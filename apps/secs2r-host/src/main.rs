#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
//! `secs2r-host`: the Windows service for ADR 0018's managed apply level.

#[cfg(any(target_os = "windows", test))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod files;
#[cfg(any(target_os = "windows", test))]
// The service runs only on Windows; elsewhere main is a stub and only the
// rules' unit tests use this module.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod rules;
#[cfg(any(target_os = "windows", test))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod setup;
#[cfg(any(target_os = "windows", test))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod transitions;

#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::process::ExitCode;
#[cfg(windows)]
use std::sync::mpsc;
#[cfg(windows)]
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
#[cfg(windows)]
use rules::Core;
#[cfg(windows)]
use secs_types::ipc::{
    ErrorCode, HostLogLine, HostManaged, HostRequest, HostResponse, IncludeState, IpcError,
    ManagedCamilla, ManagedEqApo, ManagedProcessState,
};
#[cfg(windows)]
use secs_types::rules::HostLogEvent;
#[cfg(windows)]
use setup::SetupStep;
#[cfg(windows)]
use transitions::{
    ConsoleEvent as TransitionConsoleEvent, Input as TransitionInput,
    Platform as TransitionPlatform, SessionEvent as TransitionSessionEvent, SessionUser,
    State as TransitionState,
};

#[derive(Debug, Parser)]
#[command(name = "secs2r-host", version, about = "SECS 2R managed host service")]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
enum Action {
    /// Register the automatic LocalSystem Windows service.
    Install,
    /// Stop and delete the Windows service.
    Uninstall,
    /// Enter the Windows Service Control Manager dispatcher.
    Run,
    /// Print the current host status as one JSON value.
    Status,
    /// Repair Equalizer APO as the interactive user. Service-internal.
    #[command(hide = true)]
    RepairEqapo { config_folder: std::path::PathBuf },
    /// Finish replacing the stopped service executable. Service-internal.
    #[command(hide = true)]
    FinishUpdate,
    /// Wait for the per-user NSIS installer outside its installation folder.
    #[command(hide = true)]
    InstallAppUpdate {
        #[arg(last = true)]
        restart: Vec<std::ffi::OsString>,
    },
}

#[cfg(windows)]
#[derive(Debug, Clone)]
struct Paths {
    state: PathBuf,
    log: PathBuf,
    pipe: String,
    program_data_root: Option<PathBuf>,
}

#[cfg(windows)]
impl Paths {
    fn from_env() -> Self {
        let base = program_data_root();
        let state_override = std::env::var_os("SECS2R_HOST_STATE").map(PathBuf::from);
        let log_override = std::env::var_os("SECS2R_HOST_LOG").map(PathBuf::from);
        let fully_overridden = state_override.is_some() && log_override.is_some();
        Self {
            state: state_override.unwrap_or_else(|| base.join("host.json")),
            log: log_override.unwrap_or_else(|| base.join("host.log")),
            pipe: std::env::var("SECS2R_HOST_PIPE")
                .unwrap_or_else(|_| secs_sys::host::DEFAULT_PIPE_NAME.to_owned()),
            program_data_root: (!fully_overridden).then_some(base),
        }
    }
}

#[cfg(windows)]
fn program_data_root() -> PathBuf {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("SECS2R")
}

#[cfg(windows)]
fn program_files_root() -> Result<PathBuf, IpcError> {
    std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            IpcError::new(
                ErrorCode::ApplyFailed,
                "ProgramW6432 and ProgramFiles are unavailable",
            )
        })
}

#[cfg(not(target_os = "windows"))]
fn main() -> ExitCode {
    let _ = Cli::parse();
    eprintln!("secs2r-host is available only on Windows");
    ExitCode::from(2)
}

#[cfg(windows)]
fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("secs2r-host: {}", error.detail);
            ExitCode::from(setup::exit_code(&error))
        }
    }
}

#[cfg(windows)]
fn run(cli: Cli) -> Result<(), IpcError> {
    match cli.action {
        Action::Install => {
            prepare_state_directory(&program_data_root())
                .map_err(setup::failed_at(SetupStep::StateFolder))?;
            let source = std::env::current_exe().map_err(|error| {
                IpcError::new(
                    ErrorCode::ApplyFailed,
                    format!("find current executable: {error}"),
                )
            })?;
            let paths = rules::host_install_paths(&program_files_root()?);
            prepare_service_directory(&paths.directory)
                .map_err(setup::failed_at(SetupStep::ServiceFolder))?;
            setup::install(&mut OsSetup {
                stopping: None,
                replace: &|| {
                    files::replace_host_executable(&mut files::RealUpdateFileOps, &source, &paths)
                },
                executable: &paths.executable,
                log: &Paths::from_env().log,
            })
        }
        Action::Uninstall => {
            let paths = rules::host_install_paths(&program_files_root()?);
            validate_service_directory_if_present(&paths.directory)
                .map_err(setup::failed_at(SetupStep::ServiceFolder))?;
            setup::uninstall(
                secs_sys::host::unregister_service,
                || forget_managed_state(&program_data_root()),
                || remove_host_copy(&paths),
            )
        }
        Action::Run => {
            let paths = Paths::from_env();
            if let Some(root) = &paths.program_data_root {
                prepare_state_directory(root)?;
            }
            secs_sys::host::run_service(move |events| {
                let result = service_loop(&paths, &events);
                if let Err(error) = &result {
                    eprintln!("secs2r-host service: {}", error.detail);
                    let line = rules::log_line(
                        HostLogEvent::ServiceError,
                        [("detail".to_owned(), error.detail.clone())],
                    );
                    append_log_nonfatal(&paths.log, &line);
                }
                result
            })
        }
        Action::Status => {
            let paths = Paths::from_env();
            let response = secs_sys::host::pipe_call_at(&paths.pipe, &HostRequest::Status)?;
            match response {
                HostResponse::Status(status) => println_json(&status),
                HostResponse::Error(error) => return Err(error),
                other => {
                    return Err(IpcError::new(
                        ErrorCode::ApplyFailed,
                        format!("unexpected host status response: {other:?}"),
                    ));
                }
            }
            Ok(())
        }
        Action::RepairEqapo { config_folder } => repair_eqapo_as_user(&config_folder),
        Action::FinishUpdate => finish_update(),
        Action::InstallAppUpdate { restart } => secs_sys::host::run_update_worker(&restart)
            .map_err(|error| IpcError::new(ErrorCode::ApplyFailed, error.to_string())),
    }
}

