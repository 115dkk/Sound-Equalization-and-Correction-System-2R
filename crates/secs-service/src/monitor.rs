use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use secs_project::{Project, PyJson};
use secs_types::ipc::{
    ErrorCode, IpcError, JobEvent, JobId, JobKind, JobResult, JobSnapshot, JobStarted,
    LevelMonitorStartParams, LevelPlayParams, LevelsResult,
};
use secs_types::rules::METER_FLOOR_DBFS;

use crate::jobs::{JobContext, panic_error};
use crate::measure::{MeasurementSettings, plan_for};
use crate::measurement::{input, measure_error as level_error, method};
use crate::session::{self, ProjectTicket};
use crate::{EventSink, Service, lock};

#[derive(Debug, Default)]
pub(crate) struct LevelState {
    inner: Arc<Mutex<LevelInner>>,
}

#[derive(Debug, Default)]
struct LevelInner {
    play: Option<PlayRequest>,
    next_generation: u64,
}

#[derive(Debug, Clone)]
struct PlayRequest {
    /// The monitor that was asked. A request that lands while it ends must not
    /// sound in the next one.
    job: JobId,
    role: String,
    master_dbfs: f64,
    generation: u64,
    cancel: crate::measure::CancelToken,
}

const PLAY_DURATION: Duration = Duration::from_millis(2_500);

#[derive(Clone, Copy)]
struct SettledLevel {
    input_dbfs: f64,
    spl_db: Option<f64>,
}

enum PlayFinish {
    Done(Option<SettledLevel>),
    Stopped,
    Failed(IpcError),
}

struct Monitor<'a> {
    session: &'a Arc<Mutex<crate::session::Session>>,
    state: &'a Arc<Mutex<LevelInner>>,
    ticket: ProjectTicket,
    job: &'a JobContext,
    plan: &'a secs_project::MeasurementPlan,
    handled_generation: u64,
}

impl<'a> Monitor<'a> {
    fn new(
        session: &'a Arc<Mutex<crate::session::Session>>,
        state: &'a Arc<Mutex<LevelInner>>,
        ticket: ProjectTicket,
        job: &'a JobContext,
        plan: &'a secs_project::MeasurementPlan,
    ) -> Self {
        Self {
            session,
            state,
            ticket,
            job,
            plan,
            handled_generation: 0,
        }
    }

    fn requested_play(&self) -> Option<PlayRequest> {
        lock(self.state)
            .play
            .clone()
            .filter(|play| play.job == self.job.id())
    }

    fn unhandled_request(&self) -> Option<PlayRequest> {
        self.requested_play()
            .filter(|play| play.generation != self.handled_generation)
    }

    fn next_play(&self, playback_busy: bool) -> Option<PlayRequest> {
        if playback_busy {
            return None;
        }
        let play = self.unhandled_request()?;
        self.job.attach_cancel(play.cancel.clone());
        Some(play)
    }

    fn send_meter(&self, input_dbfs: f64, peak_dbfs: f64, spl_db: Option<f64>, clip: bool) {
        self.job.send(JobEvent::Meter {
            job: self.job.id(),
            rms_dbfs: floored(input_dbfs),
            peak_dbfs: floored(peak_dbfs),
            spl_db: finite(spl_db),
            clipping: clip,
        });
    }

    fn finish_play(&mut self, play: PlayRequest, finish: PlayFinish) -> Result<(), IpcError> {
        match finish {
            PlayFinish::Done(settled) => {
                if let Some(settled) = settled {
                    store_level(
                        self.session,
                        self.ticket,
                        self.job,
                        &play.role,
                        settled.input_dbfs,
                        settled.spl_db,
                    )?;
                }
                self.end_play(play, "done", None);
            }
            PlayFinish::Stopped => self.end_play(play, "stopped", None),
            PlayFinish::Failed(error) => self.end_play(play, "failed", Some(&error)),
        }
        Ok(())
    }

    fn close(&mut self, outcome: &Result<JobResult, IpcError>) {
        let pending = {
            let mut state = lock(self.state);
            // Close admission and take the last request under the same lock
            // the caller holds while submitting it.
            self.job.close_input();
            state.play.take().filter(|play| {
                play.job == self.job.id() && play.generation != self.handled_generation
            })
        };
        if let Some(play) = pending {
            play.cancel.cancel();
            match outcome {
                Err(error)
                    if error.code != ErrorCode::Cancelled && !self.job.cancel().is_cancelled() =>
                {
                    self.end_play(play, "failed", Some(error));
                }
                _ => self.end_play(play, "stopped", None),
            }
        }
    }

