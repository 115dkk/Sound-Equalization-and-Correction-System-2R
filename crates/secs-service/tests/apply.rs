#![forbid(unsafe_code)]

mod support;

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use secs_service::{
    ApplyAdapter, Deps, LocalTime, LogLevel, ManagedHostAdapter, NoEvents, Service,
};
use secs_types::ipc::*;
use sha2::{Digest, Sha256};
use support::{Events, case_project, lock};
use tungstenite::Message;

static TEMP: AtomicU64 = AtomicU64::new(0);

/// How long a job may take on a loaded machine.
const JOB_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Debug)]
struct NativeApply;

impl ApplyAdapter for NativeApply {
    fn camilla_status(&self, address: &str, timeout: Duration) -> Result<CamillaStatus, IpcError> {
        let transport =
            secs_apply::camilla::WsTransport::connect(address, timeout).map_err(camilla_error)?;
        let status = secs_apply::camilla::Camilla::new(transport)
            .status()
            .map_err(camilla_error)?;
        Ok(CamillaStatus {
            version: status.version,
            state: status.state,
            stop_reason: status.stop_reason,
            title: status.title,
            description: status.description,
            config_path: status.config_path,
            capture_rate: status.capture_rate,
            clipped_samples: status.clipped_samples,
            processing_load_pct: status.processing_load_pct,
            playback_peak_db: status.playback_peak_db,
        })
    }

    fn camilla_apply(
        &self,
        address: &str,
        config_path: &Path,
        config_text: &str,
        timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        self.camilla_apply_report(address, config_path, config_text, timeout)
            .map(|(outcome, _previous_path)| outcome)
    }

    fn camilla_apply_report(
        &self,
        address: &str,
        config_path: &Path,
        config_text: &str,
        timeout: Duration,
    ) -> Result<(ApplyOutcome, Option<String>), IpcError> {
        let transport =
            secs_apply::camilla::WsTransport::connect(address, timeout).map_err(camilla_error)?;
        match secs_apply::camilla::Camilla::new(transport)
            .apply(&config_path.to_string_lossy(), config_text)
            .map_err(camilla_error)?
        {
            secs_apply::camilla::ApplyOutcome::Applied { previous_path } => {
                Ok((ApplyOutcome::Applied, previous_path))
            }
            secs_apply::camilla::ApplyOutcome::RolledBack {
                error,
                previous_path,
            } => Ok((
                ApplyOutcome::RolledBack {
                    error: IpcError::new(ErrorCode::ApplyFailed, error),
                },
                previous_path,
            )),
        }
    }

    fn eqapo_include_state(&self, config_text: &str) -> IncludeState {
        match secs_apply::eqapo::include_state(config_text) {
            secs_apply::eqapo::IncludeState::Absent => IncludeState::Absent,
            secs_apply::eqapo::IncludeState::Present => IncludeState::Present,
            secs_apply::eqapo::IncludeState::Damaged => IncludeState::Damaged,
        }
    }

    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        Ok(secs_apply::eqapo::with_include(config_text))
    }

    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        Ok(secs_apply::eqapo::without_include(config_text))
    }
}

/// Only the Windows-only manage tests below use this adapter.
#[cfg(target_os = "windows")]
#[derive(Debug)]
struct FixedApply {
    result: Arc<Mutex<Result<ApplyOutcome, IpcError>>>,
    /// What happens elsewhere while the job runs.
    meanwhile: Arc<Meanwhile>,
}

#[cfg(target_os = "windows")]
impl ApplyAdapter for FixedApply {
    fn camilla_status(
        &self,
        _address: &str,
        _timeout: Duration,
    ) -> Result<CamillaStatus, IpcError> {
        Err(IpcError::new(ErrorCode::NotImplemented, "unused status"))
    }

    fn camilla_apply(
        &self,
        _address: &str,
        _config_path: &Path,
        _config_text: &str,
        _timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        lock(&self.result).clone()
    }

    fn before_generation_install(&self, _root: &Path, _stage: &Path) -> Result<(), IpcError> {
        self.meanwhile.happen();
        Ok(())
    }

    fn eqapo_include_state(&self, config_text: &str) -> IncludeState {
        NativeApply.eqapo_include_state(config_text)
    }

    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_with_include(config_text)
    }

    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_without_include(config_text)
    }
}

/// A CamillaDSP that answers, next to the real Equalizer APO text rules.
#[derive(Debug)]
struct AnsweringCamilla {
    status: CamillaStatus,
}

impl ApplyAdapter for AnsweringCamilla {
    fn camilla_status(
        &self,
        _address: &str,
        _timeout: Duration,
    ) -> Result<CamillaStatus, IpcError> {
        Ok(self.status.clone())
    }

    fn camilla_apply(
        &self,
        _address: &str,
        _config_path: &Path,
        _config_text: &str,
        _timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        Err(IpcError::new(ErrorCode::NotImplemented, "unused apply"))
    }

    fn eqapo_include_state(&self, config_text: &str) -> IncludeState {
        NativeApply.eqapo_include_state(config_text)
    }

    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_with_include(config_text)
    }

    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_without_include(config_text)
    }
}

#[derive(Debug)]
struct FailingCamillaMarker {
    fail: Arc<AtomicBool>,
}

impl ApplyAdapter for FailingCamillaMarker {
    fn camilla_status(&self, address: &str, timeout: Duration) -> Result<CamillaStatus, IpcError> {
        NativeApply.camilla_status(address, timeout)
    }

    fn camilla_apply(
        &self,
        address: &str,
        config_path: &Path,
        config_text: &str,
        timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        NativeApply.camilla_apply(address, config_path, config_text, timeout)
    }

    fn camilla_apply_report(
        &self,
        address: &str,
        config_path: &Path,
        config_text: &str,
        timeout: Duration,
    ) -> Result<(ApplyOutcome, Option<String>), IpcError> {
        NativeApply.camilla_apply_report(address, config_path, config_text, timeout)
    }

    fn before_camilla_marker_write(&self, _path: &Path) -> Result<(), IpcError> {
        if self.fail.load(Ordering::SeqCst) {
            Err(IpcError::new(
                ErrorCode::ApplyFailed,
                "injected CamillaDSP marker write failure",
            ))
        } else {
            Ok(())
        }
    }

    fn eqapo_include_state(&self, config_text: &str) -> IncludeState {
        NativeApply.eqapo_include_state(config_text)
    }

    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_with_include(config_text)
    }

    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_without_include(config_text)
    }
}

#[derive(Debug)]
struct DefaultReportApply {
    outcomes: Mutex<Vec<ApplyOutcome>>,
}

impl ApplyAdapter for DefaultReportApply {
    fn camilla_status(
        &self,
        _address: &str,
        _timeout: Duration,
    ) -> Result<CamillaStatus, IpcError> {
        Err(IpcError::new(ErrorCode::NotImplemented, "unused status"))
    }

    fn camilla_apply(
        &self,
        _address: &str,
        _config_path: &Path,
        _config_text: &str,
        _timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        Ok(self.outcomes.lock().unwrap().remove(0))
    }

    fn eqapo_include_state(&self, config_text: &str) -> IncludeState {
        NativeApply.eqapo_include_state(config_text)
    }

    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_with_include(config_text)
    }

    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_without_include(config_text)
    }
}

#[derive(Debug, Default)]
struct MainConfigApply {
    paths: Arc<Mutex<Vec<PathBuf>>>,
    after_selection: Meanwhile,
}

impl ApplyAdapter for MainConfigApply {
    fn camilla_status(
        &self,
        _address: &str,
        _timeout: Duration,
    ) -> Result<CamillaStatus, IpcError> {
        Err(IpcError::new(ErrorCode::NotImplemented, "unused status"))
    }

    fn camilla_apply(
        &self,
        _address: &str,
        config_path: &Path,
        config_text: &str,
        _timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        assert!(config_text.contains("title:"));
        self.paths.lock().unwrap().push(config_path.to_owned());
        Ok(ApplyOutcome::Applied)
    }

    fn before_camilla_marker_write(&self, _marker: &Path) -> Result<(), IpcError> {
        self.after_selection.happen();
        Ok(())
    }

    fn eqapo_include_state(&self, config_text: &str) -> IncludeState {
        NativeApply.eqapo_include_state(config_text)
    }

    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_with_include(config_text)
    }

    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_without_include(config_text)
    }
}

#[derive(Debug, Default)]
struct BreakRetirement {
    previous: Mutex<Option<String>>,
    marker_writes: AtomicU64,
    moved_root: Mutex<Option<PathBuf>>,
}

impl ApplyAdapter for BreakRetirement {
    fn camilla_status(
        &self,
        _address: &str,
        _timeout: Duration,
    ) -> Result<CamillaStatus, IpcError> {
        Err(IpcError::new(ErrorCode::NotImplemented, "unused status"))
    }

    fn camilla_apply(
        &self,
        _address: &str,
        _config_path: &Path,
        _config_text: &str,
        _timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        Ok(ApplyOutcome::Applied)
    }

    fn camilla_apply_report(
        &self,
        _address: &str,
        config_path: &Path,
        _config_text: &str,
        _timeout: Duration,
    ) -> Result<(ApplyOutcome, Option<String>), IpcError> {
        let previous = lock(&self.previous).replace(config_path.to_string_lossy().into_owned());
        Ok((ApplyOutcome::Applied, previous))
    }

    fn before_camilla_marker_write(&self, marker: &Path) -> Result<(), IpcError> {
        if self.marker_writes.fetch_add(1, Ordering::SeqCst) == 2 {
            let root = marker
                .parent()
                .expect("the marker has an applied folder")
                .join("camilladsp");
            let moved = root.with_file_name("camilladsp-retirement-held");
            fs::rename(&root, &moved).unwrap();
            fs::write(&root, b"blocks read_dir").unwrap();
            *lock(&self.moved_root) = Some(moved);
        }
        Ok(())
    }

    fn eqapo_include_state(&self, config_text: &str) -> IncludeState {
        NativeApply.eqapo_include_state(config_text)
    }

    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_with_include(config_text)
    }

    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_without_include(config_text)
    }
}

#[derive(Debug)]
struct FailingEqapoSwitch {
    fail: Arc<AtomicBool>,
    break_restore: Option<PathBuf>,
}

impl ApplyAdapter for FailingEqapoSwitch {
    fn camilla_status(
        &self,
        _address: &str,
        _timeout: Duration,
    ) -> Result<CamillaStatus, IpcError> {
        Err(IpcError::new(ErrorCode::NotImplemented, "unused status"))
    }

    fn camilla_apply(
        &self,
        _address: &str,
        _config_path: &Path,
        _config_text: &str,
        _timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        Err(IpcError::new(ErrorCode::NotImplemented, "unused apply"))
    }

    fn eqapo_include_state(&self, config_text: &str) -> IncludeState {
        NativeApply.eqapo_include_state(config_text)
    }

    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        if self.fail.load(Ordering::SeqCst) {
            if let Some(entry) = &self.break_restore {
                fs::remove_file(entry).unwrap();
                fs::create_dir(entry).unwrap();
                fs::write(entry.join("held"), b"held").unwrap();
            }
            Err(IpcError::new(
                ErrorCode::ApplyFailed,
                "injected entry switch failure",
            ))
        } else {
            NativeApply.eqapo_with_include(config_text)
        }
    }

    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_without_include(config_text)
    }
}

#[derive(Debug)]
struct FailingGenerationInstall {
    fail: Arc<AtomicBool>,
}

impl ApplyAdapter for FailingGenerationInstall {
    fn camilla_status(
        &self,
        _address: &str,
        _timeout: Duration,
    ) -> Result<CamillaStatus, IpcError> {
        Err(IpcError::new(ErrorCode::NotImplemented, "unused status"))
    }

    fn camilla_apply(
        &self,
        _address: &str,
        _config_path: &Path,
        _config_text: &str,
        _timeout: Duration,
    ) -> Result<ApplyOutcome, IpcError> {
        Err(IpcError::new(ErrorCode::NotImplemented, "unused apply"))
    }

    fn before_generation_install(&self, _root: &Path, _stage: &Path) -> Result<(), IpcError> {
        if self.fail.load(Ordering::SeqCst) {
            Err(IpcError::new(
                ErrorCode::ApplyFailed,
                "injected generation install failure",
            ))
        } else {
            Ok(())
        }
    }

    fn eqapo_include_state(&self, config_text: &str) -> IncludeState {
        NativeApply.eqapo_include_state(config_text)
    }

    fn eqapo_with_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_with_include(config_text)
    }

    fn eqapo_without_include(&self, config_text: &str) -> Result<Option<String>, IpcError> {
        NativeApply.eqapo_without_include(config_text)
    }
}

#[derive(Debug)]
struct RecordingManagedHost {
    state: ServiceState,
    status: HostStatus,
    requests: Arc<Mutex<Vec<HostRequest>>>,
}

impl ManagedHostAdapter for RecordingManagedHost {
    fn service_state(&self) -> ServiceState {
        self.state
    }

    fn call(&self, request: &HostRequest) -> Result<HostResponse, IpcError> {
        lock(&self.requests).push(request.clone());
        match request {
            HostRequest::Status => Ok(HostResponse::Status(Box::new(self.status.clone()))),
            HostRequest::SetManaged(_)
            | HostRequest::StopManaging
            | HostRequest::ReleaseTarget { .. }
            | HostRequest::UpdateSelf { .. } => Ok(HostResponse::Ok),
            HostRequest::Log { .. } => Ok(HostResponse::Log(Vec::new())),
        }
    }

    fn install(&self) -> Result<(), IpcError> {
        Ok(())
    }