#[cfg(windows)]
fn remove_host_copy(paths: &rules::HostInstallPaths) -> Result<(), IpcError> {
    // A scanner or the exiting service can hold the file briefly.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match files::remove_host_copy(paths) {
            Ok(()) => return Ok(()),
            Err(error)
                if error.kind() == std::io::ErrorKind::PermissionDenied
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(error) => {
                return Err(IpcError::new(
                    ErrorCode::ApplyFailed,
                    format!("remove {}: {error}", paths.executable.display()),
                ));
            }
        }
    }
}

/// The real service, seen from the program that installs or updates it.
#[cfg(windows)]
struct OsSetup<'a> {
    /// The service this program asked to stop. An update leaves it empty: the
    /// service stops by itself.
    stopping: Option<secs_sys::host::StoppingService>,
    replace: &'a dyn Fn() -> std::io::Result<()>,
    executable: &'a Path,
    log: &'a Path,
}

#[cfg(windows)]
impl setup::ServiceSetup for OsSetup<'_> {
    fn request_stop(&mut self) -> Result<bool, IpcError> {
        self.stopping = secs_sys::host::request_service_stop()?;
        Ok(self.stopping.is_some())
    }

    fn wait_until_stopped(&mut self) -> Result<(), IpcError> {
        if let Some(stopping) = &self.stopping {
            return stopping.wait();
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while secs_sys::host::service_state() != secs_types::ipc::ServiceState::Stopped {
            if Instant::now() >= deadline {
                return Err(IpcError::new(
                    ErrorCode::ApplyFailed,
                    "the service did not stop within 30 seconds",
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    fn forget_managed_state(&mut self) -> Result<(), IpcError> {
        forget_managed_state(&program_data_root())
    }

    fn replace_executable(&mut self) -> Result<(), IpcError> {
        (self.replace)().map_err(|error| {
            IpcError::new(
                ErrorCode::ApplyFailed,
                format!("replace {}: {error}", self.executable.display()),
            )
        })
    }

    fn register(&mut self, action: rules::InstallAction) -> Result<(), IpcError> {
        secs_sys::host::register_service(
            self.executable,
            action == rules::InstallAction::ReplaceAndUpdate,
        )
    }

    fn set_recovery(&mut self) -> Result<(), IpcError> {
        secs_sys::host::set_service_recovery()
    }

    fn recovery_failed(&mut self, error: &IpcError) {
        let line = rules::log_line(
            HostLogEvent::RecoveryFailed,
            [("detail".to_owned(), error.detail.clone())],
        );
        append_log_nonfatal(self.log, &line);
    }

    fn start(&mut self) -> Result<(), IpcError> {
        secs_sys::host::start_service()
    }
}

#[cfg(windows)]
fn finish_update() -> Result<(), IpcError> {
    let current = std::env::current_exe().map_err(|error| {
        IpcError::new(
            ErrorCode::ApplyFailed,
            format!("find update helper executable: {error}"),
        )
    })?;
    let directory = current.parent().ok_or_else(|| {
        IpcError::new(
            ErrorCode::ApplyFailed,
            "update helper executable has no parent directory",
        )
    })?;
    let update_paths = rules::host_update_paths(directory);
    let paths = Paths::from_env();
    // The service starts the verified copy as this helper, so its own version
    // is the one being installed.
    let version = || ("version".to_owned(), env!("CARGO_PKG_VERSION").to_owned());
    let result = setup::finish_update(&mut OsSetup {
        stopping: None,
        replace: &|| files::replace_staged_update(&mut files::RealUpdateFileOps, &update_paths),
        executable: &update_paths.executable,
        log: &paths.log,
    });
    let (line, result) = match result {
        Ok(()) => (
            rules::log_line(HostLogEvent::UpdateDone, [version()]),
            Ok(()),
        ),
        Err(setup::UpdateError::Timeout) => (
            rules::log_line(HostLogEvent::UpdateTimeout, [version()]),
            Ok(()),
        ),
        Err(setup::UpdateError::Failed(error)) => (
            rules::log_line(
                HostLogEvent::UpdateFailed,
                [version(), ("reason".to_owned(), error.detail.clone())],
            ),
            Err(error),
        ),
    };
    append_log_nonfatal(&paths.log, &line);
    result
}

#[cfg(windows)]
fn prepare_state_directory(path: &Path) -> Result<(), IpcError> {
    match std::fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(IpcError::new(
                ErrorCode::PermissionDenied,
                format!("create {}: {error}", path.display()),
            ));
        }
    }
    let facts = secs_sys::host::inspect_state_directory(path)?;
    if !rules::state_directory_allowed(
        facts.is_directory,
        facts.is_reparse_point,
        facts.owner_is_system_or_administrators,
    ) {
        return Err(IpcError::new(
            ErrorCode::PermissionDenied,
            format!(
                "{} must be a real directory owned by SYSTEM or Administrators",
                path.display()
            ),
        ));
    }
    // Secured first: otherwise the files could be planted again.
    secs_sys::host::secure_state_directory(path)?;
    let discarded = if rules::state_contents_trusted(facts.dacl_is_protected, facts.other_access) {
        discard_foreign_state_files(path, |file| {
            secs_sys::host::inspect_state_file(file).is_ok_and(|facts| {
                rules::state_file_trusted(
                    facts.is_file,
                    facts.is_reparse_point,
                    facts.owner_is_system_or_administrators,
                )
            })
        })
    } else {
        files::discard_state_directory(path)
    };
    discarded.map_err(|error| {
        IpcError::new(
            ErrorCode::PermissionDenied,
            format!("discard the old files in {}: {error}", path.display()),
        )
    })
}

/// Removes what the service would read but did not write. A locked folder can
/// still hold it when an earlier attempt was stopped, or could not remove it.
#[cfg(any(target_os = "windows", test))]
fn discard_foreign_state_files(
    directory: &std::path::Path,
    trusted: impl Fn(&std::path::Path) -> bool,
) -> std::io::Result<()> {
    for name in rules::STATE_FILES {
        let path = directory.join(name);
        if !trusted(&path) {
            files::remove_state(&path)?;
        }
    }
    Ok(())
}

/// Prepares the state folder again only when it is not as the service left it.
#[cfg(windows)]
fn keep_state_directory(path: &Path) -> Result<(), IpcError> {
    match secs_sys::host::inspect_state_directory(path) {
        Ok(facts)
            if rules::state_directory_allowed(
                facts.is_directory,
                facts.is_reparse_point,
                facts.owner_is_system_or_administrators,
            ) && rules::state_contents_trusted(facts.dacl_is_protected, facts.other_access) =>
        {
            Ok(())
        }
        _ => prepare_state_directory(path),
    }
}

/// Removes `host.json` from the service's own state folder. `SECS2R_HOST_STATE`
/// is left out: this runs elevated for whoever started it.
#[cfg(windows)]
fn forget_managed_state(root: &Path) -> Result<(), IpcError> {
    match std::fs::symlink_metadata(root) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(IpcError::new(
                ErrorCode::ApplyFailed,
                format!("inspect {}: {error}", root.display()),
            ));
        }
    }
    let facts = secs_sys::host::inspect_state_directory(root)?;
    let state = root.join("host.json");
    if !rules::state_directory_allowed(
        facts.is_directory,
        facts.is_reparse_point,
        facts.owner_is_system_or_administrators,
    ) {
        return Err(IpcError::new(
            ErrorCode::PermissionDenied,
            format!(
                "{} was kept: the folder is not the service's",
                state.display()
            ),
        ));
    }
    files::remove_state(&state).map_err(|error| {
        IpcError::new(
            ErrorCode::ApplyFailed,
            format!("remove {}: {error}", state.display()),
        )
    })
}

#[cfg(windows)]
fn prepare_service_directory(path: &Path) -> Result<(), IpcError> {
    match std::fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(IpcError::new(
                ErrorCode::PermissionDenied,
                format!("create {}: {error}", path.display()),
            ));
        }
    }
    validate_service_directory(path)
}

