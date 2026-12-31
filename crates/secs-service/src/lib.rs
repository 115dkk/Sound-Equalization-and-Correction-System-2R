#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
//! The application service of SECS 2R.
//!
//! The service owns the open project, long-running jobs, cached design results,
//! and export assembly. Applications provide platform dependencies and an event
//! sink; they do not implement domain policy.

mod app_settings;
mod apply;
pub use app_settings::SettingsEffect;
mod cache;
mod calibration;
mod clock;
mod compute;
mod curves;
mod deploy;
mod design_export;
pub mod dirac_import;
mod export;
pub mod export_folder;
mod export_plan;
#[cfg(test)]
mod export_plan_tests;
mod export_run;
mod fs;
mod ipc;
mod jobs;
mod management;
pub mod mdat_import;
mod measure;
pub use measure::{
    CancelToken, Device, MeasureError, MeasurementSettings, MockMeasurer, RewMeasurer, Status,
    plan_for, sample, store_devices, to_audio_plan, to_rew_plan,
};
mod measurement;
pub mod measurement_file;
mod measurement_load;
mod mic_calibration;
mod monitor;
mod project_edit;
#[cfg(test)]
mod recorded_answers;
mod results;
mod session;
mod settings_edit;
mod side_mdat;
pub mod update_machine;
mod watch;

use std::borrow::Cow;
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use secs_compute::MemoryProbe;
use secs_types::ipc::{
    ApplyOutcome, BootstrapInfo, CamillaStatus, Envelope, ErrorCode, IncludeState, IpcError,
    JobEvent, LocalApiStatus, Notice, Platform, Request, UpdatePhase, UpdatePolicy, UpdateStatus,
    UpstreamBase,
};

pub use clock::{LocalTime, utc_rfc3339};
use jobs::JobRegistry;
use session::Session;

const UPSTREAM_TOML: &str = include_str!("../UPSTREAM.toml");

/// Product name shown to users.
pub const APP_NAME: &str = "SECS 2R";
/// The `secs-service` library version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(serde::Deserialize)]
struct UpstreamFile {
    upstream: UpstreamBase,
}

/// The upstream release this build follows, parsed once from `UPSTREAM.toml`.
pub fn upstream() -> &'static UpstreamBase {
    static UPSTREAM: OnceLock<UpstreamBase> = OnceLock::new();
    UPSTREAM.get_or_init(|| {
        let file: UpstreamFile =
            toml::from_str(UPSTREAM_TOML).expect("UPSTREAM.toml is checked by the policy gates");
        file.upstream
    })
}

/// Severity of a line the service writes to the embedder's log (TD-151).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Warn,
    Error,
}

/// Receives one line: level, a short static scope, and the text.
pub type LogSink = Arc<dyn Fn(LogLevel, &'static str, &str) + Send + Sync>;

/// Receives pushed job events. Implementations must return quickly.
pub trait EventSink: Send + Sync + Debug {
    /// Pushes one event.
    fn send(&self, event: JobEvent);
}

/// Event sink for callers that deliberately ignore long-job events.
#[derive(Debug, Default)]
pub struct NoEvents;
impl EventSink for NoEvents {
    fn send(&self, _event: JobEvent) {}
}

/// Structured failures from starting the REW process.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RewLaunchError {
    /// No installed REW executable could be found.
    #[error("REW executable was not found: {0}")]
    ExeNotFound(String),
    /// The discovered executable cannot be started on this host.
    #[error("REW cannot be launched: {0}")]
    CannotLaunch(String),
    /// Starting the discovered executable failed unexpectedly.
    #[error("REW launch failed: {0}")]
    LaunchFailed(String),
}

