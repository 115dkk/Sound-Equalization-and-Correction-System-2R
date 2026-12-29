use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use secs_project::{Project, PyJson};
use secs_types::ipc::SampleLoadParams;
use secs_types::ipc::*;

use crate::fs::{FileIdentity, file_identity};
use crate::measure::{
    self, MeasureError, MeasurementSettings, Measurer, plan_for, rew_executable, store_devices,
};
use crate::{Deps, EventSink, Service, lock, mdat_import, measurement_file, session};
use secs_types::role::ROLES;

type SharedReader = Arc<dyn measurement_file::MeasurementReader + Send + Sync>;

/// The measurement file scanned last, kept so that the import that follows
/// does not read it again. It holds every impulse response of the file, so it
/// goes when the import has them or the project is replaced. A cancelled
/// import dialog tells the service nothing and keeps it until then.
pub(crate) struct ScannedFile {
    path: std::path::PathBuf,
    identity: FileIdentity,
    reader: SharedReader,
}

impl std::fmt::Debug for ScannedFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScannedFile")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// [`measurement_file::open`] for a reader that jobs share.
fn read_file(
    path: &Path,
    roles: &[String],
    position: Option<i64>,
    current: i64,
) -> Result<SharedReader, MeasureError> {
    Ok(if crate::dirac_import::is_liveproject(path) {
        Arc::new(crate::dirac_import::DiracReader::read(path, roles)?)
    } else {
        Arc::new(mdat_import::MdatReader::read(
            path, roles, position, current,
        )?)
    })
}

pub(crate) fn input(field: &str, detail: impl Into<String>) -> IpcError {
    IpcError::new(ErrorCode::MeasurementInput, detail).with_param("field", field)
}

/// The single measurement/library error boundary. Pinned format rejection never falls back.
pub(crate) fn measure_error(
    error: MeasureError,
    field: &str,
    share: secs_audio::SharePreference,
) -> IpcError {
    use secs_audio::AudioError as A;
    use secs_rew::RewError as R;
    let detail = error.to_string();
    match error {
        MeasureError::RewAfterSubscribeFailure {
            source,
            subscribe_error,
        } => measure_error(MeasureError::Rew(source), field, share)
            .with_param("subscribe_error", subscribe_error),
        MeasureError::Input(_) => input(field, detail),
        MeasureError::File { reason, .. } => input(field, detail).with_param("reason", reason),
        MeasureError::InputField { field, .. } => input(field, detail),
        MeasureError::InvalidSamples { row, reason } => input(field, detail)
            .with_param("row", row)
            .with_param("reason", reason),
        MeasureError::Project(_) => IpcError::new(ErrorCode::ProjectIo, detail),
        MeasureError::Audio(A::Cancelled) | MeasureError::Rew(R::Cancelled) => {
            IpcError::new(ErrorCode::Cancelled, detail)
        }
        MeasureError::Audio(A::DeviceNotFound(device)) => {
            let mut error =
                IpcError::new(ErrorCode::DeviceUnavailable, detail).with_param("device", device);
            error.retryable = true;
            error
        }
        MeasureError::Audio(A::Backend(_)) => {
            let mut error =
                IpcError::new(ErrorCode::DeviceUnavailable, detail).with_param("device", "backend");
            error.retryable = true;
            error
        }
        MeasureError::Audio(A::Recording { issue, .. }) => {
            let mut error = IpcError::new(ErrorCode::RecordingFailed, detail)
                .with_param("reason", issue.to_string());
            error.retryable = true;
            error
        }
        MeasureError::Audio(A::UnsupportedFormat(_))
            if share != secs_audio::SharePreference::Auto =>
        {
            IpcError::new(ErrorCode::ShareModeRefused, detail)
                .with_param("share_mode", share_name(share))
        }
        MeasureError::Audio(A::UnsupportedFormat(_)) => input(field, detail),
        MeasureError::Rew(R::Connection { path, .. }) => {
            IpcError::new(ErrorCode::RewUnreachable, detail).with_param("path", path)
        }
        MeasureError::Rew(R::ProRequired { status, path }) => {
            IpcError::new(ErrorCode::RewProRequired, detail)
                .with_param("path", path)
                .with_param("status", status.to_string())
        }
        MeasureError::Rew(R::Http { status, path, .. }) => {
            IpcError::new(ErrorCode::RewFailed, detail)
                .with_param("path", path)
                .with_param("status", status.to_string())
        }
        MeasureError::Rew(R::Schema { path, .. }) => {
            IpcError::new(ErrorCode::RewFailed, detail).with_param("path", path)
        }
    }
}
fn share_name(share: secs_audio::SharePreference) -> &'static str {
    match share {
        secs_audio::SharePreference::Auto => "auto",
        secs_audio::SharePreference::Exclusive => "exclusive",
        secs_audio::SharePreference::Shared => "shared",
    }
}
pub(crate) fn start_delay(project: &Project) -> u64 {
    project
        .extra
        .iter()
        .find(|(key, _)| key == "start_delay")
        .and_then(|(_, value)| value.str())
        .and_then(|value| u64::try_from(secs_project::start_delay_seconds(value)).ok())
        .unwrap_or(0)
}