#[cfg(windows)]
fn validate_service_directory_if_present(path: &Path) -> Result<(), IpcError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => validate_service_directory(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(IpcError::new(
            ErrorCode::PermissionDenied,
            format!("inspect {}: {error}", path.display()),
        )),
    }
}

#[cfg(windows)]
fn validate_service_directory(path: &Path) -> Result<(), IpcError> {
    let facts = secs_sys::host::inspect_service_directory(path)?;
    if rules::service_directory_allowed(
        facts.is_directory,
        facts.is_reparse_point,
        facts.owner_is_system_administrators_or_trusted_installer,
    ) {
        Ok(())
    } else {
        Err(IpcError::new(
            ErrorCode::PermissionDenied,
            format!(
                "{} must be a real directory owned by SYSTEM, Administrators, or TrustedInstaller",
                path.display()
            ),
        ))
    }
}

#[cfg(windows)]
fn append_log_nonfatal(path: &Path, line: &HostLogLine) {
    if let Err(error) = files::append_log(path, line, files::LOG_LIMIT) {
        static LAST_REPORT: std::sync::OnceLock<std::sync::Mutex<Option<Instant>>> =
            std::sync::OnceLock::new();
        let reports = LAST_REPORT.get_or_init(|| std::sync::Mutex::new(None));
        let mut last = reports.lock().unwrap_or_else(|error| error.into_inner());
        let now = Instant::now();
        if last.is_none_or(|reported| now.duration_since(reported) >= Duration::from_secs(60)) {
            eprintln!("secs2r-host could not append its log: {}", error.detail);
            *last = Some(now);
        }
    }
}

#[cfg(windows)]
fn remove_old_host_copy(paths: &Paths) {
    let old = std::env::current_exe()
        .ok()
        .and_then(|executable| executable.parent().map(rules::host_update_paths))
        .map(|paths| paths.old);
    let Some(old) = old else {
        return;
    };
    match std::fs::remove_file(&old) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            let line = rules::log_line(
                HostLogEvent::OldCleanupFailed,
                [
                    ("path".to_owned(), old.to_string_lossy().into_owned()),
                    ("reason".to_owned(), error.to_string()),
                ],
            );
            append_log_nonfatal(&paths.log, &line);
        }
    }
}

#[cfg(windows)]
#[derive(Debug)]
enum HostWorkResult {
    Takeover {
        pending: transitions::PendingTakeover,
        result: Result<TakeoverWorkResult, IpcError>,
    },
    Repair {
        target: ManagedEqApo,
        result: Result<transitions::RepairWork, IpcError>,
    },
}

#[cfg(windows)]
#[derive(Debug)]
enum TakeoverWorkResult {
    Started {
        child: secs_sys::host::ManagedChild,
        pid: u32,
        /// How the port became free, when another CamillaDSP held it.
        freed: Option<HostLogLine>,
    },
    Busy {
        reason: &'static str,
        detail: String,
    },
    NoSession,
}

/// The operating-system objects that the effects of a transition act on.
#[cfg(windows)]
struct OsPlatform<'a> {
    core: Core,
    child: Option<secs_sys::host::ManagedChild>,
    watcher: Option<secs_sys::host::ConfigWatcher>,
    config_sender: mpsc::Sender<()>,
    work_sender: mpsc::Sender<HostWorkResult>,
    paths: &'a Paths,
}

