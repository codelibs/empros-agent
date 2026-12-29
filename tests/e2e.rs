// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Runs the agent against real file operations. The check is that applying the output rows,
//! in order, to the files that existed before gives the files that exist afterwards.

#![cfg(any(windows, target_os = "linux"))]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel, sync_channel};
use std::thread::{JoinHandle, sleep};
use std::time::{Duration, Instant};

use empros_agent::agent;
use empros_agent::change::{Kind, Notice};
use empros_agent::config::Config;
use empros_agent::paths::slash;
use empros_agent::walk;
use empros_agent::watch::Msg;

struct Dirs {
    _tmp: tempfile::TempDir,
    watch: PathBuf,
    out: PathBuf,
    outside: PathBuf,
}

fn dirs() -> Dirs {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        watch: tmp.path().join("watch"),
        out: tmp.path().join("out"),
        outside: tmp.path().join("outside"),
        _tmp: tmp,
    };
    fs::create_dir(&dirs.watch).unwrap();
    fs::create_dir(&dirs.outside).unwrap();
    dirs
}

fn config(watch: &Path, out: &Path, top: &str, watch_settings: &str) -> Config {
    let flush = if top.contains("flush_interval_seconds") {
        ""
    } else {
        "flush_interval_seconds=1\n"
    };
    Config::parse(&format!(
        "output_dir='{}'\n{flush}{top}\n[[watch]]\npath='{}'\n{watch_settings}\n",
        out.display(),
        watch.display()
    ))
    .unwrap()
}

struct Running {
    tx: Sender<Msg>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

fn start(config: Config) -> Running {
    let (tx, rx) = channel();
    let (ready_tx, ready_rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let (tx, stop) = (tx.clone(), stop.clone());
        std::thread::spawn(move || {
            agent::run(&config, tx, rx, stop, || ready_tx.send(()).unwrap()).unwrap();
        })
    };
    ready_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("the agent did not start");
    Running { tx, stop, thread }
}

impl Running {
    fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        self.tx.send(Msg::Stop).unwrap();
        self.thread.join().unwrap();
    }

