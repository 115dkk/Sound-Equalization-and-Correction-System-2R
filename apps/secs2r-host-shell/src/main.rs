#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Tray shell for ADR 0018's managed host service.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, Instant};

use secs_sys::host::MAIN_APP_NAMES;
use secs_types::ipc::{
    ErrorCode, HostLogLine, HostRequest, HostResponse, HostStatus, IpcError, PendingUpdate,
    ServiceState, UpdatePolicy,
};
use secs_types::rules::HostLogEvent;
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Runtime, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_updater::UpdaterExt;

const SHELL_HIDDEN_ARGUMENT: &str = "--hidden";
const PORTABLE_MARKER: &str = "portable";
const SETTINGS_FILE: &str = "settings.json";
const PENDING_UPDATE_FILE: &str = "update.json";
const APP_CONFIG_DIRECTORY: &str = "io.github.115dkk.secs2r";
const TRAY_ID: &str = "main";
/// Tells the page why the tray's own command did not open SECS 2R.
const TRAY_OPEN_ERROR: &str = "tray-open-error";
const FIRST_UPDATE_CHECK: Duration = Duration::from_secs(60);
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// The app's own limits. Without one, a server that accepts the connection and
/// never answers would end the scheduler for as long as the shell runs.
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const UPDATE_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// No longer than [`FIRST_UPDATE_CHECK`], so the scheduler's first round is the
/// second try of a service that did not answer when the shell started.
const FIRST_OFFER_RETRY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize, PartialEq)]
struct HostStatusReply {
    service: ServiceState,
    host: Option<HostStatus>,
}

/// The request that an older service take this shell's version.
#[derive(Debug, PartialEq, Eq)]
enum UpdateOffer {
    /// Not accepted yet. A failed try waits, and waits longer each time.
    Open {
        not_before: Option<Instant>,
        wait: Duration,
    },
    /// Accepted, or the service already is this version.
    Settled,
}

impl UpdateOffer {
    /// Whether to ask at `now`. The next try is set before this one is sent,
    /// so another status read meanwhile does not ask too.
    fn begin(&mut self, now: Instant) -> bool {
        let Self::Open { not_before, wait } = self else {
            return false;
        };
        if not_before.is_some_and(|at| now < at) {
            return false;
        }
        *not_before = Some(now + *wait);
        *wait = (*wait * 2).min(UPDATE_CHECK_INTERVAL);
        true
    }
}

trait HostPlatform: Send + Sync + 'static {
    fn set_shell_autostart(&self, executable: Option<&Path>) -> Result<(), IpcError>;
    fn spawn_detached(&self, executable: &Path, args: &[&str]) -> Result<(), IpcError>;
    /// `None` when the processes could not be listed.
    fn main_app_running(&self) -> Option<bool>;
}

#[derive(Debug)]
struct NativeHost;

impl HostPlatform for NativeHost {
    fn set_shell_autostart(&self, executable: Option<&Path>) -> Result<(), IpcError> {
        secs_sys::host::set_shell_autostart(executable)
    }

    fn spawn_detached(&self, executable: &Path, args: &[&str]) -> Result<(), IpcError> {
        secs_sys::host::spawn_detached(executable, args)
    }

    fn main_app_running(&self) -> Option<bool> {
        secs_sys::host::process_running_in_current_session(&MAIN_APP_NAMES).ok()
    }
}

#[derive(Debug)]
struct HostShell<P> {
    platform: P,
    managed: secs_sys::embed::OsManagedHost,
    executable: PathBuf,
    package_info: tauri::PackageInfo,
    update_offer: Mutex<UpdateOffer>,
    local_logs: Mutex<Vec<HostLogLine>>,
}

impl<P: HostPlatform> HostShell<P> {
    fn new(platform: P, managed: secs_sys::embed::OsManagedHost, executable: PathBuf) -> Self {
        Self {
            platform,
            managed,
            executable,
            package_info: tauri::PackageInfo {
                name: "SECS 2R Host".into(),
                version: env!("CARGO_PKG_VERSION")
                    .parse()
                    .expect("Cargo package version must be semver"),
                authors: env!("CARGO_PKG_AUTHORS"),
                description: env!("CARGO_PKG_DESCRIPTION"),
                crate_name: env!("CARGO_PKG_NAME"),
            },
            update_offer: Mutex::new(UpdateOffer::Open {
                not_before: None,
                wait: FIRST_OFFER_RETRY,
            }),
            local_logs: Mutex::new(Vec::new()),
        }
    }

    fn install_directory(&self) -> Result<&Path, IpcError> {
        self.executable.parent().ok_or_else(|| {
            IpcError::new(
                ErrorCode::ApplyFailed,
                "host-shell executable has no install directory",
            )
        })
    }

    fn status(&self) -> Result<HostStatusReply, IpcError> {
        self.status_at(Instant::now())
    }

    fn status_at(&self, now: Instant) -> Result<HostStatusReply, IpcError> {
        let service = self.managed.service_state();
        let response =
            (service == ServiceState::Running).then(|| self.managed.call(&HostRequest::Status));
        let reply = compose_status(service, response)?;
        if let Some(host) = &reply.host {
            self.offer_host_update(host, now);
        }
        Ok(reply)
    }