    fn end_play(&mut self, play: PlayRequest, outcome: &str, error: Option<&IpcError>) {
        send_play_end(self.job, &play.role, outcome, error);
        self.handled_generation = play.generation;
    }
}

fn floored(dbfs: f64) -> f64 {
    dbfs.max(METER_FLOOR_DBFS)
}

/// The SPL of a silent input is not a level either, and it has no floor: the
/// offset depends on the microphone.
fn finite(spl_db: Option<f64>) -> Option<f64> {
    spl_db.filter(|spl| spl.is_finite())
}

fn rew_error(error: secs_rew::RewError, rew: &crate::measure::RewLink) -> IpcError {
    rew.observe(&error);
    super::measurement::measure_error(error.into(), "level", secs_audio::SharePreference::Auto)
}

impl Service {
    pub(crate) fn start_level_monitor(
        &self,
        params: LevelMonitorStartParams,
        events: Arc<dyn EventSink>,
    ) -> Result<JobStarted, IpcError> {
        let snapshot = lock(&self.session).snapshot().map_err(IpcError::from)?;
        let ticket = snapshot.ticket;
        let project = snapshot.project;
        let settings = MeasurementSettings::from_project(&project)
            .map_err(|error| level_error(error, "settings", secs_audio::SharePreference::Auto))?;
        let plan = plan_for(&project, &settings);
        if let Some(role) = params.role.as_ref()
            && !plan.roles.contains(role)
        {
            return Err(input("role", "unknown measurement role"));
        }
        let devices = (method(&project) == "rew").then(|| secs_rew::MeasurementPlan {
            output_device: plan.output_device.clone(),
            input_device: plan.input_device.clone(),
            ..Default::default()
        });
        let deps = self.deps.clone();
        let state = self.level.inner.clone();
        let session = self.session.clone();
        let rew = self.rew.clone();
        self.jobs.start_after_setup(
            JobKind::LevelMonitor,
            events,
            deps.memory.clone(),
            || {
                if let Some(devices) = devices {
                    // Device changes can take longer than the screen's first-meter timeout.
                    self.rew
                        .client()
                        .open_plan_devices(&devices)
                        .map_err(|error| rew_error(error, &self.rew))?;
                }
                Ok(())
            },
            move |job| {
                let mut monitor = Monitor::new(&session, &state, ticket, &job, &plan);
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    monitor_loop(&deps, &project, settings, &mut monitor, &rew)
                }))
                .unwrap_or_else(|panic| Err(panic_error(panic)));
                monitor.close(&outcome);
                outcome
            },
        )
    }

    pub(crate) fn stop_level_monitor(&self) -> Result<Option<JobSnapshot>, IpcError> {
        self.jobs
            .running(JobKind::LevelMonitor)
            .map(|job| self.jobs.cancel(job))
            .transpose()
    }

    pub(crate) fn level_stop(&self) -> Result<(), IpcError> {
        if let Some(play) = lock(&self.level.inner).play.take() {
            play.cancel.cancel();
        }
        Ok(())
    }

    pub(crate) fn levels_get(&self) -> Result<LevelsResult, IpcError> {
        let session = lock(&self.session);
        let project = session.require()?.project();
        Ok(levels_result(project))
    }

    pub(crate) fn levels_fill_defaults(&self) -> Result<LevelsResult, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        let roles = plan_for(open.project(), &Default::default()).roles;
        let existing = levels_result(open.project()).levels;
        open.edit_if(|project| {
            let mut changed = false;
            for role in roles {
                if !existing.contains_key(&role) {
                    let default = -22.0 - f64::from(((role.len() * 7) % 6) as u8);
                    put_extra_map(project, "levels", &role, default);
                    changed = true;
                }
            }
            ((), changed)
        });
        Ok(levels_result(open.project()))
    }

    pub(crate) fn level_play(&self, params: LevelPlayParams) -> Result<(), IpcError> {
        if !params.master_dbfs.is_finite() || !(-120.0..=0.0).contains(&params.master_dbfs) {
            return Err(input("master_dbfs", "level outside -120..0 dBFS"));
        }
        let mut state = lock(&self.level.inner);
        let Some(job) = self.jobs.accepting(JobKind::LevelMonitor) else {
            return Err(IpcError::new(
                ErrorCode::JobNotFound,
                "level monitor is not running",
            ));
        };
        state.next_generation = state.next_generation.wrapping_add(1);
        let generation = state.next_generation;
        if let Some(play) = state.play.take() {
            play.cancel.cancel();
        }
        state.play = Some(PlayRequest {
            job,
            role: params.role,
            master_dbfs: params.master_dbfs,
            generation,
            cancel: Default::default(),
        });
        Ok(())
    }
}

