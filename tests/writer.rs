// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, UNIX_EPOCH};

use empros_agent::config::{Config, EventType};
use empros_agent::record::Record;
use empros_agent::writer::{Output, Writer};

fn config(dir: &Path, extra: &str) -> Config {
    Config::parse(&format!(
        "output_dir='{}'\n{extra}\n[[watch]]\npath='/w'\n",
        dir.display()
    ))
    .unwrap()
}

fn record(event_type: EventType, path: &str, recursive: bool) -> Record {
    Record {
        event_type,
        path: path.to_string(),
        url: format!("u:{path}"),
        recursive,
        timestamp: "2026-01-02T03:04:05+09:00[+09:00]".parse().unwrap(),
    }
}

/// Files of the directory in name order.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    files
}

fn write_one(extra: &str, records: &[Record]) -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    Writer::new(&config(dir.path(), extra))
        .write_file(records)
        .unwrap();
    let files = files(dir.path());
    assert_eq!(files.len(), 1);
    let name = files[0].file_name().unwrap().to_str().unwrap().to_string();
    (name, std::fs::read_to_string(&files[0]).unwrap())
}

fn output(config: &Config, stop: bool) -> Output<'static> {
    Output::new(
        Writer::new(config),
        config.max_rows,
        Duration::from_millis(50),
        Arc::new(AtomicBool::new(stop)),
    )
}

#[test]
fn timestamps_keep_their_offset_and_drop_the_fraction() {
    let at = |time: &str| Record {
        timestamp: time.parse().unwrap(),
        ..record(EventType::Create, "/w/a", false)
    };
    let (_, text) = write_one(
        "columns=['event_type','path','timestamp']\nheader=false",
        &[
            at("2026-01-02T03:04:05.999+00:00[+00:00]"),
            at("2026-07-02T23:59:59-04:00[-04:00]"),
            at("2026-01-02T03:04:05+05:30[+05:30]"),
        ],
    );
    assert_eq!(
        text,
        "create,/w/a,2026-01-02T03:04:05+00:00\ncreate,/w/a,2026-07-02T23:59:59-04:00\ncreate,/w/a,2026-01-02T03:04:05+05:30\n"
    );
}

#[test]
fn csv_quotes_and_selects_columns() {
    let (name, text) = write_one(
        "columns=['event_type','url','recursive']",
        &[record(EventType::Delete, "/w/a,\"b\".txt", false)],
    );
    assert!(
        name.starts_with("events-") && name.ends_with("-000001.csv"),
        "{name}"
    );
    assert_eq!(text, "delete,\"u:/w/a,\"\"b\"\".txt\",false\n");
}

#[test]
fn tsv_skips_unrepresentable() {
    let (name, text) = write_one(
        "format='tsv'",
        &[
            record(EventType::Create, "/w/a\"b", false),
            record(EventType::Create, "/w/x\ty", false),
            record(EventType::Create, "/w/x\ny", false),
        ],
    );
    assert!(name.ends_with(".tsv"), "{name}");
    assert_eq!(text, "create\t/w/a\"b\tfalse\t2026-01-02T03:04:05+09:00\n");
}

#[test]
fn jsonl_uses_column_names() {
    let (name, text) = write_one(
        "format='jsonl'",
        &[record(EventType::Delete, "/w/d/", true)],
    );
    assert!(name.ends_with(".jsonl"), "{name}");
    assert_eq!(
        text,
        "{\"event_type\":\"delete\",\"path\":\"/w/d/\",\"recursive\":true,\"timestamp\":\"2026-01-02T03:04:05+09:00\"}\n"
    );
}

#[test]
fn header_row() {
    let (_, text) = write_one("header=true", &[record(EventType::Create, "/w/a", false)]);
    assert_eq!(
        text.lines().next(),
        Some("event_type,path,recursive,timestamp")
    );
    assert_eq!(text.lines().count(), 2);
}

#[test]
fn splits_in_name_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = output(&config(dir.path(), "max_rows=10"), false);
    for i in 0..25 {
        out.push(record(EventType::Create, &format!("/w/{i:02}"), false));
    }
    out.flush();
    let files = files(dir.path());
    let rows: Vec<usize> = files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap().lines().count())
        .collect();
    assert_eq!(rows, [10, 10, 5]);
    assert!(files.iter().all(|f| f.extension().unwrap() == "csv"));
    assert!(
        std::fs::read_to_string(&files[0])
            .unwrap()
            .starts_with("create,/w/00,")
    );
    assert!(
        std::fs::read_to_string(&files[2])
            .unwrap()
            .starts_with("create,/w/20,")
    );
}

#[test]
fn never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let mut writer = Writer::new(&config(dir.path(), ""));
    let records = [record(EventType::Create, "/w/a", false)];
    writer.write_file(&records).unwrap();
    writer.write_file(&records).unwrap();
    // A second writer, as after a restart, must not reuse a name either.
    Writer::new(&config(dir.path(), ""))
        .write_file(&records)
        .unwrap();
    assert_eq!(files(dir.path()).len(), 3);
}

#[test]
fn retries_until_writable() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out");
    std::fs::write(&target, "not a directory").unwrap();
    let config = config(&target, "");
    let thread = std::thread::spawn(move || {
        let mut out = output(&config, false);
        out.push(record(EventType::Create, "/w/a", false));
        out.flush();
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(!thread.is_finished());
    std::fs::remove_file(&target).unwrap();
    // The writer creates the directory, possibly before this thread gets to run again.
    thread.join().unwrap();
    assert_eq!(files(&target).len(), 1);
}

#[test]
fn gives_up_when_stopping() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out");
    std::fs::write(&target, "not a directory").unwrap();
    let mut out = output(&config(&target, ""), true);
    out.push(record(EventType::Create, "/w/a", false));
    out.flush();
}

/// Fess reads the files in the order of their modification times, in milliseconds.
#[test]
fn modification_times_increase_with_the_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut writer = Writer::new(&config(dir.path(), ""));
    for _ in 0..200 {
        writer
            .write_file(&[record(EventType::Create, "/w/a", false)])
            .unwrap();
    }
    let times: Vec<u128> = files(dir.path())
        .iter()
        .map(|file| {
            let modified = std::fs::metadata(file).unwrap().modified().unwrap();
            modified.duration_since(UNIX_EPOCH).unwrap().as_millis()
        })
        .collect();
    assert_eq!(times.len(), 200);
    assert!(times.is_sorted_by(|a, b| a < b), "{times:?}");
}
