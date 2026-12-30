// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Turns the notifications collected for each path into output rows.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use jiff::ZonedDateTime;
use same_file::Handle;

use crate::Result;
use crate::config::{Config, EventType, WatchConfig};
use crate::filter::{Filter, OwnFiles};
use crate::paths::{slash, to_url};
use crate::record::Record;

/// What a removed path was, as far as the notification tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// Created, or renamed to this path.
    Appeared,
    Modified,
    /// Removed, or renamed away from this path.
    Gone(Kind),
}

/// What is at a path when the rows are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Missing,
    File,
    Dir,
    Unreadable,
}

/// Settings of one watched directory.
#[derive(Debug, Clone)]
pub struct WatchCtx {
    pub root: String,
    pub url: Option<String>,
    pub events: Vec<EventType>,
    pub recursive: bool,
    pub include_directories: bool,
    pub filter: Filter,
}

impl WatchCtx {
    pub fn new(config: &Config, watch: &WatchConfig) -> Result<WatchCtx> {
        let string = |path: &Path| {
            slash(path).ok_or_else(|| format!("path is not UTF-8: {}", path.display()))
        };
        let root = string(&watch.path)?;
        // Compared as directories, not as names: a link, a share or a mapped drive leads to
        // the same one under another name.
        let real_output = real_path(&config.output_dir);
        if below(&real_path(&watch.path), &real_output).is_some() {
            return Err(format!("output_dir must not be or contain the watched {root}").into());
        }
        // Notifications for an output directory inside it use the name below the root.
        let output_dir = match below(&real_output, &watch.path) {
            Some(rest) => watch.path.join(rest),
            None => config.output_dir.clone(),
        };
        let own = OwnFiles {
            output_dir: string(&output_dir)?,
            log_file: config.log_file.as_deref().map(string).transpose()?,
        };
        Ok(WatchCtx {
            filter: Filter::new(&root, watch, own),
            root,
            url: watch.url.clone(),
            events: watch.events.clone(),
            recursive: watch.recursive,
            include_directories: watch.include_directories,
        })
    }

    pub(crate) fn record(
        &self,
        event_type: EventType,
        path: String,
        recursive: bool,
        timestamp: ZonedDateTime,
    ) -> Record {
        Record {
            event_type,
            url: to_url(self.url.as_deref(), &self.root, &path),
            path,
            recursive,
            timestamp,
        }
    }
}

/// What was reported about one path since the last output.
struct Flags {
    appeared: bool,
    modified: bool,
    /// The path was removed, and it may have been a file.
    gone_file: bool,
    /// The path was removed, and it may have been a directory.
    gone_dir: bool,
    last_gone: bool,
    /// Time of the last notification.
    at: ZonedDateTime,
}

/// Notifications not yet written, merged by path.
#[derive(Default)]
pub struct Pending(BTreeMap<String, Flags>);