fn monitor_loop(
    deps: &crate::Deps,
    project: &Project,
    settings: MeasurementSettings,
    monitor: &mut Monitor<'_>,
    rew: &crate::measure::RewLink,
) -> Result<JobResult, IpcError> {
    match method(project) {
        "rew" => rew_loop(monitor, rew, deps.process.as_ref()),
        sampled @ ("native" | "mock") => sampled_loop(deps, sampled, settings, monitor),
        _ => Err(input("method", "unknown measurement method")),
    }
}

fn sampled_loop(
    deps: &crate::Deps,
    method: &str,
    settings: MeasurementSettings,
    monitor: &mut Monitor<'_>,
) -> Result<JobResult, IpcError> {
    let share = settings.share;
    let mut measurer = match method {
        "native" => SampledMeasurer::Native(Box::new(
            crate::measure::NativeMeasurer::from_backend((deps.audio_backend)(), settings),
        )),
        "mock" => SampledMeasurer::Mock((deps.mock_measurer)()),
        _ => return Err(input("method", "unsupported sampled monitor")),
    };
    while !monitor.job.cancel().is_cancelled() {
        let Some(play) = monitor.next_play(false) else {
            match &mut measurer {
                SampledMeasurer::Native(measurer) => {
                    let metered = measurer.input_meter(
                        monitor.plan,
                        monitor.job.measurement_cancel(),
                        &mut || {
                            monitor.job.cancel().is_cancelled()
                                || monitor.unhandled_request().is_some()
                        },
                        &mut |report| {
                            monitor.send_meter(
                                report.input_dbfs,
                                report.peak_dbfs,
                                report.spl_db,
                                report.clip,
                            );
                        },
                    );
                    match metered {
                        Ok(()) => (),
                        Err(crate::measure::MeasureError::Audio(
                            secs_audio::AudioError::Cancelled,
                        )) if monitor.job.cancel().is_cancelled() => break,
                        Err(error) => return Err(level_error(error, "level", share)),
                    }
                }
                SampledMeasurer::Mock(_) => std::thread::sleep(Duration::from_millis(50)),
            }
            continue;
        };
        let mut play_plan = monitor.plan.clone();
        play_plan.sweep_level_db = play.master_dbfs;
        let report = measurer.level_check_streaming(
            &play_plan,
            &play.role,
            PLAY_DURATION.as_secs_f64(),
            &play.cancel,
            &mut |report| {
                monitor.send_meter(
                    report.input_dbfs,
                    report.peak_dbfs,
                    report.spl_db,
                    report.clip,
                );
            },
        );
        match report {
            Ok(report) => {
                monitor.send_meter(
                    report.input_dbfs,
                    report.peak_dbfs,
                    report.spl_db,
                    report.clip,
                );
                monitor.finish_play(
                    play,
                    PlayFinish::Done(Some(SettledLevel {
                        input_dbfs: report.input_dbfs,
                        spl_db: report.spl_db,
                    })),
                )?;
            }
            Err(crate::measure::MeasureError::Audio(secs_audio::AudioError::Cancelled)) => {
                monitor.finish_play(play, PlayFinish::Stopped)?;
            }
            Err(error) => {
                let error = level_error(error, "level", share);
                monitor.finish_play(play, PlayFinish::Failed(error))?;
            }
        }
    }
    Ok(JobResult::Stopped)
}

enum SampledMeasurer {
    Native(Box<crate::measure::NativeMeasurer>),
    Mock(crate::measure::MockMeasurer),
}

