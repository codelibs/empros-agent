// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Decides which paths are reported.

use regex::Regex;

use crate::config::WatchConfig;

/// Files written by the agent itself, as `/` separated paths.
#[derive(Debug, Clone)]
pub struct OwnFiles {
    pub output_dir: String,
    pub log_file: Option<String>,
}

impl OwnFiles {
    fn contains(&self, path: &str) -> bool {
        // Windows names are case-insensitive.
        let fold = |p: &str| {
            if cfg!(windows) {
                p.to_lowercase()
            } else {
                p.to_string()
            }
        };
        let path = fold(path);
        let output_dir = fold(&self.output_dir);
        let in_output_dir = path
            .strip_prefix(output_dir.trim_end_matches('/'))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        in_output_dir
            || self
                .log_file
                .as_deref()
                .is_some_and(|log| is_log_file(&path, &fold(log)))
    }
}

/// The log file itself, or one of its rotations (`name_rCURRENT.log`, `name_r00000.log`).
fn is_log_file(path: &str, log: &str) -> bool {
    if path == log {
        return true;
    }
    let (stem, extension) = match log.rsplit_once('.') {
        Some((stem, extension)) if !extension.contains('/') => (stem, format!(".{extension}")),
        _ => (log, String::new()),
    };
    path.strip_prefix(stem)
        .and_then(|rest| rest.strip_suffix(extension.as_str()))
        .and_then(|rest| rest.strip_prefix("_r").or_else(|| rest.strip_prefix("_R")))
        .is_some_and(|number| {
            number.eq_ignore_ascii_case("current")
                || (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        })
}

#[derive(Debug, Clone)]
pub struct Filter {
    /// Offset of the first name below the watched root.
    start: usize,
    include: Vec<Regex>,
    exclude: Vec<Regex>,
    exclude_no_extension: bool,
    own: OwnFiles,
}

impl Filter {
    pub fn new(root: &str, watch: &WatchConfig, own: OwnFiles) -> Filter {
        Filter {
            start: root.trim_end_matches('/').len() + 1,
            include: watch.include.clone(),
            exclude: watch.exclude.clone(),
            exclude_no_extension: watch.exclude_no_extension,
            own,
        }
    }

    /// Whether a file is reported.
    pub fn file(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        self.dir(path)
            && (self.include.is_empty() || self.include.iter().any(|p| p.is_match(path)))
            && (!self.exclude_no_extension || name.contains('.'))
    }

    /// Whether a directory is reported and searched.
    pub fn dir(&self, path: &str) -> bool {
        !self.own.contains(path) && !self.excluded(path)
    }

    /// An exclude pattern applies to the path and to each directory below the root.
    fn excluded(&self, path: &str) -> bool {
        if self.exclude.is_empty() {
            return false;
        }
        let parents = path
            .get(self.start..)
            .into_iter()
            .flat_map(|below| below.match_indices('/'))
            .map(|(i, _)| &path[..self.start + i]);
        parents
            .chain([path])
            .any(|p| self.exclude.iter().any(|e| e.is_match(p)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const DEFAULT_EXCLUDE: &str = r"exclude = ['(^|/)~\$', '\.tmp$', '(^|/)Thumbs\.db$', '(^|/)desktop\.ini$',
           '(^|/)\$RECYCLE\.BIN(/|$)', '(^|/)System Volume Information(/|$)']";

    fn filter(root: &str, watch: &str) -> Filter {
        let config =
            Config::parse(&format!("output_dir='/o'\n[[watch]]\npath='/w'\n{watch}\n")).unwrap();
        let own = OwnFiles {
            output_dir: "/w/out".to_string(),
            log_file: Some("/w/agent.log".to_string()),
        };
        Filter::new(root, &config.watches[0], own)
    }

    #[test]
    fn default_exclude_patterns() {
        let f = filter("/w", DEFAULT_EXCLUDE);
        assert!(!f.file("/w/~$a.docx"));
        assert!(!f.file("/w/x.tmp"));
        assert!(!f.file("/w/$RECYCLE.BIN/a.txt"));
        assert!(!f.dir("/w/System Volume Information"));
        assert!(f.file("/w/a.txt"));
    }

    #[test]
    fn exclude_applies_to_parent_directories() {
        let f = filter("/w", "exclude = ['/tmp$']");
        assert!(!f.file("/w/tmp/a"));
        assert!(!f.file("/w/x/tmp/y/a"));
        assert!(!f.dir("/w/tmp"));
        assert!(f.file("/w/a/tmp.txt"));
    }

    #[test]
    fn include_applies_to_files_only() {
        let f = filter("/w", r"include = ['\.txt$']");
        assert!(!f.file("/w/a.md"));
        assert!(f.file("/w/a.txt"));
        assert!(f.dir("/w/docs"));
    }

    #[test]
    fn files_without_extension_can_be_excluded() {
        let f = filter("/w", "exclude_no_extension = true");
        assert!(!f.file("/w/README"));
        assert!(!f.file("/w/a.b/README"));
        assert!(f.dir("/w/docs"));
        assert!(filter("/w", "").file("/w/README"));
    }

    #[test]
    fn own_files_are_never_reported() {
        let f = filter("/w", "");
        assert!(!f.file("/w/out/e.csv"));
        assert!(!f.dir("/w/out"));
        assert!(!f.file("/w/agent.log"));
        assert!(!f.file("/w/agent_r00001.log"));
        assert!(!f.file("/w/agent_rCURRENT.log"));
        assert!(f.file("/w/other.log"));
        assert!(f.file("/w/agent_report.log"));
        assert!(f.file("/w/outer/a"));
        assert!(f.file("/w/sub/agent.log"));
    }

    #[test]
    fn root_that_ends_with_a_slash() {
        let f = filter("D:/", "exclude = ['/tmp$']");
        assert!(f.file("D:/a.txt"));
        assert!(!f.file("D:/tmp/a.txt"));
    }

    #[cfg(windows)]
    #[test]
    fn own_files_ignore_case_on_windows() {
        let f = filter("/w", "");
        assert!(!f.file("/W/OUT/e.csv"));
        assert!(!f.file("/w/Agent.LOG"));
    }
}