/// Host facilities for dialogs, folder opening, paths, and REW launch.
pub trait Host: Send + Sync + Debug {
    /// Opens a project file picker.
    fn dialog_open_project(&self) -> Result<Option<String>, IpcError> {
        not_implemented("open-project dialog")
    }
    /// Opens a project save picker.
    fn dialog_save_project(&self, _suggested: &str) -> Result<Option<String>, IpcError> {
        not_implemented("save-project dialog")
    }
    /// Opens an mdat file picker.
    fn dialog_pick_mdat(&self) -> Result<Option<String>, IpcError> {
        not_implemented("mdat dialog")
    }
    /// Opens a folder picker.
    fn dialog_pick_folder(&self, _start: Option<&Path>) -> Result<Option<String>, IpcError> {
        not_implemented("folder dialog")
    }
    /// Opens a typed save-file picker.
    fn dialog_save_file(
        &self,
        _kind: secs_types::ipc::SaveFileKind,
        _suggested: &str,
    ) -> Result<Option<String>, IpcError> {
        not_implemented("save-file dialog")
    }
    /// Opens a typed file picker.
    fn dialog_open_file(
        &self,
        _kind: secs_types::ipc::OpenFileKind,
    ) -> Result<Option<String>, IpcError> {
        not_implemented("open-file dialog")
    }
    /// Opens the fixed official CUDA installation guide for this host.
    fn open_gpu_help(&self) -> Result<(), IpcError> {
        not_implemented("GPU installation help")
    }
    /// Opens a release page of this repository in the system browser. The
    /// service builds `url` from a checked version (ADR 0020).
    fn open_release_page(&self, _url: &str) -> Result<(), IpcError> {
        not_implemented("release page")
    }
    /// Reveals a folder in the operating-system file manager.
    fn open_folder(&self, _path: &Path) -> Result<(), IpcError> {
        not_implemented("open folder")
    }
    /// Returns the user's home directory for default export paths.
    fn home_dir(&self) -> Result<std::path::PathBuf, IpcError> {
        not_implemented("home directory")
    }
    /// Starts REW in API mode without a shell. `executable` is the path the
    /// project names (TD-221); without one the host finds the installed REW.
    fn launch_rew(&self, _executable: Option<&Path>) -> Result<(), RewLaunchError> {
        Err(RewLaunchError::CannotLaunch(
            "host REW launch is not implemented".into(),
        ))
    }
    /// Reports the app-owned local API server and token.
    fn local_api_status(&self) -> Result<LocalApiStatus, IpcError> {
        not_implemented("local API status")
    }
    /// Replaces the app-owned local API token.
    fn local_api_regenerate_token(&self) -> Result<LocalApiStatus, IpcError> {
        not_implemented("local API token regeneration")
    }
}

fn not_implemented<T>(operation: &str) -> Result<T, IpcError> {
    Err(IpcError::new(
        ErrorCode::NotImplemented,
        format!("{operation} is not implemented"),
    ))
}
/// Host implementation used by headless callers.
#[derive(Debug, Default)]
pub struct NullHost;
impl Host for NullHost {}

/// A shared, stateful source of UUIDs for mdat measurements.
pub type UuidSource = Arc<Mutex<Box<dyn FnMut() -> Result<u128, secs_export::ExportError> + Send>>>;