#[cfg(windows)]
impl OsPlatform<'_> {
    fn record(&mut self, line: HostLogLine) {
        append_log_nonfatal(&self.paths.log, &line);
        self.core.record(line);
    }
}

#[cfg(windows)]
impl TransitionPlatform for OsPlatform<'_> {
    fn save_state(&mut self, managed: &HostManaged) -> Result<(), IpcError> {
        // The folder may have been deleted while the service ran, and a new one
        // takes the access entries of ProgramData, which let anyone add files.
        if let Some(root) = &self.paths.program_data_root {
            keep_state_directory(root)?;
        }
        files::save_state(&self.paths.state, managed)
    }

    fn replace_watcher(&mut self, target: Option<&ManagedEqApo>) -> Result<(), IpcError> {
        // A failure leaves none: the state then says that nothing is watched.
        self.watcher = None;
        self.watcher = target
            .map(|target| {
                let sender = self.config_sender.clone();
                let config_root = validate_eqapo_path(Path::new(&target.config_path))?;
                secs_sys::host::watch_config(&config_root.join("config.txt"), move || {
                    let _ = sender.send(());
                })
            })
            .transpose()?;
        Ok(())
    }

    fn repair_eqapo(&mut self, session: u32, target: &ManagedEqApo) -> Result<(), IpcError> {
        let target = target.clone();
        let sender = self.work_sender.clone();
        spawn_host_work("secs2r-host-repair", move || {
            let result = repair_eqapo_work(&target, session);
            let _ = sender.send(HostWorkResult::Repair { target, result });
        })
    }

    fn stop_child(&mut self) -> Result<(), IpcError> {
        if let Some(running) = self.child.take() {
            running.stop()?;
        }
        Ok(())
    }

    fn set_camilla_state(&mut self, state: ManagedProcessState) {
        self.core.camilla.pid = if state == ManagedProcessState::Running {
            self.child.as_ref().and_then(|child| child.pid().ok())
        } else {
            None
        };
        self.core.camilla.state = state;
    }

    fn clear_camilla_status(&mut self) {
        self.core.camilla = Default::default();
    }

    fn launch_child(&mut self, session: u32, target: &ManagedCamilla) -> Result<(), IpcError> {
        let pending = transitions::PendingTakeover {
            session,
            target: target.clone(),
        };
        let sender = self.work_sender.clone();
        spawn_host_work("secs2r-host-takeover", move || {
            let result = takeover_work(&pending);
            let _ = sender.send(HostWorkResult::Takeover { pending, result });
        })
    }

    fn log(&mut self, line: &HostLogLine) {
        self.record(line.clone());
    }
}

/// The transition state and the one way to change it.
#[cfg(windows)]
struct ServiceLoop<'a> {
    state: TransitionState,
    platform: OsPlatform<'a>,
}