    fn offer_host_update(&self, host: &HostStatus, now: Instant) {
        if !version_is_older(&host.version, &self.package_info) {
            return;
        }
        let offered = self.package_info.version.to_string();
        if !self.lock_offer().begin(now) {
            return;
        }
        let response = self.install_directory().and_then(|directory| {
            self.managed.call(&HostRequest::UpdateSelf {
                from_dir: directory.to_string_lossy().into_owned(),
            })
        });
        let settled = match &response {
            Ok(HostResponse::Ok) => true,
            Ok(HostResponse::Error(error)) => {
                error.params.get("reason").map(String::as_str) == Some("not_newer")
            }
            _ => false,
        };
        if settled {
            *self.lock_offer() = UpdateOffer::Settled;
        }
        let (result, detail) = match response {
            Ok(HostResponse::Ok) => ("ok", String::new()),
            Ok(HostResponse::Error(error)) | Err(error) => ("error", error.detail),
            Ok(other) => (
                "error",
                unexpected_response("host self-update", &other).detail,
            ),
        };
        let line = HostLogLine::new(
            secs_sys::clock::utc_rfc3339_now(),
            HostLogEvent::UpdateSelfAnswer,
            [
                ("version".into(), offered.to_owned()),
                ("result".into(), result.into()),
                ("detail".into(), detail),
            ]
            .into_iter()
            .filter(|(_, value)| !value.is_empty()),
        );
        self.log_locally(line);
    }

    fn lock_offer(&self) -> std::sync::MutexGuard<'_, UpdateOffer> {
        self.update_offer
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// The latest lines: the service's while it answers (`service`), and
    /// always the shell's own. A failed update of SECS 2R shows nowhere else,
    /// so it does not wait for a service (audit #266 TD-378).
    fn log(&self, lines: u32, service: bool) -> Result<Vec<HostLogLine>, IpcError> {
        let lines = clamp_log_lines(lines);
        let mut host_lines = if service {
            match self.managed.call(&HostRequest::Log { lines })? {
                HostResponse::Log(lines) => lines,
                HostResponse::Error(error) => return Err(error),
                response => return Err(unexpected_response("host log", &response)),
            }
        } else {
            Vec::new()
        };
        host_lines.extend(
            self.local_logs
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .iter()
                .cloned(),
        );
        // The service and the shell write the same UTC form, whose text sorts
        // by time.
        host_lines.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
        let keep = lines as usize;
        if host_lines.len() > keep {
            host_lines.drain(..host_lines.len() - keep);
        }
        Ok(host_lines)
    }

    /// Keeps a failed update of SECS 2R for the window's log.
    fn app_update_failed(&self, detail: String) {
        self.log_locally(HostLogLine::new(
            secs_sys::clock::utc_rfc3339_now(),
            HostLogEvent::AppUpdateFailed,
            [("detail".to_owned(), detail)],
        ));
    }

    fn log_locally(&self, line: HostLogLine) {
        self.local_logs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(line);
    }

    fn install(&self) -> Result<(), IpcError> {
        self.managed.install()?;
        self.platform.set_shell_autostart(Some(&self.executable))
    }

    fn uninstall(&self) -> Result<(), IpcError> {
        self.managed.uninstall()?;
        self.platform.set_shell_autostart(None)
    }

    fn stop_managing(&self) -> Result<(), IpcError> {
        match self.managed.call(&HostRequest::StopManaging)? {
            HostResponse::Ok => Ok(()),
            HostResponse::Error(error) => Err(error),
            response => Err(unexpected_response("stop managing", &response)),
        }
    }

    fn open_app(&self) -> Result<(), IpcError> {
        // Two copies overwrite each other's settings.
        if self.platform.main_app_running() == Some(true) {
            return Err(
                IpcError::new(ErrorCode::ApplyFailed, "SECS 2R is already open")
                    .with_param("reason", "already_running"),
            );
        }
        let directory = self.install_directory()?;
        let names = std::fs::read_dir(directory)
            .map_err(|error| {
                IpcError::new(
                    ErrorCode::ApplyFailed,
                    format!("read {}: {error}", directory.display()),
                )
            })?
            .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
            .collect::<Vec<_>>();
        let name = pick_main_app_name(&names).ok_or_else(|| {
            IpcError::new(
                ErrorCode::ApplyFailed,
                format!("SECS 2R executable is missing from {}", directory.display()),
            )
        })?;
        self.platform.spawn_detached(&directory.join(name), &[])
    }
}

fn compose_status(
    service: ServiceState,
    response: Option<Result<HostResponse, IpcError>>,
) -> Result<HostStatusReply, IpcError> {
    if service != ServiceState::Running {
        return Ok(HostStatusReply {
            service,
            host: None,
        });
    }
    match response {
        Some(Ok(HostResponse::Status(host))) => Ok(HostStatusReply {
            service,
            host: Some(*host),
        }),
        Some(Err(_)) => Ok(HostStatusReply {
            service: ServiceState::Unreachable,
            host: None,
        }),
        Some(Ok(HostResponse::Error(error))) => Err(error),
        Some(Ok(response)) => Err(unexpected_response("host status", &response)),
        None => Err(IpcError::new(
            ErrorCode::Internal,
            "running host status has no pipe response",
        )),
    }
}