/// Application protocol operations supplied by non-published app shells.
pub trait ApplyAdapter: Send + Sync + Debug {
    /// Reads one CamillaDSP instance with the given I/O timeout.
    fn camilla_status(&self, address: &str, timeout: Duration) -> Result<CamillaStatus, IpcError>;
    /// Validates, selects, and reloads one CamillaDSP configuration.
    fn camilla_apply(
        &self,
        address: &str,
        config_path: &Path,
        config_text: &str,
        timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError>;
    /// Applies a configuration and reports the path CamillaDSP previously used.
    ///
    /// Adapters that cannot obtain a trustworthy previous path use the default;
    /// the service then skips retirement for this apply.
    fn camilla_apply_report(
        &self,
        address: &str,
        config_path: &Path,
        config_text: &str,
        timeout: Duration,
    ) -> Result<(ApplyOutcome, Option<String>), IpcError> {
        self.camilla_apply(address, config_path, config_text, timeout)
            .map(|outcome| (outcome, None))
    }
    /// Test seam immediately before the CamillaDSP current marker is written.
    #[doc(hidden)]
    fn before_camilla_marker_write(&self, _path: &Path) -> Result<(), IpcError> {
        Ok(())
    }
    /// Test seam immediately before a staged generation is installed.
    #[doc(hidden)]
    fn before_generation_install(&self, _root: &Path, _stage: &Path) -> Result<(), IpcError> {
        Ok(())
    }
    /// Classifies SECS 2R's managed Equalizer APO lines.
    fn eqapo_include_state(&self, config_text: &str) -> IncludeState;
    /// Adds or repairs SECS 2R's managed Equalizer APO lines.
    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError>;
    /// Removes SECS 2R's managed Equalizer APO lines.
    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError>;
}

/// Managed-host operations supplied by an app at the operating-system boundary.
pub trait ManagedHostAdapter: Send + Sync + Debug {
    fn service_state(&self) -> secs_types::ipc::ServiceState;
    fn call(
        &self,
        request: &secs_types::ipc::HostRequest,
    ) -> Result<secs_types::ipc::HostResponse, IpcError>;
    fn install(&self) -> Result<(), IpcError>;
    fn uninstall(&self) -> Result<(), IpcError>;
}

/// Application updates supplied by an app that carries an updater (ADR 0020).
///
/// The service fills [`UpdateStatus::current`] from [`Deps::app_version`] and
/// [`UpdateStatus::policy`] from the stored app settings; adapters report the
/// rest.
pub trait UpdateAdapter: Send + Sync + Debug {
    /// The current phase, last check time and pending notice.
    fn status(&self) -> UpdateStatus;
    /// Starts a check now, whatever the policy.
    fn check(&self) -> Result<UpdateStatus, IpcError>;
    /// Starts downloading the release found by the last check.
    fn download(&self) -> Result<UpdateStatus, IpcError>;
    /// Installs the downloaded release and starts the new version.
    fn restart(&self) -> Result<(), IpcError>;
    /// Drops the one-time "updated" notice.
    fn dismiss_notice(&self) -> UpdateStatus;
    /// Called after the stored policy changed.
    fn set_policy(&self, policy: UpdatePolicy);
}

#[derive(Debug, Default)]
struct NoUpdates;
impl UpdateAdapter for NoUpdates {
    fn status(&self) -> UpdateStatus {
        UpdateStatus {
            current: String::new(),
            policy: UpdatePolicy::Off,
            phase: UpdatePhase::Off,
            checked_at: None,
            notice: None,
        }
    }

    fn check(&self) -> Result<UpdateStatus, IpcError> {
        Err(IpcError::new(
            ErrorCode::Unsupported,
            "this build has no updater",
        ))
    }

    fn download(&self) -> Result<UpdateStatus, IpcError> {
        self.check()
    }

    fn restart(&self) -> Result<(), IpcError> {
        self.check().map(|_| ())
    }

    fn dismiss_notice(&self) -> UpdateStatus {
        self.status()
    }

    fn set_policy(&self, _policy: UpdatePolicy) {}
}

#[derive(Debug, Default)]
struct NoManagedHost;
impl ManagedHostAdapter for NoManagedHost {
    fn service_state(&self) -> secs_types::ipc::ServiceState {
        secs_types::ipc::ServiceState::NotInstalled
    }

    fn call(
        &self,
        _request: &secs_types::ipc::HostRequest,
    ) -> Result<secs_types::ipc::HostResponse, IpcError> {
        Err(IpcError::new(
            ErrorCode::Unsupported,
            "no managed-host adapter was injected",
        ))
    }

    fn install(&self) -> Result<(), IpcError> {
        Err(IpcError::new(
            ErrorCode::Unsupported,
            "managed host installation is unavailable",
        ))
    }

    fn uninstall(&self) -> Result<(), IpcError> {
        Err(IpcError::new(
            ErrorCode::Unsupported,
            "managed host removal is unavailable",
        ))
    }
}

#[derive(Debug, Default)]
struct NoApplyAdapter;
impl ApplyAdapter for NoApplyAdapter {
    fn camilla_status(
        &self,
        _address: &str,
        _timeout: Duration,
    ) -> Result<CamillaStatus, IpcError> {
        Err(IpcError::new(
            ErrorCode::Unsupported,
            "no application protocol adapter was injected",
        ))
    }

    fn camilla_apply(
        &self,
        _address: &str,
        _config_path: &Path,
        _config_text: &str,
        _timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        Err(IpcError::new(
            ErrorCode::Unsupported,
            "no application protocol adapter was injected",
        ))
    }

    fn eqapo_include_state(&self, _config_text: &str) -> IncludeState {
        IncludeState::Absent
    }

    fn eqapo_with_include(&self, _config_text: &str) -> Result<Option<String>, IpcError> {
        Err(IpcError::new(
            ErrorCode::Unsupported,
            "no application protocol adapter was injected",
        ))
    }