pub(crate) fn method(project: &Project) -> &str {
    project
        .extra
        .iter()
        .find(|(k, _)| k == "devices")
        .and_then(|(_, v)| v.get("method"))
        .and_then(PyJson::str)
        .unwrap_or("native")
}
const LENGTHS: [(usize, &str); 7] = [
    (65536, "64k"),
    (131072, "128k"),
    (262144, "256k"),
    (524288, "512k"),
    (1048576, "1M"),
    (2097152, "2M"),
    (4194304, "4M"),
];
fn native_sweep_fits(
    plan: &secs_project::MeasurementPlan,
    window: secs_audio::MeasurementWindow,
    samples: usize,
) -> bool {
    let Ok(rate) = u32::try_from(plan.sample_rate) else {
        return false;
    };
    let highest = plan
        .roles
        .iter()
        .map(|role| plan.output_for(role))
        .max()
        .unwrap_or(0);
    let Ok(channels) = u16::try_from(highest) else {
        return false;
    };
    secs_audio::measurement::sequence_fits(rate, window, samples, plan.roles.len(), channels)
}

fn settings(project: &Project) -> Result<MeasureConfigResult, IpcError> {
    let s = MeasurementSettings::from_project(project)
        .map_err(|e| measure_error(e, "settings", secs_audio::SharePreference::Auto))?;
    let p = plan_for(project, &s);
    let channel = |n: i64| {
        u16::try_from(n)
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| input("channel", "channel must be in 1..65535"))
    };
    Ok(MeasureConfigResult {
        method: method(project).into(),
        sweep_level_dbfs: Some(p.sweep_level_db),
        input_device: p.input_device.clone(),
        output_device: p.output_device.clone(),
        input_channel: channel(p.input_channel)?,
        roles: p.roles.clone(),
        output_channels: p
            .roles
            .iter()
            .map(|r| channel(p.output_for(r)))
            .collect::<Result<_, _>>()?,
        sweep_length: LENGTHS
            .iter()
            .find(|(_, name)| *name == p.sweep_length)
            .map(|(n, _)| *n)
            .ok_or_else(|| input("sweep_length", "unknown sweep length"))?,
        repetitions: u8::try_from(p.repetitions)
            .map_err(|_| input("repetitions", "invalid repetition count"))?,
        sample_rate: u32::try_from(p.sample_rate)
            .map_err(|_| input("sample_rate", "invalid sample rate"))?,
        sweep_lengths: LENGTHS
            .iter()
            .filter(|(n, name)| {
                method(project) != "native"
                    || *name == p.sweep_length
                    || native_sweep_fits(&p, s.window, *n)
            })
            .map(|(n, _)| *n)
            .collect(),
        timing: p.timing_reference.as_disk_str().into(),
        loopback_input_channel: s.loopback_input_channel,
        timing_ref_output: p.timing_ref_output.map(channel).transpose()?,
        share_mode: share_name(s.share).into(),
        rew_executable: rew_executable(project).map(|path| path.to_string_lossy().into_owned()),
        // Not the project's: the callers add it from the app settings.
        rew_executable_local: None,
    })
}
fn measurer(
    deps: &Deps,
    rew: &measure::RewLink,
    method: &str,
    settings: MeasurementSettings,
) -> Result<Box<dyn Measurer>, IpcError> {
    match method {
        "native" => Ok(Box::new(
            measure::NativeMeasurer::from_backend((deps.audio_backend)(), settings)
                .with_clock(deps.unix_ms.clone()),
        )),
        "mock" => Ok(Box::new((deps.mock_measurer)())),
        "rew" => Ok(Box::new(measure::RewMeasurer::linked(
            rew.client(),
            deps.unix_ms.clone(),
            rew.clone(),
        ))),
        _ => Err(input("method", "unknown measurement method")),
    }
}
fn rew_status(deps: &Deps, rew: &measure::RewLink) -> RewStatusResult {
    let running = secs_rew::launch::rew_process_running(deps.process.as_ref());
    let mut client = rew.client();
    let reachable = client.is_running();
    if !reachable {
        rew.forget_license();
    }
    RewStatusResult {
        running: running || reachable,
        reachable,
        pro: reachable.then(|| rew.license()).flatten(),
    }
}

pub(crate) fn measure_methods_for(deps: &Deps, rew: &measure::RewLink) -> MeasureMethodsResult {
    let mut native =
        measure::NativeMeasurer::from_backend((deps.audio_backend)(), Default::default());
    let (native_devices, native_error) = match native.devices() {
        Ok(devices) => (
            devices
                .into_iter()
                .map(|d| MeasureDevice {
                    id: d.id,
                    name: d.name,
                    input_channels: d.input_channels,
                    output_channels: d.output_channels,
                })
                .collect::<Vec<_>>(),
            None,
        ),
        Err(e) => (
            vec![],
            Some(measure_error(
                e,
                "devices",
                secs_audio::SharePreference::Auto,
            )),
        ),
    };
    let rew = rew_status(deps, rew);
    let mut methods = vec!["mock".into()];
    if native_devices.iter().any(|d| d.input_channels > 0)
        && native_devices.iter().any(|d| d.output_channels > 0)
    {
        methods.push("native".into());
    }
    if rew.reachable && rew.pro != Some(false) {
        methods.push("rew".into());
    }
    MeasureMethodsResult {
        methods,
        native_devices,
        native_error,
        rew,
        mock_positions: measure::sample::index().positions.clone(),
        mock_roles: measure::sample::index()
            .entries
            .iter()
            .map(|e| e.role.clone())
            .collect(),
    }
}

impl Service {
    pub(crate) fn measure_methods(&self) -> MeasureMethodsResult {
        measure_methods_for(&self.deps, &self.rew)
    }

    pub(crate) fn measure_config_get(&self) -> Result<MeasureConfigResult, IpcError> {
        let session = lock(&self.session);
        let mut result = settings(session.require()?.project())?;
        result.rew_executable_local = self.app_settings.get().rew_executable;
        Ok(result)
    }

