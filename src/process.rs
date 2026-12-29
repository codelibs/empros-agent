// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Setup of the resident process.

use std::path::Path;

use flexi_logger::{Cleanup, Criterion, FileSpec, Logger, LoggerHandle, Naming, detailed_format};

use crate::Result;
use crate::config::Config;

/// Logs to `log_file`, keeping 20 files of 10MB, or to the standard error without it.
/// Logging lasts as long as the returned handle.
pub fn init_logging(config: &Config) -> Result<LoggerHandle> {
    let logger = Logger::try_with_env_or_str("info")?.format(detailed_format);
    let handle = match &config.log_file {
        Some(file) => logger
            .log_to_file(log_file(file)?)
            .rotate(
                Criterion::Size(10 * 1024 * 1024),
                Naming::Numbers,
                Cleanup::KeepLogFiles(20),
            )
            .append()
            .start()?,
        None => logger.log_to_stderr().start()?,
    };
    Ok(handle)
}

/// Refuses a link where the logger is going to write: whoever can create it in the log
/// directory would make the agent append to a file of their choice.
fn log_file(file: &Path) -> Result<FileSpec> {
    let spec = FileSpec::try_from(file)?;
    let current = spec.as_pathbuf(Some("rCURRENT"));
    if std::fs::symlink_metadata(&current).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("the log file is a link: {}", current.display()).into());
    }
    Ok(spec)
}

/// Gives way to the other work of a file server. Call before starting threads:
/// on Linux the priority belongs to the thread and new threads inherit it.
pub fn lower_priority() {
    // SAFETY: only the priority of this process changes.
    #[cfg(unix)]
    unsafe {
        libc::nice(10);
    }
    // SAFETY: the pseudo handle of the current process is always valid.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{
            BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass,
        };
        SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
}
