// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Writes rows to list files.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, SecondsFormat, Utc};

use crate::config::{Column, Config, Format};
use crate::record::Record;

/// How far file times may run ahead of the clock. Beyond that the clock was set back, and
/// following the last file would hold the new ones in the future.
const AHEAD: Duration = Duration::from_secs(60);

/// Writes one file per call. A file appears under its final name only when complete.
pub struct Writer {
    dir: PathBuf,
    format: Format,
    columns: Vec<Column>,
    header: bool,
    /// Time used in the last file name. It never goes back, so names keep the write order.
    last: DateTime<Utc>,
    sequence: u32,
    /// Modification time of the last file. It increases by a millisecond or more.
    modified: SystemTime,
}

impl Writer {
    pub fn new(config: &Config) -> Writer {
        Writer {
            dir: config.output_dir.clone(),
            format: config.format,
            columns: config.columns.clone(),
            header: config.header,
            last: DateTime::<Utc>::MIN_UTC,
            sequence: 0,
            modified: SystemTime::UNIX_EPOCH,
        }
    }

    pub fn write_file(&mut self, records: &[Record]) -> io::Result<()> {
        let Some(content) = self.render(records)? else {
            return Ok(());
        };
        std::fs::create_dir_all(&self.dir)?;
        let now = Utc::now();
        if now.timestamp_millis() > self.last.timestamp_millis() {
            self.last = now;
            self.sequence = 0;
        }
        // A reader may order the files by modification time, which file systems record too
        // coarsely to tell apart files written in quick succession.
        let now = SystemTime::now();
        let next = self.modified + Duration::from_millis(1);
        self.modified = if next > now + AHEAD {
            now
        } else {
            now.max(next)
        };
        let extension = match self.format {
            Format::Csv => "csv",
            Format::Tsv => "tsv",
            Format::Jsonl => "jsonl",
        };
        loop {
            self.sequence += 1;
            let name = format!(
                "events-{}-{:06}.{extension}",
                self.last.format("%Y%m%d-%H%M%S-%3f"),
                self.sequence
            );
            let path = self.dir.join(&name);
            // rename() replaces an existing file on every platform we support.
            if path.exists() {
                continue;
            }
            let tmp = self.dir.join(format!("{name}.tmp"));
            // create_new fails on anything already there, a symbolic link included. The agent
            // may run with more rights than whoever can write to the output directory.
            let mut file = match OpenOptions::new().write(true).create_new(true).open(&tmp) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            let result = fill(&mut file, &content, |file| file.set_modified(self.modified));
            // Windows cannot rename an open file.
            drop(file);
            let result = result.and_then(|()| std::fs::rename(&tmp, &path));
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            return result;
        }
    }

    /// Returns `None` when no row can be represented in the format.
    fn render(&self, records: &[Record]) -> io::Result<Option<Vec<u8>>> {
        let names: Vec<&str> = self.columns.iter().map(|c| c.name()).collect();
        let mut rows = 0;
        let content = match self.format {
            Format::Csv => {
                let mut csv = csv::WriterBuilder::new()
                    .terminator(csv::Terminator::Any(b'\n'))
                    .from_writer(Vec::new());
                if self.header {
                    csv.write_record(&names)?;
                }
                for record in records {
                    csv.write_record(self.values(record))?;
                    rows += 1;
                }
                csv.into_inner().map_err(|e| e.into_error())?
            }
            Format::Tsv => {
                let mut content = Vec::new();
                if self.header {
                    writeln!(content, "{}", names.join("\t"))?;
                }
                for record in records {
                    let values = self.values(record);
                    if values.iter().any(|v| v.contains(['\t', '\r', '\n'])) {
                        log::warn!("skipped a name that TSV cannot hold: {:?}", record.path);
                        continue;
                    }
                    writeln!(content, "{}", values.join("\t"))?;
                    rows += 1;
                }
                content
            }
            Format::Jsonl => {
                let mut content = Vec::new();
                for record in records {
                    let fields = self
                        .columns
                        .iter()
                        .map(|&column| {
                            let value = match column {
                                Column::Recursive => record.recursive.to_string(),
                                _ => serde_json::to_string(&value(record, column))?,
                            };
                            Ok(format!("\"{}\":{value}", column.name()))
                        })
                        .collect::<serde_json::Result<Vec<_>>>()?;
                    writeln!(content, "{{{}}}", fields.join(","))?;
                    rows += 1;
                }
                content
            }
        };
        Ok((rows > 0).then_some(content))
    }

    fn values(&self, record: &Record) -> Vec<String> {
        self.columns.iter().map(|&c| value(record, c)).collect()
    }
}

/// Writes the content and gives the file its modification time.
fn fill(
    file: &mut File,
    content: &[u8],
    set_time: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    file.write_all(content)?;
    // The time only helps a reader that sorts by it. Some file systems, such as a CIFS
    // mount owned by another user, allow writing but not this: the rows matter more.
    if let Err(e) = set_time(file) {
        static WARNED: Once = Once::new();
        WARNED.call_once(|| {
            log::warn!("cannot set file times, so they may not tell the order of the files: {e}");
        });
    }
    file.sync_all()
}