#[cfg(windows)]
impl ServiceLoop<'_> {
    /// Takes `input` through [`transitions::decide`] and runs what it asks
    /// for. Returns the first failure, for a client that waits for the answer.
    fn request(&mut self, input: TransitionInput) -> Result<(), IpcError> {
        let (next, effects) = transitions::decide(&self.state, input);
        self.state = next;
        transitions::drive(&mut self.state, effects, &mut self.platform)
    }

    /// The same for an input no client waits for: [`transitions::drive`] has
    /// logged its failures, and none of them may end the service.
    fn event(&mut self, input: TransitionInput) {
        let _ = self.request(input);
    }

    fn stop_child(&mut self) {
        let _ = self.platform.stop_child();
    }

    /// The console session, if the user who started management is using it.
    fn managing_session(&mut self) -> Option<u32> {
        match managing_session_for(&self.state.managed) {
            Ok(session) => session,
            Err(error) => {
                self.platform.record(rules::log_line(
                    HostLogEvent::SessionLookupFailed,
                    [("detail".to_owned(), error.detail)],
                ));
                None
            }
        }
    }

    fn console_user(&mut self, session: u32) -> SessionUser {
        if self.managing_session() == Some(session) {
            SessionUser::Owner
        } else if secs_sys::host::session_user_identity(session).is_ok() {
            SessionUser::Other
        } else {
            SessionUser::Nobody
        }
    }

    fn start(&mut self) {
        let watched = self.state.managed.eqapo.clone();
        let watching = self.platform.replace_watcher(watched.as_ref());
        let managing_session = self.managing_session();
        if managing_session.is_none()
            && (self.state.managed.camilla.is_some() || self.state.managed.eqapo.is_some())
            && let Some(session_id) = secs_sys::host::active_console_session()
        {
            let user = self.console_user(session_id);
            self.event(TransitionInput::Console {
                event: TransitionConsoleEvent::Connect,
                session_id,
                user,
            });
        }
        if managing_session.is_some() {
            self.event(TransitionInput::RestartTick {
                owner_session: managing_session,
            });
            self.event(TransitionInput::ConfigChanged {
                owner_session: managing_session,
            });
        }
        if let Err(error) = watching {
            self.event(TransitionInput::WatcherFailed {
                detail: error.detail,
            });
        }
    }

    fn session_event(&mut self, event: TransitionSessionEvent, session_id: u32) {
        let owner_session = match event {
            TransitionSessionEvent::Logon => self.managing_session(),
            TransitionSessionEvent::Logoff => self.state.managed.owner_session_id,
        };
        self.event(TransitionInput::Session {
            event,
            session_id,
            owner_matches: owner_session == Some(session_id),
        });
    }

    fn console_event(&mut self, event: TransitionConsoleEvent, session_id: u32) {
        let user = match event {
            TransitionConsoleEvent::Connect => self.console_user(session_id),
            TransitionConsoleEvent::Disconnect
                if self.state.managed.owner_session_id == Some(session_id) =>
            {
                SessionUser::Owner
            }
            TransitionConsoleEvent::Disconnect => SessionUser::Other,
        };
        self.event(TransitionInput::Console {
            event,
            session_id,
            user,
        });
    }

    /// Notices that the managed CamillaDSP ended.
    fn poll_child(&mut self) {
        let Some(running) = self.platform.child.as_ref() else {
            return;
        };
        let exit_code = match running.wait(Duration::ZERO) {
            Ok(Some(exit_code)) => Some(exit_code),
            Ok(None) => return,
            Err(error) => {
                self.platform.record(rules::log_line(
                    HostLogEvent::WaitFailed,
                    [("detail".to_owned(), error.detail)],
                ));
                None
            }
        };
        self.platform.child = None;
        self.event(TransitionInput::ChildExited {
            pid: self.platform.core.camilla.pid,
            exit_code,
            now: Instant::now(),
        });
    }

    fn finish_work(&mut self, work: HostWorkResult) {
        match work {
            HostWorkResult::Takeover { pending, result } => self.finish_takeover(pending, result),
            HostWorkResult::Repair { target, result } => {
                self.event(TransitionInput::RepairFinished {
                    target: Some(target),
                    result,
                });
            }
        }
    }

    fn finish_takeover(
        &mut self,
        pending: transitions::PendingTakeover,
        result: Result<TakeoverWorkResult, IpcError>,
    ) {
        // `decide` says what becomes of a child that only the result holds, so
        // these two effects are read here instead of driven.
        let (next, disposition) = transitions::decide(
            &self.state,
            TransitionInput::TakeoverWorkFinished {
                pending: pending.clone(),
                started_child: matches!(&result, Ok(TakeoverWorkResult::Started { .. })),
            },
        );
        self.state = next;
        if !matches!(
            disposition.as_slice(),
            [transitions::Effect::FinishCurrentTakeover]
        ) {
            if let Ok(TakeoverWorkResult::Started { child, .. }) = result {
                let _ = child.stop();
            }
            return;
        }

        let now = Instant::now();
        match result {
            Ok(TakeoverWorkResult::Started { child, pid, freed }) => {
                if let Some(line) = freed {
                    self.platform.record(line);
                }
                if let Some(previous) = self.platform.child.replace(child) {
                    let _ = previous.stop();
                }
                self.event(TransitionInput::TakeoverFinished {
                    session: Some(pending.session),
                });
                self.platform.record(rules::log_line(
                    HostLogEvent::Launch,
                    [
                        ("pid".to_owned(), pid.to_string()),
                        ("design_id".to_owned(), pending.target.design_id),
                    ],
                ));
            }
            Ok(TakeoverWorkResult::Busy { reason, detail }) => {
                self.event(TransitionInput::PortBusy {
                    reason,
                    detail,
                    now,
                });
            }
            Ok(TakeoverWorkResult::NoSession) => {
                self.event(TransitionInput::TakeoverFinished { session: None });
            }
            Err(error) => self.event(TransitionInput::LaunchFailed {
                detail: error.detail,
                now,
            }),
        }
    }

    fn handle_request(
        &mut self,
        identity: secs_sys::host::PipeClientIdentity,
        request: HostRequest,
        stop_after_response: &mut bool,
    ) -> Result<HostResponse, IpcError> {
        match request {
            HostRequest::SetManaged(update) => {
                authorize_mutation(identity)?;
                let registered = secs_sys::eqapo_install().map(|install| install.config_path);
                rules::validate_managed_paths(&update, registered.as_deref())?;
                if let Some(eqapo) = &update.eqapo {
                    validate_eqapo_path(Path::new(&eqapo.config_path))?;
                }
                let requester_sid = secs_sys::host::session_user_identity(identity.session_id)?;
                let prospective = transitions::managed_after_update(
                    &self.state,
                    &update,
                    identity.session_id,
                    &requester_sid,
                );
                let managing_session = managing_session_for(&prospective)?;
                self.request(TransitionInput::SetManaged {
                    update,
                    requester_session: identity.session_id,
                    requester_sid,
                    managing_session,
                })?;
                Ok(HostResponse::Ok)
            }
            HostRequest::StopManaging => {
                authorize_mutation(identity)?;
                self.request(TransitionInput::StopManaging)?;
                Ok(HostResponse::Ok)
            }
            HostRequest::ReleaseTarget { target } => {
                authorize_mutation(identity)?;
                self.request(TransitionInput::ReleaseTarget(target))?;
                Ok(HostResponse::Ok)
            }
            HostRequest::UpdateSelf { from_dir } => {
                authorize_mutation(identity)?;
                let install_paths = rules::host_install_paths(&program_files_root()?);
                validate_service_directory(&install_paths.directory)?;
                let update_paths = rules::host_update_paths(&install_paths.directory);
                let staged = stage_host_update(Path::new(&from_dir), &update_paths.staged)
                    .and_then(|manifest| {
                        secs_sys::host::spawn_detached(&update_paths.staged, &["finish-update"])
                            .map(|()| manifest)
                            .map_err(|error| rules::UpdateReject::Io(error.detail))
                    });
                match staged {
                    Ok(manifest) => {
                        self.platform.record(rules::log_line(
                            HostLogEvent::UpdateStaged,
                            [("version".to_owned(), manifest.version)],
                        ));
                        *stop_after_response = true;
                        Ok(HostResponse::Ok)
                    }
                    Err(rejection) => {
                        let _ = std::fs::remove_file(&update_paths.staged);
                        self.platform.record(rules::log_line(
                            HostLogEvent::UpdateRejected,
                            [
                                ("reason".to_owned(), rejection.log_reason().to_owned()),
                                ("detail".to_owned(), rejection.detail()),
                            ],
                        ));
                        Ok(HostResponse::Error(update_rejection_error(&rejection)))
                    }
                }
            }
            other => Ok(self.platform.core.handle(other, &self.state)),
        }
    }
}

