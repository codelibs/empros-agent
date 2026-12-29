// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Configuration file (TOML).

use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;

use crate::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Csv,
    Tsv,
    Jsonl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventType {
    Create,
    Modify,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    EventType,
    Path,
    Url,
    Recursive,
    Timestamp,
}

impl EventType {
    pub fn as_str(self) -> &'static str {
        match self {
            EventType::Create => "create",
            EventType::Modify => "modify",
            EventType::Delete => "delete",
        }
    }
}

impl Column {
    /// Name used in a header line and as a JSON key.
    pub fn name(self) -> &'static str {
        match self {
            Column::EventType => "event_type",
            Column::Path => "path",
            Column::Url => "url",
            Column::Recursive => "recursive",
            Column::Timestamp => "timestamp",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub output_dir: PathBuf,
    pub format: Format,
    pub max_rows: usize,
    pub flush_interval: Duration,
    pub log_file: Option<PathBuf>,
    pub columns: Vec<Column>,
    pub header: bool,
    pub watches: Vec<WatchConfig>,
}

#[derive(Debug, Clone)]
pub struct WatchConfig {
    pub path: PathBuf,
    pub url: Option<String>,
    pub events: Vec<EventType>,
    pub recursive: bool,
    pub include: Vec<Regex>,
    pub exclude: Vec<Regex>,
    pub exclude_no_extension: bool,
    pub include_directories: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    output_dir: PathBuf,
    #[serde(default = "default_format")]
    format: Format,
    #[serde(default = "default_max_rows")]
    max_rows: usize,
    #[serde(default = "default_flush_interval")]
    flush_interval_seconds: u64,
    log_file: Option<PathBuf>,
    #[serde(default = "default_columns")]
    columns: Vec<Column>,
    #[serde(default)]
    header: bool,
    #[serde(default)]
    watch: Vec<RawWatch>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWatch {
    path: PathBuf,
    url: Option<String>,
    #[serde(default = "default_events")]
    events: Vec<EventType>,
    #[serde(default = "default_recursive")]
    recursive: bool,
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    exclude_no_extension: bool,
    #[serde(default)]
    include_directories: bool,
}

fn default_format() -> Format {
    Format::Csv
}

fn default_max_rows() -> usize {
    10_000
}

fn default_flush_interval() -> u64 {
    60
}

fn default_columns() -> Vec<Column> {
    vec![
        Column::EventType,
        Column::Path,
        Column::Recursive,
        Column::Timestamp,
    ]
}

fn default_events() -> Vec<EventType> {
    vec![EventType::Create, EventType::Modify, EventType::Delete]
}

fn default_recursive() -> bool {
    true
}

fn patterns(patterns: &[String]) -> Result<Vec<Regex>> {
    patterns.iter().map(|p| Ok(Regex::new(p)?)).collect()
}

impl Config {
    pub fn parse(toml: &str) -> Result<Config> {
        let raw: RawConfig = toml::from_str(toml)?;
        if raw.watch.is_empty() {
            return Err("at least one [[watch]] is required".into());
        }
        if raw.output_dir.as_os_str().is_empty() {
            return Err("output_dir must not be empty".into());
        }
        if raw.max_rows == 0 {
            return Err("max_rows must be greater than 0".into());
        }
        if raw.flush_interval_seconds == 0 {
            return Err("flush_interval_seconds must be greater than 0".into());
        }
        if !raw.columns.contains(&Column::EventType) {
            return Err("columns must contain event_type".into());
        }
        if !raw.columns.contains(&Column::Path) && !raw.columns.contains(&Column::Url) {
            return Err("columns must contain path or url".into());
        }
        let mut watches = Vec::with_capacity(raw.watch.len());
        for w in raw.watch {
            if w.path.as_os_str().is_empty() {
                return Err("watch path must not be empty".into());
            }
            watches.push(WatchConfig {
                include: patterns(&w.include)?,
                exclude: patterns(&w.exclude)?,
                path: w.path,
                url: w.url,
                events: w.events,
                recursive: w.recursive,
                exclude_no_extension: w.exclude_no_extension,
                include_directories: w.include_directories,
            });
        }
        Ok(Config {
            output_dir: raw.output_dir,
            format: raw.format,
            max_rows: raw.max_rows,
            flush_interval: Duration::from_secs(raw.flush_interval_seconds),
            log_file: raw.log_file,
            columns: raw.columns,
            header: raw.header,
            watches,
        })
    }