fn value(record: &Record, column: Column) -> String {
    match column {
        Column::EventType => record.event_type.as_str().to_string(),
        Column::Path => record.path.clone(),
        Column::Url => record.url.clone(),
        Column::Recursive => record.recursive.to_string(),
        Column::Timestamp => record.timestamp.to_rfc3339_opts(SecondsFormat::Secs, false),
    }
}

/// Time between attempts to write while the output directory is not writable.
pub const RETRY: Duration = Duration::from_secs(5);

/// Buffers rows and writes a file for every `max_rows` of them.
pub struct Output<'a> {
    writer: Writer,
    buffer: Vec<Record>,
    max_rows: usize,
    retry: Duration,
    stop: Arc<AtomicBool>,
    /// Passes the time between two attempts.
    idle: Box<dyn FnMut(Duration) + 'a>,
}

impl<'a> Output<'a> {
    pub fn new(
        writer: Writer,
        max_rows: usize,
        retry: Duration,
        stop: Arc<AtomicBool>,
    ) -> Output<'a> {
        Output {
            writer,
            buffer: Vec::new(),
            max_rows,
            retry,
            stop,
            idle: Box::new(std::thread::sleep),
        }
    }

    /// Runs `idle` instead of sleeping between two attempts.
    pub fn idle(mut self, idle: impl FnMut(Duration) + 'a) -> Output<'a> {
        self.idle = Box::new(idle);
        self
    }

    pub fn push(&mut self, record: Record) {
        self.buffer.push(record);
        if self.buffer.len() >= self.max_rows {
            self.flush();
        }
    }

    /// Writes the buffered rows, retrying until it succeeds or a stop is requested.
    pub fn flush(&mut self) {
        if self.buffer.is_empty() {
            return;
        }
        while let Err(e) = self.writer.write_file(&self.buffer) {
            log::error!("cannot write to {}: {e}", self.writer.dir.display());
            if self.stop.load(Ordering::SeqCst) {
                log::error!("stopping, {} rows are lost", self.buffer.len());
                break;
            }
            (self.idle)(self.retry);
        }
        self.buffer.clear();
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};

    use super::*;
    use crate::config::EventType;

    fn writer_with_known_name(dir: &std::path::Path) -> Writer {
        let config = Config::parse(&format!(
            "output_dir='{}'\n[[watch]]\npath='/w'\n",
            dir.display()
        ))
        .unwrap();
        let mut writer = Writer::new(&config);
        // A time ahead of the clock is kept, so the next file name is known.
        writer.last = Utc.with_ymd_and_hms(2999, 1, 1, 0, 0, 0).unwrap();
        writer
    }

    fn records() -> [Record; 1] {
        [Record {
            event_type: EventType::Create,
            path: "/w/a".to_string(),
            url: "/w/a".to_string(),
            recursive: false,
            timestamp: DateTime::parse_from_rfc3339("2026-01-02T03:04:05+09:00").unwrap(),
        }]
    }

    const FIRST: &str = "events-29990101-000000-000-000001.csv";
    const SECOND: &str = "events-29990101-000000-000-000002.csv";

    #[test]
    fn an_existing_temporary_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join(format!("{FIRST}.tmp"));
        std::fs::write(&tmp, "keep").unwrap();
        writer_with_known_name(dir.path())
            .write_file(&records())
            .unwrap();
        assert_eq!(std::fs::read_to_string(&tmp).unwrap(), "keep");
        assert!(dir.path().join(SECOND).is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_at_the_temporary_name_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        std::fs::write(&victim, "keep").unwrap();
        std::os::unix::fs::symlink(&victim, dir.path().join(format!("{FIRST}.tmp"))).unwrap();
        writer_with_known_name(dir.path())
            .write_file(&records())
            .unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
        assert!(dir.path().join(SECOND).is_file());
    }

    #[test]
    fn a_file_whose_time_cannot_be_set_is_still_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        let mut file = File::create(&path).unwrap();
        let refused = |_: &File| Err(io::Error::from(io::ErrorKind::PermissionDenied));
        fill(&mut file, b"row", refused).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"row");
    }

    #[test]
    fn a_clock_set_back_does_not_leave_file_times_in_the_future() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = writer_with_known_name(dir.path());
        // As if a file had been written an hour ahead of what the clock says now.
        writer.modified = SystemTime::now() + Duration::from_secs(3600);
        writer.write_file(&records()).unwrap();
        let file = std::fs::read_dir(dir.path()).unwrap().next().unwrap();
        let modified = file.unwrap().metadata().unwrap().modified().unwrap();
        assert!(modified < SystemTime::now() + Duration::from_secs(120));
    }
}
