// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

// Its own test binary: a logger can be started only once per process.
#![cfg(unix)]

use empros_agent::config::Config;
use empros_agent::process;

/// The service may run with more rights than whoever can write to the log directory.
#[test]
fn a_log_file_that_is_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    std::fs::write(&victim, "keep").unwrap();
    // The name the rotating logger writes to.
    std::os::unix::fs::symlink(&victim, dir.path().join("agent_rCURRENT.log")).unwrap();
    let config = Config::parse(&format!(
        "output_dir='{0}/out'\nlog_file='{0}/agent.log'\n[[watch]]\npath='{0}'\n",
        dir.path().display()
    ))
    .unwrap();
    let logger = process::init_logging(&config);
    log::error!("something went wrong");
    assert!(logger.is_err());
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
}