    fn eqapo_without_include(&self, _config_text: &str) -> Result<Option<String>, IpcError> {
        Err(IpcError::new(
            ErrorCode::Unsupported,
            "no application protocol adapter was injected",
        ))
    }
}

/// Factories supplied by an application at the operating-system boundary.
///
/// The service itself depends on no platform crate. Measurement and level
/// requests make their audio backend and REW transport here, one for each
/// operation, and look REW up in the process list; a calculation sizes its
/// memory budget with the probe.
#[derive(Clone)]
pub struct Deps {
    /// Product version shown to users and written into exported files
    /// (bootstrap and the design manifests).
    pub app_version: Cow<'static, str>,
    /// Resolves a requested compute policy without platform dependencies in the service.
    pub acceleration: Arc<
        dyn Fn(secs_types::compute::ComputePreference) -> secs_engine::AccelerationSelection
            + Send
            + Sync,
    >,
    /// Process-local override, used by the CLI without changing persisted app settings.
    pub compute_override: Option<secs_types::compute::ComputePreference>,
    /// Creates an audio backend adapter for one measurement operation.
    pub audio_backend: Arc<dyn Fn() -> Box<dyn secs_audio::AudioBackend> + Send + Sync>,
    /// Test seam for the mock measurement method, separate from the real-device audio backend (audit #186 A28).
    pub mock_measurer: Arc<dyn Fn() -> measure::MockMeasurer + Send + Sync>,
    /// Creates a REW transport adapter for one operation.
    pub rew_transport: Arc<dyn Fn() -> Box<dyn secs_rew::Transport> + Send + Sync>,
    /// Reports running processes without shelling out.
    pub process: Arc<dyn secs_rew::launch::ProcessProbe + Send + Sync>,
    /// Reports available process memory.
    pub memory: Arc<dyn MemoryProbe>,
    /// Application host operations.
    pub host: Arc<dyn Host>,
    /// Receives every job event in addition to the sink of the individual call.
    pub observer: Arc<dyn EventSink>,
    /// Generates one UUID for each mdat measurement.
    pub uuid: UuidSource,
    /// Versioned application-settings file, or in-memory storage when absent.
    pub app_settings_path: Option<PathBuf>,
    /// Application-owned data directory used for applied bundles.
    pub app_data_path: PathBuf,
    /// App log directory exposed through bootstrap, or none when the embedder keeps no app log.
    pub log_dir: Option<PathBuf>,
    /// Reports failures that do not fail the request.
    pub log: LogSink,
    /// Detects the machine-wide Equalizer APO installation.
    pub eqapo_install: Arc<dyn Fn() -> Option<secs_types::ipc::EqApoInstall> + Send + Sync>,
    /// Connects the service to the unpublished application protocol crate.
    pub apply: Arc<dyn ApplyAdapter>,
    /// Connects the service to the Windows managed host.
    pub managed_host: Arc<dyn ManagedHostAdapter>,
    /// Connects the service to the app's updater.
    pub updates: Arc<dyn UpdateAdapter>,
    /// The user's wall clock, for export folder names. The default reads UTC;
    /// the apps add the UTC offset `secs-sys` reports.
    pub clock: Arc<dyn Fn() -> LocalTime + Send + Sync>,
    /// Offset east of UTC represented by [`Self::clock`], used to record UTC times.
    pub clock_offset_seconds: Arc<dyn Fn() -> i32 + Send + Sync>,
    /// Milliseconds since the Unix epoch, for the measurement date REW reads
    /// from an mdat (upstream `time.time()`).
    pub unix_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl Debug for Deps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deps")
            .field("app_version", &self.app_version)
            .field("acceleration", &"factory")
            .field("compute_override", &self.compute_override)
            .field("audio_backend", &"factory")
            .field("rew_transport", &"factory")
            .field("process", &"probe")
            .field("memory", &self.memory)
            .field("host", &self.host)
            .field("observer", &self.observer)
            .field("uuid", &"source")
            .field("app_settings_path", &self.app_settings_path)
            .field("app_data_path", &self.app_data_path)
            .field("log_dir", &self.log_dir)
            .field("log", &"sink")
            .field("eqapo_install", &"detector")
            .field("apply", &self.apply)
            .field("managed_host", &self.managed_host)
            .field("updates", &self.updates)
            .field("clock", &"source")
            .field("clock_offset_seconds", &"source")
            .field("unix_ms", &"source")
            .finish()
    }
}