fn unexpected_response(operation: &str, response: &HostResponse) -> IpcError {
    let response = serde_json::to_string(response).unwrap_or_else(|_| format!("{response:?}"));
    IpcError::new(
        ErrorCode::ApplyFailed,
        format!("unexpected {operation} response: {response}"),
    )
}

#[must_use]
fn clamp_log_lines(lines: u32) -> u32 {
    lines.clamp(1, 200)
}

#[must_use]
fn pick_main_app_name(names: &[OsString]) -> Option<&'static str> {
    MAIN_APP_NAMES
        .into_iter()
        .find(|candidate| names.iter().any(|name| name == OsStr::new(candidate)))
}

#[must_use]
fn started_hidden(args: &[OsString]) -> bool {
    args.iter()
        .any(|argument| argument == OsStr::new(SHELL_HIDDEN_ARGUMENT))
}

fn parse_like<T: std::str::FromStr>(value: &str, _example: &T) -> Option<T> {
    value.parse().ok()
}

fn version_is_older(installed: &str, offered: &tauri::PackageInfo) -> bool {
    parse_like(installed, &offered.version)
        .is_some_and(|installed| installed.cmp_precedence(&offered.version).is_lt())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellUpdateSkip {
    Portable,
    MainAppRunning,
    Policy,
}

fn shell_update_skip(
    portable: bool,
    main_app_running: bool,
    policy: UpdatePolicy,
) -> Option<ShellUpdateSkip> {
    if portable {
        Some(ShellUpdateSkip::Portable)
    } else if main_app_running {
        Some(ShellUpdateSkip::MainAppRunning)
    } else if policy != UpdatePolicy::Auto {
        Some(ShellUpdateSkip::Policy)
    } else {
        None
    }
}

fn read_update_policy(path: &Path) -> UpdatePolicy {
    let Ok(bytes) = std::fs::read(path) else {
        return UpdatePolicy::Auto;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return UpdatePolicy::Auto;
    };
    match value["settings"]["updates"].as_str() {
        Some("notify") => UpdatePolicy::Notify,
        Some("off") => UpdatePolicy::Off,
        _ => UpdatePolicy::Auto,
    }
}

fn pending_update(
    from: &str,
    to: &str,
    notes: Option<&str>,
    raw_json: &serde_json::Value,
) -> PendingUpdate {
    PendingUpdate {
        from: from.to_owned(),
        to: to.to_owned(),
        notes: notes.unwrap_or_default().to_owned(),
        previous: raw_json["previous"].as_str().map(str::to_owned),
    }
}

fn endpoint_override() -> Option<String> {
    std::env::var("SECS2R_UPDATE_ENDPOINT")
        .ok()
        .filter(|endpoint| !endpoint.trim().is_empty())
}

type Progress = Box<dyn FnMut(usize, Option<u64>) + Send>;

/// Runs one download, and gives it up once its progress passes the app's own
/// size limit (ADR 0058). The updater cannot be stopped from its progress
/// callback, so the download is dropped.
async fn download_within_limit<F>(download: impl FnOnce(Progress) -> F) -> Result<Vec<u8>, String>
where
    F: Future<Output = Result<Vec<u8>, String>>,
{
    let refused = Arc::new(AtomicBool::new(false));
    let refuse = refused.clone();
    let mut received = 0_u64;
    let mut download = std::pin::pin!(download(Box::new(move |chunk, total| {
        received = received.saturating_add(chunk as u64);
        if secs_sys::embed::exceeds_download_limit(received, total) {
            refuse.store(true, Ordering::Relaxed);
        }
    })));
    std::future::poll_fn(|context| {
        let result = download.as_mut().poll(context);
        if refused.load(Ordering::Relaxed) {
            return Poll::Ready(Err("the update is larger than allowed".to_owned()));
        }
        result
    })
    .await
}

async fn check_and_install_app_update(app: &AppHandle) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let install_directory = executable
        .parent()
        .ok_or_else(|| "host-shell executable has no install directory".to_owned())?;
    let app_config = app
        .path()
        .config_dir()
        .map_err(|error| error.to_string())?
        .join(APP_CONFIG_DIRECTORY);
    let policy = read_update_policy(&app_config.join(SETTINGS_FILE));
    let shell = app.state::<Arc<HostShell<NativeHost>>>();
    if shell_update_skip(
        install_directory.join(PORTABLE_MARKER).is_file(),
        shell.platform.main_app_running() != Some(false),
        policy,
    )
    .is_some()
    {
        return Ok(());
    }

    let shell_app = app.clone();
    let mut builder = app
        .updater_builder()
        .restart_after_install(false)
        // On Windows this runs before the installer is started, which can
        // still fail. The plugin's own hook removes the tray icon and hides
        // the window for good, and a shell without them cannot be reached
        // (audit #266 TD-378). The icon still has to go before the process
        // ends, or Windows keeps drawing it beside the new shell's.
        .on_before_exit(move || show_tray(&shell_app, false))
        .timeout(UPDATE_CHECK_TIMEOUT);
    if let Some(endpoint) = endpoint_override() {
        let endpoint = endpoint
            .parse()
            .map_err(|error| format!("update endpoint: {error}"))?;
        builder = builder
            .endpoints(vec![endpoint])
            .map_err(|error| error.to_string())?;
    }
    let updater = builder.build().map_err(|error| error.to_string())?;
    let Some(mut update) = updater.check().await.map_err(|error| error.to_string())? else {
        return Ok(());
    };
    update.timeout = Some(UPDATE_DOWNLOAD_TIMEOUT);
    let bytes = download_within_limit(|progress| async {
        update
            .download(progress, || {})
            .await
            .map_err(|error| error.to_string())
    })
    .await?;
    let pending = pending_update(
        env!("CARGO_PKG_VERSION"),
        &update.version,
        update.body.as_deref(),
        &update.raw_json,
    );
    let encoded = serde_json::to_vec_pretty(&pending).map_err(|error| error.to_string())?;
    install_while_idle(
        &app_config,
        || shell.platform.main_app_running(),
        &encoded,
        || {
            #[cfg(windows)]
            {
                update.verify(&bytes).map_err(|error| error.to_string())?;
                show_tray(app, false);
                secs_sys::host::launch_verified_update(&app_config, &bytes, false).map_err(
                    |error| {
                        show_tray(app, true);
                        error.to_string()
                    },
                )
            }
            #[cfg(not(windows))]
            update
                .restart_after_install(false)
                .install(&bytes)
                .map_err(|error| {
                    show_tray(app, true);
                    error.to_string()
                })
        },
    )
}