    /// The REW executable chosen on this computer. The one a project names is
    /// never started: whoever wrote the file would choose the program.
    fn chosen_rew(&self) -> Option<PathBuf> {
        self.app_settings.get().rew_executable.map(PathBuf::from)
    }

    pub(crate) fn measure_configure(
        &self,
        params: MeasureConfigureParams,
    ) -> Result<MeasureConfigResult, IpcError> {
        if !["none", "native", "rew", "mock", "mdat"].contains(&params.method.as_str()) {
            return Err(input("method", "unknown measurement method"));
        }
        let open_rew_devices = params.method == "rew";
        let rew_devices = (params.output_device.clone(), params.input_device.clone());
        if open_rew_devices
            && [&rew_devices.0, &rew_devices.1]
                .into_iter()
                .any(|name| name.as_ref().is_some_and(|name| !name.is_empty()))
        {
            self.refuse_while_measuring()?;
        }
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        let mut project = open.project().clone();
        let mut values = vec![("method".into(), PyJson::Str(params.method))];
        for (key, value) in [
            ("input", params.input_device),
            ("output", params.output_device),
        ] {
            if let Some(value) = value {
                values.push((key.into(), PyJson::Str(value)));
            }
        }
        for (key, value) in [
            ("input_channel", params.input_channel),
            ("loopback_input_channel", params.loopback_input_channel),
            ("timing_ref_output", params.timing_ref_output),
        ] {
            if let Some(value) = value {
                if value == 0 {
                    return Err(input(key, "channel must be positive"));
                }
                values.push((key.into(), PyJson::Int(value.to_string())));
            }
        }
        if let Some(length) = params.sweep_length {
            values.push((
                "sweep_length".into(),
                PyJson::Str(
                    LENGTHS
                        .iter()
                        .find(|(n, _)| *n == length)
                        .ok_or_else(|| input("sweep_length", "unsupported sweep length"))?
                        .1
                        .into(),
                ),
            ));
        }
        if let Some(repetitions) = params.repetitions {
            if !secs_types::rules::REPETITIONS.contains(&repetitions) {
                return Err(input("repetitions", "unsupported repetition count"));
            }
            values.push(("repetitions".into(), PyJson::Int(repetitions.to_string())));
        }
        if let Some(level) = params.sweep_level_dbfs {
            if !level.is_finite() || !(-120.0..=0.0).contains(&level) {
                return Err(input("sweep_level_dbfs", "level outside -120..0 dBFS"));
            }
            values.push(("sweep_level_db".into(), PyJson::Float(level)));
        }
        if let Some(timing) = params.timing {
            if !["none", "loopback", "acoustic"].contains(&timing.as_str()) {
                return Err(input("timing", "unknown timing reference"));
            }
            values.push(("timing_reference".into(), PyJson::Str(timing)));
        }
        if let Some(share) = params.share_mode {
            if !["auto", "exclusive", "shared"].contains(&share.as_str()) {
                return Err(input("share_mode", "unknown share mode"));
            }
            values.push(("share".into(), PyJson::Str(share)));
        }
        let chosen_rew = params.rew_executable.clone();
        if let Some(path) = params.rew_executable {
            if !path.is_empty() && !Path::new(&path).is_absolute() {
                return Err(input("rew_executable", "executable path must be absolute"));
            }
            values.push(("rew_executable".into(), PyJson::Str(path)));
        }
        store_devices(&mut project, values);
        if plan_for(&project, &Default::default()).timing_reference
            == secs_project::TimingReference::Acoustic
        {
            store_devices(
                &mut project,
                vec![("repetitions".into(), PyJson::Int("1".into()))],
            );
        }
        if !params.output_channels.is_empty() {
            let plan = plan_for(&project, &Default::default());
            if params.output_channels.len() != plan.roles.len()
                || params.output_channels.contains(&0)
            {
                return Err(input(
                    "output_channels",
                    "one positive output per role is required",
                ));
            }
            let outputs: BTreeMap<_, _> = plan.roles.iter().zip(&params.output_channels).collect();
            for speaker in &mut project.config.speakers {
                let multiple = speaker.bands.len() > 1;
                for band in &mut speaker.bands {
                    let role = if multiple {
                        format!("{}:{}", speaker.role, band.band)
                    } else {
                        speaker.role.clone()
                    };
                    band.out = i64::from(
                        **outputs
                            .get(&role)
                            .ok_or_else(|| input("output_channels", "unknown role"))?,
                    );
                }
            }
        }
        // A cable reference without a native loopback input is no longer an
        // error: only REW reads the timing reference (U15).
        let mut result = settings(&project)?;
        open.edit(|stored| *stored = project);
        // Storing app settings runs their effects, which may need the session.
        drop(session);
        if let Some(path) = chosen_rew {
            self.management.store(|stored| {
                stored.rew_executable = Some(path.clone()).filter(|path| !path.is_empty());
            })?;
        }
        result.rew_executable_local = self.app_settings.get().rew_executable;

        if open_rew_devices {
            let mut client = self.rew.client();
            for (kind, name) in [("output", rew_devices.0), ("input", rew_devices.1)] {
                let Some(name) = name.filter(|name| !name.is_empty()) else {
                    continue;
                };
                let devices = if kind == "output" {
                    client.output_devices()
                } else {
                    client.input_devices()
                };
                if devices.iter().any(|device| device.name == name)
                    && client.current_device(kind).as_deref() != Some(name.as_str())
                    && let Err(error) = client.set_device(kind, &name)
                {
                    self.rew.observe(&error);
                }
            }
        }
        Ok(result)
    }
    pub(crate) fn measurement_records(&self) -> Result<MeasurementRecordsResult, IpcError> {
        let session = lock(&self.session);
        let open = session.require()?;
        let project = open.project();
        let planned = plan_for(project, &Default::default()).roles;
        let records = open.store().records();
        Ok(MeasurementRecordsResult {
            records: (1..=measure::position_count(project))
                .map(|position| {
                    let record = records.iter().find(|record| record.pos == position);
                    let roles = planned
                        .iter()
                        .filter(|role| record.is_some_and(|r| r.ir.contains_key(*role)))
                        .cloned()
                        .collect::<Vec<_>>();
                    let sources = roles
                        .iter()
                        .map(|role| {
                            let value = record
                                .and_then(|r| r.source.get(role))
                                .filter(|value| !value.is_empty())
                                .cloned()
                                .unwrap_or_else(|| "measured".into());
                            (role.clone(), value)
                        })
                        .collect();
                    PositionRecord {
                        position,
                        done: roles.len() == planned.len() && !planned.is_empty(),
                        roles,
                        sources,
                    }
                })
                .collect(),
        })
    }