#[derive(Debug, Default)]
struct NoProcesses;
impl secs_rew::launch::ProcessProbe for NoProcesses {
    fn process_names(&self) -> Result<Vec<String>, secs_rew::RewError> {
        Ok(Vec::new())
    }
}

struct OfflineRew;
impl secs_rew::Transport for OfflineRew {
    fn request(
        &self,
        request: &secs_rew::Request,
    ) -> Result<secs_rew::Response, secs_rew::RewError> {
        Err(secs_rew::RewError::Connection {
            path: request.path.clone(),
            message: "no REW transport injected".into(),
        })
    }
}

fn unix_ms(time: SystemTime) -> i64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |after| {
            i64::try_from(after.as_millis()).unwrap_or(i64::MAX)
        })
}

fn random_uuid() -> Result<u128, secs_export::ExportError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| secs_export::ExportError::Random(error.to_string()))?;
    let mut value = u128::from_be_bytes(bytes);
    value &= !(0xf_u128 << 76);
    value |= 4_u128 << 76;
    value &= !(0x3_u128 << 62);
    value |= 0x2_u128 << 62;
    Ok(value)
}

impl Default for Deps {
    fn default() -> Self {
        Self {
            app_version: Cow::Borrowed(VERSION),
            acceleration: Arc::new(compute::cpu_selection),
            compute_override: None,
            audio_backend: Arc::new(|| Box::new(secs_audio::NullBackend)),
            mock_measurer: Arc::new(measure::MockMeasurer::new),
            rew_transport: Arc::new(|| Box::new(OfflineRew)),
            process: Arc::new(NoProcesses),
            memory: Arc::new(secs_compute::FixedMemory(1024 * 1024 * 1024)),
            host: Arc::new(NullHost),
            observer: Arc::new(NoEvents),
            uuid: Arc::new(Mutex::new(Box::new(random_uuid))),
            app_settings_path: None,
            app_data_path: std::env::temp_dir().join("secs2r"),
            log_dir: None,
            log: Arc::new(|level, scope, line| {
                let level = match level {
                    LogLevel::Warn => "warn",
                    LogLevel::Error => "error",
                };
                eprintln!("[{level}] {scope}: {line}");
            }),
            eqapo_install: Arc::new(|| None),
            apply: Arc::new(NoApplyAdapter),
            managed_host: Arc::new(NoManagedHost),
            updates: Arc::new(NoUpdates),
            clock: Arc::new(|| LocalTime::from_system(SystemTime::now(), 0)),
            clock_offset_seconds: Arc::new(|| 0),
            unix_ms: Arc::new(|| unix_ms(SystemTime::now())),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ServiceError {
    #[error("project is not open")]
    ProjectNotOpen,
    #[error("tutorial sessions cannot write project data")]
    TutorialBlocked,
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{detail}")]
    InvalidField { field: &'static str, detail: String },
    #[error("project I/O: {0}")]
    Project(#[from] secs_project::ProjectError),
    #[error("project I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("project I/O: {0}")]
    ProjectMessage(String),
    #[error("project I/O at {path:?}: {source}")]
    ProjectOpen {
        path: PathBuf,
        #[source]
        source: secs_project::ProjectError,
    },
    #[error("project I/O at {path:?}: {source}")]
    ProjectWrite {
        path: PathBuf,
        #[source]
        source: secs_project::ProjectError,
    },
    /// A file of the open project that Save As could not copy.
    #[error("project I/O at {path:?}: {source}")]
    ProjectRead {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the measurement folder already exists: {0:?}")]
    MeasurementFolderExists(PathBuf),
    /// Saving over an existing project failed after it was set aside, and it
    /// could not be put back.
    #[error(
        "project I/O at {path:?}: {source}; the previous project stays in {backups:?}: {restore}"
    )]
    SaveRollback {
        path: PathBuf,
        #[source]
        source: std::io::Error,
        backups: Vec<PathBuf>,
        restore: std::io::Error,
    },
}

fn project_open_ipc(path: PathBuf, source: secs_project::ProjectError) -> IpcError {
    let reason = match &source {
        secs_project::ProjectError::Io(error)
            if error.kind() == std::io::ErrorKind::PermissionDenied =>
        {
            "permission_denied"
        }
        secs_project::ProjectError::Io(error) if error.kind() == std::io::ErrorKind::NotFound => {
            "not_found"
        }
        secs_project::ProjectError::Io(_) => "io",
        secs_project::ProjectError::Json(_) => "json",
        secs_project::ProjectError::Invalid(_) => "invalid",
        secs_project::ProjectError::Wav(_) => "wav",
        secs_project::ProjectError::IrPath { .. } => "ir_path",
    };
    project_file_ipc(&path, source).with_param("reason", reason)
}

/// A project file that could not be read or written: its path, and denied
/// access as its own code.
fn project_file_ipc(path: &std::path::Path, source: secs_project::ProjectError) -> IpcError {
    match source {
        secs_project::ProjectError::Io(error) => IpcError::io(ErrorCode::ProjectIo, path, error),
        error => fs::bad_file(path, error),
    }
}

impl From<ServiceError> for IpcError {
    fn from(value: ServiceError) -> Self {
        match value {
            ServiceError::ProjectNotOpen => {
                IpcError::new(ErrorCode::ProjectNotOpen, "project is not open")
            }
            ServiceError::TutorialBlocked => IpcError::new(
                ErrorCode::TutorialBlocked,
                "tutorial sessions cannot write project data",
            ),
            ServiceError::InvalidRequest(detail) => {
                IpcError::new(ErrorCode::InvalidRequest, detail)
            }
            ServiceError::InvalidField { field, detail } => IpcError::invalid(field, detail),
            ServiceError::Project(source) => {
                IpcError::new(ErrorCode::ProjectIo, source.to_string())
            }
            ServiceError::Io(source) => IpcError::new(ErrorCode::ProjectIo, source.to_string()),
            ServiceError::ProjectMessage(detail) => IpcError::new(ErrorCode::ProjectIo, detail),
            ServiceError::ProjectOpen { path, source } => project_open_ipc(path, source),
            // No `reason`: the reasons' sentences are about opening a file, and
            // the codes' own sentences about writing one.
            ServiceError::ProjectWrite { path, source } => project_file_ipc(&path, source),
            ServiceError::MeasurementFolderExists(path) => {
                fs::bad_file(&path, "the measurement folder already exists")
                    .with_param("reason", "measurement_folder_exists")
            }
            ServiceError::ProjectRead { path, source } => fs::read_failed(&path, source),
            ServiceError::SaveRollback {
                ref path,
                ref backups,
                ..
            } => fs::bad_file(path, &value)
                .with_param("reason", "save_rollback")
                .with_param(
                    "backup",
                    backups
                        .iter()
                        .map(|path| path.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
        }
    }
}

#[derive(Debug)]
struct ObservedEvents {
    caller: Arc<dyn EventSink>,
    observer: Arc<dyn EventSink>,
}

impl EventSink for ObservedEvents {
    fn send(&self, event: JobEvent) {
        self.caller.send(event.clone());
        self.observer.send(event);
    }
}

#[cfg(test)]
mod project_error_tests {
    /// TD-208: the mapping itself, so the registration holds on every OS (the
    /// ACL round trip stays a Windows-only integration test).
    #[test]
    fn project_open_permission_denied_maps_to_permission_denied_td208() {
        let path = std::path::PathBuf::from("locked.secs");
        let error = super::project_open_ipc(
            path.clone(),
            secs_project::ProjectError::Io(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied,
            )),
        );
        assert_eq!(error.code, secs_types::ipc::ErrorCode::PermissionDenied);
        assert_eq!(
            error.params.get("reason").map(String::as_str),
            Some("permission_denied")
        );
        assert_eq!(
            error.params.get("path").map(String::as_str),
            Some(path.to_string_lossy().as_ref())
        );
        let missing = super::project_open_ipc(
            path,
            secs_project::ProjectError::Io(std::io::Error::from(std::io::ErrorKind::NotFound)),
        );
        assert_eq!(missing.code, secs_types::ipc::ErrorCode::ProjectIo);
        assert_eq!(
            missing.params.get("reason").map(String::as_str),
            Some("not_found")
        );
    }

    #[test]
    fn a_denied_project_write_is_permission_denied_with_its_path_td208() {
        let path = std::path::PathBuf::from("locked/room.secs");
        let written = |source| {
            secs_types::ipc::IpcError::from(super::ServiceError::ProjectWrite {
                path: path.clone(),
                source,
            })
        };
        let denied = written(secs_project::ProjectError::Io(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied,
        )));
        assert_eq!(denied.code, secs_types::ipc::ErrorCode::PermissionDenied);
        assert_eq!(denied.params["path"], path.to_string_lossy());
        let full = written(secs_project::ProjectError::Io(std::io::Error::from(
            std::io::ErrorKind::StorageFull,
        )));
        assert_eq!(full.code, secs_types::ipc::ErrorCode::ProjectIo);
        assert_eq!(full.params["path"], path.to_string_lossy());
    }

    /// The screen's sentence for a denied folder tells the user to allow
    /// writing to it, so a denied read says what it is by its reason.
    #[test]
    fn a_denied_read_is_told_from_a_denied_write_td208() {
        let path = std::path::PathBuf::from("locked/room.irs/L_P1.wav");
        let read = |kind| {
            secs_types::ipc::IpcError::from(super::ServiceError::ProjectRead {
                path: path.clone(),
                source: std::io::Error::from(kind),
            })
        };
        let denied = read(std::io::ErrorKind::PermissionDenied);
        assert_eq!(denied.code, secs_types::ipc::ErrorCode::PermissionDenied);
        assert_eq!(denied.params["path"], path.to_string_lossy());
        assert_eq!(denied.params["reason"], "permission_denied");
        let broken = read(std::io::ErrorKind::Other);
        assert_eq!(broken.code, secs_types::ipc::ErrorCode::ProjectIo);
        assert!(!broken.params.contains_key("reason"));
    }
}

/// One coherent application-settings snapshot and its save revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RevisedAppSettings {
    /// Monotonically increasing within one service process.
    pub revision: u64,
    /// Settings stored by that revision.
    pub settings: secs_types::ipc::AppSettings,
}

/// The application service. One instance lives as long as the app.
#[derive(Debug)]
pub struct Service {
    deps: Deps,
    session: Arc<Mutex<Session>>,
    gpu_failure: compute::GpuFailure,
    app_settings: Arc<app_settings::AppSettingsStore>,
    management: management::Management,
    settings_notice: Option<Notice>,
    side_mdat_queue: Arc<Mutex<session::SideMdatQueue>>,
    scanned_file: Arc<Mutex<Option<measurement::ScannedFile>>>,
    curves_cache: curves::CurvesCache,
    jobs: JobRegistry,
    level: monitor::LevelState,
    rew: measure::RewLink,
}

impl Service {
    /// Creates a service from platform dependency factories.
    pub fn new(deps: Deps) -> Self {
        let opened = app_settings::AppSettingsStore::open(deps.app_settings_path.as_deref());
        let settings_warning = opened.warning;
        let settings_notice = opened.notice;
        let app_settings = Arc::new(opened.store);
        app_settings.register(Arc::new(app_settings::UpdatePolicyEffect(
            deps.updates.clone(),
        )));
        let rew = measure::RewLink::new(&deps);
        let management =
            management::Management::new(deps.managed_host.clone(), app_settings.clone());
        let service = Self {
            deps,
            session: Arc::new(Mutex::new(Session::default())),
            gpu_failure: compute::GpuFailure::default(),
            app_settings,
            management,
            settings_notice,
            side_mdat_queue: Arc::new(Mutex::new(session::SideMdatQueue::default())),
            scanned_file: Arc::new(Mutex::new(None)),
            curves_cache: Mutex::new(std::collections::HashMap::new()),
            jobs: JobRegistry::default(),
            level: monitor::LevelState::default(),
            rew,
        };
        if let Some(line) = settings_warning {
            service.log(LogLevel::Warn, "settings", &line);
        }
        service
    }

    /// Registers an application-owned effect before the service is shared.
    pub fn register_settings_effect(&self, effect: Arc<dyn app_settings::SettingsEffect>) {
        self.app_settings.register(effect);
    }

    pub(crate) fn log(&self, level: LogLevel, scope: &'static str, line: &str) {
        (self.deps.log)(level, scope, line);
    }

    /// Returns the embedder's best-effort log sink for an app-owned companion server.
    #[doc(hidden)]
    pub fn log_sink(&self) -> LogSink {
        self.deps.log.clone()
    }

    /// Handles one parsed request. Long work starts a job and pushes events.
    pub fn call(&self, request: Request, events: Arc<dyn EventSink>) -> Envelope {
        let events = Arc::new(ObservedEvents {
            caller: events,
            observer: self.deps.observer.clone(),
        });
        ipc::dispatch(self, request, events)
    }

    /// Returns the aggregate state used by the local status endpoint.
    pub fn status(&self) -> secs_types::local_api::Status {
        let compute = crate::compute::ComputeIdentity::from(&self.acceleration().status);
        let (project, results, last_export) = {
            let session = lock(&self.session);
            let project = session.info().ok();
            let results = session
                .require()
                .ok()
                .map(|open| open.results.summary(open.project(), &compute));
            (project, results, session.last_export())
        };
        secs_types::local_api::Status {
            api: secs_types::local_api::API_VERSION,
            app_name: APP_NAME.to_owned(),
            app_version: self.deps.app_version.to_string(),
            library_version: VERSION.to_owned(),
            project,
            jobs: self.jobs.snapshots(),
            results,
            last_export,
        }
    }

    /// Cancels every cancellable job except a side mdat save and waits at most
    /// `timeout` for device access and side mdat saves to stop. The service
    /// still answers.
    pub fn shutdown(&self, timeout: std::time::Duration) -> bool {
        self.jobs.cancel_all();
        // A side mdat still running at the deadline is abandoned when the process
        // exits. `write_atomic_bytes` keeps the destination whole either way.
        self.jobs.wait_for_device_and_side_mdat(timeout)
    }

    /// [`Self::shutdown`] for an update that restarts the app. The install can
    /// fail and leave the app running, so the status watch goes on: the screen
    /// starts it once and learns from it that REW or a microphone appeared.
    pub fn stop_work(&self, timeout: std::time::Duration) -> bool {
        self.jobs.cancel_work();
        self.jobs.wait_for_device_and_side_mdat(timeout)
    }

    /// Closes an open tutorial and removes its folder. For a process that ends
    /// without dropping the service.
    pub fn close_tutorial(&self) {
        // A job still holding the session must not keep the app from closing;
        // the next tutorial removes the folder then.
        if let Ok(mut session) = self.session.try_lock() {
            session.end_tutorial();
        }
    }

    /// Parses and handles an untyped request. Malformed input cannot cross the seam.
    pub fn call_value(&self, request: serde_json::Value, events: Arc<dyn EventSink>) -> Envelope {
        if let Some(error) = retired_setting(&request) {
            return Envelope::Err(error);
        }
        match serde_json::from_value::<Request>(request) {
            Ok(request) => self.call(request, events),
            Err(error) => {
                Envelope::Err(IpcError::new(ErrorCode::InvalidRequest, error.to_string()))
            }
        }
    }

    fn bootstrap(&self) -> BootstrapInfo {
        BootstrapInfo {
            app_name: APP_NAME.to_owned(),
            version: self.deps.app_version.to_string(),
            prerelease: self.deps.app_version.starts_with("0."),
            upstream: upstream().clone(),
            platform: Platform {
                os: std::env::consts::OS.to_owned(),
                arch: std::env::consts::ARCH.to_owned(),
            },
            log_dir: self
                .deps
                .log_dir
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            settings_notice: self.settings_notice.clone(),
        }
    }
}

/// Refuses a calibration setting that no longer exists, and the edit of one.
/// serde passes over keys it does not know, so the caller would be told `ok`
/// while what it asked for, a low-end limit for example, is off (audit #266
/// TD-276). An unknown edit fails anyway, but without the name of its successor.
fn retired_setting(request: &serde_json::Value) -> Option<IpcError> {
    use secs_types::calibration::{RETIRED_EDITS, RETIRED_SETTINGS};

    let params = &request["params"];
    let (retired, replacement) = if request["method"] == "calibration_settings_edit" {
        RETIRED_EDITS
            .into_iter()
            .find(|(retired, _)| params["edit"]["kind"] == *retired)?
    } else {
        let settings = params["settings"].as_object()?;
        RETIRED_SETTINGS
            .into_iter()
            .find(|(retired, _)| settings.contains_key(*retired))?
    };
    let detail = format!("the setting {retired} was replaced by {replacement}");
    Some(IpcError::invalid(retired, detail).with_param("replacement", replacement))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A prior panic poisons the advisory flag, not the protected value. Jobs
    // catch panics at their thread boundary, so retaining service state is safe.
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