impl SampledMeasurer {
    fn level_check_streaming(
        &mut self,
        plan: &secs_project::MeasurementPlan,
        role: &str,
        seconds: f64,
        cancel: &crate::measure::CancelToken,
        on_level: &mut dyn FnMut(secs_audio::LevelReport),
    ) -> Result<secs_audio::LevelReport, crate::measure::MeasureError> {
        match self {
            Self::Native(measurer) => {
                measurer.level_check_streaming(plan, role, seconds, cancel, on_level)
            }
            Self::Mock(measurer) => {
                measurer.level_check_streaming(plan, role, seconds, cancel, on_level)
            }
        }
    }
}

/// The wire spelling of an error code (`snake_case`), as the envelope writes it.
fn wire_name(code: ErrorCode) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{code:?}"))
}

fn send_play_end(
    job: &crate::jobs::JobContext,
    role: &str,
    outcome: &str,
    error: Option<&IpcError>,
) {
    let mut params = BTreeMap::from([
        ("role".into(), role.into()),
        ("outcome".into(), outcome.into()),
    ]);
    if let Some(error) = error {
        params.insert("error_code".into(), wire_name(error.code));
        params.insert("detail".into(), error.detail.clone());
        if let Some(reason) = error.params.get("reason") {
            params.insert("reason".into(), reason.clone());
        }
    }
    job.send(JobEvent::Log {
        job: job.id(),
        code: "level_play_end".into(),
        params,
    });
}

/// How long a Stop that REW does not take is repeated before the play fails.
const STOP_LIMIT: Duration = Duration::from_secs(2);
const MONITOR_TICK: Duration = Duration::from_millis(100);

/// A play whose Stop REW has not taken yet. The sound may still be on, so its
/// end is told only once REW took the Stop, or as `failed` after [`STOP_LIMIT`].
/// The Stop is repeated after that too, and no other play starts meanwhile.
struct PendingStop {
    since: std::time::Instant,
    /// How the play ends; `None` once that was told.
    finish: Option<(PlayRequest, PlayFinish)>,
    /// Whether the last Stop got no answer at all.
    unreachable: bool,
}

impl PendingStop {
    fn new(play: PlayRequest, finish: PlayFinish) -> Self {
        Self {
            since: std::time::Instant::now(),
            finish: Some((play, finish)),
            unreachable: false,
        }
    }

    /// Sends Stop once. The return value tracks REW's acknowledgement independently of notices.
    fn attempt(
        &mut self,
        rew: &mut impl secs_rew::LevelMonitor,
        link: &crate::measure::RewLink,
        monitor: &mut Monitor<'_>,
    ) -> bool {
        let Err(error) = rew.stop_generator() else {
            return true;
        };
        self.unreachable = matches!(error, secs_rew::RewError::Connection { .. });
        if self.since.elapsed() >= STOP_LIMIT {
            // A play asked for since then cannot start either.
            let play = self.finish.take().map(|(play, _)| play);
            if let Some(play) = play.or_else(|| monitor.unhandled_request()) {
                let error = rew_error(error, link).with_param("reason", "stop");
                monitor.end_play(play, "failed", Some(&error));
            }
        }
        false
    }

    fn notify(self, monitor: &mut Monitor<'_>) -> Result<(), IpcError> {
        if let Some((play, finish)) = self.finish {
            monitor.finish_play(play, finish)?;
        }
        Ok(())
    }
}