    fn uninstall(&self) -> Result<(), IpcError> {
        Ok(())
    }
}

// Only the Windows-only managed apply test uses it.
#[cfg(target_os = "windows")]
#[derive(Debug)]
struct RejectingManagedHost;

#[cfg(target_os = "windows")]
impl ManagedHostAdapter for RejectingManagedHost {
    fn service_state(&self) -> ServiceState {
        ServiceState::Running
    }

    fn call(&self, request: &HostRequest) -> Result<HostResponse, IpcError> {
        match request {
            HostRequest::SetManaged(_) => Err(IpcError::new(
                ErrorCode::ApplyFailed,
                "injected SetManaged failure",
            )),
            HostRequest::Status => Ok(HostResponse::Status(Box::new(host_status()))),
            HostRequest::StopManaging
            | HostRequest::ReleaseTarget { .. }
            | HostRequest::UpdateSelf { .. } => Ok(HostResponse::Ok),
            HostRequest::Log { .. } => Ok(HostResponse::Log(Vec::new())),
        }
    }

    fn install(&self) -> Result<(), IpcError> {
        Ok(())
    }

    fn uninstall(&self) -> Result<(), IpcError> {
        Ok(())
    }
}

/// A service that keeps what it was told, as the real one does.
#[derive(Debug)]
struct ManagingHost {
    state: ServiceState,
    status: Mutex<HostStatus>,
    refuse_release: bool,
    /// Runs, but answers nothing.
    silent: bool,
    /// `config.txt` as it was when Equalizer APO was released.
    config: PathBuf,
    config_at_release: Mutex<Option<String>>,
    /// What happens elsewhere while the service lets go.
    meanwhile: Meanwhile,
    releases: Mutex<Vec<HostRequest>>,
}

#[derive(Default)]
struct Meanwhile(Mutex<Option<Box<dyn FnOnce() + Send>>>);

impl Meanwhile {
    fn set(&self, change: impl FnOnce() + Send + 'static) {
        *lock(&self.0) = Some(Box::new(change));
    }

    fn happen(&self) {
        let change = lock(&self.0).take();
        if let Some(change) = change {
            change();
        }
    }
}

impl std::fmt::Debug for Meanwhile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Meanwhile")
    }
}

impl ManagingHost {
    fn new(config: PathBuf) -> Self {
        Self {
            state: ServiceState::Running,
            status: Mutex::new(HostStatus {
                managed: HostManaged {
                    camilla: Some(ManagedCamilla {
                        exe_path: r"C:\CamillaDSP\camilladsp.exe".into(),
                        config_path: "managed.yml".into(),
                        port: 1234,
                        design_id: "managed".into(),
                    }),
                    eqapo: Some(ManagedEqApo {
                        config_path: "apo".into(),
                        design_id: "managed".into(),
                    }),
                    ..HostManaged::default()
                },
                ..host_status()
            }),
            refuse_release: false,
            silent: false,
            config,
            config_at_release: Mutex::new(None),
            meanwhile: Meanwhile::default(),
            releases: Mutex::default(),
        }
    }

    fn managed(&self) -> (bool, bool) {
        let status = lock(&self.status);
        (
            status.managed.camilla.is_some(),
            status.managed.eqapo.is_some(),
        )
    }
}

impl ManagedHostAdapter for ManagingHost {
    fn service_state(&self) -> ServiceState {
        self.state
    }

    fn call(&self, request: &HostRequest) -> Result<HostResponse, IpcError> {
        assert_eq!(self.state, ServiceState::Running, "{request:?}");
        if self.silent {
            return Err(IpcError::new(
                ErrorCode::ApplyFailed,
                "read managed-host response: timed out",
            ));
        }
        if !matches!(request, HostRequest::Status) {
            lock(&self.releases).push(request.clone());
        }
        let mut status = lock(&self.status);
        match request {
            HostRequest::Status => Ok(HostResponse::Status(Box::new(status.clone()))),
            HostRequest::ReleaseTarget { .. } if status.protocol == 0 => {
                // What the pipe client reports after retrying for five seconds.
                Err(IpcError::new(
                    ErrorCode::ApplyFailed,
                    "read managed-host response: the pipe has been ended",
                ))
            }
            HostRequest::ReleaseTarget { .. } | HostRequest::StopManaging
                if self.refuse_release =>
            {
                Ok(HostResponse::Error(IpcError::new(
                    ErrorCode::ApplyFailed,
                    "write host.json: disk full",
                )))
            }
            HostRequest::StopManaging => {
                self.meanwhile.happen();
                status.managed = HostManaged::default();
                Ok(HostResponse::Ok)
            }
            HostRequest::ReleaseTarget { target } => {
                self.meanwhile.happen();
                match target {
                    HostTarget::Camilla => status.managed.camilla = None,
                    HostTarget::Eqapo => {
                        *lock(&self.config_at_release) = fs::read_to_string(&self.config).ok();
                        status.managed.eqapo = None;
                    }
                }
                Ok(HostResponse::Ok)
            }
            request => panic!("unexpected {request:?}"),
        }
    }

    fn install(&self) -> Result<(), IpcError> {
        Ok(())
    }

    fn uninstall(&self) -> Result<(), IpcError> {
        Ok(())
    }
}

fn host_status() -> HostStatus {
    HostStatus {
        version: "test".into(),
        protocol: HOST_PROTOCOL,
        managed: HostManaged::default(),
        camilla: ManagedProcess::default(),
        eqapo_include: IncludeState::Absent,
        last_repair: None,
        eqapo_error: None,
    }
}

fn camilla_error(error: secs_apply::ApplyError) -> IpcError {
    let connection_refused = matches!(
        &error,
        secs_apply::ApplyError::Connect {
            connection_refused: true,
            ..
        }
    );
    let previous_path = match &error {
        secs_apply::ApplyError::RollbackFailed { previous_path, .. }
        | secs_apply::ApplyError::SelectionUncertain { previous_path, .. } => {
            Some(previous_path.clone())
        }
        _ => None,
    };
    let mut ipc = IpcError::new(ErrorCode::ApplyFailed, error.to_string());
    ipc.retryable = matches!(
        error,
        secs_apply::ApplyError::Connect { .. } | secs_apply::ApplyError::Transport(_)
    );
    if connection_refused {
        ipc.params
            .insert("reason".to_owned(), "connection_refused".to_owned());
    }
    if let Some(previous_path) = previous_path {
        ipc.params.insert("previous_path".to_owned(), previous_path);
    }
    ipc
}

fn root(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "secs-apply-service-{name}-{}-{}",
        std::process::id(),
        TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

fn snapshot_files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn visit(root: &Path, at: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, out);
            } else {
                out.push((
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(path).unwrap(),
                ));
            }
        }
    }
    let mut out = Vec::new();
    visit(root, root, &mut out);
    out.sort_by(|left, right| left.0.cmp(&right.0));
    out
}

fn ok(service: &Service, request: Request) -> Response {
    match service.call(request, Arc::new(NoEvents)) {
        Envelope::Ok(response) => *response,
        Envelope::Err(error) => panic!("request failed: {error:?}"),
    }
}

fn started(service: &Service, request: Request, events: Arc<Events>) -> JobStarted {
    let response = match service.call(request, events) {
        Envelope::Ok(response) => *response,
        Envelope::Err(error) => panic!("job did not start: {error:?}"),
    };
    match response {
        Response::Calibrate(started)
        | Response::Export(started)
        | Response::ApplyCamilla(started)
        | Response::ApplyEqapo(started) => started,
        other => panic!("unexpected response: {other:?}"),
    }
}

fn succeeded(event: JobEvent) -> JobResult {
    match event {
        JobEvent::Finished {
            status: JobStatus::Succeeded,
            result: Some(result),
            ..
        } => *result,
        other => panic!("job did not succeed: {other:?}"),
    }
}

fn calibrated_service(root: &Path, deps: Deps) -> Service {
    calibrated_service_with_apply(root, deps, Arc::new(NativeApply))
}

fn calibrated_service_with_apply(
    root: &Path,
    mut deps: Deps,
    apply: Arc<dyn ApplyAdapter>,
) -> Service {
    deps.app_data_path = root.join("app-data");
    deps.apply = apply;
    deps.clock = Arc::new(|| LocalTime {
        year: 2024,
        month: 1,
        day: 2,
        hour: 3,
        minute: 4,
        second: 5,
    });
    deps.unix_ms = Arc::new(|| 1_704_164_645_000);
    let (project, settings) = case_project::write(root, "room");
    let service = Service::new(deps);
    assert!(matches!(
        ok(
            &service,
            Request::ProjectOpen(ProjectPathParams {
                path: project.to_string_lossy().into_owned(),
            })
        ),
        Response::ProjectOpen(_)
    ));
    let events = Arc::new(Events::default());
    let calibration = started(
        &service,
        Request::Calibrate(CalibrateParams {
            settings: Some(settings),
            ..Default::default()
        }),
        events.clone(),
    );
    succeeded(events.wait(calibration.job, JOB_TIMEOUT));
    service
}

fn set_apply(service: &Service, camilla: CamillaApply, eqapo: EqApoApply) {
    assert_eq!(
        ok(
            service,
            Request::ApplySettingsSet(ApplySettings {
                camilla: camilla.clone(),
                eqapo: eqapo.clone(),
            })
        ),
        Response::ApplySettingsSet(ApplySettings { camilla, eqapo })
    );
}

fn ws_server(replies: Vec<String>) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let mut requests = Vec::new();
        for reply in replies {
            let mut request = socket.read().unwrap().to_text().unwrap().to_owned();
            // A script without the state plays a CamillaDSP that does not tell it.
            if request == r#""GetState""# && !reply.contains("GetState") {
                socket.send(Message::Text(unsupported().into())).unwrap();
                request = socket.read().unwrap().to_text().unwrap().to_owned();
            }
            requests.push(request);
            socket.send(Message::Text(reply.into())).unwrap();
        }
        requests
    });
    (address, server)
}

fn reply(command: &str, value: serde_json::Value) -> String {
    serde_json::json!({command: {"result": "Ok", "value": value}}).to_string()
}

fn reply_ok(command: &str) -> String {
    serde_json::json!({command: {"result": "Ok"}}).to_string()
}

fn rejected(command: &str, message: &str) -> String {
    serde_json::json!({command: {"result": "Error", "value": message}}).to_string()
}

fn unsupported() -> String {
    serde_json::json!({"Invalid": {"error": "unknown variant"}}).to_string()
}

fn status_replies(title: Option<&str>, description: Option<&str>) -> Vec<String> {
    let optional = |command: &str, value: Option<&str>| {
        value.map_or_else(unsupported, |value| {
            reply(command, serde_json::json!(value))
        })
    };
    vec![
        reply("GetVersion", serde_json::json!("4.1.3")),
        reply("GetState", serde_json::json!("Running")),
        unsupported(),
        optional("GetConfigTitle", title),
        optional("GetConfigDescription", description),
        unsupported(),
        unsupported(),
        unsupported(),
        unsupported(),
        unsupported(),
    ]
}

fn yaml_string(text: &str, key: &str) -> String {
    let prefix = format!("{key}: ");
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("{key} is absent"));
    serde_json::from_str(value).unwrap()
}

fn apply_devices() -> CamillaDevices {
    CamillaDevices {
        capture: CamillaCaptureDevice::Wasapi {
            device: None,
            format: CamillaWasapiFormat::F32,
            exclusive: false,
            loopback: false,
        },
        playback: CamillaPlaybackDevice::Wasapi {
            device: None,
            format: CamillaWasapiFormat::F32,
            exclusive: false,
        },
    }
}

#[test]
fn a_device_that_does_not_open_is_reported_as_rolled_back() {
    let root = root("device-busy");
    let service = calibrated_service(&root, Deps::default());
    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply("GetConfigFilePath", serde_json::json!("before.yml")),
        reply("GetState", serde_json::json!("Running")),
        reply("GetStopReason", serde_json::json!("None")),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
        reply("GetState", serde_json::json!("Inactive")),
        reply(
            "GetStopReason",
            serde_json::json!({"PlaybackError": "device busy"}),
        ),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
        reply("GetState", serde_json::json!("Starting")),
        reply("GetStopReason", serde_json::json!("None")),
        reply("GetState", serde_json::json!("Running")),
        reply("GetStopReason", serde_json::json!("None")),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let job = apply_camilla(&service, events.clone());
    let JobResult::Apply(result) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    assert!(
        matches!(&result.outcome, ApplyOutcome::RolledBack { error } if error.detail.contains("device busy")),
        "{:?}",
        result.outcome
    );
    let requests = server.join().unwrap();
    assert_eq!(requests[8], r#"{"SetConfigFilePath":"before.yml"}"#);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn apply_rejects_placeholder_devices_before_starting_a_job() {
    let root = root("no-placeholder");
    let service =
        calibrated_service_with_apply(&root, Deps::default(), Arc::new(MainConfigApply::default()));
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address: "localhost:9000".into(),
            exe_path: None,
        },
        EqApoApply::default(),
    );
    for (devices, field) in [
        (None, "apply.camilla.capture"),
        (
            Some(CamillaDevices {
                capture: CamillaCaptureDevice::File,
                ..apply_devices()
            }),
            "apply.camilla.capture",
        ),
        (
            Some(CamillaDevices {
                playback: CamillaPlaybackDevice::File,
                ..apply_devices()
            }),
            "apply.camilla.playback",
        ),
    ] {
        let error = refused(
            &service,
            Request::ApplyCamilla(ApplyCamillaParams {
                camilla_devices: devices,
            }),
        );
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.params["field"], field);
    }
    fs::remove_dir_all(root).unwrap();
}

