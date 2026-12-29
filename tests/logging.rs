// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

use empros_agent::change::WatchCtx;
use empros_agent::config::Config;
use empros_agent::paths::slash;
use empros_agent::process;

/// The names the logger really uses must be the names the filter leaves out,
/// or a log inside a watched directory would report itself for ever.
#[test]
fn log_files_are_never_reported() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config::parse(&format!(
        "output_dir='{0}/out'\nlog_file='{0}/agent.log'\n[[watch]]\npath='{0}'\n",
        dir.path().display()
    ))
    .unwrap();
    let logger = process::init_logging(&config).unwrap();
    log::error!("something went wrong");
    logger.flush();
    let ctx = WatchCtx::new(&config, &config.watches[0]).unwrap();
    let mut logged = String::new();
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let path = entry.unwrap().path();
        assert!(!ctx.filter.file(&slash(&path).unwrap()), "{path:?}");
        logged += &std::fs::read_to_string(&path).unwrap();
    }
    assert!(logged.contains("something went wrong"), "{logged}");
}