fn rew_loop(
    monitor: &mut Monitor<'_>,
    rew: &crate::measure::RewLink,
    process: &(dyn secs_rew::launch::ProcessProbe + Send + Sync),
) -> Result<JobResult, IpcError> {
    let pending = Arc::new(Mutex::new(Vec::<secs_rew::Level>::new()));
    let callback_pending = pending.clone();
    let link = rew;
    let mut rew = link.client();
    secs_rew::LevelMonitor::start(
        &mut rew,
        Arc::new(move |level| lock(&callback_pending).push(level)),
    )
    .map_err(|error| rew_error(error, link))?;
    let mut active: Option<(PlayRequest, std::time::Instant, Option<secs_rew::Level>)> = None;
    let mut stopping: Option<PendingStop> = None;
    let result = (|| {
        while !monitor.job.cancel().is_cancelled() {
            for level in std::mem::take(&mut *lock(&pending)) {
                monitor.send_meter(level.input_dbfs, level.peak_dbfs, level.spl_db, level.clip);
                if let Some((_, _, settled)) = active.as_mut() {
                    *settled = Some(level);
                }
            }
            let requested = monitor.requested_play();
            if active.as_ref().is_some_and(|(play, _, _)| {
                requested
                    .as_ref()
                    .is_none_or(|requested| requested.generation != play.generation)
            }) && let Some((play, _, _)) = active.take()
            {
                stopping = Some(PendingStop::new(play, PlayFinish::Stopped));
            }
            if active
                .as_ref()
                .is_some_and(|(_, started, _)| started.elapsed() >= PLAY_DURATION)
                && let Some((play, _, settled)) = active.take()
            {
                let settled = settled.map(|level| SettledLevel {
                    input_dbfs: level.input_dbfs,
                    spl_db: level.spl_db,
                });
                stopping = Some(PendingStop::new(play, PlayFinish::Done(settled)));
            }
            if let Some(mut stop) = stopping.take() {
                if stop.attempt(&mut rew, link, monitor) {
                    stop.notify(monitor)?;
                } else {
                    stopping = Some(stop);
                }
            }
            // A replacement can arrive after the active request was checked above.
            // Wait for the next pass to stop that play before starting its replacement.
            if let Some(play) = monitor.next_play(active.is_some() || stopping.is_some()) {
                let output = if monitor.plan.roles.iter().any(|role| role == &play.role) {
                    u32::try_from(monitor.plan.output_for(&play.role))
                        .ok()
                        .filter(|value| *value > 0)
                        .ok_or_else(|| input("role", "role has no output"))
                } else {
                    Err(input("role", "unknown measurement role"))
                };
                match output {
                    Err(error) => monitor.finish_play(play, PlayFinish::Failed(error))?,
                    Ok(output) => {
                        if let Err(error) = secs_rew::LevelMonitor::prepare_pink(
                            &mut rew,
                            &play.role,
                            output,
                            play.master_dbfs,
                        ) {
                            // Nothing was asked to sound, so no Stop is owed.
                            let error = rew_error(error, link);
                            monitor.finish_play(play, PlayFinish::Failed(error))?;
                            continue;
                        }
                        // The set-up is several requests long; a stop asked
                        // for meanwhile must not be followed by the sound.
                        if play.cancel.is_cancelled() {
                            monitor.finish_play(play, PlayFinish::Stopped)?;
                            continue;
                        }
                        match secs_rew::LevelMonitor::start_generator(&mut rew) {
                            Ok(()) => active = Some((play, std::time::Instant::now(), None)),
                            Err(error) => {
                                // REW may have started the generator before the reply
                                // was lost, so stop it as the other paths do.
                                let error = rew_error(error, link);
                                stopping = Some(PendingStop::new(play, PlayFinish::Failed(error)));
                                continue;
                            }
                        }
                    }
                }
            }
            std::thread::sleep(MONITOR_TICK);
        }
        Ok(JobResult::Stopped)
    })();
    let owed = match (active, stopping) {
        (Some((play, _, _)), _) => Some(PendingStop::new(play, PlayFinish::Stopped)),
        (None, owed) => owed,
    };
    let cleanup = if let Some(mut stop) = owed {
        // The monitor was closed before the play could end by itself.
        if let Some((_, finish @ PlayFinish::Done(_))) = &mut stop.finish {
            *finish = PlayFinish::Stopped;
        }
        // Keep the job (and its device group) until REW takes the Stop, even
        // when the play has already been reported as failed. A REW that is gone
        // plays nothing and never answers.
        while !stop.attempt(&mut rew, link, monitor) {
            if stop.finish.is_none()
                && stop.unreachable
                && !secs_rew::launch::rew_process_running(process)
            {
                break;
            }
            std::thread::sleep(MONITOR_TICK);
        }
        stop.notify(monitor)
    } else {
        // Nothing the monitor started is left to stop, so one request is enough.
        let _ = secs_rew::LevelMonitor::stop_generator(&mut rew);
        Ok(())
    };
    secs_rew::LevelMonitor::stop(&mut rew);
    match result {
        Err(error) => Err(error),
        Ok(result) => cleanup.map(|()| result),
    }
}