    pub(crate) fn start_sample_load(
        &self,
        params: SampleLoadParams,
        events: Arc<dyn EventSink>,
    ) -> Result<JobStarted, IpcError> {
        let (roles, ticket) = {
            let session = lock(&self.session);
            let open = session.require()?;
            let roles = plan_for(open.project(), &Default::default()).roles;
            (roles, session.ticket()?)
        };
        // 17 is the largest measurement layout (패밀리); checked before any allocation.
        let positions = match params.positions {
            None => vec![1],
            Some(count @ 2..=17) => (1..=count).map(i64::from).collect(),
            Some(_) => return Err(input("positions", "positions must be from 2 to 17")),
        };
        let embedded = params.positions.is_none();
        let session = self.session.clone();
        self.start_job(JobKind::SampleLoad, events, move |ctx| {
            let total = (roles.len() * positions.len()) as u64;
            if let Some(role) = roles.first() {
                ctx.report_progress(role, 0, total);
            }
            // The responses are made before the commit, which can no longer be
            // cancelled once it starts writing them.
            let mut prepared = Vec::with_capacity(positions.len());
            for position in positions {
                let mut results = Vec::with_capacity(roles.len());
                for role in &roles {
                    ctx.cancel()
                        .check()
                        .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?;
                    let (ir, sample_rate, t0_s) = if embedded {
                        measure::sample::ir(role, 1)
                            .unwrap_or_else(|_| (measure::sample::fallback_ir(role), 48_000, 0.0))
                    } else {
                        (
                            measure::sample::position_variation(
                                &measure::sample::fallback_ir(role),
                                u32::try_from(position).unwrap_or(u32::MAX),
                            ),
                            48_000,
                            0.0,
                        )
                    };
                    results.push(secs_project::MeasurementResult {
                        role: role.clone(),
                        pos: position,
                        ir,
                        sample_rate,
                        t0_s,
                        spl_db: None,
                        spl_offset_db: None,
                        snr_db: None,
                        uuid: Some(format!("sample-{role}-{position}")),
                        // Upstream sets `source` only for mdat imports.
                        source: None,
                        source_info: None,
                    });
                }
                prepared.push((position, results));
            }
            let (info, recorded) =
                session::commit(&session, ticket, &ctx, session::Finality::Final, |open| {
                    let recorded = prepared
                        .iter()
                        .flat_map(|(_, results)| results)
                        .map(|result| result.role.clone())
                        .collect::<Vec<_>>();
                    // All positions or none: a failure must not cost a measurement.
                    open.store_mut()
                        .replace_positions(prepared, &roles)
                        .map_err(|error| {
                            measure_error(error.into(), "record", secs_audio::SharePreference::Auto)
                        })?;
                    Ok(((session::info(open), recorded), false))
                })?;
            // A sink may ask for project info, which takes the session lock.
            for (index, role) in recorded.iter().enumerate() {
                ctx.report_progress(role, index as u64 + 1, total);
            }
            Ok(JobResult::Measurement(info))
        })
    }

