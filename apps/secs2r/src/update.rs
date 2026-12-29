//! Rust-only application updater (ADR 0020). No updater command is exposed to the webview.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use secs_service::update_machine::{
    FoundRelease, UpdateCommand, UpdateEvent, UpdateFailure, UpdateMachine, notice_from_pending,
};
use secs_service::{LogLevel, Service, UpdateAdapter};
use secs_types::ipc::{
    ErrorCode, IpcError, PendingUpdate, UpdateInstall, UpdatePhase, UpdatePolicy, UpdateStatus,
};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_updater::{Update, UpdaterExt};

struct Inner {
    machine: UpdateMachine,
    update: Option<Update>,
    bytes: Option<Vec<u8>>,
    task: Option<(u64, tauri::async_runtime::JoinHandle<()>)>,
    closed: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    wake: Condvar,
}

/// Receives update-machine diagnostics with their service log level.
pub(crate) type UpdateLog = Arc<dyn Fn(LogLevel, &str) + Send + Sync>;

pub(crate) struct TauriUpdates<R: Runtime = tauri::Wry> {
    app: AppHandle<R>,
    path: PathBuf,
    endpoint: Option<String>,
    log: UpdateLog,
    other_copy: Arc<dyn Fn() -> bool + Send + Sync>,
    access: Arc<dyn Fn() -> Access + Send + Sync>,
    portable: bool,
    deb: bool,
    shared: Arc<Shared>,
}

impl<R: Runtime> Clone for TauriUpdates<R> {
    fn clone(&self) -> Self {
        Self {
            app: self.app.clone(),
            path: self.path.clone(),
            endpoint: self.endpoint.clone(),
            log: self.log.clone(),
            other_copy: self.other_copy.clone(),
            access: self.access.clone(),
            portable: self.portable,
            deb: self.deb,
            shared: self.shared.clone(),
        }
    }
}

impl<R: Runtime> std::fmt::Debug for TauriUpdates<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TauriUpdates")
            .field("path", &self.path)
            .field("status", lock(&self.shared.inner).machine.status())
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn endpoint_override(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

/// The Windows installer ends every running copy of the app without asking,
/// with whatever that copy has not saved or is measuring. When the processes
/// cannot be read, assume there is one.
fn other_copy_running() -> bool {
    secs_sys::host::processes_in_current_session(&secs_sys::host::MAIN_APP_NAMES)
        .map_or(true, |count| count > 1)
}

/// Whether the update can take the place of this copy of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Yes,
    NeedsPassword,
    No,
}

/// What an update replaces in its folder: the bundle on macOS, the AppImage on
/// Linux. `None` where an installer or a package does the work, and in a
/// development build.
fn replaced_file() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let exe = std::env::current_exe().ok()?;
        return exe
            .ancestors()
            .find(|path| path.extension().is_some_and(|extension| extension == "app"))
            .map(Path::to_path_buf);
    }
    matches!(
        tauri::utils::platform::bundle_type(),
        Some(tauri::utils::config::BundleType::AppImage)
    )
    .then(|| std::env::var_os("APPIMAGE").map(PathBuf::from))
    .flatten()
}

/// Tries the folder of `target` with a file that is gone again at once. Only a
/// try tells: a mounted dmg and a translocated app look writable by their mode.
fn replace_access(target: &Path, asks_password: bool) -> Access {
    let probe = target.with_file_name(format!(".secs2r-update-{}", std::process::id()));
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe);
    match made {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            Access::Yes
        }
        Err(error) => refused_access(error.kind(), asks_password),
    }
}

/// The updater asks for the administrator password on macOS only, and only a
/// permission can be granted that way.
fn refused_access(error: std::io::ErrorKind, asks_password: bool) -> Access {
    match error {
        std::io::ErrorKind::PermissionDenied if asks_password => Access::NeedsPassword,
        _ => Access::No,
    }
}

fn install_mode(deb: bool, access: Access) -> UpdateInstall {
    if deb || access == Access::NeedsPassword {
        UpdateInstall::OnRequest
    } else {
        UpdateInstall::OnExit
    }
}

fn atomic_pending(path: &Path, pending: &PendingUpdate) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(pending)?;
    let parent = path.parent().expect("update.json has a config directory");
    std::fs::create_dir_all(parent)?;
    secs_types::fs::write_atomic_bytes(path, &bytes)
}