/// Stores a settled level in the project the monitor started from. A level
/// that settles after another project was opened is dropped, and the
/// monitor keeps running.
fn store_level(
    session: &Arc<Mutex<crate::session::Session>>,
    ticket: ProjectTicket,
    job: &JobContext,
    role: &str,
    dbfs: f64,
    spl_db: Option<f64>,
) -> Result<(), IpcError> {
    let stored = session::commit(session, ticket, job, session::Finality::Streaming, |open| {
        open.edit(|project| {
            put_extra_map(project, "levels", role, floored(dbfs));
            if let Some(spl) = finite(spl_db) {
                put_extra_map(project, "spl", role, spl);
            }
        });
        Ok(((), true))
    });
    match stored {
        Err(error) if error.code == ErrorCode::StaleInputs => Ok(()),
        other => other,
    }
}

fn levels_result(project: &Project) -> LevelsResult {
    let read = |key: &str| {
        project
            .extra
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.object())
            .into_iter()
            .flatten()
            .filter_map(|(role, value)| match value {
                PyJson::Float(number) => Some((role.clone(), *number)),
                PyJson::Int(number) | PyJson::Str(number) => {
                    number.parse().ok().map(|number| (role.clone(), number))
                }
                _ => None,
            })
            // Older versions stored the level of a silent input, minus infinity.
            .filter(|(_, level)| level.is_finite())
            .collect()
    };
    LevelsResult {
        levels: read("levels"),
        spl: read("spl"),
    }
}

