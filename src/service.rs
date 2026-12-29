// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! The Windows service.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use windows_service::service::{
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use crate::config::Config;
use crate::watch::Msg;
use crate::{Result, agent, process};

const NAME: &str = "empros-agent";

/// The entry point called by Windows takes no arguments of ours.
static CONFIG: OnceLock<PathBuf> = OnceLock::new();

/// Registers this program as a service that starts with the system, as LocalSystem.
pub fn install(config: &Path) -> Result<()> {
    let config = std::path::absolute(config)?;
    // Better to fail here than when the service starts.
    Config::load(&config)?;
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )?;
    let info = ServiceInfo {
        name: NAME.into(),
        display_name: NAME.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: std::env::current_exe()?,
        launch_arguments: vec![
            "service".into(),
            "run".into(),
            "-c".into(),
            config.into_os_string(),
        ],
        dependencies: Vec::new(),
        account_name: None,
        account_password: None,
    };
    let service = manager.create_service(&info, ServiceAccess::CHANGE_CONFIG)?;
    service.set_description("Writes file change events to list files")?;
    Ok(())
}

/// Stops and removes the service.
pub fn uninstall() -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let service = manager.open_service(
        NAME,
        ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
    )?;
    if service.query_status()?.current_state != ServiceState::Stopped {
        service.stop()?;
    }
    service.delete()?;
    Ok(())
}

/// Runs as the service. Only Windows can start it this way.
pub fn run(config: &Path) -> Result<()> {
    CONFIG
        .set(std::path::absolute(config)?)
        .map_err(|_| "the service is already running")?;
    service_dispatcher::start(NAME, ffi_service_main)?;
    Ok(())
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    if let Err(e) = serve() {
        log::error!("{e}");
    }
}

fn serve() -> Result<()> {
    let config = CONFIG.get().ok_or("no configuration")?;
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let status = Arc::new(OnceLock::<ServiceStatusHandle>::new());
    let handler = {
        let (tx, stop, status) = (tx.clone(), stop.clone(), status.clone());
        move |control| match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                if let Some(status) = status.get() {
                    report(status, ServiceState::StopPending, 0);
                }
                stop.store(true, Ordering::SeqCst);
                let _ = tx.send(Msg::Stop);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    };
    let registered = service_control_handler::register(NAME, handler)?;
    let status = status.get_or_init(|| registered);
    report(status, ServiceState::StartPending, 0);

    process::lower_priority();
    let mut logger = None;
    let result = Config::load(config).and_then(|config| {
        logger = Some(process::init_logging(&config)?);
        agent::run(&config, tx, rx, stop, || {
            report(status, ServiceState::Running, 0);
            log::info!("watching");
        })
    });
    let exit_code = u32::from(result.is_err());
    report(status, ServiceState::Stopped, exit_code);
    result
}

fn report(status: &ServiceStatusHandle, state: ServiceState, exit_code: u32) {
    let result = status.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: match exit_code {
            0 => ServiceExitCode::NO_ERROR,
            code => ServiceExitCode::ServiceSpecific(code),
        },
        checkpoint: 0,
        wait_hint: Duration::from_secs(30),
        process_id: None,
    });
    if let Err(e) = result {
        log::error!("cannot report the service state: {e}");
    }
}