impl Pending {
    pub fn add(&mut self, path: String, notice: Notice, at: ZonedDateTime) {
        let flags = self.0.entry(path).or_insert(Flags {
            appeared: false,
            modified: false,
            gone_file: false,
            gone_dir: false,
            last_gone: false,
            at: at.clone(),
        });
        flags.at = at;
        flags.last_gone = matches!(notice, Notice::Gone(_));
        match notice {
            Notice::Appeared => flags.appeared = true,
            Notice::Modified => flags.modified = true,
            Notice::Gone(kind) => {
                flags.gone_file |= kind != Kind::Dir;
                flags.gone_dir |= kind != Kind::File;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Rows of one output unit. `deletes` are written first, then `upserts`, then the
/// content of the directories in `walks`.
#[derive(Debug)]
pub struct Resolved {
    pub deletes: Vec<Record>,
    pub upserts: Vec<Record>,
    pub walks: Vec<(String, ZonedDateTime)>,
}

/// Decides the rows from what is at each path now and what was reported about it, so
/// that the order in which notifications arrived does not remove what still exists.
pub fn resolve(pending: Pending, ctx: &WatchCtx, state: &dyn Fn(&str) -> State) -> Resolved {
    let mut resolved = Resolved {
        deletes: Vec::new(),
        upserts: Vec::new(),
        walks: Vec::new(),
    };
    for (path, flags) in pending.0 {
        match state(&path) {
            State::Missing => resolved.delete(ctx, &path, &flags, true),
            State::File => resolved.upsert(ctx, path, &flags),
            State::Unreadable if flags.last_gone => resolved.delete(ctx, &path, &flags, true),
            State::Unreadable => resolved.upsert(ctx, path, &flags),
            State::Dir => resolved.directory(ctx, path, &flags),
        }
    }
    resolved
}

impl Resolved {
    fn delete(&mut self, ctx: &WatchCtx, path: &str, flags: &Flags, recursive: bool) {
        if !ctx.events.contains(&EventType::Delete) {
            return;
        }
        if flags.gone_file && ctx.filter.file(path) {
            let record = ctx.record(EventType::Delete, path.to_string(), false, flags.at.clone());
            self.deletes.push(record);
        }
        if recursive && flags.gone_dir && ctx.filter.dir(path) {
            let record = ctx.record(
                EventType::Delete,
                format!("{path}/"),
                true,
                flags.at.clone(),
            );
            self.deletes.push(record);
        }
    }

    fn upsert(&mut self, ctx: &WatchCtx, path: String, flags: &Flags) {
        let requested = |event| ctx.events.contains(&event);
        let event = if flags.appeared && requested(EventType::Create) {
            EventType::Create
        } else if flags.modified && requested(EventType::Modify) {
            EventType::Modify
        } else {
            return;
        };
        if ctx.filter.file(&path) {
            self.upserts
                .push(ctx.record(event, path, false, flags.at.clone()));
        }
    }

    fn directory(&mut self, ctx: &WatchCtx, path: String, flags: &Flags) {
        let gone = flags.gone_file || flags.gone_dir;
        let create = ctx.events.contains(&EventType::Create);
        let walk = ctx.recursive && create;
        // The content removed by a recursive delete must be listed again.
        self.delete(ctx, &path, flags, walk);
        if !(gone || flags.appeared) || !ctx.filter.dir(&path) {
            return;
        }
        if walk {
            self.walks.push((path, flags.at.clone()));
        } else if flags.appeared && create && ctx.include_directories {
            let record = ctx.record(
                EventType::Create,
                format!("{path}/"),
                false,
                flags.at.clone(),
            );
            self.upserts.push(record);
        }
    }
}

/// Whether `path` or a directory between it and `root` is a link. A directory can be
/// replaced by a link after it was reported, and following it would leave the root.
pub(crate) fn has_link(root: &str, path: &str) -> bool {
    let start = root.trim_end_matches('/').len() + 1;
    let Some(below) = path.get(start..) else {
        return false;
    };
    below
        .match_indices('/')
        .map(|(i, _)| &path[..start + i])
        .chain([path])
        .any(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()))
}

/// State of a path below `root`. Links, paths behind a link and special files count as
/// missing.
pub fn real_state(root: &str, path: &str) -> State {
    if has_link(root, path) {
        return State::Missing;
    }
    let state = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => State::Dir,
        Ok(metadata) if metadata.is_file() => State::File,
        Ok(_) => State::Missing,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            State::Missing
        }
        Err(e) => {
            log::warn!("cannot check {path:?}: {e}");
            State::Unreadable
        }
    };
    // Windows opens a path whatever its case, so a rename of the case only would
    // otherwise never remove the old name.
    #[cfg(windows)]
    if matches!(state, State::File | State::Dir) && differs_only_in_case(root, path) {
        return State::Missing;
    }
    state
}

#[cfg(windows)]
fn differs_only_in_case(root: &str, path: &str) -> bool {
    let Some(below) = path.get(root.len()..) else {
        return false;
    };
    let Some(actual) = std::fs::canonicalize(path).ok().and_then(|p| slash(&p)) else {
        return false;
    };
    // Only the names below the root: the root itself may be written with short names.
    let given: Vec<&str> = below.trim_start_matches('/').rsplit('/').collect();
    let names: Vec<&str> = actual.rsplit('/').take(given.len()).collect();
    given.len() == names.len()
        && given != names
        && given
            .iter()
            .zip(&names)
            .all(|(a, b)| a.to_lowercase() == b.to_lowercase())
}

/// The part of `dir` below `top`, when `dir` or a directory above it is `top`.
fn below<'a>(dir: &'a Path, top: &Path) -> Option<&'a Path> {
    let top = Handle::from_path(top).ok()?;
    let ancestor = dir
        .ancestors()
        .find(|a| Handle::from_path(a).is_ok_and(|a| a == top))?;
    dir.strip_prefix(ancestor).ok()
}

