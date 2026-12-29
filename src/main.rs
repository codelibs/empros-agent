// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;

use empros_agent::config::Config;
use empros_agent::watch::Msg;
use empros_agent::{Result, agent, process, walk};

const USAGE: &str = "usage: empros-agent <run|scan> -c <config.toml>
       empros-agent service install -c <config.toml>   (Windows)
       empros-agent service uninstall                  (Windows)";

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    #[cfg(windows)]
    if let [command, rest @ ..] = args.as_slice()
        && command == "service"
    {
        return service(rest);
    }
    let (command, config) = match args.as_slice() {
        [command, flag, config] if flag == "-c" => (command.to_str(), PathBuf::from(config)),
        _ => return usage(),
    };
    let result = match command {
        Some("run") => run(&config),
        Some("scan") => scan(&config),
        _ => return usage(),
    };
    exit(result)
}

fn exit(result: Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn service(args: &[OsString]) -> ExitCode {
    use empros_agent::service;

    let result = match args {
        [command, flag, config] if flag == "-c" && command == "install" => {
            service::install(Path::new(config))
        }
        [command, flag, config] if flag == "-c" && command == "run" => {
            service::run(Path::new(config))
        }
        [command] if command == "uninstall" => service::uninstall(),
        _ => return usage(),
    };
    exit(result)
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

/// Watches until Ctrl-C, SIGTERM or the console is closed.
fn run(path: &Path) -> Result<()> {
    process::lower_priority();
    let config = Config::load(path)?;
    let _logger = process::init_logging(&config)?;
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    ctrlc::set_handler({
        let (tx, stop) = (tx.clone(), stop.clone());
        move || {
            stop.store(true, Ordering::SeqCst);
            let _ = tx.send(Msg::Stop);
        }
    })?;
    agent::run(&config, tx, rx, stop, || log::info!("watching")).inspect_err(|e| log::error!("{e}"))
}

fn scan(path: &Path) -> Result<()> {
    process::lower_priority();
    let config = Config::load(path)?;
    let _logger = process::init_logging(&config)?;
    let stop = Arc::new(AtomicBool::new(false));
    ctrlc::set_handler({
        let stop = stop.clone();
        move || stop.store(true, Ordering::SeqCst)
    })?;
    walk::scan(&config, stop).inspect_err(|e| log::error!("{e}"))
}