#[cfg(windows)]
fn service_loop(
    paths: &Paths,
    service_events: &mpsc::Receiver<secs_sys::host::ServiceEvent>,
) -> Result<(), IpcError> {
    remove_old_host_copy(paths);
    let registered = secs_sys::eqapo_install().map(|install| install.config_path);
    let managed = match files::load_state(&paths.state)
        .and_then(|saved| rules::accept_saved_state(saved, registered.as_deref()))
    {
        Ok(managed) => managed,
        Err(error) => {
            let line = rules::log_line(
                HostLogEvent::StateCorrupt,
                [("detail".to_owned(), error.detail)],
            );
            append_log_nonfatal(&paths.log, &line);
            HostManaged::default()
        }
    };
    let mut core = Core::new(env!("CARGO_PKG_VERSION"));
    for line in files::load_logs(&paths.log, 1000) {
        core.record(line);
    }
    let (config_sender, config_events) = mpsc::channel();
    let (work_sender, work_events) = mpsc::channel();
    let mut service = ServiceLoop {
        state: TransitionState::new(managed, None),
        platform: OsPlatform {
            core,
            child: None,
            watcher: None,
            config_sender,
            work_sender,
            paths,
        },
    };
    service.start();

    let mut repair_retry_at = None;
    let mut pipe_slot = None;
    let mut pipe_retry_at = Instant::now();
    let mut stop_after_response = false;
    loop {
        while let Ok(event) = service_events.try_recv() {
            match event {
                secs_sys::host::ServiceEvent::Stop => {
                    service.stop_child();
                    return Ok(());
                }
                secs_sys::host::ServiceEvent::SessionLogon(session) => {
                    service.session_event(TransitionSessionEvent::Logon, session);
                }
                secs_sys::host::ServiceEvent::SessionLogoff(session) => {
                    service.session_event(TransitionSessionEvent::Logoff, session);
                }
                secs_sys::host::ServiceEvent::ConsoleConnect(session) => {
                    service.console_event(TransitionConsoleEvent::Connect, session);
                }
                secs_sys::host::ServiceEvent::ConsoleDisconnect(session) => {
                    service.console_event(TransitionConsoleEvent::Disconnect, session);
                }
            }
        }

        while let Ok(work) = work_events.try_recv() {
            service.finish_work(work);
        }

        // One save raises several events; one check covers them all.
        if config_events.try_iter().count() > 0 {
            let owner_session = service.managing_session();
            service.event(TransitionInput::ConfigChanged { owner_session });
        }

        service
            .state
            .sync_repair_retry_deadline(&mut repair_retry_at, Instant::now());
        if repair_retry_at.is_some_and(|deadline| Instant::now() >= deadline) {
            repair_retry_at = None;
            let managing_session = service.managing_session();
            service.event(TransitionInput::RepairRetry { managing_session });
        }

        service.poll_child();

        if service
            .state
            .restart_due
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            let owner_session = service.managing_session();
            service.event(TransitionInput::RestartTick { owner_session });
        }

        if pipe_slot.is_none() && Instant::now() >= pipe_retry_at {
            match secs_sys::host::PipeServerSlot::create(&paths.pipe) {
                Ok(slot) => pipe_slot = Some(slot),
                Err(error) => {
                    service.platform.record(rules::log_line(
                        HostLogEvent::PipeCreateFailed,
                        [("detail".to_owned(), error.detail)],
                    ));
                    pipe_retry_at = Instant::now() + Duration::from_secs(1);
                }
            }
        }
        let served = match pipe_slot.as_mut() {
            Some(slot) => secs_sys::host::pipe_server(
                slot,
                Duration::from_millis(100),
                |identity, request| {
                    service
                        .handle_request(identity, request, &mut stop_after_response)
                        .unwrap_or_else(HostResponse::Error)
                },
            ),
            None => {
                std::thread::sleep(Duration::from_millis(100));
                Ok(false)
            }
        };
        // One client's failure (it left before the answer, a broken frame)
        // must not stop the service; the retained instance serves the next client.
        if let Err(error) = served {
            let line = rules::log_line(
                HostLogEvent::PipeError,
                [("detail".to_owned(), error.detail)],
            );
            append_log_nonfatal(&paths.log, &line);
            std::thread::sleep(Duration::from_millis(100));
        }
        if stop_after_response {
            service.stop_child();
            return Ok(());
        }
    }
}

#[cfg(windows)]
fn stage_host_update(
    from_dir: &Path,
    staged_executable: &Path,
) -> Result<rules::HostManifest, rules::UpdateReject> {
    files::validate_update_source(from_dir)?;
    let manifest_bytes = files::read_bounded(
        &from_dir.join(rules::UPDATE_MANIFEST),
        rules::MANIFEST_LIMIT,
    )?;
    let signature_bytes = files::read_bounded(
        &from_dir.join(rules::UPDATE_SIGNATURE),
        rules::MANIFEST_LIMIT,
    )?;
    let signature_text =
        std::str::from_utf8(&signature_bytes).map_err(|_| rules::UpdateReject::BadSignature)?;
    let manifest =
        rules::verify_manifest(rules::updater_pubkey(), &manifest_bytes, signature_text)?;
    // Read, then check the version and hash, then write: the protected folder
    // must never hold bytes the signed manifest does not name.
    let executable =
        files::read_bounded(&from_dir.join(&manifest.file), rules::HOST_EXECUTABLE_LIMIT)?;
    rules::accept_update(
        env!("CARGO_PKG_VERSION"),
        &manifest,
        &rules::sha256_hex(&executable),
    )?;
    files::write_staged(staged_executable, &executable)?;
    Ok(manifest)
}

#[cfg(windows)]
fn update_rejection_error(rejection: &rules::UpdateReject) -> IpcError {
    IpcError::new(ErrorCode::ApplyFailed, rejection.detail())
        .with_param("reason", rejection.log_reason())
}

#[cfg(windows)]
fn authorize_mutation(identity: secs_sys::host::PipeClientIdentity) -> Result<(), IpcError> {
    rules::authorize_mutation(
        secs_sys::host::active_console_session(),
        identity.session_id,
        identity.process_id,
    )
}

