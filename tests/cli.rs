// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Runs the built program.

use std::path::Path;
use std::process::{Command, Output};

fn agent(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_empros-agent"))
        .args(args)
        .output()
        .unwrap()
}

fn config(dir: &Path, top: &str) -> String {
    std::fs::create_dir(dir.join("watch")).unwrap();
    let file = dir.join("agent.toml");
    std::fs::write(
        &file,
        format!("output_dir='out'\n{top}\n[[watch]]\npath='watch'\n"),
    )
    .unwrap();
    file.to_str().unwrap().to_string()
}

fn output_text(dir: &Path) -> String {
    let Ok(entries) = std::fs::read_dir(dir.join("out")) else {
        return String::new();
    };
    entries
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect()
}

#[test]
fn wrong_arguments_show_the_usage() {
    for args in [
        &[][..],
        &["run"],
        &["start", "-c", "x"],
        &["scan", "-x", "y"],
        &["service"],
        &["service", "install"],
    ] {
        let result = agent(args);
        assert_eq!(result.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("usage:"));
    }
}

#[test]
fn a_missing_configuration_is_an_error() {
    let result = agent(&["run", "-c", "no-such-file.toml"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("no-such-file.toml"));
}

#[test]
fn scan_writes_the_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    let file = config(dir.path(), "");
    std::fs::write(dir.path().join("watch/a.txt"), "").unwrap();
    let result = agent(&["scan", "-c", &file]);
    assert!(result.status.success(), "{result:?}");
    assert!(output_text(dir.path()).contains("watch/a.txt,false,"));
}

/// `systemctl stop` sends SIGTERM. What has not been written yet must not be lost.
#[cfg(target_os = "linux")]
#[test]
fn run_writes_what_is_left_when_terminated() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let file = config(
        dir.path(),
        "flush_interval_seconds=600\nlog_file='agent.log'",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_empros-agent"))
        .args(["run", "-c", &file])
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(2));
    std::fs::write(dir.path().join("watch/a.txt"), "").unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(output_text(dir.path()), "");
    // SAFETY: the process is our child and still running.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    assert!(child.wait().unwrap().success());
    assert!(output_text(dir.path()).contains("watch/a.txt,false,"));
    let log = std::fs::read_to_string(dir.path().join("agent_rCURRENT.log")).unwrap();
    assert!(log.contains("watching"), "{log}");
}