    pub(crate) fn start_measure(
        &self,
        params: MeasurePositionParams,
        events: Arc<dyn EventSink>,
    ) -> Result<JobStarted, IpcError> {
        let snapshot = lock(&self.session).snapshot().map_err(IpcError::from)?;
        let ticket = snapshot.ticket;
        let project = snapshot.project;
        let active_method = method(&project);
        if matches!(active_method, "none" | "mdat") {
            return Err(input("method", "selected method cannot run a measurement"));
        }
        let mut s = MeasurementSettings::from_project(&project)
            .map_err(|e| measure_error(e, "settings", secs_audio::SharePreference::Auto))?;
        if params.position < 1 || params.position > measure::position_count(&project) {
            return Err(input("position", "position outside layout"));
        }
        s.positions = Some(vec![params.position]);
        let p = plan_for(&project, &s);
        if let Some(error) = p.validate().first() {
            return Err(input("plan", format!("{error:?}")));
        }
        if active_method == "native"
            && let Some((samples, _)) = LENGTHS.iter().find(|(_, name)| *name == p.sweep_length)
            && !native_sweep_fits(&p, s.window, *samples)
        {
            return Err(
                input("sweep_length", "measurement sequence exceeds 512 MiB")
                    .with_param("reason", "sweep_too_long"),
            );
        }
        let share = s.share;
        let delay = start_delay(&project);
        let rew = method(&project) == "rew";
        let rew_link = self.rew.clone();
        let mut m = measurer(&self.deps, &self.rew, method(&project), s)?;
        let commit_boundary = m.commit_boundary();
        let session = self.session.clone();
        let uuid = self.deps.uuid.clone();
        self.start_job(JobKind::Measure, events, move |ctx| {
            let countdown_started = std::time::Instant::now();
            let mut seconds_passed = 0;
            while seconds_passed < delay {
                if ctx.cancel().is_cancelled() {
                    ctx.report_progress(secs_types::rules::stage::CANCELLED, 0, 100);
                    return Err(IpcError::new(ErrorCode::Cancelled, "cancelled"));
                }
                let next = std::time::Duration::from_secs(seconds_passed + 1);
                let remaining = next.saturating_sub(countdown_started.elapsed());
                if !remaining.is_zero() {
                    std::thread::sleep(remaining.min(std::time::Duration::from_millis(10)));
                    continue;
                }
                seconds_passed += 1;
                ctx.report_progress(secs_types::rules::stage::COUNTDOWN, seconds_passed, delay);
            }
            if ctx.cancel().is_cancelled() {
                ctx.report_progress(secs_types::rules::stage::CANCELLED, 0, 100);
                return Err(IpcError::new(ErrorCode::Cancelled, "cancelled"));
            }
            let mut count = 0;
            let mut first_role = true;
            let mut batch = Vec::new();
            let mut report = |role: String, snr: Option<f64>, measurement_id: Option<String>| {
                let mut params = std::collections::BTreeMap::from([
                    ("role".to_owned(), role.clone()),
                    ("position".to_owned(), params.position.to_string()),
                ]);
                if let Some(id) = measurement_id {
                    params.insert("measurement_id".into(), id);
                    // REW replaces the entire position on its first successful role.
                    // Even a quiet commit (no warning) retires the previous take.
                    if commit_boundary == measure::CommitBoundary::Role {
                        ctx.log(Notice {
                            code: "measurement_recorded".into(),
                            params: params.clone(),
                        });
                    }
                }
                count += 1;
                ctx.report_progress(&role, count, p.roles.len() as u64);
                if let Some(snr) = snr.filter(|v| *v < secs_rew::LOW_SNR_DB) {
                    params.insert("snr_db".into(), snr.to_string());
                    params.insert("threshold_db".into(), secs_rew::LOW_SNR_DB.to_string());
                    ctx.log(Notice {
                        code: "measurement_low_snr".into(),
                        params,
                    });
                }
            };
            let mut failure = None;
            let measured = m.measure_recording(
                &p,
                params.position,
                Some(&ctx),
                ctx.measurement_cancel(),
                &mut |mut result| {
                    let recorded = (|| -> Result<(), IpcError> {
                        measure::validate_samples(
                            &result.ir,
                            format!("{} P{}", result.role, result.pos),
                        )
                        .map_err(|error| measure_error(error, "record", share))?;
                        if result.uuid.is_none() {
                            result.uuid = Some(format!(
                                "{:032x}",
                                lock(&uuid).as_mut()().map_err(|e| IpcError::new(
                                    ErrorCode::Internal,
                                    e.to_string()
                                ))?
                            ));
                        }
                        if commit_boundary == measure::CommitBoundary::Position {
                            // Recorded below, all roles or none.
                            batch.push(result);
                            return Ok(());
                        }
                        let role = result.role.clone();
                        let snr = result.snr_db;
                        let measurement_id = result.uuid.clone();
                        let first = std::mem::take(&mut first_role);
                        let record = |open: &mut session::OpenProject| -> Result<_, IpcError> {
                            let outcome = {
                                let mut store = open.store_mut();
                                if first {
                                    // Empties the position too, but puts it
                                    // back if this cannot be saved.
                                    store.record_position(params.position, vec![result], &p.roles)
                                } else {
                                    store.record(result, Some(&p.roles)).map(|_| ())
                                }
                                .map_err(|e| measure_error(e.into(), "record", share))
                            };
                            outcome?;
                            Ok(((), false))
                        };
                        session::commit(
                            &session,
                            ticket,
                            &ctx,
                            session::Finality::Streaming,
                            record,
                        )?;
                        report(role, snr, measurement_id);
                        Ok(())
                    })();
                    if let Err(error) = recorded {
                        failure = Some(error);
                        return Err(MeasureError::Input("record failed".into()));
                    }
                    Ok(())
                },
            );
            for notice in m.take_notices() {
                ctx.log(notice);
            }
            measured.map_err(|e| failure.unwrap_or_else(|| measure_error(e, "plan", share)))?;
            if !batch.is_empty() {
                let reports = batch
                    .iter()
                    .map(|r| (r.role.clone(), r.snr_db, r.uuid.clone()))
                    .collect::<Vec<_>>();
                session::commit(&session, ticket, &ctx, session::Finality::Final, |open| {
                    open.store_mut()
                        .record_position(params.position, batch, &p.roles)
                        .map_err(|e| measure_error(e.into(), "record", share))?;
                    Ok(((), false))
                })?;
                for (role, snr, measurement_id) in reports {
                    report(role, snr, measurement_id);
                }
            }
            if rew {
                rew_link.confirm_license();
            }
            if ctx.cancel().is_cancelled() {
                ctx.report_progress(secs_types::rules::stage::CANCELLED, 0, 100);
                return Err(IpcError::new(ErrorCode::Cancelled, "cancelled"));
            }
            let info = session::commit(
                &session,
                ticket,
                &ctx,
                session::Finality::Streaming,
                |open| Ok((session::info(open), false)),
            )?;
            Ok(JobResult::Measurement(info))
        })
    }
    pub(crate) fn position_clear(
        &self,
        params: PositionClearParams,
    ) -> Result<UndoResult, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        let mut store = open.store_mut();
        let removed = store
            .remove_position(params.position)
            .ok_or_else(|| IpcError::new(ErrorCode::InvalidRequest, "position has no record"))?;
        if let Err(error) = store.save() {
            store
                .restore_position(removed)
                .expect("nothing recorded the position since it was removed");
            drop(store);
            return Err(measure_error(
                error.into(),
                "position",
                secs_audio::SharePreference::Auto,
            ));
        }
        drop(store);
        let token = session::push_position_undo(open, removed);
        Ok(UndoResult {
            token,
            project: session::info(open),
        })
    }
    pub(crate) fn undo(&self, params: UndoParams) -> Result<ProjectInfo, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        let payload = open.undo_payload(&params.token).cloned().ok_or_else(|| {
            IpcError::new(ErrorCode::InvalidRequest, "unknown or used undo token")
        })?;
        match payload {
            session::UndoPayload::Position(removed) => {
                if !matches!(open.project().measurements, PyJson::Array(_)) {
                    return Err(IpcError::new(
                        ErrorCode::InvalidRequest,
                        "measurement list changed",
                    ));
                }
                let position = removed.position();
                let mut store = open.store_mut();
                store.restore_position(removed).map_err(|_| {
                    IpcError::new(ErrorCode::InvalidRequest, "position was recorded again")
                })?;
                if let Err(error) = store.save() {
                    store.remove_position(position);
                    drop(store);
                    return Err(measure_error(
                        error.into(),
                        "undo",
                        secs_audio::SharePreference::Auto,
                    ));
                }
                drop(store);
            }
            session::UndoPayload::Measurements {
                measurements,
                mut config,
                array,
                arrangement_only,
            } => {
                // The job measures for the layout this would replace.
                self.refuse_while_measuring()?;
                if !measurement_entries(open.project()).is_empty() {
                    return Err(IpcError::new(
                        ErrorCode::InvalidRequest,
                        "measurements changed after destructive edit",
                    ));
                }
                open.edit(|project| {
                    project.measurements = measurements;
                    // The measurements need the speakers they were made with.
                    if !arrangement_only || project.config.roles() != config.roles() {
                        // Choosing a device was no part of the change.
                        config.device.clone_from(&project.config.device);
                        project.config = config;
                    }
                    if let Some(array) = array {
                        crate::project_edit::set_extra(project, "array", array);
                    } else {
                        project.extra.retain(|(key, _)| key != "array");
                    }
                });
            }
        }
        open.take_undo(&params.token);
        Ok(session::info(open))
    }
    pub(crate) fn rew_info(&self) -> RewInfoResult {
        let mut client = self.rew.client();
        let mut info = client.info();
        let current_audio = if info.reachable {
            client.current_audio()
        } else {
            Default::default()
        };
        if !info.reachable {
            self.rew.forget_license();
        }
        let executable_path = self
            .chosen_rew()
            .or_else(secs_rew::launch::find_rew_exe)
            .map(|p| p.to_string_lossy().into_owned());
        info.running |= secs_rew::launch::rew_process_running(self.deps.process.as_ref());
        let devices = |items: Vec<secs_rew::DeviceInfo>| {
            items
                .into_iter()
                .map(|d| RewDeviceInfo {
                    id: d.id,
                    name: d.name,
                    channels: d.channels,
                })
                .collect()
        };
        RewInfoResult {
            executable_path,
            running: info.running,
            reachable: info.reachable,
            version: info.version,
            driver: info.driver,
            pro: info.reachable.then(|| self.rew.license()).flatten(),
            input_device: current_audio.input_device,
            output_device: current_audio.output_device,
            input: current_audio.input,
            blocking: info.blocking,
            input_calibration_file: info.input_calibration_file,
            input_devices: info.input_devices.map(devices),
            output_devices: info.output_devices.map(devices),
            input_channel_names: info.input_channel_names,
            sample_rate: info.sample_rate,
            sweep: info.sweep.map(|s| RewSweepInfo {
                start_hz: s.start_hz,
                end_hz: s.end_hz,
                length: s.length,
            }),
            level_dbfs: info.level_dbfs,
        }
    }

    pub(crate) fn rew_driver_set(
        &self,
        params: RewDriverSetParams,
    ) -> Result<RewInfoResult, IpcError> {
        if params.driver.trim().is_empty() {
            return Err(input("driver", "driver must not be empty"));
        }
        self.refuse_while_measuring()?;
        let mut client = self.rew.client();
        client.set_driver(&params.driver).map_err(|error| {
            self.rew.observe(&error);
            measure_error(error.into(), "driver", secs_audio::SharePreference::Auto)
        })?;
        Ok(self.rew_info())
    }

    /// REW's driver and devices stay as they are while a measurement job
    /// sweeps through REW (TD-91).
    pub(crate) fn refuse_while_measuring(&self) -> Result<(), IpcError> {
        match self.jobs.running_measurement() {
            Some(kind) => Err(IpcError::new(
                ErrorCode::JobBusy,
                "a measurement job is using the audio devices",
            )
            .with_param("kind", format!("{kind:?}"))),
            None => Ok(()),
        }
    }

    pub(crate) fn rew_launch(&self) -> Result<RewStatusResult, IpcError> {
        self.rew.forget_license();
        let status = rew_status(&self.deps, &self.rew);
        if status.running {
            return Ok(status);
        }
        // The chosen executable (TD-221) is tried before the fixed install paths.
        let executable = self.chosen_rew();
        self.deps
            .host
            .launch_rew(executable.as_deref())
            .map_err(|error| {
                let reason = match &error {
                    crate::RewLaunchError::ExeNotFound(_) => "exe_not_found",
                    crate::RewLaunchError::CannotLaunch(_) => "cannot_launch",
                    crate::RewLaunchError::LaunchFailed(_) => "launch_failed",
                };
                let error = IpcError::new(ErrorCode::RewFailed, error.to_string())
                    .with_param("reason", reason);
                match &executable {
                    Some(path) => error.with_param("path", path.to_string_lossy()),
                    None => error,
                }
            })?;
        Ok(RewStatusResult {
            running: true,
            reachable: false,
            pro: None,
        })
    }
    pub(crate) fn mdat_scan(&self, params: MdatScanParams) -> Result<MdatScanResult, IpcError> {
        let roles = ROLES.into_iter().map(str::to_owned).collect::<Vec<_>>();
        let path = Path::new(&params.path);
        let reader = read_file(path, &roles, None, 1).map_err(|e| {
            measure_error(e, "path", secs_audio::SharePreference::Auto)
                .with_param("path", &params.path)
        })?;
        let rows = reader.rows();
        // Classify against all roles first: an unplanned centre must not
        // become the first channel of a stereo project by file order.
        let layout = lock(&self.session).require().ok().map(|open| {
            let project = open.project();
            (
                plan_for(project, &Default::default()).roles,
                measure::position_count(project),
            )
        });
        let result = MdatScanResult {
            suggestions: rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| {
                    let role = row.role.as_ref()?;
                    if layout.as_ref().is_some_and(|(roles, count)| {
                        !roles.contains(role) || !(1..=*count).contains(&row.position)
                    }) {
                        return None;
                    }
                    Some(MdatAssignment {
                        measurement: row.title.clone(),
                        role: role.clone(),
                        index: Some(index),
                        position: Some(row.position),
                    })
                })
                .collect(),
            problems: mdat_import::scan_notices(rows),
            measurements: rows
                .iter()
                .enumerate()
                .map(|(index, row)| MdatScanMeasurement {
                    index,
                    title: row.title.clone(),
                    role: row.role.clone(),
                    position: row.position,
                    position_tagged: row.position_tagged,
                    looks_like_sub: row.looks_like_sub,
                })
                .collect(),
        };
        *lock(&self.scanned_file) = file_identity(path).map(|identity| ScannedFile {
            path: path.to_owned(),
            identity,
            reader,
        });
        Ok(result)
    }
    pub(crate) fn start_mdat(
        &self,
        params: MdatImportParams,
        events: Arc<dyn EventSink>,
    ) -> Result<JobStarted, IpcError> {
        let snapshot = lock(&self.session).snapshot().map_err(IpcError::from)?;
        let ticket = snapshot.ticket;
        let project = snapshot.project;
        let session = self.session.clone();
        let scanned_file = self.scanned_file.clone();
        self.start_job(JobKind::MdatImport, events, move |ctx| {
            // Read the file once here, without the session lock; the lock
            // is held only for the import below (TD-37).
            let path = Path::new(&params.path);
            let plan = plan_for(&project, &Default::default());
            let path_error = |e| {
                measure_error(e, "path", secs_audio::SharePreference::Auto)
                    .with_param("path", &params.path)
            };
            let scanned = file_identity(path).and_then(|identity| {
                lock(&scanned_file)
                    .as_ref()
                    .filter(|scanned| scanned.path == path && scanned.identity == identity)
                    .map(|scanned| scanned.reader.clone())
            });
            let reader = match scanned {
                Some(reader) => reader,
                None => read_file(path, &plan.roles, Some(params.position), params.position)
                    .map_err(path_error)?,
            };
            let titles = reader
                .rows()
                .iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>();
            let mut assignments = vec![
                measurement_file::Assignment {
                    role: None,
                    position: None
                };
                titles.len()
            ];
            for a in params.assignments {
                let matches = titles
                    .iter()
                    .enumerate()
                    .filter(|(_, title)| **title == a.measurement)
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>();
                let index = a
                    .index
                    .or_else(|| {
                        if matches.len() == 1 {
                            Some(matches[0])
                        } else {
                            None
                        }
                    })
                    .ok_or_else(|| input("assignments", "title missing or ambiguous"))?;
                if index >= assignments.len()
                    || titles[index] != a.measurement
                    || assignments[index].role.is_some()
                    || !plan.roles.contains(&a.role)
                {
                    return Err(input("assignments", "invalid row or role")
                        .with_param("row", a.measurement)
                        .with_param("role", a.role));
                }
                let position = a.position.unwrap_or(params.position);
                if !(1..=measure::position_count(&project)).contains(&position) {
                    return Err(input("position", "position outside layout")
                        .with_param("row", a.measurement)
                        .with_param("role", a.role));
                }
                assignments[index] = measurement_file::Assignment {
                    role: Some(a.role),
                    position: Some(position),
                };
            }
            let problems = mdat_import::problem_notices(
                &assignments
                    .iter()
                    .map(|a| a.role.clone())
                    .collect::<Vec<_>>(),
                &assignments
                    .iter()
                    .map(|a| a.position.unwrap_or(params.position))
                    .collect::<Vec<_>>(),
            );
            if let Some(problem) = problems.first() {
                let mut error = input("assignments", &problem.code);
                error.params.extend(problem.params.clone());
                return Err(error);
            }
            let file_name = measurement_file::file_name(path);
            let prepared = measurement_file::prepare(
                &*reader,
                &file_name,
                &assignments,
                &plan.roles,
                measure::position_count(&project),
            )
            .map_err(path_error)?;
            if prepared.is_empty() {
                return Err(input("assignments", "mdat_nothing_selected"));
            }
            let (count, info) = session::commit(
                &session,
                ticket,
                &ctx,
                session::Finality::Final,
                move |open| {
                    let mut store = open.store_mut();
                    let count =
                        measurement_file::record_with(prepared, &plan.roles, |result, roles| {
                            store.record(result, Some(roles)).map(drop)
                        });
                    drop(store);
                    let count = count.map_err(path_error)?;
                    Ok(((count, session::info(open)), false))
                },
            )?;
            // The file is in the project now; its responses are not kept twice.
            lock(&scanned_file).take_if(|scanned| scanned.path == path);
            ctx.report_progress(
                secs_types::rules::stage::MDAT_IMPORT,
                count as u64,
                count as u64,
            );
            Ok(JobResult::MdatImport(info))
        })
    }
}
fn measurement_entries(project: &Project) -> &[PyJson] {
    match &project.measurements {
        PyJson::Array(entries) => entries,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measurement_error_mapping_covers_every_variant() {
        use secs_audio::{AudioError as A, SharePreference as S};
        use secs_rew::RewError as R;
        let cases = [
            (
                MeasureError::File {
                    reason: "file_format",
                    detail: "bad file".into(),
                },
                S::Auto,
                ErrorCode::MeasurementInput,
                "reason",
                "file_format",
            ),
            (
                MeasureError::Input("bad".into()),
                S::Auto,
                ErrorCode::MeasurementInput,
                "field",
                "plan",
            ),
            (
                MeasureError::InputField {
                    field: "mic_calibration",
                    detail: "bad calibration".into(),
                },
                S::Auto,
                ErrorCode::MeasurementInput,
                "field",
                "mic_calibration",
            ),
            (
                MeasureError::InvalidSamples {
                    row: "bad row".into(),
                    reason: "empty",
                },
                S::Auto,
                ErrorCode::MeasurementInput,
                "row",
                "bad row",
            ),
            (
                A::DeviceNotFound("gone".into()).into(),
                S::Auto,
                ErrorCode::DeviceUnavailable,
                "device",
                "gone",
            ),
            (
                A::Backend("gone".into()).into(),
                S::Auto,
                ErrorCode::DeviceUnavailable,
                "device",
                "backend",
            ),
            (
                A::Recording {
                    issue: secs_audio::RecordingIssue::Gap,
                    detail: "lost samples".into(),
                }
                .into(),
                S::Auto,
                ErrorCode::RecordingFailed,
                "reason",
                "gap",
            ),
            (
                A::Recording {
                    issue: secs_audio::RecordingIssue::Underrun,
                    detail: "late render".into(),
                }
                .into(),
                S::Auto,
                ErrorCode::RecordingFailed,
                "reason",
                "underrun",
            ),
            (
                A::Recording {
                    issue: secs_audio::RecordingIssue::NonFinite,
                    detail: "bad sample".into(),
                }
                .into(),
                S::Auto,
                ErrorCode::RecordingFailed,
                "reason",
                "nonfinite",
            ),
            (
                A::Recording {
                    issue: secs_audio::RecordingIssue::Silent,
                    detail: "unusable".into(),
                }
                .into(),
                S::Auto,
                ErrorCode::RecordingFailed,
                "reason",
                "silent",
            ),
            (
                A::Recording {
                    issue: secs_audio::RecordingIssue::Silent,
                    detail: "unusable".into(),
                }
                .into(),
                S::Exclusive,
                ErrorCode::RecordingFailed,
                "reason",
                "silent",
            ),
            (
                A::Recording {
                    issue: secs_audio::RecordingIssue::Late,
                    detail: "unusable".into(),
                }
                .into(),
                S::Shared,
                ErrorCode::RecordingFailed,
                "reason",
                "late",
            ),
            (
                A::UnsupportedFormat("bad".into()).into(),
                S::Auto,
                ErrorCode::MeasurementInput,
                "field",
                "plan",
            ),
            (
                A::UnsupportedFormat("refused".into()).into(),
                S::Exclusive,
                ErrorCode::ShareModeRefused,
                "share_mode",
                "exclusive",
            ),
            (
                A::UnsupportedFormat("refused".into()).into(),
                S::Shared,
                ErrorCode::ShareModeRefused,
                "share_mode",
                "shared",
            ),
            (
                R::Connection {
                    path: "/version".into(),
                    message: "offline".into(),
                }
                .into(),
                S::Auto,
                ErrorCode::RewUnreachable,
                "path",
                "/version",
            ),
            (
                R::Http {
                    path: "/measure".into(),
                    status: 500,
                    message: "failure".into(),
                }
                .into(),
                S::Auto,
                ErrorCode::RewFailed,
                "status",
                "500",
            ),
            (
                R::Schema {
                    path: "/ir".into(),
                    message: "bad".into(),
                }
                .into(),
                S::Auto,
                ErrorCode::RewFailed,
                "path",
                "/ir",
            ),
            (
                R::ProRequired {
                    path: "/measure/command".into(),
                    status: 403,
                }
                .into(),
                S::Auto,
                ErrorCode::RewProRequired,
                "status",
                "403",
            ),
        ];
        for (error, share, code, key, value) in cases {
            let got = measure_error(error, "plan", share);
            assert_eq!(got.code, code);
            assert_eq!(got.params[key], value);
            assert_eq!(
                got.retryable,
                matches!(
                    code,
                    ErrorCode::DeviceUnavailable | ErrorCode::RecordingFailed
                )
            );
        }
        for error in [
            MeasureError::Audio(A::Cancelled),
            MeasureError::Rew(R::Cancelled),
        ] {
            assert_eq!(
                measure_error(error, "plan", S::Auto).code,
                ErrorCode::Cancelled
            );
        }
        let error = secs_project::Project::load_text("not json").unwrap_err();
        assert_eq!(
            measure_error(error.into(), "project", S::Auto).code,
            ErrorCode::ProjectIo
        );
    }
}