fn apply_camilla(service: &Service, events: Arc<Events>) -> JobStarted {
    apply_camilla_with(service, Some(apply_devices()), events)
}

fn apply_camilla_with(
    service: &Service,
    camilla_devices: Option<CamillaDevices>,
    events: Arc<Events>,
) -> JobStarted {
    started(
        service,
        Request::ApplyCamilla(ApplyCamillaParams { camilla_devices }),
        events,
    )
}

fn assert_camilla_writer_result() {
    let root = root("main-config-result");
    let paths = Arc::new(Mutex::new(Vec::new()));
    let service = calibrated_service_with_apply(
        &root,
        Deps::default(),
        Arc::new(MainConfigApply {
            paths: paths.clone(),
            ..Default::default()
        }),
    );
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address: "unused:1234".into(),
            exe_path: None,
        },
        EqApoApply::default(),
    );

    let events = Arc::new(Events::default());
    let job = apply_camilla(&service, events.clone());
    let JobResult::Apply(result) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    assert!(!result.design_id.is_empty());
    let paths = paths.lock().unwrap();
    assert_eq!(paths.len(), 1);
    assert!(paths[0].ends_with("configs/secs_mixed.yml"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn camilla_apply_reads_the_main_config_from_the_export_result() {
    assert_camilla_writer_result();
}

#[test]
fn apply_reports_the_same_output_rate_peq_notes_as_export() {
    let root = root("output-rate-peq-notes");
    drop(calibrated_service_with_apply(
        &root,
        Deps::default(),
        Arc::new(MainConfigApply::default()),
    ));
    let project = root.join("room.secs");
    let cache = project.with_extension("irs").join("secs_run_cache.json");
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
    let saved_chain = &mut saved["results"]["calibration_chain"];
    let mut chain: secs_types::chain::SignalChain =
        serde_json::from_value(saved_chain.take()).unwrap();
    // Isolate a 12 kHz cut whose response changes by about 2.33 dB at 96 kHz.
    for main in &mut chain.mains {
        main.input_peq.clear();
        main.top_peq.clear();
    }
    chain.mains[0].input_peq.push((12_000.0, 0.7, -6.0));
    *saved_chain = serde_json::to_value(&chain).unwrap();
    fs::write(&cache, serde_json::to_vec(&saved).unwrap()).unwrap();

    let config_root = root.join("EqualizerAPO/config");
    fs::create_dir_all(&config_root).unwrap();
    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO".into(),
        variant: EqApoVariant::Official,
    };
    let service = Service::new(Deps {
        app_data_path: root.join("app-data"),
        apply: Arc::new(MainConfigApply::default()),
        eqapo_install: Arc::new(move || Some(install.clone())),
        ..Deps::default()
    });
    assert!(matches!(
        ok(
            &service,
            Request::ProjectOpen(ProjectPathParams {
                path: project.to_string_lossy().into_owned(),
            }),
        ),
        Response::ProjectOpen(_)
    ));
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address: "unused:9000".into(),
            exe_path: None,
        },
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );
    let Response::DspSet(profile) = ok(
        &service,
        Request::DspSet(DspSetParams {
            preset: Some("camilla".into()),
            fields: None,
        }),
    ) else {
        panic!("DSP profile is absent")
    };

    for rate in [96_000, 48_000] {
        let mut fields = profile.fields.clone();
        fields.output_rate = OutputRateChoice::Fixed(rate);
        ok(
            &service,
            Request::DspSet(DspSetParams {
                preset: None,
                fields: Some(fields),
            }),
        );
        for (kind, apply) in [
            (
                ExportKind::CamillaDsp,
                Request::ApplyCamilla(ApplyCamillaParams {
                    camilla_devices: Some(apply_devices()),
                }),
            ),
            (ExportKind::EqualizerApo, Request::ApplyEqapo),
        ] {
            let events = Arc::new(Events::default());
            let export = started(
                &service,
                Request::Export(ExportParams {
                    kind,
                    folder: root
                        .join(format!("{kind:?}-{rate}"))
                        .to_string_lossy()
                        .into_owned(),
                    mdat_scope: None,
                    design_name: None,
                    camilla_devices: (kind == ExportKind::CamillaDsp).then(apply_devices),
                    extra_rates: Vec::new(),
                }),
                events.clone(),
            );
            let JobResult::Export(exported) = succeeded(events.wait(export.job, JOB_TIMEOUT))
            else {
                panic!("export result is absent")
            };
            assert_eq!(exported.output_rate, rate);
            if rate == 96_000 {
                let [notice] = exported.notes.as_slice() else {
                    panic!("expected one output-rate note, got {:?}", exported.notes);
                };
                assert_eq!(notice.code, "output_rate_peq");
                assert_eq!(notice.params["role"], chain.mains[0].role);
                assert_eq!(notice.params["rate"], "96000");
                assert_eq!(notice.params["hz"], "20000");
                assert_eq!(notice.params["db"], "2.33");
            } else {
                assert!(exported.notes.is_empty(), "{:?}", exported.notes);
            }
            let job = started(&service, apply, events.clone());
            let JobResult::Apply(applied) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
                panic!("apply result is absent")
            };
            assert_eq!(applied.outcome, ApplyOutcome::Applied);
            assert_eq!(applied.notes, exported.notes, "{kind:?} at {rate} Hz");
        }
    }
    drop(service);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_second_camilla_apply_cannot_install_while_the_first_is_retiring() {
    let root = root("concurrent-apply");
    let first = Arc::new(MainConfigApply::default());
    let second = Arc::new(MainConfigApply::default());
    let app = calibrated_service_with_apply(&root, Deps::default(), first.clone());
    let cli = calibrated_service_with_apply(&root, Deps::default(), second.clone());
    for service in [&app, &cli] {
        set_apply(
            service,
            CamillaApply {
                level: ApplyLevel::Apply,
                address: "unused:9000".into(),
                exe_path: None,
            },
            EqApoApply::default(),
        );
    }
    let (selected, ready) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    first.after_selection.set(move || {
        selected.send(()).unwrap();
        wait.recv_timeout(JOB_TIMEOUT).unwrap();
    });
    let events = Arc::new(Events::default());
    let job = apply_camilla(&app, events.clone());
    ready.recv_timeout(JOB_TIMEOUT).unwrap();
    let active = lock(&first.paths)[0].clone();
    let competing = Arc::new(Events::default());
    let other = apply_camilla(&cli, competing.clone());
    let outcome = competing.wait(other.job, JOB_TIMEOUT);
    resume.send(()).unwrap();
    succeeded(events.wait(job.job, JOB_TIMEOUT));
    assert!(
        matches!(outcome, JobEvent::Finished { status: JobStatus::Failed, error: Some(ref error), .. }
        if error.params.get("reason").is_some_and(|reason| reason == "apply_busy"))
    );
    assert!(lock(&second.paths).is_empty());
    assert!(active.is_file());
    assert_eq!(
        fs::read_dir(root.join("app-data/applied/camilladsp"))
            .unwrap()
            .count(),
        1
    );

    let retry = apply_camilla(&cli, competing.clone());
    succeeded(competing.wait(retry.job, JOB_TIMEOUT));
    assert!(lock(&second.paths)[0].is_file());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn managed_address_is_checked_on_both_settings_requests() {
    let service = Service::new(Deps::default());
    let mut app = AppSettings::default();
    app.apply.camilla.level = ApplyLevel::Manage;
    app.apply.camilla.address = "[::1]:9000".into();
    for request in [
        Request::ApplySettingsSet(app.apply.clone()),
        Request::AppSettingsSet(AppSettingsParams { settings: app }),
    ] {
        let error = refused(&service, request);
        assert_eq!(error.params["field"], "apply.camilla.address");
        assert_eq!(stored_apply(&service), ApplySettings::default());
    }
}

#[test]
fn apply_settings_round_trip_and_legacy_defaults() {
    let root = root("settings");
    let path = root.join("settings.json");
    fs::write(
        &path,
        br#"{"version":1,"settings":{"language":"en","recent_projects":[],"last_window_size":null}}"#,
    )
    .unwrap();
    let service = Service::new(Deps {
        app_settings_path: Some(path.clone()),
        app_data_path: root.clone(),
        ..Deps::default()
    });
    let Response::AppSettingsGet(old) = ok(&service, Request::AppSettingsGet) else {
        panic!()
    };
    assert_eq!(old.apply, ApplySettings::default());

    let settings = ApplySettings {
        camilla: CamillaApply {
            level: ApplyLevel::Manage,
            address: "127.0.0.1:4321".into(),
            exe_path: Some("camilladsp.exe".into()),
        },
        eqapo: EqApoApply {
            level: ApplyLevel::Apply,
        },
    };
    assert_eq!(
        ok(&service, Request::ApplySettingsSet(settings.clone())),
        Response::ApplySettingsSet(settings.clone())
    );
    drop(service);
    let reopened = Service::new(Deps {
        app_settings_path: Some(path),
        app_data_path: root.clone(),
        ..Deps::default()
    });
    let Response::AppSettingsGet(saved) = ok(&reopened, Request::AppSettingsGet) else {
        panic!()
    };
    assert_eq!(saved.apply, settings);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn apply_settings_rejects_addresses_without_a_port() {
    let service = Service::new(Deps::default());
    let mut settings = ApplySettings::default();
    settings.camilla.address = "localhost".into();
    let Envelope::Err(error) =
        service.call(Request::ApplySettingsSet(settings), Arc::new(NoEvents))
    else {
        panic!("invalid address must fail")
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(
        error.params.get("field").map(String::as_str),
        Some("camilla.address")
    );
}

#[test]
fn managed_host_status_and_missing_camilla_executable_are_typed() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let expected = host_status();
    let service = Service::new(Deps {
        managed_host: Arc::new(RecordingManagedHost {
            state: ServiceState::Running,
            status: expected.clone(),
            requests: requests.clone(),
        }),
        ..Deps::default()
    });
    let Response::ApplyStatus(status) = ok(&service, Request::ApplyStatus) else {
        panic!()
    };
    assert_eq!(status.host, ServiceState::Running);
    assert_eq!(status.host_status, Some(Box::new(expected)));
    assert_eq!(
        ok(&service, Request::HostInstall),
        Response::HostInstall(())
    );
    assert_eq!(
        ok(&service, Request::HostUninstall),
        Response::HostUninstall(())
    );
    assert_eq!(
        ok(&service, Request::HostStopManaging),
        Response::HostStopManaging(())
    );
    assert_eq!(
        *lock(&requests),
        vec![HostRequest::Status, HostRequest::StopManaging]
    );

    let mut settings = ApplySettings::default();
    settings.camilla.level = ApplyLevel::Manage;
    ok(&service, Request::ApplySettingsSet(settings));
    let Envelope::Err(error) = service.call(
        Request::ApplyCamilla(ApplyCamillaParams::default()),
        Arc::new(NoEvents),
    ) else {
        panic!("missing managed executable must fail before starting a job")
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(
        error.params.get("field").map(String::as_str),
        Some("apply.camilla.exe_path")
    );
}

#[cfg(target_os = "windows")]
#[test]
fn manage_camilla_sends_the_applied_target_to_the_host() {
    let root = root("managed-camilla");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let service = calibrated_service(
        &root,
        Deps {
            managed_host: Arc::new(RecordingManagedHost {
                state: ServiceState::Running,
                status: host_status(),
                requests: requests.clone(),
            }),
            ..Deps::default()
        },
    );
    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply("GetConfigFilePath", serde_json::json!("old.yml")),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
    ]);
    let expected_port = address
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse::<u16>().ok())
        .unwrap();
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Manage,
            address,
            exe_path: Some(r"C:\CamillaDSP\camilladsp.exe".into()),
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let job = apply_camilla(&service, events.clone());
    succeeded(events.wait(job.job, JOB_TIMEOUT));
    server.join().unwrap();
    let calls = lock(&requests);
    assert!(matches!(
        calls.as_slice(),
        [HostRequest::SetManaged(HostManaged {
            camilla: Some(ManagedCamilla { port, .. }),
            eqapo: None,
            ..
        })] if *port == expected_port
    ));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn a_path_the_service_would_refuse_leaves_camilla_as_it_is() {
    let root = root("managed-camilla-share");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let service = calibrated_service(
        &root,
        Deps {
            managed_host: Arc::new(RecordingManagedHost {
                state: ServiceState::Running,
                status: host_status(),
                requests: requests.clone(),
            }),
            ..Deps::default()
        },
    );
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Manage,
            address: "127.0.0.1:12345".into(),
            exe_path: Some(r"\\nas\audio\camilladsp.exe".into()),
        },
        EqApoApply::default(),
    );
    let error = refused(
        &service,
        Request::ApplyCamilla(ApplyCamillaParams {
            camilla_devices: Some(apply_devices()),
        }),
    );
    assert_eq!(error.params["reason"], "not_local_drive");
    assert_eq!(error.params["field"], "apply.camilla.exe_path");
    assert!(lock(&requests).is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn failed_set_managed_keeps_the_generation_camilla_already_accepted() {
    let root = root("managed-camilla-host-failure");
    let service = calibrated_service(
        &root,
        Deps {
            managed_host: Arc::new(RejectingManagedHost),
            ..Deps::default()
        },
    );
    let applied = root.join("app-data/applied/camilladsp");
    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply("GetConfigFilePath", serde_json::json!("before.yml")),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let first_job = apply_camilla(&service, events.clone());
    let JobResult::Apply(first) = succeeded(events.wait(first_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    server.join().unwrap();

    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply("GetConfigFilePath", serde_json::json!("before.yml")),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Manage,
            address,
            exe_path: Some(r"C:\CamillaDSP\camilladsp.exe".into()),
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let failed_job = apply_camilla(&service, events.clone());
    let JobEvent::Finished {
        status: JobStatus::Failed,
        error: Some(error),
        ..
    } = events.wait(failed_job.job, JOB_TIMEOUT)
    else {
        panic!("host handoff must fail")
    };
    assert_eq!(error.detail, "injected SetManaged failure");
    server.join().unwrap();

    let generations = fs::read_dir(&applied)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            path.is_dir().then_some(path)
        })
        .collect::<Vec<_>>();
    assert_eq!(generations.len(), 2);
    assert!(Path::new(&first.folder).is_dir());
    assert!(
        generations
            .iter()
            .all(|generation| generation.join("secs-design.json").is_file())
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn managed_camilla_hands_over_only_when_nothing_is_listening() {
    let root = root("managed-handover");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let host = Arc::new(RecordingManagedHost {
        state: ServiceState::Running,
        status: host_status(),
        requests: requests.clone(),
    });
    let refused = IpcError::new(ErrorCode::ApplyFailed, "connection refused")
        .with_param("reason", "connection_refused");
    let service = calibrated_service_with_apply(
        &root,
        Deps {
            managed_host: host.clone(),
            ..Deps::default()
        },
        Arc::new(FixedApply {
            result: Arc::new(Mutex::new(Err(refused))),
            meanwhile: Arc::default(),
        }),
    );
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Manage,
            address: "127.0.0.1:12345".into(),
            exe_path: Some(r"C:\CamillaDSP\camilladsp.exe".into()),
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let started = apply_camilla(&service, events.clone());
    let JobResult::Apply(result) = succeeded(events.wait(started.job, JOB_TIMEOUT)) else {
        panic!("managed apply result is absent")
    };
    assert_eq!(result.outcome, ApplyOutcome::HandedOver);
    assert!(matches!(
        lock(&requests).as_slice(),
        [HostRequest::SetManaged(HostManaged {
            camilla: Some(_),
            ..
        })]
    ));

    lock(&requests).clear();
    let rejected = calibrated_service_with_apply(
        &root,
        Deps {
            managed_host: host,
            ..Deps::default()
        },
        Arc::new(FixedApply {
            result: Arc::new(Mutex::new(Err(IpcError::new(
                ErrorCode::ApplyFailed,
                "listening CamillaDSP rejected the design",
            )))),
            meanwhile: Arc::default(),
        }),
    );
    set_apply(
        &rejected,
        CamillaApply {
            level: ApplyLevel::Manage,
            address: "127.0.0.1:12345".into(),
            exe_path: Some(r"C:\CamillaDSP\camilladsp.exe".into()),
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let started = apply_camilla(&rejected, events.clone());
    assert!(matches!(
        events.wait(started.job, JOB_TIMEOUT),
        JobEvent::Finished {
            status: JobStatus::Failed,
            ..
        }
    ));
    assert!(lock(&requests).is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn a_level_lowered_while_an_apply_runs_keeps_the_design_from_the_service_td291() {
    let root = root("managed-lowered");
    let refused = IpcError::new(ErrorCode::ApplyFailed, "connection refused")
        .with_param("reason", "connection_refused");
    let install_root = root.join("apo");
    fs::create_dir_all(&install_root).unwrap();
    fs::write(install_root.join("config.txt"), b"Preamp: -3 dB\n").unwrap();
    let install = EqApoInstall {
        config_path: install_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO".into(),
        variant: EqApoVariant::Official,
    };
    let requests = Arc::new(Mutex::new(Vec::new()));
    let reply = Arc::new(Mutex::new(Ok(ApplyOutcome::Applied)));
    let meanwhile = Arc::new(Meanwhile::default());
    let service = Arc::new(calibrated_service_with_apply(
        &root,
        Deps {
            managed_host: Arc::new(RecordingManagedHost {
                state: ServiceState::Running,
                status: host_status(),
                requests: requests.clone(),
            }),
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
        Arc::new(FixedApply {
            result: reply.clone(),
            meanwhile: meanwhile.clone(),
        }),
    ));
    for (result, eqapo) in [
        (Ok(ApplyOutcome::Applied), false),
        (Err(refused), false),
        (Ok(ApplyOutcome::Applied), true),
    ] {
        lock(&reply).clone_from(&result);
        ok(&service, Request::ApplySettingsSet(managed_levels()));
        meanwhile.set({
            let service = service.clone();
            move || {
                let mut lowered = managed_levels();
                lowered.camilla.level = ApplyLevel::Apply;
                lowered.eqapo.level = ApplyLevel::Apply;
                ok(&service, Request::ApplySettingsSet(lowered));
            }
        });

        let events = Arc::new(Events::default());
        let job = if eqapo {
            started(&service, Request::ApplyEqapo, events.clone())
        } else {
            apply_camilla(&service, events.clone())
        };

        match (events.wait(job.job, JOB_TIMEOUT), result) {
            (
                JobEvent::Finished {
                    status: JobStatus::Succeeded,
                    ..
                },
                Ok(_),
            ) => {}
            // Nobody runs the design: CamillaDSP did not answer, and the service was not asked.
            (
                JobEvent::Finished {
                    status: JobStatus::Failed,
                    error: Some(error),
                    ..
                },
                Err(refused),
            ) => assert_eq!(error, refused),
            (event, result) => panic!("{result:?} ended as {event:?}"),
        }
        assert!(
            !lock(&requests)
                .iter()
                .any(|request| matches!(request, HostRequest::SetManaged(_))),
            "{:?}",
            lock(&requests)
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn apply_camilla_covers_success_rejection_rollback_folder_and_design_matches() {
    let root = root("camilla");
    let service = calibrated_service(&root, Deps::default());
    let applied = root.join("app-data/applied/camilladsp");
    fs::create_dir_all(&applied).unwrap();
    fs::write(applied.join("obsolete.txt"), b"old").unwrap();

    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply("GetConfigFilePath", serde_json::json!("old.yml")),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let started = apply_camilla(&service, events.clone());
    let JobResult::Apply(first) = succeeded(events.wait(started.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    assert!(matches!(first.outcome, ApplyOutcome::Applied));
    assert!(!first.stale);
    assert_eq!(
        PathBuf::from(&first.folder),
        applied.join(format!("{}-1", &first.design_id[..16]))
    );
    assert!(applied.join("obsolete.txt").exists());
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 4);

    let yml = fs::read_dir(PathBuf::from(&first.folder).join("configs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension().and_then(|value| value.to_str()) == Some("yml")
                && !path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with("_bypass.yml")
        })
        .unwrap();
    let yaml = fs::read_to_string(&yml).unwrap();
    let title = yaml_string(&yaml, "title");
    let description = yaml_string(&yaml, "description");
    assert!(description.contains(&format!("secs-design {}", first.design_id)));

    let (address, server) = ws_server(vec![rejected("ValidateConfig", "bad yaml")]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let rejected_job = apply_camilla(&service, events.clone());
    assert!(matches!(
        events.wait(rejected_job.job, JOB_TIMEOUT),
        JobEvent::Finished {
            status: JobStatus::Failed,
            error: Some(IpcError {
                code: ErrorCode::ApplyFailed,
                ..
            }),
            ..
        }
    ));
    assert_eq!(server.join().unwrap().len(), 1);

    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply("GetConfigFilePath", serde_json::json!("old.yml")),
        reply_ok("SetConfigFilePath"),
        rejected("Reload", "cannot start"),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
        reply("GetState", serde_json::json!("Starting")),
        reply("GetStopReason", serde_json::json!("None")),
        reply("GetState", serde_json::json!("Running")),
        reply("GetStopReason", serde_json::json!("None")),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let rollback_job = apply_camilla(&service, events.clone());
    let JobResult::Apply(rolled_back) = succeeded(events.wait(rollback_job.job, JOB_TIMEOUT))
    else {
        panic!("apply result is absent")
    };
    assert!(matches!(
        rolled_back.outcome,
        ApplyOutcome::RolledBack {
            error: IpcError {
                code: ErrorCode::ApplyFailed,
                ..
            }
        }
    ));
    assert_eq!(server.join().unwrap().len(), 10);

    for (status_title, status_description, expected) in [
        (
            Some(title.as_str()),
            Some(description.as_str()),
            DesignMatch::This {
                design_id: first.design_id.clone(),
            },
        ),
        (
            Some("another config"),
            Some(description.as_str()),
            DesignMatch::Other {
                title: "another config".into(),
            },
        ),
        (None, None, DesignMatch::Unknown),
    ] {
        let (address, server) = ws_server(status_replies(status_title, status_description));
        set_apply(
            &service,
            CamillaApply {
                level: ApplyLevel::Apply,
                address,
                exe_path: None,
            },
            EqApoApply::default(),
        );
        let Response::ApplyStatus(status) = ok(&service, Request::ApplyStatus) else {
            panic!()
        };
        assert!(status.camilla.reachable);
        assert_eq!(status.camilla.design, expected);
        assert_eq!(server.join().unwrap().len(), 10);
    }

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rejected_camilla_generation_keeps_previous_bytes_and_restores_its_path() {
    let root = root("camilla-generation-rollback");
    let service = calibrated_service(&root, Deps::default());
    let applied = root.join("app-data/applied/camilladsp");

    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply("GetConfigFilePath", serde_json::json!("before.yml")),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let first_job = apply_camilla(&service, events.clone());
    let JobResult::Apply(first) = succeeded(events.wait(first_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    server.join().unwrap();
    let first_folder = PathBuf::from(&first.folder);
    let first_config = fs::read_dir(first_folder.join("configs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension().and_then(|value| value.to_str()) == Some("yml")
                && !path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with("_bypass.yml")
        })
        .unwrap();
    let first_bytes = fs::read(&first_config).unwrap();

    let devices = CamillaDevices {
        capture: CamillaCaptureDevice::Asio {
            device: "capture-device".into(),
        },
        playback: CamillaPlaybackDevice::Asio {
            device: "playback-device".into(),
        },
    };
    let previous_path = first_config.to_string_lossy().into_owned();
    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply("GetConfigFilePath", serde_json::json!(previous_path)),
        reply_ok("SetConfigFilePath"),
        rejected("Reload", "cannot start"),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
        reply("GetState", serde_json::json!("Starting")),
        reply("GetStopReason", serde_json::json!("None")),
        reply("GetState", serde_json::json!("Paused")),
        reply("GetStopReason", serde_json::json!("None")),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let failed_job = apply_camilla_with(&service, Some(devices.clone()), events.clone());
    let JobResult::Apply(rolled_back) = succeeded(events.wait(failed_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    assert!(matches!(
        rolled_back.outcome,
        ApplyOutcome::RolledBack { .. }
    ));
    let requests = server.join().unwrap();
    assert!(requests[4].contains(&first_config.to_string_lossy().replace('\\', "\\\\")));
    assert_eq!(fs::read(&first_config).unwrap(), first_bytes);
    assert!(first_folder.is_dir());
    let rolled_back_folder = PathBuf::from(&rolled_back.folder);
    assert!(rolled_back_folder.is_dir());
    assert_eq!(
        fs::read_to_string(applied.join("secs-retained-generations.txt")).unwrap(),
        format!(
            "{}\n",
            rolled_back_folder.file_name().unwrap().to_string_lossy()
        )
    );

    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply(
            "GetConfigFilePath",
            serde_json::json!(first_config.to_string_lossy()),
        ),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let success_job = apply_camilla_with(&service, Some(devices), events.clone());
    let JobResult::Apply(second) = succeeded(events.wait(success_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    server.join().unwrap();
    assert_ne!(second.folder, first.folder);
    assert!(first_folder.exists());
    assert!(rolled_back_folder.exists());
    assert!(Path::new(&second.folder).is_dir());
    assert!(!applied.join("secs-retained-generations.txt").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unknown_camilla_previous_path_keeps_every_generation_and_retained_record() {
    let root = root("camilla-unknown-previous");
    let service = calibrated_service_with_apply(
        &root,
        Deps::default(),
        Arc::new(DefaultReportApply {
            outcomes: Mutex::new(vec![
                ApplyOutcome::Applied,
                ApplyOutcome::RolledBack {
                    error: IpcError::new(ErrorCode::ApplyFailed, "reload rejected"),
                },
                ApplyOutcome::Applied,
            ]),
        }),
    );
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address: "unused:1".into(),
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let apply_once = || {
        let events = Arc::new(Events::default());
        let job = apply_camilla(&service, events.clone());
        let JobResult::Apply(result) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
            panic!("apply result is absent")
        };
        result
    };

    let first = apply_once();
    let second = apply_once();
    let third = apply_once();
    assert!(Path::new(&first.folder).exists());
    assert!(Path::new(&second.folder).exists());
    assert!(Path::new(&third.folder).exists());
    assert_eq!(
        fs::read_to_string(root.join("app-data/applied/camilladsp/secs-retained-generations.txt"))
            .unwrap(),
        format!(
            "{}\n",
            Path::new(&second.folder)
                .file_name()
                .unwrap()
                .to_string_lossy()
        )
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_camilla_rollback_keeps_both_possible_active_generations() {
    let root = root("camilla-rollback-failed");
    let service = calibrated_service(&root, Deps::default());
    let applied = root.join("app-data/applied/camilladsp");
    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply("GetConfigFilePath", serde_json::json!("before.yml")),
        reply_ok("SetConfigFilePath"),
        reply_ok("Reload"),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let first_job = apply_camilla(&service, events.clone());
    let JobResult::Apply(first) = succeeded(events.wait(first_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    server.join().unwrap();
    let first_folder = PathBuf::from(first.folder);
    let first_config = fs::read_dir(first_folder.join("configs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension().and_then(|value| value.to_str()) == Some("yml")
                && !path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with("_bypass.yml")
        })
        .unwrap();

    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply(
            "GetConfigFilePath",
            serde_json::json!(first_config.to_string_lossy()),
        ),
        reply_ok("SetConfigFilePath"),
        rejected("Reload", "cannot start"),
        rejected("SetConfigFilePath", "cannot restore"),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let failed_job = apply_camilla(&service, events.clone());
    let JobEvent::Finished {
        status: JobStatus::Failed,
        error: Some(error),
        ..
    } = events.wait(failed_job.job, JOB_TIMEOUT)
    else {
        panic!("apply must fail")
    };
    assert!(error.detail.contains("rollback failed"));
    server.join().unwrap();
    let generations = fs::read_dir(&applied)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            path.is_dir().then_some(path)
        })
        .collect::<Vec<_>>();
    assert_eq!(generations.len(), 2);
    assert!(first_folder.exists());
    assert!(
        generations
            .iter()
            .all(|generation| generation.join("secs-design.json").is_file())
    );
    let failed_folder = generations
        .iter()
        .find(|generation| *generation != &first_folder)
        .unwrap()
        .clone();
    let mut retained_names = [
        first_folder
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        failed_folder
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ];
    retained_names.sort();
    assert_eq!(
        fs::read_to_string(applied.join("secs-retained-generations.txt")).unwrap(),
        format!("{}\n", retained_names.join("\n"))
    );
    let main_config = |folder: &Path| {
        fs::read_dir(folder.join("configs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.extension().and_then(|value| value.to_str()) == Some("yml")
                    && !path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .ends_with("_bypass.yml")
            })
            .unwrap()
    };
    let apply_success = |previous: &Path| {
        let (address, server) = ws_server(vec![
            reply("ValidateConfig", serde_json::json!("validated")),
            reply(
                "GetConfigFilePath",
                serde_json::json!(previous.to_string_lossy()),
            ),
            reply_ok("SetConfigFilePath"),
            reply_ok("Reload"),
        ]);
        set_apply(
            &service,
            CamillaApply {
                level: ApplyLevel::Apply,
                address,
                exe_path: None,
            },
            EqApoApply::default(),
        );
        let events = Arc::new(Events::default());
        let job = apply_camilla(&service, events.clone());
        let JobResult::Apply(result) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
            panic!("apply result is absent")
        };
        server.join().unwrap();
        result
    };

    let third = apply_success(&main_config(&failed_folder));
    assert!(first_folder.exists());
    assert!(failed_folder.exists());
    assert!(Path::new(&third.folder).exists());
    assert!(!applied.join("secs-retained-generations.txt").exists());

    let fourth = apply_success(&main_config(Path::new(&third.folder)));
    assert!(!first_folder.exists());
    assert!(!failed_folder.exists());
    assert!(Path::new(&third.folder).exists());
    assert!(Path::new(&fourth.folder).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_camilla_apply_retains_the_reported_previous_path_without_a_marker() {
    let root = root("camilla-failed-reported-previous");
    let fail_marker = Arc::new(AtomicBool::new(true));
    let service = calibrated_service_with_apply(
        &root,
        Deps::default(),
        Arc::new(FailingCamillaMarker {
            fail: fail_marker.clone(),
        }),
    );
    let applied = root.join("app-data/applied/camilladsp");
    let main_config = |folder: &Path| {
        fs::read_dir(folder.join("configs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.extension().and_then(|value| value.to_str()) == Some("yml")
                    && !path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .ends_with("_bypass.yml")
            })
            .unwrap()
    };
    let apply_success = |previous: &Path| {
        let (address, server) = ws_server(vec![
            reply("ValidateConfig", serde_json::json!("validated")),
            reply(
                "GetConfigFilePath",
                serde_json::json!(previous.to_string_lossy()),
            ),
            reply_ok("SetConfigFilePath"),
            reply_ok("Reload"),
        ]);
        set_apply(
            &service,
            CamillaApply {
                level: ApplyLevel::Apply,
                address,
                exe_path: None,
            },
            EqApoApply::default(),
        );
        let events = Arc::new(Events::default());
        let job = apply_camilla(&service, events.clone());
        let JobResult::Apply(result) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
            panic!("apply result is absent")
        };
        server.join().unwrap();
        result
    };

    let first = apply_success(Path::new("before.yml"));
    let first_folder = PathBuf::from(&first.folder);
    let first_config = main_config(&first_folder);
    assert!(
        !root
            .join("app-data/applied/camilladsp-current.txt")
            .exists()
    );

    let (address, server) = ws_server(vec![
        reply("ValidateConfig", serde_json::json!("validated")),
        reply(
            "GetConfigFilePath",
            serde_json::json!(first_config.to_string_lossy()),
        ),
        reply_ok("SetConfigFilePath"),
        rejected("Reload", "cannot start"),
        rejected("SetConfigFilePath", "cannot restore"),
    ]);
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address,
            exe_path: None,
        },
        EqApoApply::default(),
    );
    let events = Arc::new(Events::default());
    let failed = apply_camilla(&service, events.clone());
    assert!(matches!(
        events.wait(failed.job, JOB_TIMEOUT),
        JobEvent::Finished {
            status: JobStatus::Failed,
            ..
        }
    ));
    server.join().unwrap();
    let failed_folder = fs::read_dir(&applied)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir() && path != &first_folder)
        .unwrap();
    let failed_config = main_config(&failed_folder);

    fail_marker.store(false, Ordering::SeqCst);
    let third = apply_success(&failed_config);
    assert!(first_folder.exists());
    assert!(failed_folder.exists());
    assert!(Path::new(&third.folder).exists());

    let fourth = apply_success(&main_config(Path::new(&third.folder)));
    assert!(!first_folder.exists());
    assert!(!failed_folder.exists());
    assert!(Path::new(&third.folder).exists());
    assert!(Path::new(&fourth.folder).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn camilla_pruning_uses_the_reported_previous_path_after_a_marker_write_fails() {
    let root = root("camilla-stale-marker");
    let fail_marker = Arc::new(AtomicBool::new(false));
    let service = calibrated_service_with_apply(
        &root,
        Deps::default(),
        Arc::new(FailingCamillaMarker {
            fail: fail_marker.clone(),
        }),
    );
    let marker = root.join("app-data/applied/camilladsp-current.txt");
    let apply_once = |previous_path: &str| {
        let (address, server) = ws_server(vec![
            reply("ValidateConfig", serde_json::json!("validated")),
            reply("GetConfigFilePath", serde_json::json!(previous_path)),
            reply_ok("SetConfigFilePath"),
            reply_ok("Reload"),
        ]);
        set_apply(
            &service,
            CamillaApply {
                level: ApplyLevel::Apply,
                address,
                exe_path: None,
            },
            EqApoApply::default(),
        );
        let events = Arc::new(Events::default());
        let job = apply_camilla(&service, events.clone());
        let JobResult::Apply(result) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
            panic!("apply result is absent")
        };
        server.join().unwrap();
        result
    };
    let main_config = |folder: &str| {
        fs::read_dir(Path::new(folder).join("configs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.extension().and_then(|value| value.to_str()) == Some("yml")
                    && !path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .ends_with("_bypass.yml")
            })
            .unwrap()
    };

    let first = apply_once("before.yml");
    let first_config = main_config(&first.folder);
    let first_name = Path::new(&first.folder).file_name().unwrap().to_owned();
    assert_eq!(fs::read(&marker).unwrap(), first_name.as_encoded_bytes());

    fail_marker.store(true, Ordering::SeqCst);
    let second = apply_once(&first_config.to_string_lossy());
    let second_config = main_config(&second.folder);
    assert_eq!(fs::read(&marker).unwrap(), first_name.as_encoded_bytes());

    fail_marker.store(false, Ordering::SeqCst);
    let third = apply_once(&second_config.to_string_lossy());
    assert!(Path::new(&second.folder).exists());
    assert!(!Path::new(&first.folder).exists());
    assert!(Path::new(&third.folder).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn apply_camilla_gives_each_design_its_own_folder_so_reload_reads_its_firs() {
    // CamillaDSP's Reload rebuilds only filters whose definition changed, and a
    // Conv filter's definition is its absolute file name. A new design must
    // therefore name its FIRs in another folder, or the old ones keep playing.
    let root = root("camilla-designs");
    let service = calibrated_service(&root, Deps::default());
    let applied = root.join("app-data/applied/camilladsp");
    // Older releases applied every design into this folder itself.
    fs::create_dir_all(applied.join("configs")).unwrap();
    fs::write(applied.join("configs/secs_linear.yml"), b"old").unwrap();
    let apply_once = |service: &Service, previous: &Path| {
        let (address, server) = ws_server(vec![
            reply("ValidateConfig", serde_json::json!("validated")),
            reply(
                "GetConfigFilePath",
                serde_json::json!(previous.to_string_lossy()),
            ),
            reply_ok("SetConfigFilePath"),
            reply_ok("Reload"),
        ]);
        set_apply(
            service,
            CamillaApply {
                level: ApplyLevel::Apply,
                address,
                exe_path: None,
            },
            EqApoApply::default(),
        );
        let events = Arc::new(Events::default());
        let started = apply_camilla(service, events.clone());
        let JobResult::Apply(result) = succeeded(events.wait(started.job, JOB_TIMEOUT)) else {
            panic!("apply result is absent")
        };
        assert!(matches!(result.outcome, ApplyOutcome::Applied));
        (result, server.join().unwrap())
    };
    let main_config = |folder: &str| {
        fs::read_dir(Path::new(folder).join("configs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.extension().and_then(|value| value.to_str()) == Some("yml")
                    && !path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .ends_with("_bypass.yml")
            })
            .unwrap()
    };

    let old_config = applied.join("configs/secs_linear.yml");
    let (first, requests) = apply_once(&service, &old_config);
    assert_eq!(
        PathBuf::from(&first.folder),
        applied.join(format!("{}-1", &first.design_id[..16]))
    );
    assert!(requests[2].contains("SetConfigFilePath"));
    assert!(requests[2].contains(&first.design_id[..16]));
    assert!(applied.join("configs").exists());
    let first_config = main_config(&first.folder);
    let (again, _) = apply_once(&service, &first_config);
    assert_ne!(again.folder, first.folder);
    assert!(Path::new(&first.folder).exists());
    assert!(!applied.join("configs").exists());

    // A setting that changes only the FIRs: a new design and a new folder.
    ok(
        &service,
        Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
            edit: secs_types::settings_edit::SettingEdit::HfPhase { on: true },
        }),
    );
    let events = Arc::new(Events::default());
    let calibration = started(
        &service,
        Request::Calibrate(CalibrateParams::default()),
        events.clone(),
    );
    succeeded(events.wait(calibration.job, JOB_TIMEOUT));
    let again_config = main_config(&again.folder);
    let (second, requests) = apply_once(&service, &again_config);
    assert_ne!(second.design_id, first.design_id);
    assert_ne!(second.folder, first.folder);
    let second_yaml = fs::read_to_string(main_config(&second.folder)).unwrap();
    assert!(second_yaml.contains(&format!("secs-design {}", second.design_id)));
    assert!(requests[2].contains(&second.design_id[..16]));
    assert!(PathBuf::from(&second.folder).join("coeffs").is_dir());
    assert!(!Path::new(&first.folder).exists());
    assert!(Path::new(&again.folder).exists());
    let mut left: Vec<_> = fs::read_dir(&applied)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    left.sort();
    let mut expected = vec![PathBuf::from(&again.folder), PathBuf::from(&second.folder)];
    expected.sort();
    assert_eq!(left, expected);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn eqapo_apply_leaves_no_design_index_in_the_config_root_td153() {
    let root = root("eqapo-no-index");
    let config_root = root.join("EqualizerAPO/config");
    fs::create_dir_all(&config_root).unwrap();
    fs::write(config_root.join("config.txt"), "Preamp: -3 dB\n").unwrap();
    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let service = calibrated_service(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
    );
    set_apply(
        &service,
        CamillaApply::default(),
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );

    let events = Arc::new(Events::default());
    let job = started(&service, Request::ApplyEqapo, events.clone());
    succeeded(events.wait(job.job, JOB_TIMEOUT));
    let mut names = fs::read_dir(&config_root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["SECS2R", "config.txt", "config.txt.secs2r-backup"]);
    assert!(!config_root.join("designs.json").exists());
    assert!(!root.join("app-data/applied/designs.json").exists());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn camilla_apply_leaves_no_design_index_in_applied_td153() {
    let root = root("camilla-no-index");
    let service = calibrated_service_with_apply(
        &root,
        Deps::default(),
        Arc::new(DefaultReportApply {
            outcomes: Mutex::new(vec![ApplyOutcome::Applied]),
        }),
    );
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address: "127.0.0.1:1234".into(),
            exe_path: None,
        },
        EqApoApply::default(),
    );

    let events = Arc::new(Events::default());
    let job = apply_camilla(&service, events.clone());
    succeeded(events.wait(job.job, JOB_TIMEOUT));
    assert!(!root.join("app-data/applied/designs.json").exists());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn retire_failure_reaches_the_log_sink_td151() {
    let root = root("retire-log");
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink_lines = lines.clone();
    let apply = Arc::new(BreakRetirement::default());
    let service = calibrated_service_with_apply(
        &root,
        Deps {
            log: Arc::new(move |level, scope, line| {
                lock(&sink_lines).push((level, scope.to_owned(), line.to_owned()));
            }),
            ..Deps::default()
        },
        apply.clone(),
    );
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address: "127.0.0.1:1234".into(),
            exe_path: None,
        },
        EqApoApply::default(),
    );

    let mut folders = Vec::new();
    for _ in 0..3 {
        let events = Arc::new(Events::default());
        let job = apply_camilla(&service, events.clone());
        let JobResult::Apply(result) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
            panic!("apply result is absent")
        };
        folders.push(PathBuf::from(result.folder));
    }
    let previous_name = folders[1]
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let lines = lock(&lines);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].0, LogLevel::Error);
    assert_eq!(lines[0].1, "apply");
    assert!(lines[0].2.contains("retire"));
    // The adapter leaves a file where the applied folder was. Windows reads the
    // `retained` list under it as absent and fails while pruning, naming the kept
    // generations; Unix cannot read it (NotADirectory) and skips retirement.
    if cfg!(windows) {
        assert!(lines[0].2.contains(&previous_name), "{}", lines[0].2);
    } else {
        assert!(
            lines[0].2.contains("could not read retained"),
            "{}",
            lines[0].2
        );
    }
    drop(lines);

    let applied = root.join("app-data/applied/camilladsp");
    fs::remove_file(&applied).unwrap();
    fs::rename(lock(&apply.moved_root).take().unwrap(), &applied).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn applying_creates_a_missing_config_txt() {
    let root = root("missing-config");
    let folder = root.join("config");
    fs::create_dir(&folder).unwrap();
    let install = EqApoInstall {
        config_path: folder.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO".into(),
        variant: EqApoVariant::Official,
    };
    let service = calibrated_service_with_apply(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
        Arc::new(BreakRetirement::default()),
    );
    set_apply(
        &service,
        CamillaApply::default(),
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );
    let Response::ApplyStatus(status) = ok(&service, Request::ApplyStatus) else {
        panic!()
    };
    assert_eq!(status.eqapo.include, IncludeState::Absent);
    assert_eq!(status.eqapo.error, None);
    let events = Arc::new(Events::default());
    let job = started(&service, Request::ApplyEqapo, events.clone());
    succeeded(events.wait(job.job, JOB_TIMEOUT));
    assert_eq!(
        fs::read_to_string(folder.join("config.txt")).unwrap(),
        format!(
            "{}\n{}\n",
            secs_apply::eqapo::MARKER,
            secs_apply::eqapo::INCLUDE
        )
    );
    assert!(!folder.join("config.txt.secs2r-backup").exists());
    fs::remove_file(folder.join("config.txt")).unwrap();
    ok(&service, Request::RevertEqapo);
    assert!(!folder.join("config.txt").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn apply_eqapo_installs_reapplies_repairs_once_and_removes_stale_files() {
    let root = root("eqapo-apply");
    let config_root = root.join("EqualizerAPO/config");
    fs::create_dir_all(&config_root).unwrap();
    let original = "Preamp: -3 dB\n";
    fs::write(config_root.join("config.txt"), original).unwrap();
    fs::create_dir_all(config_root.join("SECS2R/old/nested")).unwrap();
    fs::write(config_root.join("SECS2R/stale.txt"), b"stale").unwrap();
    fs::write(config_root.join("SECS2R/old/nested/stale.txt"), b"stale").unwrap();
    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let service = calibrated_service(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
    );
    set_apply(
        &service,
        CamillaApply::default(),
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );

    let events = Arc::new(Events::default());
    let first_job = started(&service, Request::ApplyEqapo, events.clone());
    let JobResult::Apply(first) = succeeded(events.wait(first_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    assert!(matches!(first.outcome, ApplyOutcome::Applied));
    let bundle = config_root.join("SECS2R");
    let first_name = format!("{}-1", &first.design_id[..16]);
    let first_generation = bundle.join(&first_name);
    assert_eq!(
        fs::read_to_string(bundle.join("SECS.txt")).unwrap(),
        format!("Include: {first_name}\\config.txt\r\n")
    );
    assert!(first_generation.join("config.txt").is_file());
    assert!(first_generation.join("secs-design.json").is_file());
    assert!(bundle.join("stale.txt").exists());
    assert!(bundle.join("old").exists());
    assert_eq!(
        fs::read_to_string(config_root.join("config.txt.secs2r-backup")).unwrap(),
        original
    );
    assert_eq!(
        secs_apply::eqapo::include_state(
            &fs::read_to_string(config_root.join("config.txt")).unwrap()
        ),
        secs_apply::eqapo::IncludeState::Present
    );

    let events = Arc::new(Events::default());
    let second_job = started(&service, Request::ApplyEqapo, events.clone());
    let JobResult::Apply(second) = succeeded(events.wait(second_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    let second_name = format!("{}-2", &second.design_id[..16]);
    assert_eq!(
        fs::read_to_string(bundle.join("SECS.txt")).unwrap(),
        format!("Include: {second_name}\\config.txt\r\n")
    );
    assert!(first_generation.exists());
    assert!(bundle.join(&second_name).join("config.txt").is_file());
    assert!(!bundle.join("stale.txt").exists());
    assert!(!bundle.join("old").exists());

    fs::write(
        config_root.join("config.txt"),
        format!("Preamp: -6 dB\n{}\n", secs_apply::eqapo::MARKER),
    )
    .unwrap();
    let events = Arc::new(Events::default());
    let repair_job = started(&service, Request::ApplyEqapo, events.clone());
    let JobResult::Apply(third) = succeeded(events.wait(repair_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    assert!(!first_generation.exists());
    assert!(bundle.join(&second_name).exists());
    assert!(Path::new(&third.folder).exists());
    assert_eq!(
        secs_apply::eqapo::include_state(
            &fs::read_to_string(config_root.join("config.txt")).unwrap()
        ),
        secs_apply::eqapo::IncludeState::Present
    );
    assert_eq!(
        fs::read_to_string(config_root.join("config.txt.secs2r-backup")).unwrap(),
        original,
        "the first backup was replaced"
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn applied_eqapo_manifest_names_every_installed_file_with_size_and_hash() {
    let root = root("eqapo-manifest");
    let config_root = root.join("EqualizerAPO/config");
    fs::create_dir_all(&config_root).unwrap();
    fs::write(config_root.join("config.txt"), "Preamp: -3 dB\n").unwrap();
    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let service = calibrated_service(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
    );
    set_apply(
        &service,
        CamillaApply::default(),
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );
    let events = Arc::new(Events::default());
    let job = started(&service, Request::ApplyEqapo, events.clone());
    let JobResult::Apply(result) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    let generation = PathBuf::from(result.folder);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(generation.join("secs-design.json")).unwrap()).unwrap();
    let files = manifest["files"].as_array().unwrap();
    assert!(!files.is_empty());
    for record in files {
        let path = generation.join(record["path"].as_str().unwrap());
        let bytes = fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert_eq!(record["bytes"].as_u64().unwrap(), bytes.len() as u64);
        let digest = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        assert_eq!(record["sha256"].as_str().unwrap(), digest);
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn a_junction_target_is_refused_like_a_symlink_td197() {
    let root = root("eqapo-junction-target");
    let config_root = root.join("EqualizerAPO").join("config");
    let outside = root.join("outside");
    fs::create_dir_all(&config_root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(config_root.join("config.txt"), "Preamp: -3 dB\n").unwrap();
    let junction = config_root.join("SECS2R");
    let output = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "mklink /J failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let service = calibrated_service(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
    );
    set_apply(
        &service,
        CamillaApply::default(),
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );
    let events = Arc::new(Events::default());
    let job = started(&service, Request::ApplyEqapo, events.clone());
    let JobEvent::Finished {
        status: JobStatus::Failed,
        error: Some(error),
        ..
    } = events.wait(job.job, JOB_TIMEOUT)
    else {
        panic!("junction deployment target must be refused")
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(
        error.detail,
        "deployment root must not be a link or junction"
    );
    assert_eq!(error.params["path"], junction.to_string_lossy());

    fs::remove_dir(&junction).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn apply_eqapo_prunes_a_link_without_touching_its_target() {
    let root = root("eqapo-linked-stale");
    let config_root = root.join("EqualizerAPO/config");
    let outside = root.join("outside");
    fs::create_dir_all(config_root.join("SECS2R")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(config_root.join("config.txt"), "Preamp: -3 dB\n").unwrap();
    fs::write(outside.join("sentinel.txt"), b"outside").unwrap();
    let link = config_root.join("SECS2R/linked");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(windows)]
    if let Err(symlink_error) = std::os::windows::fs::symlink_dir(&outside, &link) {
        // Without the symlink privilege a junction stands in: a directory reparse
        // point too, which retirement must remove without following. mklink takes
        // only backslashes.
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let output = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(native(&link))
            .arg(native(&outside))
            .output()
            .expect("run mklink /J after symlink_dir failed");
        assert!(
            output.status.success(),
            "symlink_dir failed ({symlink_error}); mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let service = calibrated_service(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
    );
    set_apply(
        &service,
        CamillaApply::default(),
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );
    // Retirement starts once a previous generation exists (the second apply),
    // as in `apply_eqapo_installs_reapplies_repairs_once_and_removes_stale_files`.
    for _ in 0..2 {
        let events = Arc::new(Events::default());
        let job = started(&service, Request::ApplyEqapo, events.clone());
        succeeded(events.wait(job.job, JOB_TIMEOUT));
    }

    assert_eq!(fs::read(outside.join("sentinel.txt")).unwrap(), b"outside");
    assert!(fs::symlink_metadata(&link).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_eqapo_include_repair_keeps_every_generation_the_entry_has_referenced() {
    let root = root("eqapo-switch-failure");
    let config_root = root.join("EqualizerAPO/config");
    fs::create_dir_all(&config_root).unwrap();
    fs::write(config_root.join("config.txt"), "Preamp: -3 dB\n").unwrap();
    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let fail = Arc::new(AtomicBool::new(false));
    let service = calibrated_service_with_apply(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
        Arc::new(FailingEqapoSwitch {
            fail: fail.clone(),
            break_restore: None,
        }),
    );
    set_apply(
        &service,
        CamillaApply::default(),
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );

    let events = Arc::new(Events::default());
    let first_job = started(&service, Request::ApplyEqapo, events.clone());
    let JobResult::Apply(first) = succeeded(events.wait(first_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    let applied = config_root.join("SECS2R");
    let entry_before = fs::read(applied.join("SECS.txt")).unwrap();
    let previous = applied.join(format!("{}-1", &first.design_id[..16]));
    assert!(previous.join("config.txt").is_file());

    fail.store(true, Ordering::SeqCst);
    let events = Arc::new(Events::default());
    let failed_job = started(&service, Request::ApplyEqapo, events.clone());
    assert!(matches!(
        events.wait(failed_job.job, JOB_TIMEOUT),
        JobEvent::Finished {
            status: JobStatus::Failed,
            error: Some(IpcError {
                code: ErrorCode::ApplyFailed,
                ..
            }),
            ..
        }
    ));
    assert_eq!(fs::read(applied.join("SECS.txt")).unwrap(), entry_before);
    assert!(previous.join("config.txt").is_file());
    let mut generations: Vec<_> = fs::read_dir(&applied)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    generations.sort();
    let failed = applied.join(format!("{}-2", &first.design_id[..16]));
    assert_eq!(generations, [previous.clone(), failed.clone()]);
    let mut retained_names = [
        previous.file_name().unwrap().to_string_lossy().into_owned(),
        failed.file_name().unwrap().to_string_lossy().into_owned(),
    ];
    retained_names.sort();
    assert_eq!(
        fs::read_to_string(applied.join("secs-retained-generations.txt")).unwrap(),
        format!("{}\n", retained_names.join("\n"))
    );

    fail.store(false, Ordering::SeqCst);
    let events = Arc::new(Events::default());
    let third_job = started(&service, Request::ApplyEqapo, events.clone());
    let JobResult::Apply(third) = succeeded(events.wait(third_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    assert!(previous.exists());
    assert!(failed.exists());
    assert!(Path::new(&third.folder).exists());
    assert!(!applied.join("secs-retained-generations.txt").exists());

    let events = Arc::new(Events::default());
    let fourth_job = started(&service, Request::ApplyEqapo, events.clone());
    let JobResult::Apply(fourth) = succeeded(events.wait(fourth_job.job, JOB_TIMEOUT)) else {
        panic!("apply result is absent")
    };
    assert!(!previous.exists());
    assert!(!failed.exists());
    assert!(Path::new(&third.folder).exists());
    assert!(Path::new(&fourth.folder).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_eqapo_generation_install_preserves_every_previous_byte() {
    let root = root("eqapo-generation-install-failure");
    let config_root = root.join("EqualizerAPO/config");
    fs::create_dir_all(&config_root).unwrap();
    fs::write(config_root.join("config.txt"), "Preamp: -3 dB\n").unwrap();
    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let fail = Arc::new(AtomicBool::new(false));
    let service = calibrated_service_with_apply(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
        Arc::new(FailingGenerationInstall { fail: fail.clone() }),
    );
    set_apply(
        &service,
        CamillaApply::default(),
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );
    let events = Arc::new(Events::default());
    let first_job = started(&service, Request::ApplyEqapo, events.clone());
    succeeded(events.wait(first_job.job, JOB_TIMEOUT));
    let applied = config_root.join("SECS2R");
    let before = snapshot_files(&applied);

    fail.store(true, Ordering::SeqCst);
    let events = Arc::new(Events::default());
    let failed_job = started(&service, Request::ApplyEqapo, events.clone());
    assert!(matches!(
        events.wait(failed_job.job, JOB_TIMEOUT),
        JobEvent::Finished {
            status: JobStatus::Failed,
            error: Some(IpcError {
                code: ErrorCode::ApplyFailed,
                ..
            }),
            ..
        }
    ));
    assert_eq!(snapshot_files(&applied), before);
    let generations = fs::read_dir(&applied)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            path.is_dir().then_some(path)
        })
        .collect::<Vec<_>>();
    assert_eq!(generations.len(), 1);
    fs::remove_dir_all(root).unwrap();
}

/// What an apply stages beside its folder goes when the folder refuses the
/// generation: a file has its name.
#[test]
fn an_apply_that_cannot_install_leaves_no_staging_folder_td311() {
    let root = root("apply-staging");
    let config_root = root.join("EqualizerAPO/config");
    fs::create_dir_all(&config_root).unwrap();
    fs::write(config_root.join("SECS2R"), b"a file").unwrap();
    let applied = root.join("app-data/applied");
    fs::create_dir_all(&applied).unwrap();
    fs::write(applied.join("camilladsp"), b"a file").unwrap();
    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let service = calibrated_service(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
    );
    set_apply(
        &service,
        CamillaApply {
            level: ApplyLevel::Apply,
            address: "127.0.0.1:1234".into(),
            exe_path: None,
        },
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );
    for (request, folder, name) in [
        (Request::ApplyEqapo, &config_root, "SECS2R"),
        (
            Request::ApplyCamilla(ApplyCamillaParams {
                camilla_devices: Some(apply_devices()),
            }),
            &applied,
            "camilladsp",
        ),
    ] {
        let events = Arc::new(Events::default());
        let job = started(&service, request, events.clone());
        assert!(matches!(
            events.wait(job.job, JOB_TIMEOUT),
            JobEvent::Finished {
                status: JobStatus::Failed,
                ..
            }
        ));
        let left = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(left, [name]);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_eqapo_restore_keeps_the_generation_the_entry_may_reference() {
    let root = root("eqapo-restore-failure");
    let config_root = root.join("EqualizerAPO/config");
    fs::create_dir_all(&config_root).unwrap();
    fs::write(config_root.join("config.txt"), "Preamp: -3 dB\n").unwrap();
    let install = EqApoInstall {
        config_path: config_root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let fail = Arc::new(AtomicBool::new(false));
    let entry = config_root.join("SECS2R/SECS.txt");
    let service = calibrated_service_with_apply(
        &root,
        Deps {
            eqapo_install: Arc::new(move || Some(install.clone())),
            ..Deps::default()
        },
        Arc::new(FailingEqapoSwitch {
            fail: fail.clone(),
            break_restore: Some(entry.clone()),
        }),
    );
    set_apply(
        &service,
        CamillaApply::default(),
        EqApoApply {
            level: ApplyLevel::Apply,
        },
    );
    let events = Arc::new(Events::default());
    let first_job = started(&service, Request::ApplyEqapo, events.clone());
    succeeded(events.wait(first_job.job, JOB_TIMEOUT));

    fail.store(true, Ordering::SeqCst);
    let events = Arc::new(Events::default());
    let failed_job = started(&service, Request::ApplyEqapo, events.clone());
    let JobEvent::Finished {
        status: JobStatus::Failed,
        error: Some(error),
        ..
    } = events.wait(failed_job.job, JOB_TIMEOUT)
    else {
        panic!("apply must fail")
    };
    assert!(error.detail.contains("rollback failed"));
    let generations = fs::read_dir(config_root.join("SECS2R"))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            path.is_dir()
                .then_some(path)
                .filter(|path| path.file_name().unwrap() != "SECS.txt")
        })
        .collect::<Vec<_>>();
    assert_eq!(generations.len(), 2);
    assert!(
        generations
            .iter()
            .all(|generation| generation.join("config.txt").is_file())
    );
    fs::remove_dir_all(root).unwrap();
}

fn assert_eqapo_config_encoding_error(name: &str, bytes: &[u8]) {
    let root = root(name);
    let config = root.join("config.txt");
    fs::write(&config, bytes).unwrap();
    let install = EqApoInstall {
        config_path: root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO/current".into(),
        variant: EqApoVariant::Official,
    };
    // CamillaDSP and the managed service have nothing to do with this file.
    let running = CamillaStatus {
        version: "3.0.0".into(),
        state: "Running".into(),
        stop_reason: None,
        title: None,
        description: None,
        config_path: None,
        capture_rate: None,
        clipped_samples: None,
        processing_load_pct: None,
        playback_peak_db: None,
    };
    let service = Service::new(Deps {
        eqapo_install: Arc::new(move || Some(install.clone())),
        apply: Arc::new(AnsweringCamilla {
            status: running.clone(),
        }),
        managed_host: Arc::new(RecordingManagedHost {
            state: ServiceState::Running,
            status: host_status(),
            requests: Arc::default(),
        }),
        ..Deps::default()
    });

    let Response::ApplyStatus(status) = ok(&service, Request::ApplyStatus) else {
        panic!()
    };
    assert_eq!(status.camilla.status, Some(running));
    assert_eq!(status.host_status, Some(Box::new(host_status())));
    assert!(status.eqapo.installed);
    assert_eq!(
        status.eqapo.config_path.as_deref(),
        Some(root.to_string_lossy().as_ref())
    );
    let error = status.eqapo.error.expect("the file cannot be read");
    assert_eq!(error.code, ErrorCode::ApplyFailed);
    assert_eq!(
        error.params.get("reason").map(String::as_str),
        Some("config_encoding")
    );
    assert_eq!(
        error.params.get("path").map(String::as_str),
        Some(config.to_string_lossy().as_ref())
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn latin1_config_txt_is_reported_as_an_encoding_problem_td199() {
    assert_eqapo_config_encoding_error("latin1-config", b"# caf\xe9\r\nInclude: x\r\n");
}

#[test]
fn utf16_config_txt_is_reported_as_an_encoding_problem_td199() {
    assert_eqapo_config_encoding_error(
        "utf16-config",
        &[0xff, 0xfe, b'#', 0, b' ', 0, b'x', 0, b'\r', 0, b'\n', 0],
    );
}

#[test]
fn relative_eqapo_config_path_is_unsupported_td200() {
    let relative = PathBuf::from(format!(
        "relative-eqapo-{}-{}/config",
        std::process::id(),
        TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let relative_root = relative.parent().unwrap().to_path_buf();
    let _ = fs::remove_dir_all(&relative_root);
    let install = EqApoInstall {
        config_path: relative.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO/current".into(),
        variant: EqApoVariant::Official,
    };
    let service = Service::new(Deps {
        eqapo_install: Arc::new(move || Some(install.clone())),
        apply: Arc::new(MainConfigApply::default()),
        ..Deps::default()
    });

    let Response::ApplyStatus(status) = ok(&service, Request::ApplyStatus) else {
        panic!()
    };
    assert!(status.eqapo.installed);
    let error = status
        .eqapo
        .error
        .expect("a relative Equalizer APO config path must be rejected");
    assert_eq!(error.code, ErrorCode::Unsupported);
    assert_eq!(
        error.params.get("reason").map(String::as_str),
        Some("eqapo_config_path")
    );
    assert!(!relative_root.exists());
}

#[test]
fn eqapo_status_reads_injected_install_and_applied_manifest() {
    let root = root("status");
    fs::write(
        root.join("config.txt"),
        format!(
            "{}\n{}\n",
            secs_apply::eqapo::MARKER,
            secs_apply::eqapo::INCLUDE
        ),
    )
    .unwrap();
    fs::create_dir_all(root.join("SECS2R/abc-1")).unwrap();
    fs::write(
        root.join("SECS2R/SECS.txt"),
        "Include: abc-1\\config.txt\r\n",
    )
    .unwrap();
    fs::write(
        root.join("SECS2R/abc-1/secs-design.json"),
        br#"{"design_id":"abc"}"#,
    )
    .unwrap();
    let install = EqApoInstall {
        config_path: root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO-XT/current".into(),
        variant: EqApoVariant::Xt,
    };
    let service = Service::new(Deps {
        eqapo_install: Arc::new(move || Some(install.clone())),
        apply: Arc::new(MainConfigApply::default()),
        ..Deps::default()
    });
    let Response::ApplyStatus(status) = ok(&service, Request::ApplyStatus) else {
        panic!()
    };
    assert!(status.eqapo.installed);
    assert_eq!(status.eqapo.variant, EqApoVariant::Xt);
    assert_eq!(status.eqapo.include, IncludeState::Present);
    assert_eq!(status.eqapo.error, None);
    assert_eq!(status.eqapo.applied_design_id.as_deref(), Some("abc"));

    fs::remove_file(root.join("SECS2R/SECS.txt")).unwrap();
    fs::write(
        root.join("SECS2R/secs-design.json"),
        br#"{"design_id":"flat"}"#,
    )
    .unwrap();
    let Response::ApplyStatus(status) = ok(&service, Request::ApplyStatus) else {
        panic!()
    };
    assert_eq!(status.eqapo.applied_design_id.as_deref(), Some("flat"));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn eqapo_status_refuses_a_junction_design_folder() {
    let root = root("status-junction-design");
    let bundle = root.join("SECS2R");
    let outside = root.join("outside");
    fs::create_dir_all(&bundle).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(root.join("config.txt"), b"").unwrap();
    fs::write(bundle.join("SECS.txt"), b"Include: linked\\config.txt\r\n").unwrap();
    fs::write(
        outside.join("secs-design.json"),
        br#"{"design_id":"outside"}"#,
    )
    .unwrap();
    let junction = bundle.join("linked");
    let output = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "mklink /J failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let install = EqApoInstall {
        config_path: root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO/current".into(),
        variant: EqApoVariant::Official,
    };
    let service = Service::new(Deps {
        eqapo_install: Arc::new(move || Some(install.clone())),
        apply: Arc::new(MainConfigApply::default()),
        ..Deps::default()
    });

    let Response::ApplyStatus(status) = ok(&service, Request::ApplyStatus) else {
        panic!()
    };
    assert_eq!(status.eqapo.applied_design_id, None);

    fs::remove_dir(&junction).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn revert_eqapo_removes_only_the_managed_pair_and_keeps_bundle() {
    let root = root("revert");
    fs::create_dir_all(root.join("SECS2R")).unwrap();
    fs::write(root.join("SECS2R/keep.txt"), b"keep").unwrap();
    fs::write(
        root.join("config.txt"),
        format!(
            "Preamp: -3 dB\n{}\n{}\n",
            secs_apply::eqapo::MARKER,
            secs_apply::eqapo::INCLUDE
        ),
    )
    .unwrap();
    let install = EqApoInstall {
        config_path: root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO".into(),
        variant: EqApoVariant::Official,
    };
    let service = Service::new(Deps {
        eqapo_install: Arc::new(move || Some(install.clone())),
        apply: Arc::new(NativeApply),
        ..Deps::default()
    });
    assert_eq!(
        ok(&service, Request::RevertEqapo),
        Response::RevertEqapo(())
    );
    assert_eq!(
        fs::read_to_string(root.join("config.txt")).unwrap(),
        "Preamp: -3 dB\n"
    );
    assert_eq!(fs::read(root.join("SECS2R/keep.txt")).unwrap(), b"keep");
    fs::remove_dir_all(root).unwrap();
}

/// An installed Equalizer APO whose `config.txt` carries SECS 2R's lines.
fn eqapo_with_lines(root: &Path) -> (PathBuf, String, EqApoInstall) {
    let config = root.join("config.txt");
    let text = format!(
        "Preamp: -3 dB\n{}\n{}\n",
        secs_apply::eqapo::MARKER,
        secs_apply::eqapo::INCLUDE
    );
    fs::write(&config, &text).unwrap();
    let install = EqApoInstall {
        config_path: root.to_string_lossy().into_owned(),
        install_path: "EqualizerAPO".into(),
        variant: EqApoVariant::Official,
    };
    (config, text, install)
}

fn service_with_host(install: EqApoInstall, host: &Arc<ManagingHost>) -> Service {
    Service::new(Deps {
        eqapo_install: Arc::new(move || Some(install.clone())),
        apply: Arc::new(NativeApply),
        managed_host: host.clone(),
        ..Deps::default()
    })
}

fn refused(service: &Service, request: Request) -> IpcError {
    let Envelope::Err(error) = service.call(request.clone(), Arc::new(NoEvents)) else {
        panic!("{request:?} must be refused")
    };
    error
}

#[test]
fn revert_releases_equalizer_apo_before_it_takes_the_line_out_td290() {
    let root = root("revert-managed");
    let (config, text, install) = eqapo_with_lines(&root);
    let host = Arc::new(ManagingHost::new(config.clone()));
    let service = service_with_host(install, &host);

    ok(&service, Request::RevertEqapo);

    assert_eq!(host.managed(), (true, false), "CamillaDSP stays managed");
    assert_eq!(
        lock(&host.config_at_release).as_deref(),
        Some(text.as_str()),
        "a service still watching config.txt would put the line back"
    );
    assert_eq!(fs::read_to_string(&config).unwrap(), "Preamp: -3 dB\n");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn revert_leaves_config_txt_alone_when_management_cannot_end_td290() {
    let root = root("revert-refused");
    let (config, text, install) = eqapo_with_lines(&root);
    let cases = [
        (
            "host_release",
            ManagingHost {
                refuse_release: true,
                ..ManagingHost::new(config.clone())
            },
        ),
        ("host_outdated", {
            let host = ManagingHost::new(config.clone());
            lock(&host.status).protocol = 0;
            host
        }),
    ];
    for (reason, host) in cases {
        let host = Arc::new(host);
        let service = service_with_host(install.clone(), &host);

        let error = refused(&service, Request::RevertEqapo);

        assert_eq!(error.code, ErrorCode::ApplyFailed, "{reason}");
        assert_eq!(
            error.params.get("reason").map(String::as_str),
            Some(reason),
            "{error:?}"
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), text, "{reason}");
        assert_eq!(host.managed(), (true, true), "{reason}");
    }
    fs::remove_dir_all(root).unwrap();
}

/// The CLI keeps no settings, so the stored level says nothing about what the
/// service took over: a service that does not say is never assumed to be idle.
#[test]
fn revert_is_refused_at_every_level_while_the_service_does_not_say_td290() {
    let root = root("revert-silent");
    let (config, text, install) = eqapo_with_lines(&root);
    for (state, silent) in [
        (ServiceState::Stopped, false),
        (ServiceState::Unreachable, false),
        (ServiceState::Running, true),
    ] {
        for level in [ApplyLevel::Files, ApplyLevel::Apply, ApplyLevel::Manage] {
            let host = Arc::new(ManagingHost {
                state,
                silent,
                ..ManagingHost::new(config.clone())
            });
            let service = service_with_host(install.clone(), &host);
            set_apply(&service, CamillaApply::default(), EqApoApply { level });

            let error = refused(&service, Request::RevertEqapo);

            assert_eq!(
                error.params.get("reason").map(String::as_str),
                Some("host_unreachable"),
                "{state:?} {level:?} {error:?}"
            );
            assert_eq!(fs::read_to_string(&config).unwrap(), text);
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn revert_keeps_what_was_written_to_config_txt_while_the_service_let_go_td290() {
    let root = root("revert-meanwhile");
    let (config, text, install) = eqapo_with_lines(&root);
    let host = Arc::new(ManagingHost::new(config.clone()));
    host.meanwhile.set({
        let config = config.clone();
        let text = text.replace("Preamp: -3 dB", "Preamp: -6 dB");
        move || fs::write(config, text).unwrap()
    });
    ok(
        &service_with_host(install.clone(), &host),
        Request::RevertEqapo,
    );
    assert_eq!(fs::read_to_string(&config).unwrap(), "Preamp: -6 dB\n");

    // The service's own repair can put the lines back just before it lets go.
    fs::write(&config, "Preamp: -3 dB\n").unwrap();
    let host = Arc::new(ManagingHost::new(config.clone()));
    host.meanwhile.set({
        let config = config.clone();
        move || fs::write(config, text).unwrap()
    });
    ok(&service_with_host(install, &host), Request::RevertEqapo);
    assert_eq!(fs::read_to_string(&config).unwrap(), "Preamp: -3 dB\n");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn revert_leaves_a_target_managed_that_came_after_the_status_td290() {
    let root = root("revert-other");
    let (config, _, install) = eqapo_with_lines(&root);
    let host = Arc::new(ManagingHost::new(config));
    lock(&host.status).managed.camilla = None;

    ok(&service_with_host(install, &host), Request::RevertEqapo);

    assert_eq!(
        *lock(&host.releases),
        [HostRequest::ReleaseTarget {
            target: HostTarget::Eqapo
        }]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn revert_works_with_an_older_service_that_manages_nothing_else_td290() {
    let root = root("revert-older");
    let (config, _, install) = eqapo_with_lines(&root);
    let host = Arc::new(ManagingHost::new(config.clone()));
    {
        let mut status = lock(&host.status);
        status.protocol = 0;
        status.managed.camilla = None;
    }

    ok(&service_with_host(install, &host), Request::RevertEqapo);

    assert_eq!(*lock(&host.releases), [HostRequest::StopManaging]);
    assert_eq!(fs::read_to_string(&config).unwrap(), "Preamp: -3 dB\n");
    fs::remove_dir_all(root).unwrap();
}

fn managed_levels() -> ApplySettings {
    ApplySettings {
        camilla: CamillaApply {
            level: ApplyLevel::Manage,
            address: "127.0.0.1:1234".into(),
            exe_path: Some(r"C:\CamillaDSP\camilladsp.exe".into()),
        },
        eqapo: EqApoApply {
            level: ApplyLevel::Manage,
        },
    }
}

fn stored_apply(service: &Service) -> ApplySettings {
    let Response::AppSettingsGet(settings) = ok(service, Request::AppSettingsGet) else {
        panic!()
    };
    settings.apply
}

#[test]
fn leaving_the_manage_level_releases_that_target_first_td291() {
    let host = Arc::new(ManagingHost::new("unused".into()));
    let service = Service::new(Deps {
        managed_host: host.clone(),
        ..Deps::default()
    });
    let mut settings = managed_levels();
    ok(&service, Request::ApplySettingsSet(settings.clone()));
    assert_eq!(host.managed(), (true, true));

    settings.camilla.address = "127.0.0.1:4321".into();
    ok(&service, Request::ApplySettingsSet(settings.clone()));
    assert_eq!(host.managed(), (true, true), "the level did not change");

    settings.camilla.level = ApplyLevel::Apply;
    ok(&service, Request::ApplySettingsSet(settings.clone()));
    assert_eq!(host.managed(), (false, true));
    assert_eq!(stored_apply(&service), settings);

    // The same levels arrive with the whole app settings too.
    let Response::AppSettingsGet(mut app) = ok(&service, Request::AppSettingsGet) else {
        panic!()
    };
    app.apply.eqapo.level = ApplyLevel::Files;
    ok(
        &service,
        Request::AppSettingsSet(AppSettingsParams {
            settings: app.clone(),
        }),
    );
    assert_eq!(host.managed(), (false, false));
    assert_eq!(stored_apply(&service), app.apply);
}

/// The CLI keeps no settings: every `apply` starts at the default level and
/// loads its design into the CamillaDSP that the service is running.
#[test]
fn choosing_a_level_from_anywhere_but_manage_ends_no_management_td291() {
    let host = Arc::new(ManagingHost::new("unused".into()));
    let service = Service::new(Deps {
        managed_host: host.clone(),
        ..Deps::default()
    });
    let mut settings = ApplySettings::default();
    settings.camilla.level = ApplyLevel::Apply;
    ok(&service, Request::ApplySettingsSet(settings));
    assert_eq!(host.managed(), (true, true));
}

#[test]
fn the_level_stays_when_the_service_does_not_let_go_td291() {
    let mut outdated = ManagingHost::new("unused".into());
    outdated.status.get_mut().unwrap().protocol = 0;
    let cases = [
        (
            "host_release",
            ManagingHost {
                refuse_release: true,
                ..ManagingHost::new("unused".into())
            },
        ),
        ("host_outdated", outdated),
        (
            "host_unreachable",
            ManagingHost {
                state: ServiceState::Stopped,
                ..ManagingHost::new("unused".into())
            },
        ),
    ];
    for (reason, host) in cases {
        let host = Arc::new(host);
        let service = Service::new(Deps {
            managed_host: host.clone(),
            ..Deps::default()
        });
        let settings = managed_levels();
        ok(&service, Request::ApplySettingsSet(settings.clone()));

        let mut lowered = settings.clone();
        lowered.camilla.level = ApplyLevel::Files;
        let error = refused(&service, Request::ApplySettingsSet(lowered));

        assert_eq!(
            error.params.get("reason").map(String::as_str),
            Some(reason),
            "{error:?}"
        );
        assert_eq!(stored_apply(&service), settings, "{reason}");
        assert_eq!(host.managed(), (true, true), "{reason}");
    }
}

#[test]
fn leaving_the_manage_level_for_both_targets_is_one_request_td291() {
    let mut lowered = managed_levels();
    lowered.camilla.level = ApplyLevel::Apply;
    lowered.eqapo.level = ApplyLevel::Files;
    for refuse_release in [true, false] {
        let host = Arc::new(ManagingHost {
            refuse_release,
            ..ManagingHost::new("unused".into())
        });
        let service = Service::new(Deps {
            managed_host: host.clone(),
            ..Deps::default()
        });
        ok(&service, Request::ApplySettingsSet(managed_levels()));

        let answer = service.call(
            Request::ApplySettingsSet(lowered.clone()),
            Arc::new(NoEvents),
        );

        assert_eq!(matches!(answer, Envelope::Err(_)), refuse_release);
        assert_eq!(*lock(&host.releases), [HostRequest::StopManaging]);
        assert_eq!(host.managed(), (refuse_release, refuse_release));
        assert_eq!(
            stored_apply(&service),
            if refuse_release {
                managed_levels()
            } else {
                lowered.clone()
            }
        );
    }
}

#[test]
fn settings_that_cannot_be_stored_end_no_management_td291() {
    let host = Arc::new(ManagingHost::new("unused".into()));
    let service = Service::new(Deps {
        managed_host: host.clone(),
        ..Deps::default()
    });
    ok(&service, Request::ApplySettingsSet(managed_levels()));
    let Response::AppSettingsGet(mut app) = ok(&service, Request::AppSettingsGet) else {
        panic!()
    };
    app.apply.camilla.level = ApplyLevel::Files;
    app.last_window_size = Some((0, 600));

    let error = refused(
        &service,
        Request::AppSettingsSet(AppSettingsParams { settings: app }),
    );

    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(host.managed(), (true, true));
    assert_eq!(stored_apply(&service), managed_levels());
}

#[test]
fn a_level_change_keeps_settings_stored_while_the_service_let_go_td291() {
    let host = Arc::new(ManagingHost::new("unused".into()));
    let service = Arc::new(Service::new(Deps {
        managed_host: host.clone(),
        ..Deps::default()
    }));
    ok(&service, Request::ApplySettingsSet(managed_levels()));
    host.meanwhile.set({
        let service = service.clone();
        move || {
            let Response::AppSettingsGet(mut app) = ok(&service, Request::AppSettingsGet) else {
                panic!()
            };
            app.last_window_size = Some((1234, 567));
            ok(
                &service,
                Request::AppSettingsSet(AppSettingsParams { settings: app }),
            );
        }
    });
    let mut lowered = managed_levels();
    lowered.camilla.level = ApplyLevel::Files;

    ok(&service, Request::ApplySettingsSet(lowered.clone()));

    let Response::AppSettingsGet(app) = ok(&service, Request::AppSettingsGet) else {
        panic!()
    };
    assert_eq!(app.last_window_size, Some((1234, 567)));
    assert_eq!(app.apply, lowered);
}

/// Applies `times` designs to a CamillaDSP that reports the one before, and
/// returns their folders. The service manages the first from then on.
fn apply_while_the_first_stays_managed(
    name: &str,
    after_first: ServiceState,
) -> (PathBuf, Vec<PathBuf>) {
    let root = root(name);
    let host = Arc::new(Mutex::new(ManagingHost::new("unused".into())));
    {
        let mut host = lock(&host);
        host.state = ServiceState::NotInstalled;
    }
    let service = calibrated_service(
        &root,
        Deps {
            managed_host: Arc::new(SharedHost(host.clone())),
            ..Deps::default()
        },
    );
    let mut folders: Vec<PathBuf> = Vec::new();
    for _ in 0..3 {
        let previous = folders.last().map_or_else(
            || "before.yml".into(),
            |folder: &PathBuf| folder.join("configs/secs_mixed.yml"),
        );
        let (address, server) = ws_server(vec![
            reply("ValidateConfig", serde_json::json!("validated")),
            reply(
                "GetConfigFilePath",
                serde_json::json!(previous.to_string_lossy()),
            ),
            reply_ok("SetConfigFilePath"),
            reply_ok("Reload"),
        ]);
        set_apply(
            &service,
            CamillaApply {
                level: ApplyLevel::Apply,
                address,
                exe_path: None,
            },
            EqApoApply::default(),
        );
        let events = Arc::new(Events::default());
        let job = apply_camilla(&service, events.clone());
        let JobResult::Apply(result) = succeeded(events.wait(job.job, JOB_TIMEOUT)) else {
            panic!("apply result is absent")
        };
        server.join().unwrap();
        folders.push(PathBuf::from(&result.folder));
        let mut host = lock(&host);
        host.state = after_first;
        host.status
            .get_mut()
            .unwrap()
            .managed
            .camilla
            .as_mut()
            .unwrap()
            .config_path = folders[0]
            .join("configs/secs_mixed.yml")
            .to_string_lossy()
            .into_owned();
    }
    (root, folders)
}

/// Lets a test change the service between two requests.
#[derive(Debug)]
struct SharedHost(Arc<Mutex<ManagingHost>>);

impl ManagedHostAdapter for SharedHost {
    fn service_state(&self) -> ServiceState {
        lock(&self.0).service_state()
    }

    fn call(&self, request: &HostRequest) -> Result<HostResponse, IpcError> {
        lock(&self.0).call(request)
    }

    fn install(&self) -> Result<(), IpcError> {
        Ok(())
    }

    fn uninstall(&self) -> Result<(), IpcError> {
        Ok(())
    }
}

#[test]
fn applying_keeps_the_files_the_service_would_restart_with_td291() {
    // A service from before 1.0 can still manage a design the app no longer does.
    let (root, folders) =
        apply_while_the_first_stays_managed("managed-generation", ServiceState::Running);
    assert!(folders.iter().all(|folder| folder.is_dir()), "{folders:?}");
    fs::remove_dir_all(root).unwrap();

    // Its files are unknown while it cannot be asked: none are removed.
    let (root, folders) =
        apply_while_the_first_stays_managed("silent-generation", ServiceState::Stopped);
    assert!(folders.iter().all(|folder| folder.is_dir()), "{folders:?}");
    fs::remove_dir_all(root).unwrap();

    let (root, folders) =
        apply_while_the_first_stays_managed("no-service", ServiceState::NotInstalled);
    assert_eq!(
        folders
            .iter()
            .map(|folder| folder.is_dir())
            .collect::<Vec<_>>(),
        [false, true, true]
    );
    fs::remove_dir_all(root).unwrap();
}