fn put_extra_map(project: &mut Project, key: &str, role: &str, value: f64) {
    let entry = if let Some((_, value)) = project.extra.iter_mut().find(|(name, _)| name == key) {
        value
    } else {
        project
            .extra
            .push((key.to_owned(), PyJson::Object(Vec::new())));
        &mut project.extra.last_mut().expect("just inserted").1
    };
    if !matches!(entry, PyJson::Object(_)) {
        *entry = PyJson::Object(Vec::new());
    }
    let PyJson::Object(values) = entry else {
        unreachable!()
    };
    let rounded = (value * 100.0).round() / 100.0;
    if let Some((_, stored)) = values.iter_mut().find(|(name, _)| name == role) {
        *stored = PyJson::Float(rounded);
    } else {
        values.push((role.to_owned(), PyJson::Float(rounded)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secs_types::ipc::{JobStatus, MeasureConfigureParams};
    use std::sync::{Weak, mpsc};

    const WAIT: Duration = Duration::from_secs(5);
    const DEVICE_SWITCH: &str = "/audio/java/output-device";
    const SUBSCRIBE: &str = "/input-levels/subscribe";
    const SETUP_FAILURE: &str = "injected monitor setup failure";

    #[derive(Clone)]
    struct FailingSetup {
        path: &'static str,
        entered: mpsc::Sender<()>,
        release: Arc<Mutex<mpsc::Receiver<()>>>,
    }

    impl secs_rew::Transport for FailingSetup {
        fn request(
            &self,
            request: &secs_rew::Request,
        ) -> Result<secs_rew::Response, secs_rew::RewError> {
            if request.path == self.path && request.method == "POST" {
                self.entered.send(()).unwrap();
                lock(&self.release).recv_timeout(WAIT).unwrap();
                return Err(secs_rew::RewError::Connection {
                    path: request.path.clone(),
                    message: SETUP_FAILURE.into(),
                });
            }
            let body = match request.path.as_str() {
                "/audio/driver" => serde_json::json!({"driver": "Java"}),
                "/audio/java/output-devices" => serde_json::json!(["wanted", "current"]),
                "/audio/java/output-channels" => serde_json::json!(["L", "R"]),
                DEVICE_SWITCH => serde_json::json!("current"),
                path => panic!("unexpected REW request: {path}"),
            };
            Ok(secs_rew::Response::ok(body))
        }
    }

    type RecordedEvent = (JobEvent, Option<Result<(), IpcError>>);

    #[derive(Debug)]
    struct TestEvents {
        service: Weak<Service>,
        events: mpsc::Sender<RecordedEvent>,
    }

    impl EventSink for TestEvents {
        fn send(&self, event: JobEvent) {
            // Probe admission while the monitor is notifying the pending
            // request, before the registry sends the job's Finished event.
            let during_close = match &event {
                JobEvent::Log { code, .. } if code == "level_play_end" => {
                    Some(self.service.upgrade().unwrap().level_play(play_params("R")))
                }
                _ => None,
            };
            self.events.send((event, during_close)).unwrap();
        }
    }

    fn play_params(role: &str) -> LevelPlayParams {
        LevelPlayParams {
            role: role.into(),
            master_dbfs: -30.0,
        }
    }

    struct SetupTest {
        dir: std::path::PathBuf,
        service: Arc<Service>,
        events: Arc<TestEvents>,
        received: mpsc::Receiver<RecordedEvent>,
        entered: mpsc::Receiver<()>,
        release: mpsc::Sender<()>,
    }

    impl SetupTest {
        fn new(path: &'static str, name: &str) -> Self {
            let (entered, setup_entered) = mpsc::channel();
            let (release, setup_release) = mpsc::channel();
            let transport = FailingSetup {
                path,
                entered,
                release: Arc::new(Mutex::new(setup_release)),
            };
            let service = Arc::new(Service::new(crate::Deps {
                rew_transport: Arc::new(move || Box::new(transport.clone())),
                ..Default::default()
            }));
            let dir = std::env::temp_dir().join(format!("secs-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let mut session = lock(&service.session);
            session
                .create(dir.join("room.secs"), "2.0", 0, false, false, &dir)
                .unwrap();
            session.require_mut().unwrap().edit(|project| {
                let mut devices = vec![("method".into(), PyJson::Str("rew".into()))];
                if path == DEVICE_SWITCH {
                    devices.push(("output".into(), PyJson::Str("wanted".into())));
                }
                crate::measure::store_devices(project, devices);
            });
            drop(session);

            let (events, received) = mpsc::channel();
            Self {
                dir,
                events: Arc::new(TestEvents {
                    service: Arc::downgrade(&service),
                    events,
                }),
                service,
                received,
                entered: setup_entered,
                release,
            }
        }
    }

    impl Drop for SetupTest {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn pending_device_setup_owns_the_group_without_accepting_play() {
        let test = SetupTest::new(DEVICE_SWITCH, "monitor-switch-fail");
        let (play, competing, snapshots, reserved, start) = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                test.service
                    .start_level_monitor(Default::default(), test.events.clone())
            });
            test.entered.recv_timeout(WAIT).unwrap();
            let play = test.service.level_play(play_params("L"));
            let competing =
                test.service
                    .start_job(JobKind::Measure, Arc::new(crate::NoEvents), |_| {
                        panic!("the reservation excludes any other device job")
                    });
            let snapshots = test.service.jobs.snapshots();
            let reserved = test.service.jobs.running_in_device_group();
            test.release.send(()).unwrap();
            (play, competing, snapshots, reserved, worker.join().unwrap())
        });

        assert_eq!(play.unwrap_err().code, ErrorCode::JobNotFound);
        assert_eq!(competing.unwrap_err().code, ErrorCode::JobBusy);
        assert!(snapshots.is_empty());
        assert!(reserved);
        let error = start.unwrap_err();
        assert_eq!(error.code, ErrorCode::RewUnreachable);
        assert!(error.detail.contains(SETUP_FAILURE));
        assert!(!test.service.jobs.running_in_device_group());
        assert!(test.service.jobs.snapshots().is_empty());
        assert!(lock(&test.service.level.inner).play.is_none());
        assert!(matches!(
            test.received.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    #[test]
    fn failed_subscription_finishes_the_play_accepted_while_it_was_pending() {
        let test = SetupTest::new(SUBSCRIBE, "monitor-subscribe-fail");
        let started = test
            .service
            .start_level_monitor(Default::default(), test.events.clone())
            .unwrap();
        test.entered.recv_timeout(WAIT).unwrap();
        let accepted = test.service.level_play(play_params("L"));
        test.release.send(()).unwrap();
        accepted.unwrap();

        assert!(matches!(
            test.received.recv_timeout(WAIT).unwrap(),
            (JobEvent::Started { job, kind: JobKind::LevelMonitor }, None) if job == started.job
        ));
        let (end, during_close) = test.received.recv_timeout(WAIT).unwrap();
        assert_eq!(
            during_close.unwrap().unwrap_err().code,
            ErrorCode::JobNotFound
        );
        assert!(matches!(
            end,
            JobEvent::Log { job, code, params }
                if job == started.job && code == "level_play_end"
                    && params["role"] == "L" && params["outcome"] == "failed"
                    && params["error_code"] == "rew_unreachable"
                    && params["detail"].contains(SETUP_FAILURE)
        ));
        assert!(matches!(
            test.received.recv_timeout(WAIT).unwrap(),
            (JobEvent::Finished { job, status: JobStatus::Failed, .. }, None)
                if job == started.job
        ));
        assert!(lock(&test.service.level.inner).play.is_none());
    }

    #[test]
    fn a_request_arriving_after_the_active_play_check_waits_for_stop() {
        let service = Arc::new(Service::new(Default::default()));
        let dir = std::env::temp_dir().join(format!("secs-replace-play-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        lock(&service.session)
            .create(dir.join("room.secs"), "2.0", 0, false, false, &dir)
            .unwrap();
        let snapshot = lock(&service.session).snapshot().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let handler = service.clone();
        service
            .start_job(
                JobKind::LevelMonitor,
                Arc::new(crate::NoEvents),
                move |job| {
                    let plan = plan_for(&snapshot.project, &Default::default());
                    let mut monitor = Monitor::new(
                        &handler.session,
                        &handler.level.inner,
                        snapshot.ticket,
                        &job,
                        &plan,
                    );
                    let request = |role: &str| {
                        handler
                            .level_play(LevelPlayParams {
                                role: role.into(),
                                master_dbfs: -30.0,
                            })
                            .unwrap()
                    };
                    request("L");
                    let active = monitor.next_play(false).unwrap();
                    assert_eq!(
                        monitor.requested_play().unwrap().generation,
                        active.generation
                    );
                    // The previous request check saw L. Inject R before the next-play check.
                    request("R");
                    let while_busy = monitor.next_play(true).is_some();
                    assert!(active.cancel.is_cancelled());
                    monitor.finish_play(active, PlayFinish::Stopped)?;
                    let next = monitor.next_play(false).unwrap();
                    tx.send((while_busy, next.role)).unwrap();
                    Ok(JobResult::Stopped)
                },
            )
            .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (false, "R".into()),
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_play_asked_of_an_ended_monitor_is_not_played_by_the_next() {
        #[derive(Debug)]
        struct Ends(std::sync::mpsc::Sender<String>);
        impl EventSink for Ends {
            fn send(&self, event: JobEvent) {
                if matches!(event, JobEvent::Meter { .. }) {
                    self.0.send("meter".into()).unwrap();
                } else if let JobEvent::Log { code, params, .. } = event
                    && code == "level_play_end"
                {
                    self.0.send(params["role"].clone()).unwrap();
                }
            }
        }
        let service = Service::new(Default::default());
        let dir = std::env::temp_dir().join(format!("secs-ended-monitor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        lock(&service.session)
            .create(dir.join("room.secs"), "2.0", 0, false, false, &dir)
            .unwrap();
        service
            .measure_configure(MeasureConfigureParams {
                method: "mock".into(),
                ..Default::default()
            })
            .unwrap();
        // The old caller stored its request after the previous monitor cleared the slot.
        {
            let mut state = lock(&service.level.inner);
            state.next_generation = 1;
            state.play = Some(PlayRequest {
                job: JobId(u64::MAX),
                role: "L".into(),
                master_dbfs: -30.0,
                generation: 1,
                cancel: Default::default(),
            });
        }
        let (tx, rx) = std::sync::mpsc::channel();
        service
            .start_level_monitor(Default::default(), Arc::new(Ends(tx)))
            .unwrap();
        let stale = rx.recv_timeout(Duration::from_millis(500));
        service
            .level_play(LevelPlayParams {
                role: "R".into(),
                master_dbfs: -30.0,
            })
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let fresh = loop {
            let event = rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            if event != "meter" {
                break event;
            }
        };
        service.stop_level_monitor().unwrap();
        assert!(
            service
                .jobs
                .wait_for_device_and_side_mdat(Duration::from_secs(2))
        );
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            stale.is_err(),
            "unexpected play from previous monitor: {stale:?}"
        );
        assert_eq!(fresh, "R");
    }
}