    /// Lets the notifications arrive, then stops.
    fn settle_and_stop(self) {
        sleep(Duration::from_secs(2));
        self.stop();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    event: String,
    path: String,
    recursive: bool,
}

fn row(event: &str, path: String, recursive: bool) -> Row {
    Row {
        event: event.to_string(),
        path,
        recursive,
    }
}

/// Output files in name order.
fn output_files(out: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(out) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries.map(|e| e.unwrap().path()).collect();
    files.sort();
    files
}

fn rows(out: &Path) -> Vec<Row> {
    let mut rows = Vec::new();
    for file in output_files(out) {
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .from_path(file)
            .unwrap();
        for record in reader.records() {
            let record = record.unwrap();
            rows.push(row(&record[0], record[1].to_string(), &record[2] == "true"));
        }
    }
    rows
}

fn path_of(root: &Path, name: &str) -> String {
    format!("{}/{name}", slash(root).unwrap())
}

fn files_on_disk(directory: &Path) -> BTreeSet<String> {
    let mut files = BTreeSet::new();
    let mut directories = vec![slash(directory).unwrap()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(&directory).unwrap() {
            let entry = entry.unwrap();
            let path = format!("{directory}/{}", entry.file_name().to_str().unwrap());
            if entry.file_type().unwrap().is_dir() {
                directories.push(path);
            } else {
                files.insert(path);
            }
        }
    }
    files
}

fn apply(mut files: BTreeSet<String>, rows: &[Row]) -> BTreeSet<String> {
    for row in rows {
        match (row.event.as_str(), row.recursive) {
            ("delete", true) => files.retain(|f| !f.starts_with(&row.path)),
            ("delete", false) => {
                files.remove(&row.path);
            }
            _ if row.path.ends_with('/') => {}
            _ => {
                files.insert(row.path.clone());
            }
        }
    }
    files
}

fn write(root: &Path, name: &str, content: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn rename(root: &Path, from: &str, to: &str) {
    fs::rename(root.join(from), root.join(to)).unwrap();
}

/// Prepares the watched directory, runs `during` under the agent and checks the result.
fn scenario(
    watch_settings: &str,
    before: impl FnOnce(&Dirs),
    during: impl FnOnce(&Dirs),
) -> (Dirs, Vec<Row>) {
    let dirs = dirs();
    before(&dirs);
    let initial = files_on_disk(&dirs.watch);
    let running = start(config(&dirs.watch, &dirs.out, "", watch_settings));
    during(&dirs);
    running.settle_and_stop();
    let rows = rows(&dirs.out);
    assert_eq!(
        apply(initial, &rows),
        files_on_disk(&dirs.watch),
        "rows: {rows:#?}"
    );
    (dirs, rows)
}

#[test]
fn files() {
    let (dirs, rows) = scenario(
        "",
        |d| {
            for name in ["a", "b", "c"] {
                write(&d.watch, name, "1");
            }
        },
        |d| {
            write(&d.watch, "d", "1");
            write(&d.watch, "a", "22");
            fs::remove_file(d.watch.join("b")).unwrap();
            rename(&d.watch, "c", "c2");
        },
    );
    for (event, name) in [
        ("create", "d"),
        ("modify", "a"),
        ("delete", "b"),
        ("delete", "c"),
        ("create", "c2"),
    ] {
        let expected = row(event, path_of(&dirs.watch, name), false);
        assert!(rows.contains(&expected), "{expected:?} in {rows:#?}");
    }
}

#[test]
fn directory_moves() {
    scenario(
        "",
        |d| {
            write(&d.watch, "one/x", "");
            write(&d.watch, "one/y/z", "");
            write(&d.watch, "two/w", "");
            write(&d.watch, "gone/g", "");
            write(&d.watch, "gone/h/i", "");
            write(&d.outside, "in/p", "");
            write(&d.outside, "in/q/s", "");
        },
        |d| {
            rename(&d.watch, "one", "one2");
            fs::rename(d.outside.join("in"), d.watch.join("in")).unwrap();
            fs::rename(d.watch.join("two"), d.outside.join("two")).unwrap();
            fs::remove_dir_all(d.watch.join("gone")).unwrap();
        },
    );
}

#[test]
fn nested_tree() {
    scenario(
        "",
        |d| write(&d.outside, "tree/sub/old", "1"),
        |d| {
            write(&d.watch, "a/f1", "");
            write(&d.watch, "a/b/f2", "");
            write(&d.watch, "a/b/c/f3", "");
            fs::rename(d.outside.join("tree"), d.watch.join("tree")).unwrap();
            write(&d.watch, "tree/sub/new", "");
            write(&d.watch, "tree/sub/old", "22");
        },
    );
}

#[test]
fn replaced_and_round_trip() {
    scenario(
        "",
        |d| {
            write(&d.watch, "d/f", "");
            write(&d.watch, "file", "1");
            write(&d.watch, "there/k", "");
        },
        |d| {
            fs::remove_dir_all(d.watch.join("d")).unwrap();
            write(&d.watch, "d/g", "");
            fs::remove_file(d.watch.join("file")).unwrap();
            write(&d.watch, "file", "2");
            rename(&d.watch, "there", "back");
            rename(&d.watch, "back", "there");
        },
    );
}

#[test]
fn names() {
    let long = ["directory-with-a-rather-long-name-0123456789"; 7].join("/");
    let (dirs, rows) = scenario(
        "",
        |_| {},
        |d| {
            write(&d.watch, "日 本 #%,[].txt", "");
            write(&d.watch, &format!("{long}/file"), "");
        },
    );
    for name in ["日 本 #%,[].txt", &format!("{long}/file")] {
        assert!(rows.iter().any(|r| r.path == path_of(&dirs.watch, name)));
    }
    assert!(path_of(&dirs.watch, &long).len() > 260);
}

#[test]
fn own_output_ignored() {
    let dirs = dirs();
    let out = dirs.watch.join("out");
    let top = format!("log_file='{}'", dirs.watch.join("agent.log").display());
    let running = start(config(&dirs.watch, &out, &top, ""));
    write(&dirs.watch, "a", "");
    write(&dirs.watch, "agent.log", "");
    write(&dirs.watch, "agent_rCURRENT.log", "");
    sleep(Duration::from_secs(2));
    let count = output_files(&out).len();
    sleep(Duration::from_secs(2));
    assert_eq!(output_files(&out).len(), count);
    running.stop();
    let rows = rows(&out);
    assert!(
        rows.iter().all(|r| r.path == path_of(&dirs.watch, "a")),
        "{rows:#?}"
    );
    assert!(!rows.is_empty());
}

#[test]
fn delete_only() {
    let dirs = dirs();
    write(&dirs.watch, "doc.docx", "1");
    write(&dirs.watch, "there/k", "");
    let running = start(config(&dirs.watch, &dirs.out, "", "events=['delete']"));
    // How an office application saves a document.
    rename(&dirs.watch, "doc.docx", "~old.tmp");
    write(&dirs.watch, "~new.tmp", "2");
    rename(&dirs.watch, "~new.tmp", "doc.docx");
    fs::remove_file(dirs.watch.join("~old.tmp")).unwrap();
    rename(&dirs.watch, "there", "back");
    rename(&dirs.watch, "back", "there");
    running.settle_and_stop();
    let rows = rows(&dirs.out);
    let document = path_of(&dirs.watch, "doc.docx");
    let directory = path_of(&dirs.watch, "there/");
    assert!(
        rows.iter()
            .all(|r| r.event == "delete" && r.path != document && r.path != directory),
        "{rows:#?}"
    );
}

#[cfg(windows)]
#[test]
fn case_only_rename() {
    scenario(
        "",
        |d| {
            write(&d.watch, "Foo.txt", "");
            write(&d.watch, "Dir/f", "");
        },
        |d| {
            rename(&d.watch, "Foo.txt", "foo.txt");
            rename(&d.watch, "Dir", "dir");
        },
    );
}

#[test]
fn directories() {
    let (dirs, rows) = scenario(
        "include_directories=true",
        |_| {},
        |d| fs::create_dir(d.watch.join("empty")).unwrap(),
    );
    let expected = row("create", path_of(&dirs.watch, "empty/"), false);
    assert!(rows.contains(&expected), "{rows:#?}");
}

#[cfg(target_os = "linux")]
#[test]
fn linux_single_delete() {
    let (dirs, rows) = scenario(
        "",
        |d| write(&d.watch, "a", ""),
        |d| fs::remove_file(d.watch.join("a")).unwrap(),
    );
    assert_eq!(rows, [row("delete", path_of(&dirs.watch, "a"), false)]);
}

fn removed(path: PathBuf, kind: Kind) -> Msg {
    Msg::Notice {
        watch: 0,
        path,
        notice: Notice::Gone(kind),
        at: chrono::Local::now().fixed_offset(),
    }
}

#[test]
fn bulk() {
    let dirs = dirs();
    let running = start(config(
        &dirs.watch,
        &dirs.out,
        "flush_interval_seconds=60",
        "",
    ));
    for i in 0..100_000 {
        let path = dirs.watch.join(format!("f{i:06}"));
        running.tx.send(removed(path, Kind::File)).unwrap();
    }
    running.stop();
    assert_eq!(output_files(&dirs.out).len(), 10);
    assert_eq!(rows(&dirs.out).len(), 100_000);
}

#[test]
fn removal_of_the_watched_directory_has_no_row() {
    let dirs = dirs();
    let running = start(config(&dirs.watch, &dirs.out, "", ""));
    running
        .tx
        .send(removed(dirs.watch.clone(), Kind::Dir))
        .unwrap();
    running.stop();
    assert!(rows(&dirs.out).is_empty());
}

#[test]
fn missing_watch_path() {
    let dirs = dirs();
    let config = config(&dirs.watch.join("none"), &dirs.out, "", "");
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let mut ready = false;
    let result = agent::run(&config, tx, rx, stop, || ready = true);
    assert!(result.is_err());
    assert!(!ready);
}

#[test]
fn scan_lists_files() {
    let dirs = dirs();
    write(&dirs.watch, "a", "");
    write(&dirs.watch, "sub/b", "");
    let config = config(&dirs.watch, &dirs.out, "", "events=['delete']");
    walk::scan(&config, Arc::new(AtomicBool::new(false))).unwrap();
    let mut actual = rows(&dirs.out);
    actual.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(
        actual,
        [
            row("create", path_of(&dirs.watch, "a"), false),
            row("create", path_of(&dirs.watch, "sub/b"), false),
        ]
    );
}

#[test]
fn notifications_are_taken_while_the_output_cannot_be_written() {
    let d = dirs();
    // A file where the output directory should be.
    fs::write(&d.out, "").unwrap();
    fs::write(d.watch.join("a.txt"), "x").unwrap();
    let config = config(&d.watch, &d.out, "max_rows=1", "");
    let path = d.watch.join("a.txt");
    let notice = |notice| Msg::Notice {
        watch: 0,
        path: path.clone(),
        notice,
        at: chrono::Local::now().fixed_offset(),
    };
    // Without a buffer, a message is sent only when the agent is receiving. What the
    // watcher reports goes elsewhere.
    let (tx, rx) = sync_channel(0);
    let (watcher_tx, _watcher_rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let stop = stop.clone();
        std::thread::spawn(move || agent::run(&config, watcher_tx, rx, stop, || ()).unwrap())
    };
    tx.send(notice(Notice::Appeared)).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    let mut sent = 0;
    while sent < 100 && Instant::now() < until {
        match tx.try_send(notice(Notice::Modified)) {
            Ok(()) => sent += 1,
            Err(_) => sleep(Duration::from_millis(1)),
        }
    }
    fs::remove_file(&d.out).unwrap();
    // Both batches are written without any further message.
    let until = Instant::now() + Duration::from_secs(20);
    while outputs(&d.out).len() < 2 && Instant::now() < until {
        sleep(Duration::from_millis(100));
    }
    let written = outputs(&d.out).len();
    stop.store(true, Ordering::SeqCst);
    tx.send(Msg::Stop).unwrap();
    thread.join().unwrap();
    assert_eq!(sent, 100);
    // The hundred notifications were merged into one row.
    assert_eq!((written, outputs(&d.out).len()), (2, 2));
}

/// The list files that are complete.
fn outputs(out: &Path) -> Vec<PathBuf> {
    fs::read_dir(out)
        .map(|entries| {
            entries
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|x| x == "csv"))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_stopped_scan_is_an_error() {
    let d = dirs();
    fs::write(d.watch.join("a.txt"), "x").unwrap();
    let config = config(&d.watch, &d.out, "", "");
    assert!(walk::scan(&config, Arc::new(AtomicBool::new(true))).is_err());
}