fn remove_pending(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn found_release(update: &Update) -> FoundRelease {
    FoundRelease {
        version: update.version.clone(),
        notes: update.body.clone().unwrap_or_default(),
        previous: update
            .raw_json
            .get("previous")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
    }
}

fn phase_version(phase: &UpdatePhase) -> Option<&str> {
    match phase {
        UpdatePhase::Available { version }
        | UpdatePhase::Downloading { version, .. }
        | UpdatePhase::Ready { version, .. }
        | UpdatePhase::Installing { version }
        | UpdatePhase::Portable { version, .. } => Some(version),
        _ => None,
    }
}

impl<R: Runtime> TauriUpdates<R> {
    /// Scheduling starts only after the service has loaded the stored policy.
    pub(crate) fn new(app: AppHandle<R>, config_dir: &Path, log: UpdateLog) -> Self {
        let path = config_dir.join("update.json");
        let current = app.package_info().version.to_string();
        let notice = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .and_then(|pending| notice_from_pending(pending, &current));
        if notice.is_none() {
            let _ = remove_pending(&path);
        }
        let portable = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("portable").is_file()))
            .unwrap_or(false);
        let deb = matches!(
            tauri::utils::platform::bundle_type(),
            Some(tauri::utils::config::BundleType::Deb)
        );
        let mut machine = UpdateMachine::new(&current, portable, install_mode(deb, Access::Yes));
        machine
            .step(UpdateEvent::Start {
                policy: UpdatePolicy::Off,
                notice,
            })
            .expect("Start cannot fail");
        Self {
            app,
            path,
            endpoint: endpoint_override(std::env::var("SECS2R_UPDATE_ENDPOINT").ok().as_deref())
                .map(str::to_owned),
            log,
            other_copy: Arc::new(other_copy_running),
            access: Arc::new(|| {
                replaced_file().map_or(Access::Yes, |target| {
                    replace_access(&target, cfg!(target_os = "macos"))
                })
            }),
            portable,
            deb,
            shared: Arc::new(Shared {
                inner: Mutex::new(Inner {
                    machine,
                    update: None,
                    bytes: None,
                    task: None,
                    closed: false,
                }),
                wake: Condvar::new(),
            }),
        }
    }

    #[cfg(test)]
    fn with_endpoint(mut self, endpoint: &str) -> Self {
        self.endpoint = Some(endpoint.to_owned());
        self
    }

    fn step(&self, event: UpdateEvent) -> Result<Vec<UpdateCommand>, IpcError> {
        lock(&self.shared.inner).machine.step(event)
    }

    fn dispatch(&self, event: UpdateEvent) -> Result<UpdateStatus, IpcError> {
        let commands = self.step(event)?;
        self.execute(commands, None);
        Ok(self.status())
    }

    fn execute(&self, commands: Vec<UpdateCommand>, generation: Option<u64>) {
        for command in commands {
            match command {
                UpdateCommand::Check { generation } => self.start_check(generation),
                UpdateCommand::Download { generation, .. } => self.start_download(generation),
                UpdateCommand::Cancel { generation } => self.cancel_task(generation),
                UpdateCommand::SavePending(pending) => {
                    if let Err(error) = atomic_pending(&self.path, &pending) {
                        lock(&self.shared.inner).bytes = None;
                        if let Some(generation) = generation {
                            let commands = self
                                .step(UpdateEvent::DownloadResult {
                                    generation,
                                    result: Err(UpdateFailure {
                                        reason: "Could not save update details",
                                        cause: format!("saving the update details failed: {error}"),
                                    }),
                                })
                                .unwrap_or_default();
                            self.execute(commands, Some(generation));
                        } else {
                            (self.log)(
                                LogLevel::Error,
                                &format!("saving the update details failed: {error}"),
                            );
                        }
                    }
                }
                UpdateCommand::RemovePending => {
                    let mut inner = lock(&self.shared.inner);
                    if matches!(
                        inner.machine.status().phase,
                        UpdatePhase::Ready { .. } | UpdatePhase::Installing { .. }
                    ) {
                        continue;
                    }
                    inner.bytes = None;
                    if let Err(error) = remove_pending(&self.path) {
                        drop(inner);
                        (self.log)(
                            LogLevel::Error,
                            &format!("removing the update details failed: {error}"),
                        );
                    }
                }
                UpdateCommand::Install { restart } => self.start_install(restart),
                UpdateCommand::Log { level, line } => (self.log)(level, &line),
            }
        }
    }

    fn cancel_task(&self, generation: u64) {
        let mut inner = lock(&self.shared.inner);
        if let Some((_, task)) = inner.task.take_if(|(id, _)| *id == generation) {
            task.abort();
        }
    }

    fn start_check(&self, generation: u64) {
        let had_bytes = {
            let mut inner = lock(&self.shared.inner);
            if !inner.machine.is_current(generation) {
                return;
            }
            if let Some((_, task)) = inner.task.take() {
                task.abort();
            }
            inner.update = None;
            inner.bytes.take().is_some()
        };
        if had_bytes {
            let _ = remove_pending(&self.path);
        }
        let this = self.clone();
        let task = tauri::async_runtime::spawn(async move {
            let result = async {
                let mut builder = this
                    .app
                    .updater_builder()
                    .restart_after_install(false)
                    // On Windows this runs before the installer is started,
                    // which can still fail. The plugin's own hook hides every
                    // window for good, and with them the failure and the way
                    // to try again (audit #266 TD-297). A started installer
                    // ends the process, so nothing needs hiding.
                    .on_before_exit(|| {})
                    .timeout(Duration::from_secs(60));
                if let Some(endpoint) = this.endpoint.as_deref() {
                    let url = endpoint.parse().map_err(|error| UpdateFailure {
                        reason: "Invalid update address",
                        cause: format!("update address failed: {endpoint:?}: {error}"),
                    })?;
                    builder = builder
                        .endpoints(vec![url])
                        .map_err(|error| UpdateFailure {
                            reason: "Invalid update address",
                            cause: format!("update address failed: {error}"),
                        })?;
                }
                builder
                    .build()
                    .map_err(|error| UpdateFailure {
                        reason: "Could not configure updates",
                        cause: format!("update configuration failed: {error}"),
                    })?
                    .check()
                    .await
                    .map_err(|error| UpdateFailure {
                        reason: "Could not check for updates",
                        cause: format!("update check failed: {error}"),
                    })
            }
            .await;
            this.finish_check(generation, result);
        });
        self.keep_task(generation, task);
    }

    /// Keeps the task so that `Cancel` can stop it, unless a newer command has
    /// its own by now.
    fn keep_task(&self, generation: u64, task: tauri::async_runtime::JoinHandle<()>) {
        let mut inner = lock(&self.shared.inner);
        if inner.machine.is_current(generation) {
            inner.task = Some((generation, task));
        } else {
            task.abort();
        }
    }

    fn finish_check(&self, generation: u64, result: Result<Option<Update>, UpdateFailure>) {
        // Only with a release at hand: in a folder macOS guards (Downloads, an
        // external disk) the try can ask the user for permission.
        let access = if matches!(result, Ok(Some(_))) {
            (self.access)()
        } else {
            Access::Yes
        };
        let commands = {
            let mut inner = lock(&self.shared.inner);
            // The access probe can wait for a system prompt. Check again
            // under the same lock as set_install and the release update.
            if !inner.machine.is_current(generation)
                || !matches!(inner.machine.status().phase, UpdatePhase::Checking)
            {
                return;
            }
            match result {
                Ok(Some(mut update)) => {
                    update.timeout = Some(Duration::from_secs(10 * 60));
                    let release = found_release(&update);
                    inner.machine.set_install(
                        self.portable || access == Access::No,
                        install_mode(self.deb, access),
                    );
                    let commands = inner
                        .machine
                        .step(UpdateEvent::CheckResult {
                            generation,
                            result: Ok(Some(release)),
                        })
                        .unwrap_or_default();
                    if phase_version(&inner.machine.status().phase) == Some(update.version.as_str())
                    {
                        inner.update = Some(update);
                        inner.bytes = None;
                    }
                    commands
                }
                Ok(None) => {
                    let commands = inner
                        .machine
                        .step(UpdateEvent::CheckResult {
                            generation,
                            result: Ok(None),
                        })
                        .unwrap_or_default();
                    if matches!(inner.machine.status().phase, UpdatePhase::UpToDate) {
                        inner.update = None;
                        inner.bytes = None;
                    }
                    commands
                }
                Err(failure) => {
                    let commands = inner
                        .machine
                        .step(UpdateEvent::CheckResult {
                            generation,
                            result: Err(failure),
                        })
                        .unwrap_or_default();
                    if matches!(inner.machine.status().phase, UpdatePhase::Failed { .. }) {
                        inner.update = None;
                        inner.bytes = None;
                    }
                    commands
                }
            }
        };
        self.execute(commands, None);
    }

    fn start_download(&self, generation: u64) {
        let update = {
            let inner = lock(&self.shared.inner);
            if !inner.machine.is_current(generation) {
                return;
            }
            inner.update.clone()
        };
        let Some(update) = update else {
            let commands = self
                .step(UpdateEvent::DownloadResult {
                    generation,
                    result: Err(UpdateFailure {
                        reason: "Could not download or verify the update",
                        cause: "update download failed: no checked release is available".into(),
                    }),
                })
                .unwrap_or_default();
            self.execute(commands, Some(generation));
            return;
        };
        let this = self.clone();
        let task = tauri::async_runtime::spawn(async move {
            let progress = this.clone();
            let mut received = 0_u64;
            let result = update
                .download(
                    move |chunk, total| {
                        received = received.saturating_add(chunk as u64);
                        let commands = progress
                            .step(UpdateEvent::DownloadProgress {
                                generation,
                                received,
                                total,
                            })
                            .unwrap_or_default();
                        progress.execute(commands, Some(generation));
                    },
                    || {},
                )
                .await
                .map_err(|error| UpdateFailure {
                    reason: "Could not download or verify the update",
                    cause: format!("update download failed: {error}"),
                });
            this.finish_download(generation, result);
        });
        self.keep_task(generation, task);
    }

    fn finish_download(&self, generation: u64, result: Result<Vec<u8>, UpdateFailure>) {
        let commands = {
            let mut inner = lock(&self.shared.inner);
            let was_downloading = matches!(
                inner.machine.status().phase,
                UpdatePhase::Downloading { .. }
            );
            match result {
                Ok(bytes) => {
                    let commands = inner
                        .machine
                        .step(UpdateEvent::DownloadResult {
                            generation,
                            result: Ok(()),
                        })
                        .unwrap_or_default();
                    if was_downloading
                        && matches!(inner.machine.status().phase, UpdatePhase::Ready { .. })
                    {
                        inner.bytes = Some(bytes);
                    }
                    commands
                }
                Err(failure) => inner
                    .machine
                    .step(UpdateEvent::DownloadResult {
                        generation,
                        result: Err(failure),
                    })
                    .unwrap_or_default(),
            }
        };
        self.execute(commands, Some(generation));
    }

    fn take_install(&self) -> Option<(Update, Vec<u8>)> {
        let mut inner = lock(&self.shared.inner);
        Some((inner.update.take()?, inner.bytes.take()?))
    }

    fn defer_install(&self, reason: &str) {
        let _ = self.dispatch(UpdateEvent::InstallDeferred);
        (self.log)(LogLevel::Warn, &format!("update not installed: {reason}"));
    }

    fn install(&self, restart: bool) {
        self.install_after_stop(restart, |timeout| {
            self.app.state::<Arc<Service>>().stop_work(timeout)
        });
    }

    fn install_after_stop(&self, restart: bool, stop: impl FnOnce(Duration) -> bool) {
        #[cfg(any(windows, test))]
        let _install = match secs_sys::host::begin_update_install(
            self.path
                .parent()
                .expect("update.json has a config directory"),
        ) {
            Ok(guard) => guard,
            Err(error) => {
                self.defer_install(&format!("could not lock app startup: {error}"));
                return;
            }
        };
        if restart && !stop(Duration::from_secs(3)) {
            self.defer_install("device shutdown or side mdat save still pending");
            return;
        }
        // A copy may have started between the request and the end of the
        // wait. Do not consume either the release or its bytes on refusal.
        if (self.other_copy)() {
            self.defer_install("another copy of the app is running");
            return;
        }
        let result = self
            .take_install()
            .ok_or_else(|| "no downloaded release is available".to_owned())
            .and_then(|(update, bytes)| {
                #[cfg(windows)]
                {
                    update.verify(&bytes).map_err(|error| error.to_string())?;
                    secs_sys::host::launch_verified_update(
                        self.path.parent().expect("update config directory"),
                        &bytes,
                        restart,
                    )
                    .map_err(|error| error.to_string())
                }
                #[cfg(not(windows))]
                update
                    .restart_after_install(restart)
                    .install(bytes)
                    .map_err(|error| error.to_string())
            });
        match result {
            Ok(()) if restart => self.app.restart(),
            Ok(()) => {}
            Err(cause) => {
                let _ = self.dispatch(UpdateEvent::InstallFailed(UpdateFailure {
                    reason: "Could not install the update",
                    cause: format!("update install failed: {cause}"),
                }));
            }
        }
    }

    fn start_install(&self, restart: bool) {
        if restart {
            let this = self.clone();
            tauri::async_runtime::spawn_blocking(move || this.install(true));
        } else {
            self.install(false);
        }
    }

    pub(crate) fn start(&self, policy: UpdatePolicy) {
        {
            let mut inner = lock(&self.shared.inner);
            inner.closed = false;
            let notice = inner.machine.status().notice.clone();
            inner
                .machine
                .step(UpdateEvent::Start { policy, notice })
                .expect("Start cannot fail");
        }
        let this = self.clone();
        // Tauri does not re-export Tokio's timer. Its blocking pool waits on a
        // condition variable and wakes immediately when the app exits.
        tauri::async_runtime::spawn_blocking(move || {
            let mut delay = Duration::from_secs(15);
            loop {
                let inner = lock(&this.shared.inner);
                let (inner, _) = this
                    .shared
                    .wake
                    .wait_timeout_while(inner, delay, |inner| !inner.closed)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if inner.closed {
                    break;
                }
                drop(inner);
                let _ = this.dispatch(UpdateEvent::Tick);
                delay = Duration::from_secs(6 * 60 * 60);
            }
        });
    }

    /// Called once jobs are shut down. The save flow has finished too, except
    /// where macOS ends the app itself (Dock, logout).
    pub(crate) fn on_exit(&self) {
        {
            let mut inner = lock(&self.shared.inner);
            inner.closed = true;
            self.shared.wake.notify_all();
        }
        let _ = self.dispatch(UpdateEvent::Exit);
    }
}