#[cfg(windows)]
fn managing_session_for(managed: &HostManaged) -> Result<Option<u32>, IpcError> {
    let Some(active) = secs_sys::host::active_console_session() else {
        return Ok(None);
    };
    let sid = match secs_sys::host::session_user_identity(active) {
        Ok(sid) => sid,
        Err(error) if is_no_session(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(rules::managed_user_allowed(managed.owner_user_sid.as_deref(), &sid).then_some(active))
}

/// The console shows the logon screen; that is not a failed lookup.
#[cfg(windows)]
fn is_no_session(error: &IpcError) -> bool {
    error
        .params
        .get("reason")
        .is_some_and(|reason| reason == secs_sys::host::NO_SESSION_REASON)
}

#[cfg(windows)]
fn validate_eqapo_path(requested: &Path) -> Result<PathBuf, IpcError> {
    let detected = secs_sys::eqapo_install().ok_or_else(|| {
        IpcError::new(
            ErrorCode::PermissionDenied,
            "Equalizer APO machine configuration is not registered",
        )
    })?;
    let requested = std::fs::canonicalize(requested).map_err(|error| {
        IpcError::new(
            ErrorCode::PermissionDenied,
            format!("canonicalize {}: {error}", requested.display()),
        )
    })?;
    let detected = std::fs::canonicalize(&detected.config_path).map_err(|error| {
        IpcError::new(
            ErrorCode::PermissionDenied,
            format!("canonicalize {}: {error}", detected.config_path),
        )
    })?;
    if rules::eqapo_path_allowed(&requested, &detected) {
        Ok(detected)
    } else {
        Err(IpcError::new(
            ErrorCode::PermissionDenied,
            "managed Equalizer APO path does not match HKLM ConfigPath",
        ))
    }
}

#[cfg(windows)]
#[derive(Debug)]
enum PortTakeover {
    /// Nothing holds the port; the line says what did.
    Free(Option<HostLogLine>),
    /// Why the port stayed busy, for the `port_busy` log line.
    Busy(&'static str, String),
}

/// Frees `port` for the service's CamillaDSP: a CamillaDSP on it is asked to
/// exit and, if it does not, ended; another program is left alone. `Err` means
/// the port could not be examined, not that it is taken.
#[cfg(windows)]
fn takeover_port(port: u16) -> Result<PortTakeover, IpcError> {
    let taken_over = || {
        PortTakeover::Free(Some(rules::log_line(
            HostLogEvent::Takeover,
            [("port".to_owned(), port.to_string())],
        )))
    };
    // netstat, not a connect probe, says whether anything listens (see
    // `tcp_listener_pid`: a free loopback port times out a short connect).
    if secs_sys::host::tcp_listener_pid(port)?.is_none() {
        return Ok(PortTakeover::Free(None));
    }

    let address = format!("127.0.0.1:{port}");
    let transport =
        match secs_apply::camilla::WsTransport::connect(&address, Duration::from_secs(3)) {
            Ok(transport) => transport,
            Err(secs_apply::ApplyError::Connect {
                connection_refused: true,
                ..
            }) => return Ok(PortTakeover::Free(None)),
            Err(error) => return Ok(PortTakeover::Busy("not_camilla", error.to_string())),
        };
    let mut camilla = secs_apply::camilla::Camilla::new(transport);
    if let Err(error) = camilla.version().and_then(|_| camilla.exit()) {
        return Ok(PortTakeover::Busy("exit_request", error.to_string()));
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match secs_sys::host::tcp_listener_pid(port) {
            Ok(None) => return Ok(taken_over()),
            _ if Instant::now() >= deadline => break,
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    // CamillaDSP 4.1.3 stops processing on Exit but keeps the
    // port when a capture thread blocks (a silent loopback).
    Ok(match secs_sys::host::terminate_camilla_listener(port) {
        Ok(secs_sys::host::ListenerOutcome::Terminated(pid)) => {
            if port_closes(port, Duration::from_secs(5)) {
                PortTakeover::Free(Some(rules::log_line(
                    HostLogEvent::TakeoverTerminated,
                    [
                        ("port".to_owned(), port.to_string()),
                        ("pid".to_owned(), pid.to_string()),
                    ],
                )))
            } else {
                PortTakeover::Busy("still_open", format!("ended {pid}"))
            }
        }
        // The listener went away between the last poll and now.
        Ok(secs_sys::host::ListenerOutcome::NotFound) => taken_over(),
        Ok(secs_sys::host::ListenerOutcome::NotCamilla { pid, image }) => {
            PortTakeover::Busy("other_program", format!("{pid} {image}"))
        }
        Err(error) => PortTakeover::Busy("terminate_failed", error.detail),
    })
}

/// Whether netstat stops showing a listener on `port` within `within`.
#[cfg(windows)]
fn port_closes(port: u16, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        match secs_sys::host::tcp_listener_pid(port) {
            Ok(None) => return true,
            _ if Instant::now() >= deadline => return false,
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

#[cfg(windows)]
fn spawn_host_work(name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), IpcError> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .map(|_| ())
        .map_err(|error| {
            IpcError::new(
                ErrorCode::ApplyFailed,
                format!("start managed-host worker {name}: {error}"),
            )
        })
}

#[cfg(windows)]
fn takeover_work(pending: &transitions::PendingTakeover) -> Result<TakeoverWorkResult, IpcError> {
    let freed = match takeover_port(pending.target.port)? {
        PortTakeover::Free(line) => line,
        PortTakeover::Busy(reason, detail) => {
            return Ok(TakeoverWorkResult::Busy { reason, detail });
        }
    };
    match secs_sys::host::launch_camilla(
        Path::new(&pending.target.exe_path),
        Path::new(&pending.target.config_path),
        pending.target.port,
        pending.session,
    ) {
        Ok(child) => {
            let pid = child.pid()?;
            Ok(TakeoverWorkResult::Started { child, pid, freed })
        }
        Err(error) if is_no_session(&error) => Ok(TakeoverWorkResult::NoSession),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn repair_eqapo_work(
    managed: &ManagedEqApo,
    session: u32,
) -> Result<transitions::RepairWork, IpcError> {
    let config_root = validate_eqapo_path(Path::new(&managed.config_path))?;
    let config = config_root.join("config.txt");
    let text = files::read_eqapo_config(&config)?.unwrap_or_default();
    let state = include_state(&text);
    if rules::repair_text(&text).is_none() {
        return Ok(transitions::RepairWork {
            include_state: state,
            repaired: None,
        });
    }

    let host = std::env::current_exe().map_err(|error| {
        IpcError::new(
            ErrorCode::ApplyFailed,
            format!("find host executable: {error}"),
        )
    })?;
    let helper = secs_sys::host::launch_eqapo_repair(&host, &config_root, session)?;
    let helper_pid = helper.pid()?;
    let exit = helper.wait(Duration::from_secs(30))?;
    let Some(exit) = exit else {
        helper.stop()?;
        return Err(IpcError::new(
            ErrorCode::ApplyFailed,
            "Equalizer APO repair helper timed out",
        ));
    };
    if exit != 0 {
        return Err(IpcError::new(
            ErrorCode::ApplyFailed,
            format!("Equalizer APO repair helper exited with {exit}"),
        ));
    }

    let repaired = files::read_eqapo_config(&config)?.ok_or_else(|| {
        IpcError::new(
            ErrorCode::ApplyFailed,
            format!("repaired {} is missing", config.display()),
        )
    })?;
    let timestamp = secs_service::utc_rfc3339(std::time::SystemTime::now());
    Ok(transitions::RepairWork {
        include_state: include_state(&repaired),
        repaired: Some(transitions::RepairRecord {
            path: config.to_string_lossy().into_owned(),
            design_id: managed.design_id.clone(),
            timestamp,
            helper_pid,
        }),
    })
}

#[cfg(windows)]
fn include_state(text: &str) -> IncludeState {
    match secs_apply::eqapo::include_state(text) {
        secs_apply::eqapo::IncludeState::Absent => IncludeState::Absent,
        secs_apply::eqapo::IncludeState::Present => IncludeState::Present,
        secs_apply::eqapo::IncludeState::Damaged => IncludeState::Damaged,
    }
}

#[cfg(windows)]
fn repair_eqapo_as_user(config_folder: &Path) -> Result<(), IpcError> {
    let config_root = validate_eqapo_path(config_folder)?;
    files::repair_eqapo_config(&config_root.join("config.txt"))
}

#[cfg(windows)]
fn println_json(value: &impl serde::Serialize) {
    match serde_json::to_string(value) {
        Ok(json) => println!("{json}"),
        Err(error) => eprintln!("secs2r-host: could not serialize status: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn securing_inherited_state_discards_old_files_only_once() {
        let root = std::env::temp_dir().join(format!(
            "secs2r-state-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let facts = secs_sys::host::inspect_state_directory(&root).unwrap();
        if !facts.owner_is_system_or_administrators {
            assert!(prepare_state_directory(&root).is_err());
            std::fs::remove_dir(&root).unwrap();
            eprintln!("Run elevated to check preservation on the second start");
            return;
        }
        for name in ["host.json", "host.log", "host.log.1"] {
            std::fs::write(root.join(name), b"old").unwrap();
        }
        prepare_state_directory(&root).unwrap();
        for name in ["host.json", "host.log", "host.log.1"] {
            assert!(!root.join(name).exists());
        }
        let state = root.join("host.json");
        files::save_state(&state, &HostManaged::default()).unwrap();
        let bytes = std::fs::read(&state).unwrap();
        prepare_state_directory(&root).unwrap();
        keep_state_directory(&root).unwrap();
        assert_eq!(std::fs::read(&state).unwrap(), bytes);

        // The folder is locked now. What is not the service's file and cannot
        // be removed must fail every attempt, not only the first.
        std::fs::remove_file(&state).unwrap();
        std::fs::create_dir(&state).unwrap();
        for _ in 0..2 {
            assert!(prepare_state_directory(&root).is_err());
        }
        std::fs::remove_dir(&state).unwrap();
        prepare_state_directory(&root).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn foreign_state_files_are_removed_until_none_is_left() {
        let root = std::env::temp_dir().join(format!("secs2r-foreign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // Missing files are no error.
        discard_foreign_state_files(&root, |_| false).unwrap();
        for name in rules::STATE_FILES {
            std::fs::write(root.join(name), b"state").unwrap();
        }
        let own = |path: &std::path::Path| path.ends_with("host.log");
        discard_foreign_state_files(&root, own).unwrap();
        for name in rules::STATE_FILES {
            assert_eq!(root.join(name).exists(), name == "host.log", "{name}");
        }
        // What cannot be removed is an error at every attempt.
        std::fs::create_dir(root.join("host.json")).unwrap();
        for _ in 0..2 {
            assert!(discard_foreign_state_files(&root, own).is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commands_parse() {
        for (name, expected) in [
            ("install", Action::Install),
            ("uninstall", Action::Uninstall),
            ("run", Action::Run),
            ("status", Action::Status),
        ] {
            assert_eq!(
                Cli::try_parse_from(["secs2r-host", name]).unwrap().action,
                expected
            );
        }
        assert_eq!(
            Cli::try_parse_from(["secs2r-host", "repair-eqapo", r"C:\apo"])
                .unwrap()
                .action,
            Action::RepairEqapo {
                config_folder: std::path::PathBuf::from(r"C:\apo")
            }
        );
        assert_eq!(
            Cli::try_parse_from([
                "secs2r-host",
                "install-app-update",
                "--",
                "SECS 2R.exe",
                "--test"
            ])
            .unwrap()
            .action,
            Action::InstallAppUpdate {
                restart: vec!["SECS 2R.exe".into(), "--test".into()]
            }
        );
        assert_eq!(
            Cli::try_parse_from(["secs2r-host", "finish-update"])
                .unwrap()
                .action,
            Action::FinishUpdate
        );
    }
}
