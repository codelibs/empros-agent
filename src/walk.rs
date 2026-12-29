// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Lists the content of directories.

use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, FixedOffset, Local};

use crate::Result;
use crate::change::{WatchCtx, has_link};
use crate::config::{Config, EventType};
use crate::record::Record;
use crate::writer::{Output, RETRY, Writer};

/// Emits a `create` row for what is inside `roots`. Links are not followed.
/// Paths in `skip` already have a row. `cancel` stops the listing.
pub fn walk(
    roots: Vec<(String, DateTime<FixedOffset>)>,
    ctx: &WatchCtx,
    skip: &HashSet<String>,
    cancel: &dyn Fn() -> bool,
    sink: &mut dyn FnMut(Record),
) {
    if !ctx.events.contains(&EventType::Create) {
        return;
    }
    let roots: BTreeMap<String, DateTime<FixedOffset>> = roots.into_iter().collect();
    for (root, at) in &roots {
        // A root inside another one is listed with it.
        let covered = ctx.recursive
            && root
                .match_indices('/')
                .any(|(i, _)| roots.contains_key(&root[..i]));
        if covered || has_link(&ctx.root, root) {
            continue;
        }
        let mut emit = |path: String| {
            if !skip.contains(&path) {
                sink(ctx.record(EventType::Create, path, false, *at));
            }
        };
        if ctx.include_directories && *root != ctx.root {
            emit(format!("{root}/"));
        }
        let mut directories = vec![root.clone()];
        while let Some(directory) = directories.pop() {
            // Checked again right before reading: it may have changed since it was found.
            if has_link(&ctx.root, &directory) {
                continue;
            }
            let entries = match std::fs::read_dir(&directory) {
                Ok(entries) => entries,
                Err(e) => {
                    warn_unless_gone(&directory, &e);
                    continue;
                }
            };
            for entry in entries {
                if cancel() {
                    return;
                }
                let entry = entry.and_then(|e| Ok((e.file_name(), e.file_type()?)));
                let (name, file_type) = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        warn_unless_gone(&directory, &e);
                        continue;
                    }
                };
                let Some(name) = name.to_str() else {
                    log::warn!("skipped a name that is not UTF-8 in {directory:?}: {name:?}");
                    continue;
                };
                let path = format!("{}/{name}", directory.trim_end_matches('/'));
                // A link is neither a directory nor a file here.
                if file_type.is_dir() {
                    if ctx.filter.dir(&path) {
                        if ctx.include_directories {
                            emit(format!("{path}/"));
                        }
                        if ctx.recursive {
                            directories.push(path);
                        }
                    }
                } else if file_type.is_file() && ctx.filter.file(&path) {
                    emit(path);
                }
            }
        }
    }
}

/// Writes a `create` row for every file that exists now.
pub fn scan(config: &Config, stop: Arc<AtomicBool>) -> Result<()> {
    let at = Local::now().fixed_offset();
    let mut output = Output::new(Writer::new(config), config.max_rows, RETRY, stop.clone());
    for watch in &config.watches {
        if !watch.path.is_dir() {
            return Err(format!("not a directory: {}", watch.path.display()).into());
        }
        let mut ctx = WatchCtx::new(config, watch)?;
        ctx.events = vec![EventType::Create];
        walk(
            vec![(ctx.root.clone(), at)],
            &ctx,
            &HashSet::new(),
            &|| stop.load(Ordering::SeqCst),
            &mut |record| output.push(record),
        );
    }
    output.flush();
    if stop.load(Ordering::SeqCst) {
        return Err("stopped before everything was listed".into());
    }
    Ok(())
}

fn warn_unless_gone(directory: &str, error: &std::io::Error) {
    if error.kind() != ErrorKind::NotFound {
        log::warn!("cannot list {directory:?}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::config::Config;
    use crate::paths::slash;

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a/sub")).unwrap();
        std::fs::create_dir(dir.path().join("a/empty")).unwrap();
        std::fs::write(dir.path().join("a/f1"), "").unwrap();
        std::fs::write(dir.path().join("a/sub/f2"), "").unwrap();
        dir
    }

    /// Paths, relative to the watched directory, emitted for the given roots.
    fn walked(
        root: &Path,
        watch: &str,
        roots: &[&str],
        skip: &[&str],
        cancel: bool,
    ) -> Vec<String> {
        let root = slash(root).unwrap();
        let config = Config::parse(&format!(
            "output_dir='/o'\n[[watch]]\npath='{root}'\n{watch}\n"
        ))
        .unwrap();
        let ctx = WatchCtx::new(&config, &config.watches[0]).unwrap();
        let at = DateTime::parse_from_rfc3339("2026-01-02T03:04:05+09:00").unwrap();
        let full = |p: &&str| {
            if p.is_empty() {
                root.clone()
            } else {
                format!("{root}/{p}")
            }
        };
        let mut out = Vec::new();
        walk(
            roots.iter().map(|p| (full(p), at)).collect(),
            &ctx,
            &skip.iter().map(full).collect(),
            &|| cancel,
            &mut |r| {
                assert_eq!(r.event_type.as_str(), "create");
                assert!(!r.recursive);
                out.push(r.path[root.len() + 1..].to_string());
            },
        );
        out.sort();
        out
    }

    #[test]
    fn nested_roots_are_listed_once() {
        let t = tree();
        assert_eq!(
            walked(t.path(), "", &["a", "a/sub", "a"], &[], false),
            ["a/f1", "a/sub/f2"]
        );
    }

    #[test]
    fn directories_are_listed_on_request() {
        let t = tree();
        assert_eq!(
            walked(t.path(), "include_directories=true", &["a"], &[], false),
            ["a/", "a/empty/", "a/f1", "a/sub/", "a/sub/f2"]
        );
    }

    #[test]
    fn the_watched_directory_has_no_row_of_its_own() {
        let t = tree();
        assert_eq!(
            walked(t.path(), "include_directories=true", &[""], &[], false),
            ["a/", "a/empty/", "a/f1", "a/sub/", "a/sub/f2"]
        );
    }

    #[test]
    fn skip_exclude_events_and_cancel() {
        let t = tree();
        assert_eq!(walked(t.path(), "", &["a"], &["a/f1"], false), ["a/sub/f2"]);
        assert_eq!(
            walked(t.path(), "exclude=['/sub$']", &["a"], &[], false),
            ["a/f1"]
        );
        assert!(walked(t.path(), "events=['modify','delete']", &["a"], &[], false).is_empty());
        assert!(walked(t.path(), "", &["a"], &[], true).is_empty());
    }

    #[test]
    fn non_recursive_lists_direct_files() {
        let t = tree();
        assert_eq!(
            walked(t.path(), "recursive=false", &["a"], &[], false),
            ["a/f1"]
        );
    }

    #[test]
    fn links_are_not_followed() {
        let t = tree();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "").unwrap();
        let link = t.path().join("a").join("link");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), &link).unwrap();
            std::os::unix::fs::symlink(outside.path().join("secret"), t.path().join("a/flink"))
                .unwrap();
        }
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(outside.path())
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            walked(t.path(), "", &["a"], &[], false),
            ["a/f1", "a/sub/f2"]
        );
        // A directory to list may have been replaced by a link since it was chosen.
        std::fs::create_dir(outside.path().join("inner")).unwrap();
        std::fs::write(outside.path().join("inner/deep"), "").unwrap();
        for roots in [["a/link"], ["a/link/inner"]] {
            let rows = walked(t.path(), "include_directories=true", &roots, &[], false);
            assert!(rows.is_empty(), "{rows:?}");
        }
    }
}