impl<R: Runtime> UpdateAdapter for TauriUpdates<R> {
    fn status(&self) -> UpdateStatus {
        lock(&self.shared.inner).machine.status().clone()
    }

    fn check(&self) -> Result<UpdateStatus, IpcError> {
        self.dispatch(UpdateEvent::Check)
    }

    fn download(&self) -> Result<UpdateStatus, IpcError> {
        self.dispatch(UpdateEvent::Download)
    }

    fn restart(&self) -> Result<(), IpcError> {
        if matches!(self.status().phase, UpdatePhase::Ready { .. }) && (self.other_copy)() {
            return Err(IpcError::new(
                ErrorCode::InvalidRequest,
                "Another copy of the app is running",
            )
            .with_param("reason", "other_copy_running"));
        }
        self.dispatch(UpdateEvent::Restart).map(|_| ())
    }

    fn dismiss_notice(&self) -> UpdateStatus {
        self.dispatch(UpdateEvent::DismissNotice)
            .unwrap_or_else(|_| self.status())
    }

    fn set_policy(&self, policy: UpdatePolicy) {
        let _ = self.dispatch(UpdateEvent::SetPolicy(policy));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secs_types::ipc::UpdateStep;
    use std::time::Instant;

    /// The updater of a mock app with the app's own updater settings, the
    /// lines it logs, and the config folder to remove afterwards.
    struct Fixture {
        app: tauri::App<tauri::test::MockRuntime>,
        updates: TauriUpdates<tauri::test::MockRuntime>,
        lines: Arc<Mutex<Vec<String>>>,
        dir: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let config: serde_json::Value =
                serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
            // The mock context carries no plugin section; give the updater the
            // app's own configuration (public key, endpoints).
            let mut context = tauri::test::mock_context(tauri::test::noop_assets());
            context
                .config_mut()
                .plugins
                .0
                .insert("updater".into(), config["plugins"]["updater"].clone());
            let app = tauri::test::mock_builder()
                .plugin(tauri_plugin_updater::Builder::new().build())
                .build(context)
                .expect("mock app");
            let lines: Arc<Mutex<Vec<String>>> = Arc::default();
            let sink = lines.clone();
            let dir = std::env::temp_dir().join(format!(
                "secs2r-update-{name}-{}-{}",
                std::process::id(),
                Instant::now().elapsed().as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let updates = TauriUpdates::new(
                app.handle().clone(),
                &dir,
                Arc::new(move |_level, text| lock(&sink).push(text.to_owned())),
            )
            .with_endpoint("https://127.0.0.1:1/latest.json");
            Self {
                app,
                updates,
                lines,
                dir,
            }
        }

        /// The first phase other than `working`.
        fn settled(&self, working: impl Fn(&UpdatePhase) -> bool) -> UpdatePhase {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                let phase = self.updates.status().phase;
                if !working(&phase) {
                    return phase;
                }
                assert!(Instant::now() < deadline, "still {phase:?}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        /// Starts the scheduled check of the `auto` policy without a request
        /// and returns its generation.
        fn checking(&self) -> u64 {
            self.updates
                .step(UpdateEvent::Start {
                    policy: UpdatePolicy::Auto,
                    notice: None,
                })
                .unwrap();
            let commands = self.updates.step(UpdateEvent::Tick).unwrap();
            let [UpdateCommand::Check { generation }] = commands.as_slice() else {
                panic!("expected one check command, got {commands:?}");
            };
            *generation
        }

        /// A release whose package is behind a closed port and has no valid
        /// signature.
        fn release(&self) -> Update {
            self.app
                .updater_builder()
                .target("test")
                .build()
                .unwrap()
                .restore_update(serde_json::json!({
                    "version": "99.0.0",
                    "platforms": {
                        "test": { "url": "https://127.0.0.1:1/setup", "signature": "none" }
                    }
                }))
                .unwrap()
                .expect("a newer release")
        }

        /// Brings the machine to `Ready` without a download.
        fn make_ready(&self) {
            let generation = self.checking();
            let commands = self
                .updates
                .step(UpdateEvent::CheckResult {
                    generation,
                    result: Ok(Some(FoundRelease {
                        version: "99.0.0".into(),
                        notes: "Changes".into(),
                        previous: None,
                    })),
                })
                .unwrap();
            let [UpdateCommand::Download { generation, .. }] = commands.as_slice() else {
                panic!("expected one download command, got {commands:?}");
            };
            self.updates
                .step(UpdateEvent::DownloadResult {
                    generation: *generation,
                    result: Ok(()),
                })
                .unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn exit_leaves_the_install_to_the_last_copy() {
        let mut fixture = Fixture::new("other-exit");
        fixture.make_ready();
        fixture.updates.other_copy = Arc::new(|| true);
        fixture.updates.on_exit();
        let lines = lock(&fixture.lines);
        assert!(
            !lines
                .iter()
                .any(|line| line.starts_with("update install failed: ")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|line| line.contains("another copy")));
    }

    #[test]
    fn restart_is_refused_while_another_copy_runs() {
        let mut fixture = Fixture::new("other-restart");
        fixture.make_ready();
        fixture.updates.other_copy = Arc::new(|| true);
        let error = fixture.updates.restart().unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.params["reason"], "other_copy_running");
        assert!(matches!(
            fixture.updates.status().phase,
            UpdatePhase::Ready { .. }
        ));
    }

    #[test]
    fn restart_waits_for_confirmed_shutdown_and_keeps_the_ready_release() {
        let fixture = Fixture::new("stop-pending");
        fixture.make_ready();
        let ready = fixture.updates.status().phase;
        let update = fixture.release();
        {
            let mut inner = lock(&fixture.updates.shared.inner);
            inner.update = Some(update);
            inner.bytes = Some(vec![42]);
        }
        let commands = fixture.updates.step(UpdateEvent::Restart).unwrap();
        assert!(matches!(
            commands.as_slice(),
            [UpdateCommand::Install { restart: true }]
        ));
        fixture.updates.install_after_stop(true, |timeout| {
            assert_eq!(timeout, Duration::from_secs(3));
            false
        });
        assert_eq!(fixture.updates.status().phase, ready);
        assert!(
            lock(&fixture.lines)
                .iter()
                .any(|line| line.contains("shutdown"))
        );
        let (update, bytes) = fixture.updates.take_install().expect("download retained");
        assert_eq!(update.version, "99.0.0");
        assert_eq!(bytes, [42]);
    }

    #[test]
    fn a_copy_found_at_install_time_preserves_the_download_for_retry() {
        let mut fixture = Fixture::new("late-copy");
        fixture
            .app
            .manage(Arc::new(Service::new(secs_service::Deps::default())));
        fixture.make_ready();
        let ready = fixture.updates.status().phase;
        let update = fixture.release();
        {
            let mut inner = lock(&fixture.updates.shared.inner);
            inner.update = Some(update);
            inner.bytes = Some(vec![42]);
        }
        let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = checks.clone();
        fixture.updates.other_copy =
            Arc::new(move || counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) != 0);
        fixture.updates.restart().unwrap();
        assert_eq!(
            fixture.settled(|phase| matches!(phase, UpdatePhase::Installing { .. })),
            ready
        );
        assert_eq!(checks.load(std::sync::atomic::Ordering::SeqCst), 2);
        let inner = lock(&fixture.updates.shared.inner);
        assert_eq!(inner.bytes.as_deref(), Some([42].as_slice()));
        assert_eq!(inner.update.as_ref().unwrap().version, "99.0.0");
    }

    #[test]
    fn app_start_in_progress_defers_an_exit_install() {
        let fixture = Fixture::new("starting");
        fixture.make_ready();
        let ready = fixture.updates.status().phase;
        let _starting = secs_sys::host::begin_app_start(&fixture.dir).unwrap();
        fixture.updates.on_exit();
        assert_eq!(fixture.updates.status().phase, ready);
    }

    /// The real updater, a mock app and a closed port: the connection error
    /// reaches the log with its cause while the screen's reason stays fixed
    /// (audit #186 TD-164).
    #[test]
    fn check_failure_logs_its_cause_td164() {
        let fixture = Fixture::new("td164");

        let status = fixture.updates.check().unwrap();
        assert_eq!(status.phase, UpdatePhase::Checking);
        assert_eq!(
            fixture.settled(|phase| matches!(phase, UpdatePhase::Checking)),
            UpdatePhase::Failed {
                step: UpdateStep::Check,
                reason: "Could not check for updates".into()
            }
        );
        let lines = lock(&fixture.lines);
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("update check failed: ") && line.contains("127.0.0.1")),
            "the connection error must reach the log with its cause: {lines:?}"
        );
    }

    /// An install the updater refuses (here bytes its signature does not
    /// cover; for a user a dismissed password prompt) leaves the running app
    /// able to check again (audit #266 TD-297, TD-312).
    #[test]
    fn a_failed_install_leaves_the_updater_usable_td312() {
        for downloaded in [true, false] {
            let fixture = Fixture::new("td312");
            fixture
                .app
                .manage(Arc::new(Service::new(secs_service::Deps::default())));
            fixture.make_ready();
            if downloaded {
                let update = fixture.release();
                let mut inner = lock(&fixture.updates.shared.inner);
                inner.update = Some(update);
                inner.bytes = Some(b"not the signed package".to_vec());
            }

            fixture.updates.restart().unwrap();

            assert_eq!(
                fixture.settled(|phase| matches!(phase, UpdatePhase::Installing { .. })),
                UpdatePhase::Failed {
                    step: UpdateStep::Install,
                    reason: "Could not install the update".into()
                }
            );
            assert_eq!(
                lock(&fixture.lines)
                    .iter()
                    .filter(|line| line.starts_with("update install failed: "))
                    .count(),
                1
            );
            assert_eq!(
                fixture.updates.check().unwrap().phase,
                UpdatePhase::Checking
            );
        }
    }

    /// The commands run after the machine is let go, so the timer's check can
    /// start after the one the user asked for a moment later. The newer one is
    /// the only one whose answer counts.
    #[test]
    fn a_check_that_starts_late_does_not_stop_the_newer_one() {
        // Accepts and says nothing: the newer check is still waiting when the
        // older one starts.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut fixture = Fixture::new("late-check");
        fixture.updates.endpoint = Some(format!(
            "https://{}/latest.json",
            silent.local_addr().unwrap()
        ));
        let updates = &fixture.updates;
        let older = updates.step(UpdateEvent::Check).unwrap();
        let newer = updates.step(UpdateEvent::Check).unwrap();
        updates.execute(newer, None);
        updates.execute(older, None);
        drop(silent);

        assert_eq!(
            fixture.settled(|phase| matches!(phase, UpdatePhase::Checking)),
            UpdatePhase::Failed {
                step: UpdateStep::Check,
                reason: "Could not check for updates".into()
            }
        );
    }

    #[test]
    fn delayed_cancel_only_aborts_the_generation_it_names() {
        let fixture = Fixture::new("delayed-cancel");
        let updates = &fixture.updates;
        let old = fixture.checking();
        let cancel = updates
            .step(UpdateEvent::SetPolicy(UpdatePolicy::Off))
            .unwrap();
        let [UpdateCommand::Check { generation }] = updates
            .step(UpdateEvent::SetPolicy(UpdatePolicy::Auto))
            .unwrap()[..]
        else {
            panic!("expected a new check")
        };
        assert_ne!(generation, old);
        let task = tauri::async_runtime::spawn(std::future::pending());
        updates.keep_task(generation, task);
        updates.execute(cancel, None);
        assert!(matches!(lock(&updates.shared.inner).task, Some((id, _)) if id == generation));
        updates.cancel_task(generation);
        assert!(lock(&updates.shared.inner).task.is_none());
    }

    #[test]
    fn a_check_invalidated_during_the_access_probe_cannot_change_install_mode() {
        let mut fixture = Fixture::new("late-access");
        let old = fixture.checking();
        let (started, download) = std::sync::mpsc::channel();
        let updates = fixture.updates.clone();
        fixture.updates.access = Arc::new(move || {
            // A second check and its download start while the old probe waits.
            let [UpdateCommand::Check { generation }] =
                updates.step(UpdateEvent::Check).unwrap()[..]
            else {
                panic!("expected another check")
            };
            let commands = updates
                .step(UpdateEvent::CheckResult {
                    generation,
                    result: Ok(Some(FoundRelease {
                        version: "100.0.0".into(),
                        notes: String::new(),
                        previous: None,
                    })),
                })
                .unwrap();
            let [UpdateCommand::Download { generation, .. }] = commands[..] else {
                panic!("expected download")
            };
            started.send(generation).unwrap();
            Access::NeedsPassword
        });
        fixture
            .updates
            .finish_check(old, Ok(Some(fixture.release())));
        let updates = &fixture.updates;
        assert!(matches!(
            updates.status().phase,
            UpdatePhase::Downloading { .. }
        ));
        updates
            .step(UpdateEvent::DownloadResult {
                generation: download.try_recv().unwrap(),
                result: Ok(()),
            })
            .unwrap();
        assert_eq!(
            updates.status().phase,
            UpdatePhase::Ready {
                version: "100.0.0".into(),
                install: UpdateInstall::OnExit,
            }
        );
    }

    #[test]
    fn install_mode_waits_for_the_user_when_a_password_is_needed() {
        for (deb, access, expected) in [
            (false, Access::Yes, UpdateInstall::OnExit),
            (false, Access::NeedsPassword, UpdateInstall::OnRequest),
            (true, Access::Yes, UpdateInstall::OnRequest),
        ] {
            assert_eq!(install_mode(deb, access), expected, "{deb} {access:?}");
        }
    }

    #[test]
    fn a_release_that_needs_a_password_is_not_installed_on_exit() {
        let mut fixture = Fixture::new("password");
        fixture.updates.access = Arc::new(|| Access::NeedsPassword);
        // The plugin's own check sets up TLS for the process, and `release`
        // skips it. Without it the download panics.
        let updater = fixture
            .app
            .updater_builder()
            .endpoints(vec!["https://127.0.0.1:1/latest.json".parse().unwrap()])
            .unwrap()
            .build()
            .unwrap();
        assert!(tauri::async_runtime::block_on(updater.check()).is_err());
        let generation = fixture.checking();
        fixture
            .updates
            .finish_check(generation, Ok(Some(fixture.release())));
        // The download goes to a closed port; only what follows it matters here.
        fixture.settled(|phase| matches!(phase, UpdatePhase::Downloading { .. }));
        fixture.make_ready();
        assert!(matches!(
            fixture.updates.status().phase,
            UpdatePhase::Ready {
                install: UpdateInstall::OnRequest,
                ..
            }
        ));
    }

    #[test]
    fn a_copy_that_cannot_be_replaced_offers_the_release_page() {
        let mut fixture = Fixture::new("read-only");
        fixture.updates.access = Arc::new(|| Access::No);
        let generation = fixture.checking();
        fixture
            .updates
            .finish_check(generation, Ok(Some(fixture.release())));
        assert!(
            matches!(
                fixture.updates.status().phase,
                UpdatePhase::Portable { ref version, .. } if version == "99.0.0"
            ),
            "{:?}",
            fixture.updates.status().phase
        );
    }

    #[test]
    fn replace_access_tells_a_password_from_a_read_only_place() {
        use std::io::ErrorKind;
        for (error, macos, app_image) in [
            (
                ErrorKind::PermissionDenied,
                Access::NeedsPassword,
                Access::No,
            ),
            (ErrorKind::ReadOnlyFilesystem, Access::No, Access::No),
            (ErrorKind::NotFound, Access::No, Access::No),
        ] {
            assert_eq!(refused_access(error, true), macos, "{error:?}");
            assert_eq!(refused_access(error, false), app_image, "{error:?}");
        }

        let fixture = Fixture::new("access");
        let app = fixture.dir.join("SECS 2R.app");
        assert_eq!(replace_access(&app, true), Access::Yes);
        assert_eq!(std::fs::read_dir(&fixture.dir).unwrap().count(), 0);
        assert_eq!(
            replace_access(&fixture.dir.join("gone/SECS 2R.app"), true),
            Access::No
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_without_write_permission_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new("access-mode");
        let folder = fixture.dir.join("locked");
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Permissions do not stop root (a container).
        if std::fs::write(folder.join("root"), "").is_err() {
            let target = folder.join("SECS 2R.app");
            assert_eq!(replace_access(&target, true), Access::NeedsPassword);
            assert_eq!(replace_access(&target, false), Access::No);
        }
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn updater_config_requires_signed_version() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["plugins"]["updater"]["requireSignedVersion"], true);
        let updater: tauri_plugin_updater::Config =
            serde_json::from_value(config["plugins"]["updater"].clone()).unwrap();
        assert!(updater.require_signed_version);
        assert_eq!(updater.endpoints.len(), 2);
        assert_eq!(
            config["plugins"]["updater"]["windows"]["installMode"],
            "quiet"
        );
        assert_eq!(config["bundle"]["createUpdaterArtifacts"], true);
    }

    #[test]
    fn update_endpoint_override_preserves_nonempty_address() {
        assert_eq!(endpoint_override(None), None);
        assert_eq!(endpoint_override(Some("")), None);
        assert_eq!(
            endpoint_override(Some("http://127.0.0.1:1234/latest.json")),
            Some("http://127.0.0.1:1234/latest.json")
        );
    }

    #[derive(Clone, Copy)]
    enum RecordedPhase {
        Off,
        Idle,
        Checking,
        UpToDate,
        Available,
        Downloading,
        Ready,
        Installing,
        Portable,
        Failed,
    }

    impl RecordedPhase {
        const ALL: [Self; 10] = [
            Self::Off,
            Self::Idle,
            Self::Checking,
            Self::UpToDate,
            Self::Available,
            Self::Downloading,
            Self::Ready,
            Self::Installing,
            Self::Portable,
            Self::Failed,
        ];
    }

    fn machine_check(machine: &mut secs_service::update_machine::UpdateMachine) -> u64 {
        let commands = machine
            .step(secs_service::update_machine::UpdateEvent::Tick)
            .unwrap();
        match commands.as_slice() {
            [secs_service::update_machine::UpdateCommand::Check { generation }] => *generation,
            other => panic!("expected check command, got {other:?}"),
        }
    }

    fn recorded_machine(phase: RecordedPhase) -> secs_service::update_machine::UpdateMachine {
        use secs_service::update_machine::{
            FoundRelease, UpdateEvent, UpdateFailure, UpdateMachine,
        };

        let portable = matches!(phase, RecordedPhase::Portable);
        let policy = match phase {
            RecordedPhase::Off => UpdatePolicy::Off,
            RecordedPhase::Idle
            | RecordedPhase::Checking
            | RecordedPhase::UpToDate
            | RecordedPhase::Available => UpdatePolicy::Notify,
            _ => UpdatePolicy::Auto,
        };
        let mut machine = UpdateMachine::new("1.0.0", portable, UpdateInstall::OnExit);
        machine
            .step(UpdateEvent::Start {
                policy,
                notice: None,
            })
            .unwrap();
        if matches!(phase, RecordedPhase::Off | RecordedPhase::Idle) {
            return machine;
        }
        let generation = machine_check(&mut machine);
        if matches!(phase, RecordedPhase::Checking) {
            return machine;
        }
        let result = match phase {
            RecordedPhase::UpToDate => Ok(None),
            RecordedPhase::Failed => Err(UpdateFailure {
                reason: "Could not check for updates",
                cause: "recorded failure".into(),
            }),
            _ => Ok(Some(FoundRelease {
                version: "1.2.3".into(),
                notes: "Changes".into(),
                previous: Some("1.1.0".into()),
            })),
        };
        let commands = machine
            .step(UpdateEvent::CheckResult { generation, result })
            .unwrap();
        if matches!(phase, RecordedPhase::Downloading) {
            return machine;
        }
        if matches!(
            phase,
            RecordedPhase::Available
                | RecordedPhase::Portable
                | RecordedPhase::UpToDate
                | RecordedPhase::Failed
        ) {
            return machine;
        }
        let generation = match commands.as_slice() {
            [secs_service::update_machine::UpdateCommand::Download { generation, .. }] => {
                *generation
            }
            other => panic!("expected download command, got {other:?}"),
        };
        machine
            .step(UpdateEvent::DownloadResult {
                generation,
                result: Ok(()),
            })
            .unwrap();
        if matches!(phase, RecordedPhase::Installing) {
            machine.step(UpdateEvent::Restart).unwrap();
        }
        machine
    }

    fn phase_kind(machine: &secs_service::update_machine::UpdateMachine) -> serde_json::Value {
        serde_json::to_value(&machine.status().phase).unwrap()["kind"].clone()
    }

    fn transition_entry(
        method: &str,
        input: RecordedPhase,
        policy: UpdatePolicy,
        event: secs_service::update_machine::UpdateEvent,
    ) -> serde_json::Value {
        let mut machine = recorded_machine(input);
        let input_kind = phase_kind(&machine);
        let result = machine.step(event);
        let params = serde_json::json!({
            "method": method,
            "policy": policy,
            "phase": input_kind,
        });
        let data = match result {
            Ok(_) => serde_json::json!({
                "policy": machine.status().policy,
                "phase": phase_kind(&machine),
            }),
            Err(error) => serde_json::json!({
                "error": { "code": error.code, "detail": error.detail }
            }),
        };
        serde_json::json!({ "params": params, "data": data })
    }

    fn update_transition_records() -> Vec<serde_json::Value> {
        use secs_service::update_machine::UpdateEvent;

        let mut entries = Vec::new();
        for phase in RecordedPhase::ALL {
            for policy in [UpdatePolicy::Auto, UpdatePolicy::Notify, UpdatePolicy::Off] {
                entries.push(transition_entry(
                    "app_settings_set",
                    phase,
                    policy,
                    UpdateEvent::SetPolicy(policy),
                ));
            }
            let policy = recorded_machine(phase).status().policy;
            for (method, event) in [
                ("update_check", UpdateEvent::Check),
                ("update_download", UpdateEvent::Download),
                ("update_restart", UpdateEvent::Restart),
                ("update_notice_dismiss", UpdateEvent::DismissNotice),
            ] {
                entries.push(transition_entry(method, phase, policy, event));
            }
        }
        entries
    }

    #[test]
    fn update_transitions_match_the_recorded_table() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("ui/src/ipc/recorded/update_transitions.json");
        let actual = serde_json::Value::Array(update_transition_records());
        if std::env::var("SECS_RECORD").as_deref() == Ok("1") {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, serde_json::to_string_pretty(&actual).unwrap() + "\n").unwrap();
            return;
        }
        let expected = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        assert_eq!(
            expected.as_ref(),
            Some(&actual),
            "{} differs from the updater state machine; run SECS_RECORD=1 cargo test -p secs2r update_transitions_match_the_recorded_table",
            path.display()
        );
    }
}