    /// Reads a configuration file. Relative paths are resolved against its directory,
    /// because a Windows service does not start in a useful working directory.
    pub fn load(path: &Path) -> Result<Config> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut config = Config::parse(&text)?;
        let base = std::path::absolute(path)?;
        let base = base.parent().unwrap_or(Path::new("."));
        let resolve = |p: &Path| std::path::absolute(base.join(p));
        config.output_dir = resolve(&config.output_dir)?;
        if let Some(log_file) = &config.log_file {
            config.log_file = Some(resolve(log_file)?);
        }
        for watch in &mut config.watches {
            watch.path = resolve(&watch.path)?;
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c = Config::parse("output_dir='/o'\n[[watch]]\npath='/w'\n").unwrap();
        assert_eq!(c.format, Format::Csv);
        assert_eq!(c.max_rows, 10_000);
        assert_eq!(c.flush_interval, Duration::from_secs(60));
        assert_eq!(
            c.columns,
            [
                Column::EventType,
                Column::Path,
                Column::Recursive,
                Column::Timestamp
            ]
        );
        assert!(!c.header);
        let w = &c.watches[0];
        assert_eq!(
            w.events,
            [EventType::Create, EventType::Modify, EventType::Delete]
        );
        assert!(w.recursive && !w.include_directories && !w.exclude_no_extension);
        assert!(w.include.is_empty() && w.exclude.is_empty() && w.url.is_none());
    }

    #[test]
    fn rejects_invalid() {
        for toml in [
            "output_dir='/o'",                                               // no watch
            "output_dir='/o'\ncolumns=['path']\n[[watch]]\npath='/w'",       // no event_type
            "output_dir='/o'\ncolumns=['event_type']\n[[watch]]\npath='/w'", // no path or url
            "output_dir='/o'\nmax_rows=0\n[[watch]]\npath='/w'",
            "output_dir='/o'\nflush_interval_seconds=0\n[[watch]]\npath='/w'",
            "output_dir='/o'\n[[watch]]\npath='/w'\nexclude=['(']",
            "output_dir='/o'\n[[watch]]\npath='/w'\nevents=['overflow']",
            "output_dir='/o'\nmax_row=1\n[[watch]]\npath='/w'", // unknown key
        ] {
            assert!(Config::parse(toml).is_err(), "{toml}");
        }
    }

    #[test]
    fn the_sample_configurations_are_valid() {
        let sample = Config::parse(include_str!("../dist/agent.toml")).unwrap();
        assert_eq!(sample.format, Format::Csv);
        assert!(!sample.watches[0].exclude.is_empty());
        let fess = Config::parse(include_str!("../dist/agent-fess.toml")).unwrap();
        assert_eq!(fess.format, Format::Csv);
        assert_eq!(
            fess.columns,
            [
                Column::EventType,
                Column::Url,
                Column::Recursive,
                Column::Timestamp
            ]
        );
        assert!(fess.watches[0].url.is_some() && !fess.watches[0].include_directories);
        let linux = Config::parse(include_str!("../dist/agent-linux.toml")).unwrap();
        assert_eq!(linux.output_dir, Path::new("/var/lib/empros-agent/output"));
        assert_eq!(linux.watches[0].path, Path::new("/srv/share"));
        // The installer of Windows appends the watched path to its template.
        let template = include_str!("../packaging/windows/config.toml");
        let windows = Config::parse(&format!("{template}path = '''D:\\Bob's 共有'''\n")).unwrap();
        assert_eq!(windows.output_dir, Path::new("output"));
        assert_eq!(windows.log_file, Some(PathBuf::from("logs/agent.log")));
        assert_eq!(windows.watches[0].path, Path::new("D:\\Bob's 共有"));
        assert!(!windows.watches[0].exclude.is_empty());
    }

    #[test]
    fn load_resolves_paths_against_the_config_directory() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agent.toml");
        std::fs::write(
            &file,
            "output_dir='out'\nlog_file='a.log'\n[[watch]]\npath='share'\n",
        )
        .unwrap();
        let c = Config::load(&file).unwrap();
        assert_eq!(c.output_dir, dir.path().join("out"));
        assert_eq!(c.log_file, Some(dir.path().join("a.log")));
        assert_eq!(c.watches[0].path, dir.path().join("share"));
    }
}