fn install_while_idle(
    config: &Path,
    running: impl Fn() -> Option<bool>,
    pending: &[u8],
    install: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let _install = match secs_sys::host::begin_update_install(config) {
        Ok(guard) => guard,
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
        Err(error) => return Err(format!("could not lock app startup: {error}")),
    };
    if running() != Some(false) {
        return Ok(());
    }
    secs_types::fs::write_atomic_bytes(&config.join(PENDING_UPDATE_FILE), pending)
        .map_err(|error| error.to_string())?;
    if running() != Some(false) {
        return Ok(());
    }
    install()
}

fn show_tray(app: &AppHandle, visible: bool) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_visible(visible);
    }
}

fn start_update_scheduler(app: AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_UPDATE_CHECK);
        loop {
            // A hidden shell reads the status nowhere else, and only a status
            // read offers the service its update (audit #266 TD-385).
            let _ = app.state::<Arc<HostShell<NativeHost>>>().status();
            if let Err(error) = tauri::async_runtime::block_on(check_and_install_app_update(&app)) {
                app.state::<Arc<HostShell<NativeHost>>>()
                    .app_update_failed(error);
            }
            std::thread::sleep(UPDATE_CHECK_INTERVAL);
        }
    });
}

async fn run_blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, IpcError> + Send + 'static,
) -> Result<T, IpcError> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| IpcError::new(ErrorCode::Internal, error.to_string()))?
}

#[tauri::command]
async fn host_status(
    shell: State<'_, Arc<HostShell<NativeHost>>>,
) -> Result<HostStatusReply, IpcError> {
    let shell = Arc::clone(shell.inner());
    run_blocking(move || shell.status()).await
}

#[tauri::command]
async fn host_log(
    lines: u32,
    service: bool,
    shell: State<'_, Arc<HostShell<NativeHost>>>,
) -> Result<Vec<HostLogLine>, IpcError> {
    let shell = Arc::clone(shell.inner());
    run_blocking(move || shell.log(lines, service)).await
}

#[tauri::command]
async fn host_install(shell: State<'_, Arc<HostShell<NativeHost>>>) -> Result<(), IpcError> {
    let shell = Arc::clone(shell.inner());
    run_blocking(move || shell.install()).await
}

#[tauri::command]
async fn host_uninstall(shell: State<'_, Arc<HostShell<NativeHost>>>) -> Result<(), IpcError> {
    let shell = Arc::clone(shell.inner());
    run_blocking(move || shell.uninstall()).await
}

#[tauri::command]
async fn host_stop_managing(shell: State<'_, Arc<HostShell<NativeHost>>>) -> Result<(), IpcError> {
    let shell = Arc::clone(shell.inner());
    run_blocking(move || shell.stop_managing()).await
}

#[tauri::command]
async fn open_app(shell: State<'_, Arc<HostShell<NativeHost>>>) -> Result<(), IpcError> {
    let shell = Arc::clone(shell.inner());
    run_blocking(move || shell.open_app()).await
}