/// The path with links resolved, as far as it exists.
fn real_path(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => real_path(parent).join(name),
            _ => path.to_path_buf(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::{Dir as GoneDir, File as GoneFile, Unknown};
    use Notice::{Appeared, Gone, Modified};

    fn ctx(watch: &str) -> WatchCtx {
        let config =
            Config::parse(&format!("output_dir='/o'\n[[watch]]\npath='/w'\n{watch}\n")).unwrap();
        WatchCtx::new(&config, &config.watches[0]).unwrap()
    }

    fn new_ctx(output: &std::path::Path, watch: &std::path::Path) -> Result<WatchCtx> {
        let config = Config::parse(&format!(
            "output_dir='{}'\n[[watch]]\npath='{}'\n",
            output.display(),
            watch.display()
        ))
        .unwrap();
        WatchCtx::new(&config, &config.watches[0])
    }

    #[test]
    fn output_dir_must_not_contain_the_watched_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let watch = tmp.path().join("watch");
        std::fs::create_dir(&watch).unwrap();
        for output in [watch.as_path(), tmp.path()] {
            assert!(new_ctx(output, &watch).is_err(), "{output:?}");
        }
    }

    /// Notifications use the name below the watched directory, not the configured one.
    #[cfg(unix)]
    #[test]
    fn output_dir_reached_through_a_link_is_excluded() {
        let tmp = tempfile::tempdir().unwrap();
        let watch = tmp.path().join("watch");
        std::fs::create_dir(&watch).unwrap();
        std::os::unix::fs::symlink(&watch, tmp.path().join("alias")).unwrap();
        // The output directory does not exist yet.
        let ctx = new_ctx(&tmp.path().join("alias/out"), &watch).unwrap();
        let root = slash(&watch).unwrap();
        assert!(!ctx.filter.file(&format!("{root}/out/events.csv")));
        assert!(ctx.filter.file(&format!("{root}/a.txt")));
    }

    /// The administrative share is another name for the same directory.
    #[cfg(windows)]
    #[test]
    fn output_dir_reached_through_a_share_is_excluded() {
        let tmp = tempfile::tempdir().unwrap();
        let watch = tmp.path().join("watch");
        std::fs::create_dir(&watch).unwrap();
        let path = tmp.path().to_str().unwrap();
        let share = PathBuf::from(format!(r"\\localhost\{}${}", &path[..1], &path[2..]));
        if !share.is_dir() {
            // Only administrators can use it. CI runs as one.
            assert!(
                std::env::var_os("CI").is_none(),
                "{share:?} is not reachable"
            );
            return;
        }
        let ctx = new_ctx(&share.join("watch").join("out"), &watch).unwrap();
        let root = slash(&watch).unwrap();
        assert!(!ctx.filter.file(&format!("{root}/out/events.csv")));
        assert!(ctx.filter.file(&format!("{root}/a.txt")));
        assert!(new_ctx(&share, &watch).is_err());
    }

    /// Rows and walks for notifications on `/w/a`.
    fn resolve_a(watch: &str, notices: &[Notice], state: State) -> (Vec<String>, Vec<String>) {
        let mut pending = Pending::default();
        let at: ZonedDateTime = "2026-01-02T03:04:05+09:00[+09:00]".parse().unwrap();
        for &notice in notices {
            pending.add("/w/a".to_string(), notice, at.clone());
        }
        let resolved = resolve(pending, &ctx(watch), &|_| state);
        let rows = resolved
            .deletes
            .iter()
            .chain(&resolved.upserts)
            .map(|r| {
                assert_eq!(r.path, r.url);
                assert_eq!(r.timestamp, at);
                let recursive = if r.recursive { " recursive" } else { "" };
                format!("{} {}{recursive}", r.event_type.as_str(), &r.path[3..])
            })
            .collect();
        let walks = resolved
            .walks
            .iter()
            .map(|(p, _)| p[3..].to_string())
            .collect();
        (rows, walks)
    }

    #[track_caller]
    fn check(watch: &str, notices: &[Notice], state: State, rows: &[&str], walks: &[&str]) {
        let (actual_rows, actual_walks) = resolve_a(watch, notices, state);
        assert_eq!(actual_rows, rows, "rows for {notices:?} {state:?} {watch}");
        assert_eq!(
            actual_walks, walks,
            "walks for {notices:?} {state:?} {watch}"
        );
    }

    #[test]
    fn files() {
        check("", &[Appeared], State::File, &["create a"], &[]);
        check("", &[Appeared, Modified], State::File, &["create a"], &[]);
        check("", &[Modified], State::File, &["modify a"], &[]);
        check("", &[Gone(GoneFile)], State::Missing, &["delete a"], &[]);
        // An editor saves by renaming the old file away and a new one in.
        check(
            "",
            &[Gone(Unknown), Appeared],
            State::File,
            &["create a"],
            &[],
        );
        // The notification for its return is still to come.
        check("", &[Gone(Unknown)], State::File, &[], &[]);
        // The removal notification is still to come.
        check("", &[Appeared], State::Missing, &[], &[]);
    }

    #[test]
    fn removed_directories() {
        check(
            "",
            &[Gone(GoneDir)],
            State::Missing,
            &["delete a/ recursive"],
            &[],
        );
        check(
            "",
            &[Gone(Unknown)],
            State::Missing,
            &["delete a", "delete a/ recursive"],
            &[],
        );
    }

    #[test]
    fn present_directories() {
        check("", &[Modified], State::Dir, &[], &[]);
        check("", &[Appeared], State::Dir, &[], &["a"]);
        // Moved in and then changed: the content must still be listed.
        check("", &[Appeared, Modified], State::Dir, &[], &["a"]);
        for notices in [&[Gone(Unknown), Appeared][..], &[Gone(Unknown)]] {
            check(
                "",
                notices,
                State::Dir,
                &["delete a", "delete a/ recursive"],
                &["a"],
            );
        }
    }

    #[test]
    fn unreadable_paths_count_as_files() {
        check(
            "",
            &[Appeared, Gone(GoneFile)],
            State::Unreadable,
            &["delete a"],
            &[],
        );
        check("", &[Modified], State::Unreadable, &["modify a"], &[]);
    }

    #[test]
    fn a_recursive_delete_needs_a_walk() {
        for watch in ["events=['delete']", "recursive=false"] {
            check(
                watch,
                &[Gone(Unknown), Appeared],
                State::Dir,
                &["delete a"],
                &[],
            );
        }
    }

    #[test]
    fn events_select_the_rows() {
        check(
            "events=['modify']",
            &[Appeared, Modified],
            State::File,
            &["modify a"],
            &[],
        );
        check(
            "events=['delete']",
            &[Gone(Unknown), Appeared],
            State::File,
            &[],
            &[],
        );
        check(
            "events=['create']",
            &[Gone(GoneFile)],
            State::Missing,
            &[],
            &[],
        );
    }

    #[test]
    fn non_recursive_watches_do_not_walk() {
        check("recursive=false", &[Appeared], State::Dir, &[], &[]);
        check(
            "recursive=false\ninclude_directories=true",
            &[Appeared],
            State::Dir,
            &["create a/"],
            &[],
        );
    }

    #[test]
    fn excluded_paths_give_nothing() {
        check(
            "exclude=['/a$']",
            &[Gone(Unknown)],
            State::Missing,
            &[],
            &[],
        );
        check("exclude=['/a$']", &[Appeared], State::Dir, &[], &[]);
        check("include=['x$']", &[Appeared], State::File, &[], &[]);
        // include is for files only.
        check(
            "include=['x$']",
            &[Gone(Unknown)],
            State::Missing,
            &["delete a/ recursive"],
            &[],
        );
    }

    #[test]
    fn real_states() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::paths::slash(dir.path()).unwrap();
        std::fs::write(dir.path().join("f"), "").unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        let state = |name: &str| real_state(&root, &format!("{root}/{name}"));
        assert_eq!(state("f"), State::File);
        assert_eq!(state("d"), State::Dir);
        assert_eq!(state("none"), State::Missing);
        assert_eq!(state("f/below-a-file"), State::Missing);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("f"), dir.path().join("link")).unwrap();
            assert_eq!(state("link"), State::Missing);
        }
    }

    #[cfg(unix)]
    #[test]
    fn paths_behind_a_link_are_missing() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("sub")).unwrap();
        std::fs::write(outside.path().join("f"), "").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("swapped")).unwrap();
        let root = crate::paths::slash(dir.path()).unwrap();
        let state = |name: &str| real_state(&root, &format!("{root}/{name}"));
        assert_eq!(state("swapped/f"), State::Missing);
        assert_eq!(state("swapped/sub"), State::Missing);
    }

    #[cfg(windows)]
    #[test]
    fn a_name_that_differs_only_in_case_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::paths::slash(dir.path()).unwrap();
        std::fs::create_dir(dir.path().join("Sub")).unwrap();
        std::fs::write(dir.path().join("Sub/Foo.txt"), "").unwrap();
        std::fs::write(dir.path().join("Ａ.txt"), "").unwrap();
        let state = |name: &str| real_state(&root, &format!("{root}/{name}"));
        assert_eq!(state("Sub/Foo.txt"), State::File);
        assert_eq!(state("Sub/foo.txt"), State::Missing);
        assert_eq!(state("sub/Foo.txt"), State::Missing);
        assert_eq!(state("sub"), State::Missing);
        assert_eq!(state("ａ.txt"), State::Missing);
    }
}