struct TrayMenu {
    open: MenuItem<tauri::Wry>,
    open_app: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

#[tauri::command(rename_all = "snake_case")]
async fn tray_labels(
    open: String,
    open_app: String,
    quit: String,
    menu: State<'_, TrayMenu>,
) -> Result<(), IpcError> {
    let open_item = menu.open.clone();
    let open_app_item = menu.open_app.clone();
    let quit_item = menu.quit.clone();
    run_blocking(move || {
        open_item
            .set_text(open)
            .and_then(|()| open_app_item.set_text(open_app))
            .and_then(|()| quit_item.set_text(quit))
            .map_err(|error| {
                IpcError::new(
                    ErrorCode::Internal,
                    format!("set host-shell tray labels: {error}"),
                )
            })
    })
    .await
}

fn show_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn main() {
    let hidden = started_hidden(&std::env::args_os().skip(1).collect::<Vec<_>>());
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
        }))
        .setup(move |app| {
            let executable = std::env::current_exe()?;
            let managed = secs_sys::embed::OsManagedHost::new(
                secs_sys::embed::host_executable(&executable),
                None,
            );
            let shell = Arc::new(HostShell::new(NativeHost, managed, executable));
            let _ = shell.status();
            app.manage(shell);
            start_update_scheduler(app.handle().clone());

            let window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("host.html".into()))
                    .title("SECS 2R Host")
                    .inner_size(420.0, 560.0)
                    .min_inner_size(420.0, 560.0)
                    .center()
                    .visible(false)
                    .build()?;

            let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
            let open_app = MenuItem::with_id(app, "open_app", "Open SECS 2R", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &open_app, &quit])?;
            let mut tray = TrayIconBuilder::with_id(TRAY_ID)
                .tooltip("SECS 2R Host")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main(app),
                    "open_app" => {
                        let shell = app.state::<Arc<HostShell<NativeHost>>>();
                        if let Err(error) = shell.open_app() {
                            // The tray has no text of its own; the page has.
                            show_main(app);
                            let _ = app.emit_to("main", TRAY_OPEN_ERROR, error);
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    ) {
                        show_main(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            app.manage(TrayMenu {
                open,
                open_app,
                quit,
            });

            if !hidden {
                window.show()?;
                window.set_focus()?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main"
                && let tauri::WindowEvent::CloseRequested { api, .. } = event
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            host_status,
            host_log,
            host_install,
            host_uninstall,
            host_stop_managing,
            open_app,
            tray_labels
        ])
        .run(tauri::generate_context!())
        .unwrap_or_else(|error| {
            eprintln!("SECS 2R Host could not start: {error}");
            std::process::exit(1);
        });
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    use secs_types::ipc::{HOST_PROTOCOL, HostManaged, IncludeState, ManagedProcess};

    use super::*;

    #[derive(Debug, Clone)]
    struct FakeHost {
        service: ServiceState,
        responses: Arc<Mutex<VecDeque<Result<HostResponse, IpcError>>>>,
        actions: Arc<Mutex<Vec<String>>>,
        main_running: bool,
    }

    impl FakeHost {
        fn new(service: ServiceState, responses: Vec<Result<HostResponse, IpcError>>) -> Self {
            Self {
                service,
                responses: Arc::new(Mutex::new(responses.into())),
                actions: Arc::new(Mutex::new(Vec::new())),
                main_running: false,
            }
        }

        fn actions(&self) -> Vec<String> {
            self.actions.lock().unwrap().clone()
        }

        fn set_autostart(&self, executable: Option<&Path>) {
            self.actions.lock().unwrap().push(match executable {
                Some(path) => format!("autostart:{}", path.display()),
                None => "autostart:off".into(),
            });
        }

        fn spawn(&self, executable: &Path, args: &[&str]) {
            self.actions.lock().unwrap().push(format!(
                "spawn:{}:{}",
                executable.display(),
                args.join(" ")
            ));
        }
    }

    impl secs_sys::embed::HostCommands for FakeHost {
        fn service_state(&self) -> ServiceState {
            self.service
        }

        fn pipe_call(&self, request: &HostRequest) -> Result<HostResponse, IpcError> {
            self.actions.lock().unwrap().push(format!("{request:?}"));
            self.responses.lock().unwrap().pop_front().unwrap()
        }

        fn install_service(&self, executable: &Path) -> Result<(), IpcError> {
            self.actions
                .lock()
                .unwrap()
                .push(format!("install:{}", executable.display()));
            Ok(())
        }

        fn uninstall_service(&self, executable: &Path) -> Result<(), IpcError> {
            self.actions
                .lock()
                .unwrap()
                .push(format!("uninstall:{}", executable.display()));
            Ok(())
        }

        fn set_shell_autostart(&self, executable: Option<&Path>) -> Result<(), IpcError> {
            self.set_autostart(executable);
            Ok(())
        }

        fn spawn_detached(&self, executable: &Path, args: &[&str]) -> Result<(), IpcError> {
            self.spawn(executable, args);
            Ok(())
        }
    }

    impl HostPlatform for FakeHost {
        fn set_shell_autostart(&self, executable: Option<&Path>) -> Result<(), IpcError> {
            self.set_autostart(executable);
            Ok(())
        }

        fn spawn_detached(&self, executable: &Path, args: &[&str]) -> Result<(), IpcError> {
            self.spawn(executable, args);
            Ok(())
        }

        fn main_app_running(&self) -> Option<bool> {
            Some(self.main_running)
        }
    }

    fn host_shell(fake: FakeHost, executable: PathBuf) -> HostShell<FakeHost> {
        let managed = secs_sys::embed::OsManagedHost::with_commands(
            secs_sys::embed::host_executable(&executable),
            None,
            Arc::new(fake.clone()),
        );
        HostShell::new(fake, managed, executable)
    }

    fn host_status_value() -> HostStatus {
        HostStatus {
            version: "1".into(),
            protocol: HOST_PROTOCOL,
            managed: HostManaged::default(),
            camilla: ManagedProcess::default(),
            eqapo_include: IncludeState::Absent,
            last_repair: None,
            eqapo_error: None,
        }
    }

    #[test]
    fn open_app_does_not_start_a_second_copy() {
        let root = std::env::temp_dir().join(format!("secs2r-shell-open-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(MAIN_APP_NAMES[0]), b"").unwrap();
        let mut fake = FakeHost::new(ServiceState::Running, vec![]);
        let executable = root.join("secs2r-host-shell.exe");
        host_shell(fake.clone(), executable.clone())
            .open_app()
            .unwrap();
        assert_eq!(fake.actions().len(), 1);
        fake.main_running = true;
        let result = host_shell(fake.clone(), executable).open_app();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(fake.actions().len(), 1, "spawned a second copy");
        assert_eq!(result.unwrap_err().params["reason"], "already_running");
    }

    #[test]
    fn shell_update_skip_rules_require_installed_idle_auto_mode() {
        assert_eq!(
            shell_update_skip(true, false, UpdatePolicy::Auto),
            Some(ShellUpdateSkip::Portable)
        );
        assert_eq!(
            shell_update_skip(false, true, UpdatePolicy::Auto),
            Some(ShellUpdateSkip::MainAppRunning)
        );
        assert_eq!(
            shell_update_skip(false, false, UpdatePolicy::Notify),
            Some(ShellUpdateSkip::Policy)
        );
        assert_eq!(
            shell_update_skip(false, false, UpdatePolicy::Off),
            Some(ShellUpdateSkip::Policy)
        );
        assert_eq!(shell_update_skip(false, false, UpdatePolicy::Auto), None);
    }

    #[test]
    fn shell_rechecks_after_saving_and_holds_the_gate_through_install() {
        let config = std::env::temp_dir().join(format!("secs-shell-gate-{}", std::process::id()));
        let pending = config.join(PENDING_UPDATE_FILE);
        let starting = secs_sys::host::begin_app_start(&config).unwrap();
        install_while_idle(
            &config,
            || Some(false),
            b"one",
            || panic!("startup in progress"),
        )
        .unwrap();
        assert!(!pending.exists());
        drop(starting);
        install_while_idle(
            &config,
            || Some(pending.exists()),
            b"two",
            || panic!("late copy"),
        )
        .unwrap();
        assert_eq!(std::fs::read(&pending).unwrap(), b"two");
        let mut installed = false;
        install_while_idle(
            &config,
            || Some(false),
            b"three",
            || {
                assert!(secs_sys::host::begin_app_start(&config).is_err());
                installed = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(installed);
        std::fs::remove_dir_all(config).unwrap();
    }

    #[test]
    fn policy_reader_defaults_missing_and_unreadable_and_reads_each_policy() {
        let root = std::env::temp_dir().join(format!(
            "secs2r-host-shell-policy-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join(SETTINGS_FILE);
        assert_eq!(read_update_policy(&path), UpdatePolicy::Auto);
        std::fs::create_dir(&path).unwrap();
        assert_eq!(read_update_policy(&path), UpdatePolicy::Auto);
        std::fs::remove_dir(&path).unwrap();
        for (name, expected) in [
            ("auto", UpdatePolicy::Auto),
            ("notify", UpdatePolicy::Notify),
            ("off", UpdatePolicy::Off),
        ] {
            std::fs::write(
                &path,
                format!(r#"{{"version":1,"settings":{{"updates":"{name}"}}}}"#),
            )
            .unwrap();
            assert_eq!(read_update_policy(&path), expected);
        }
        std::fs::write(&path, b"not json").unwrap();
        assert_eq!(read_update_policy(&path), UpdatePolicy::Auto);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn semantic_versions_compare_release_and_prerelease_order() {
        let offered = |version: &str| tauri::PackageInfo {
            name: "test".into(),
            version: version.parse().unwrap(),
            authors: "",
            description: "",
            crate_name: "test",
        };
        assert!(version_is_older("0.35.0", &offered("0.35.1")));
        assert!(version_is_older("1.0.0-alpha.1", &offered("1.0.0-alpha.2")));
        assert!(version_is_older("1.0.0-rc.1", &offered("1.0.0")));
        assert!(!version_is_older("1.0.0", &offered("1.0.0-rc.1")));
        assert!(!version_is_older("1.0", &offered("1.0.1")));
        assert!(!version_is_older("1.0.0", &offered("1.0.0+build.2")));
    }

    #[test]
    fn service_update_is_offered_once_for_the_shell_version() {
        let mut old = host_status_value();
        old.version = "0.35.0".into();
        let fake = FakeHost::new(
            ServiceState::Running,
            vec![
                Ok(HostResponse::Status(Box::new(old.clone()))),
                Ok(HostResponse::Ok),
                Ok(HostResponse::Status(Box::new(old))),
            ],
        );
        let shell = host_shell(fake, PathBuf::from("SECS 2R").join("secs2r-host-shell.exe"));

        shell.status().unwrap();
        shell.status().unwrap();

        let actions = shell.platform.actions();
        assert_eq!(
            actions
                .iter()
                .filter(|action| action.starts_with("UpdateSelf"))
                .count(),
            1
        );
        let logs = shell.local_logs.lock().unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].event, "update_self_answer");
        assert_eq!(logs[0].fields.get("result").map(String::as_str), Some("ok"));
    }

    #[test]
    fn a_failed_service_update_is_offered_again_after_a_wait_td385() {
        let mut old = host_status_value();
        old.version = "0.35.0".into();
        let status = || Ok(HostResponse::Status(Box::new(old.clone())));
        let failed = |reason: &str| {
            Ok(HostResponse::Error(
                IpcError::new(ErrorCode::ApplyFailed, "host update I/O failed")
                    .with_param("reason", reason),
            ))
        };
        let fake = FakeHost::new(
            ServiceState::Running,
            vec![
                status(),
                Err(IpcError::new(ErrorCode::ApplyFailed, "pipe busy")),
                status(),
                status(),
                failed("io"),
                status(),
                status(),
                Ok(HostResponse::Ok),
                status(),
            ],
        );
        let shell = host_shell(fake, PathBuf::from("SECS 2R").join("secs2r-host-shell.exe"));
        let offers = || {
            shell
                .platform
                .actions()
                .iter()
                .filter(|action| action.starts_with("UpdateSelf"))
                .count()
        };
        let start = Instant::now();
        let at = |seconds| {
            shell
                .status_at(start + Duration::from_secs(seconds))
                .unwrap()
        };

        at(0);
        at(3);
        assert_eq!(offers(), 1, "a window that polls must not ask every time");
        at(60);
        assert_eq!(offers(), 2);
        at(120);
        assert_eq!(offers(), 2, "the wait grows with each failure");
        at(180);
        assert_eq!(offers(), 3);
        at(100_000);
        assert_eq!(offers(), 3, "accepted once is enough");
    }

    #[test]
    fn a_service_that_is_already_current_is_not_asked_again_td385() {
        let mut old = host_status_value();
        old.version = "0.35.0".into();
        let fake = FakeHost::new(
            ServiceState::Running,
            vec![
                Ok(HostResponse::Status(Box::new(old.clone()))),
                Ok(HostResponse::Error(
                    IpcError::new(ErrorCode::ApplyFailed, "not newer")
                        .with_param("reason", "not_newer"),
                )),
                Ok(HostResponse::Status(Box::new(old))),
            ],
        );
        let shell = host_shell(fake, PathBuf::from("SECS 2R").join("secs2r-host-shell.exe"));
        let start = Instant::now();
        shell.status_at(start).unwrap();
        shell
            .status_at(start + Duration::from_secs(100_000))
            .unwrap();
        assert_eq!(shell.platform.actions().len(), 3);
    }

    /// A server that keeps sending: every poll receives one more chunk.
    async fn endless(mut progress: Progress, chunk: usize) -> Result<Vec<u8>, String> {
        for _ in 0..1_000 {
            progress(chunk, None);
            let mut yielded = false;
            std::future::poll_fn(|context| {
                if std::mem::replace(&mut yielded, true) {
                    return std::task::Poll::Ready(());
                }
                context.waker().wake_by_ref();
                std::task::Poll::Pending
            })
            .await;
        }
        Ok(Vec::new())
    }

    #[test]
    fn a_download_past_the_limit_is_given_up_td378() {
        let chunks = Arc::new(Mutex::new(0));
        let counted = chunks.clone();
        let result = tauri::async_runtime::block_on(download_within_limit(|mut progress| {
            endless(
                Box::new(move |chunk, total| {
                    *counted.lock().unwrap() += 1;
                    progress(chunk, total);
                }),
                200 * 1024 * 1024,
            )
        }));
        let error = result.unwrap_err();
        assert!(error.contains("larger than allowed"), "{error}");
        assert_eq!(
            *chunks.lock().unwrap(),
            3,
            "stops at the chunk that passed it"
        );

        // A size the server announces is enough to refuse it.
        let announced =
            tauri::async_runtime::block_on(download_within_limit(|mut progress| async move {
                progress(1, Some(1024 * 1024 * 1024));
                Ok(vec![0])
            }));
        assert!(announced.is_err());

        let allowed =
            tauri::async_runtime::block_on(download_within_limit(|mut progress| async move {
                progress(3, Some(3));
                Ok(vec![1, 2, 3])
            }));
        assert_eq!(allowed.unwrap(), [1, 2, 3]);
    }

    #[test]
    fn a_failed_app_update_is_in_the_window_log_in_time_order_td378() {
        let host_line = |timestamp: &str| {
            HostLogLine::new(
                timestamp.into(),
                HostLogEvent::StateCorrupt,
                [("detail".to_owned(), "raw".to_owned())],
            )
        };
        let fake = FakeHost::new(
            ServiceState::Running,
            vec![Ok(HostResponse::Log(vec![
                host_line("2020-01-01T00:00:00.5+00:00"),
                host_line("9999-01-01T00:00:00+00:00"),
            ]))],
        );
        let shell = host_shell(fake, PathBuf::from("SECS 2R").join("secs2r-host-shell.exe"));

        shell.app_update_failed("connection timed out".into());

        let lines = shell.log(50, true).unwrap();
        assert_eq!(
            lines
                .iter()
                .map(|line| line.event.as_str())
                .collect::<Vec<_>>(),
            ["state_corrupt", "app_update_failed", "state_corrupt"]
        );
        assert_eq!(
            lines[1].fields.get("detail").map(String::as_str),
            Some("connection timed out")
        );
    }

    #[test]
    fn a_failed_app_update_is_read_without_the_service_td378() {
        let fake = FakeHost::new(ServiceState::Stopped, Vec::new());
        let shell = host_shell(fake, PathBuf::from("SECS 2R").join("secs2r-host-shell.exe"));

        shell.app_update_failed("connection timed out".into());

        let lines = shell.log(50, false).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].event, "app_update_failed");
        assert_eq!(shell.platform.actions(), [""; 0], "nothing asks the pipe");
    }

    /// Tauri expects camelCase keys unless a command says otherwise, and the
    /// page hides a refused call behind the menu's English defaults.
    #[test]
    fn the_tray_menu_takes_the_labels_as_the_page_sends_them() {
        let app = tauri::test::mock_builder()
            .invoke_handler(tauri::generate_handler![tray_labels])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let webview = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
            .build()
            .unwrap();
        let answer = tauri::test::get_ipc_response(
            &webview,
            tauri::webview::InvokeRequest {
                cmd: "tray_labels".into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: webview.url().unwrap(),
                body: serde_json::json!({
                    "open": "창 열기", "open_app": "SECS 2R 열기", "quit": "끝내기"
                })
                .into(),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            },
        );
        // All three labels were read; the test app has no tray menu to put
        // them in.
        let refused = answer.unwrap_err();
        let refused = refused.as_str().unwrap();
        assert!(refused.contains("state not managed"), "{refused}");
    }

    #[test]
    fn pending_update_keeps_notes_and_previous_release() {
        let pending = pending_update(
            "1.0.0",
            "1.2.0",
            Some("notes"),
            &serde_json::json!({ "previous": "1.1.0" }),
        );
        assert_eq!(pending.from, "1.0.0");
        assert_eq!(pending.to, "1.2.0");
        assert_eq!(pending.notes, "notes");
        assert_eq!(pending.previous.as_deref(), Some("1.1.0"));
    }

    #[test]
    fn status_composition_marks_pipe_failures_unreachable() {
        let status = host_status_value();
        assert_eq!(
            compose_status(
                ServiceState::Running,
                Some(Ok(HostResponse::Status(Box::new(status.clone())))),
            )
            .unwrap(),
            HostStatusReply {
                service: ServiceState::Running,
                host: Some(status),
            }
        );
        assert_eq!(
            compose_status(
                ServiceState::Running,
                Some(Err(IpcError::new(ErrorCode::ApplyFailed, "pipe"))),
            )
            .unwrap(),
            HostStatusReply {
                service: ServiceState::Unreachable,
                host: None,
            }
        );
        assert_eq!(
            compose_status(ServiceState::Stopped, None).unwrap(),
            HostStatusReply {
                service: ServiceState::Stopped,
                host: None,
            }
        );
    }

    #[test]
    fn log_line_clamp_stays_between_one_and_two_hundred() {
        assert_eq!(clamp_log_lines(0), 1);
        assert_eq!(clamp_log_lines(50), 50);
        assert_eq!(clamp_log_lines(500), 200);
    }

    #[test]
    fn main_app_selection_prefers_portable_name() {
        let names = [OsString::from("secs2r.exe"), OsString::from("SECS 2R.exe")];
        assert_eq!(pick_main_app_name(&names), Some("SECS 2R.exe"));
        assert_eq!(
            pick_main_app_name(&[OsString::from("secs2r.exe")]),
            Some("secs2r.exe")
        );
        assert_eq!(pick_main_app_name(&[OsString::from("other.exe")]), None);
    }

    #[test]
    fn hidden_argument_is_order_independent() {
        assert!(started_hidden(&[
            OsString::from("anything"),
            OsString::from("--hidden")
        ]));
        assert!(!started_hidden(&[OsString::from("--visible")]));
    }

    #[test]
    fn fake_host_receives_clamped_log_and_install_sequence() {
        let fake = FakeHost::new(
            ServiceState::Running,
            vec![Ok(HostResponse::Log(Vec::new()))],
        );
        // Built from parts: a backslash is no separator off Windows, and the
        // service has no .exe suffix there.
        let folder = PathBuf::from("SECS 2R");
        let shell_path = folder.join("secs2r-host-shell.exe");
        let shell = host_shell(fake, shell_path.clone());
        assert!(shell.log(0, true).unwrap().is_empty());
        shell.install().unwrap();
        assert_eq!(
            shell.platform.actions(),
            [
                "Log { lines: 1 }".to_owned(),
                format!(
                    "install:{}",
                    secs_sys::embed::host_executable(&shell_path).display()
                ),
                format!("autostart:{}", shell_path.display()),
            ]
        );
    }
}
