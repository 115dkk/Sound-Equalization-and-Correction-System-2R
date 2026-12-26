use std::sync::{Arc, Mutex};

use secs_compute::{Context, FixedMemory, MemoryBudget};
use secs_engine::{
    CalibrationRequest, Design, MeasurementSet, Metrics, ProjectView, Tuning, calibrate,
};
use secs_project::{Project, calibration_from_project, store_calibration};
use secs_types::calibration::CalibrationSettings;
use secs_types::ipc::{
    CalibrateParams, CalibrationSummary, ChannelScore, ErrorCode, IpcError, JobKind, JobResult,
    JobStarted, LateEnergy, MetricsSummary, MimoChannelScore, MimoLateEnergy, MimoParams,
    MimoSummary, Notice, ResultsSummary, VerdictSummary, XoCandidateScore, XoGroupScores,
    XoRecommendation,
};

use crate::jobs::JobContext;
use crate::results::{CacheOwner, CalibrationRun, MimoResult, ProjectKeys, calibration_stale};
use crate::session::{self, ProjectSnapshot, ProjectTicket, Session};
use crate::settings_edit::received_settings;
use crate::{EventSink, Service, lock};

/// What loading the measurements needs, taken under the session lock
/// without reading any WAV (TD-37).
#[derive(Debug)]
pub(crate) struct Snapshot {
    project: ProjectSnapshot,
    project_settings: CalibrationSettings,
    settings: CalibrationSettings,
}

pub(crate) struct Prepared {
    pub ticket: ProjectTicket,
    pub project: Project,
    pub project_settings: CalibrationSettings,
    pub settings: CalibrationSettings,
    pub measurements: MeasurementSet,
    pub measurement_notices: Vec<Notice>,
    pub signature: String,
    pub target_key: String,
    pub config_key: String,
}

impl Service {
    /// Whether a MIMO run with these settings (the open project's when the
    /// request carries none) designs FIR supports. With no project open the
    /// answer is `true`, so the acceleration check keeps its place ahead of
    /// the missing-project error.
    pub(crate) fn runs_fir_supports(&self, settings: Option<&CalibrationSettings>) -> bool {
        match settings {
            Some(settings) => settings.mimo_fir,
            None => lock(&self.session).require().map_or(true, |open| {
                calibration_from_project(open.project()).mimo_fir
            }),
        }
    }

    pub(crate) fn start_calibration(
        &self,
        params: CalibrateParams,
        events: Arc<dyn EventSink>,
    ) -> Result<JobStarted, IpcError> {
        let run_mimo = params.mimo && !params.subs_only;
        let background = params.background;
        let selection = run_mimo
            .then(|| self.require_acceleration(self.runs_fir_supports(params.settings.as_ref())))
            .transpose()?;
        let snapshot = self.snapshot(params.settings)?;
        if run_mimo {
            check_mimo_preconditions(&snapshot.project.project, &snapshot.settings)?;
        }
        let subs_only = params.subs_only;
        let session = self.session.clone();
        let gpu_failure = self.gpu_failure.clone();
        self.start_job(JobKind::Calibrate, events, move |job| {
            job.log(settings_notice(&snapshot.settings, background));
            let ctx = compute_context(&job, background);
            let prepared = snapshot.load(&session, &job, ctx.budget())?;
            let groups = project_groups(&prepared.project);
            let inverted = prepared.project.config.inverted_mains();
            let view = ProjectView {
                groups: &groups,
                project_xo: &prepared.project.xo,
                target: &prepared.project.target,
                inverted: &inverted,
            };
            let calibration = calibrate(
                &CalibrationRequest {
                    view: &view,
                    irs: &prepared.measurements,
                    settings: &prepared.settings,
                    subs_only,
                },
                &ctx,
            )
            .map_err(engine_error)?;
            let design = Arc::new(calibration.design);
            // The 2 s export view and the summary's sub sums are built outside
            // the session lock.
            let late_energy = design.late_energy_until(&ctx).map_err(engine_error)?;
            let mut summary = summarize(&design, &prepared.settings, &late_energy);
            summary.notices = prepared.measurement_notices;
            summary.notices.extend(
                secs_export::sub_gain_warnings(&design)
                    .into_iter()
                    .map(crate::curves::warning),
            );
            if calibration.resampled > 0 {
                summary.notices.push(Notice {
                    code: "measurement_resampled".into(),
                    params: [
                        ("count".into(), calibration.resampled.to_string()),
                        ("target_hz".into(), "48000".into()),
                    ]
                    .into(),
                });
            }
            let ticket = prepared.ticket;
            let calibration_key = ProjectKeys {
                config: prepared.config_key.clone(),
                signature: prepared.signature.clone(),
                target: prepared.target_key.clone(),
            }
            .run(&prepared.settings);
            let commit_calibration = |open: &mut session::OpenProject| {
                let run = CalibrationRun::new(
                    summary,
                    prepared.settings.clone(),
                    prepared.signature,
                    prepared.target_key,
                    prepared.config_key,
                    calibration_key.clone(),
                    design.clone(),
                );
                open.results.commit_calibration(run, subs_only);
                let stores_settings =
                    calibration_from_project(open.project()) == prepared.project_settings;
                if stores_settings {
                    open.edit(|project| store_calibration(project, &prepared.settings));
                }
                Ok(((), stores_settings))
            };
            let finality = if run_mimo {
                session::Finality::Phase
            } else {
                session::Finality::Final
            };
            let owner = if subs_only {
                CacheOwner::Subs
            } else {
                CacheOwner::Calibration
            };
            session::commit_results(&session, ticket, &job, finality, owner, commit_calibration)?;
            if let Some(selection) = selection {
                compute_and_commit_mimo(
                    &session,
                    &gpu_failure,
                    ticket,
                    &job,
                    MimoRun {
                        design,
                        settings: prepared.settings,
                        selection,
                        calibration_key,
                        background,
                    },
                )?;
            }
            Ok(JobResult::Calibration)
        })
    }

    pub(crate) fn start_xo(
        &self,
        background: bool,
        events: Arc<dyn EventSink>,
    ) -> Result<JobStarted, IpcError> {
        let snapshot = self.snapshot(None)?;
        let recommendation_key = xo_rec_key(&snapshot.project.project, &snapshot.settings);
        let session = self.session.clone();
        self.start_job(JobKind::RecommendXo, events, move |job| {
            job.log(settings_notice(&snapshot.settings, background));
            let ctx = compute_context(&job, background);
            let prepared = snapshot.load(&session, &job, ctx.budget())?;
            let groups = project_groups(&prepared.project);
            let inverted = prepared.project.config.inverted_mains();
            let view = ProjectView {
                groups: &groups,
                project_xo: &prepared.project.xo,
                target: &prepared.project.target,
                inverted: &inverted,
            };
            let result = secs_engine::xo::recommend_xo(
                &view,
                &prepared.measurements,
                &prepared.settings,
                &Tuning::default(),
                &secs_engine::xo::XO_CANDIDATES,
                &ctx,
            )
            .map_err(engine_error)?;
            let recommendation = XoRecommendation {
                best: result.best,
                candidates: result.candidates,
                table: result
                    .table
                    .into_iter()
                    .map(|(group, rows)| XoGroupScores {
                        group,
                        rows: rows
                            .into_iter()
                            .map(|row| XoCandidateScore {
                                hz: row.fc,
                                flat_pct: row.scores.flat,
                                gd_ms: row.scores.gd,
                                late_db: row.scores.late,
                                score: row.score,
                            })
                            .collect(),
                    })
                    .collect(),
            };
            session::commit(
                &session,
                prepared.ticket,
                &job,
                session::Finality::Final,
                |open| {
                    let mut settings = calibration_from_project(open.project());
                    let xo_unchanged = settings.xo == prepared.settings.xo
                        && settings.xo_rec_include == prepared.settings.xo_rec_include;
                    if xo_unchanged {
                        for (group, hz) in &recommendation.best {
                            match settings.xo.iter_mut().find(|(name, _)| name == group) {
                                Some((_, current)) => *current = *hz,
                                None => settings.xo.push((group.clone(), *hz)),
                            }
                        }
                    }
                    settings.xo_rec = recommendation.best.clone();
                    settings.xo_rec_key.clone_from(&recommendation_key);
                    open.edit(|project| store_calibration(project, &settings));
                    Ok(((), true))
                },
            )?;
            Ok(JobResult::Xo(recommendation))
        })
    }

    pub(crate) fn start_mimo(
        &self,
        params: MimoParams,
        events: Arc<dyn EventSink>,
    ) -> Result<JobStarted, IpcError> {
        let selection =
            self.require_acceleration(self.runs_fir_supports(params.settings.as_ref()))?;
        let session_guard = lock(&self.session);
        let open = session_guard.require().map_err(IpcError::from)?;
        let ticket = session_guard.ticket()?;
        let project_settings = calibration_from_project(open.project());
        let settings = resolve_run_settings(open.project(), &project_settings, params.settings)?;
        check_mimo_preconditions(open.project(), &settings)?;
        let calibration = open.results.live_calibration().ok_or_else(|| {
            IpcError::new(ErrorCode::EngineInput, "calibration must run before MIMO")
        })?;
        if calibration_stale(calibration, open.project()) {
            return Err(IpcError::new(
                ErrorCode::StaleInputs,
                "calibration result is stale",
            ));
        }
        if settings.engine_key() != calibration.settings.engine_key() {
            return Err(IpcError::new(
                ErrorCode::StaleInputs,
                "MIMO settings do not match the calibration result",
            ));
        }
        let calibration_key = calibration.run_key.clone();
        let design = calibration.shared_design();
        drop(session_guard);
        let session = self.session.clone();
        let gpu_failure = self.gpu_failure.clone();
        self.start_job(JobKind::Mimo, events, move |job| {
            job.log(settings_notice(&settings, false));
            compute_and_commit_mimo(
                &session,
                &gpu_failure,
                ticket,
                &job,
                MimoRun {
                    design,
                    settings,
                    selection,
                    calibration_key,
                    background: false,
                },
            )?;
            Ok(JobResult::Mimo)
        })
    }

    pub(crate) fn results(&self) -> Result<ResultsSummary, IpcError> {
        self.read_open(|open, compute| open.results.summary(open.project(), compute))
    }

    /// Holds the session lock only to copy the project; the WAVs are read by
    /// [`Snapshot::load`] inside the job, so a busy group answers `JobBusy`
    /// before any file is read and other requests do not wait (TD-37).
    pub(crate) fn snapshot(
        &self,
        override_settings: Option<CalibrationSettings>,
    ) -> Result<Snapshot, IpcError> {
        let session = lock(&self.session);
        let project = session.snapshot().map_err(IpcError::from)?;
        let project_settings = calibration_from_project(&project.project);
        let settings =
            resolve_run_settings(&project.project, &project_settings, override_settings)?;
        Ok(Snapshot {
            project,
            project_settings,
            settings,
        })
    }
}

fn resolve_run_settings(
    project: &Project,
    project_settings: &CalibrationSettings,
    override_settings: Option<CalibrationSettings>,
) -> Result<CalibrationSettings, IpcError> {
    let is_override = override_settings.is_some();
    let mut settings = override_settings.map_or_else(
        || project_settings.clone(),
        |settings| received_settings(project, settings),
    );
    // A request may carry settings the edit checks never saw; the run, its
    // notes and its export use the bands the engine uses (ADR 0024).
    settings.rc_bands = secs_types::calibration::valid_rc_bands(&settings.rc_bands);
    if is_override {
        let subs = crate::results::active_subs(project, &crate::results::measured_roles(project));
        settings = settings.checked_for_subs(|role| subs.contains(&role))?;
        // The project stores these three within limits `checked` does not
        // cover. Its own reader cuts them, so that the run uses what is
        // read back and its result is not stale at once.
        let mut stored = Project::default();
        store_calibration(&mut stored, &settings);
        let stored = calibration_from_project(&stored);
        settings.subs_manual = stored.subs_manual;
        settings.room_volume_m3 = stored.room_volume_m3;
        settings.bundle_layouts = stored.bundle_layouts;
        settings.keep_sent_xo(project_settings);
    }
    Ok(settings)
}

fn check_mimo_preconditions(
    project: &Project,
    settings: &CalibrationSettings,
) -> Result<(), IpcError> {
    if !settings.mimo_on {
        return Err(engine_error(secs_engine::EngineError::Input(
            "MIMO is disabled".into(),
        )));
    }
    let positions = secs_project::measured_positions(project).len();
    let (available, reason) = secs_engine::availability(positions);
    if !available {
        return Err(engine_error(secs_engine::EngineError::Input(reason)));
    }
    Ok(())
}

struct MimoRun {
    design: Arc<Design>,
    settings: CalibrationSettings,
    selection: secs_engine::AccelerationSelection,
    calibration_key: String,
    background: bool,
}

fn compute_and_commit_mimo(
    session: &Arc<std::sync::Mutex<session::Session>>,
    gpu_failure: &crate::compute::GpuFailure,
    ticket: ProjectTicket,
    job: &JobContext,
    run: MimoRun,
) -> Result<(), IpcError> {
    let MimoRun {
        design,
        settings,
        selection,
        calibration_key,
        background,
    } = run;
    let compute_key = crate::compute::ComputeIdentity::from(&selection.status);
    let ctx = compute_context(job, background);
    let run = secs_engine::compute_with_acceleration(
        &design,
        design.measurements(),
        design.config(),
        &settings,
        &Tuning::default(),
        &ctx,
        &selection,
    )
    .map_err(|error| engine_error(error).with_param("stage", "mimo"))?;
    gpu_failure.record_run(&run.compute);
    let fallback = crate::compute::fallback_notice(&run.compute);
    session::commit_results(
        session,
        ticket,
        job,
        session::Finality::Final,
        CacheOwner::Mimo,
        |open| {
            let mut summary = summarize_mimo(&run);
            summary.notices = fallback.iter().cloned().collect();
            open.results.commit_mimo(MimoResult {
                summary,
                settings_key: settings.mimo_key(),
                compute_key,
                calibration_key,
                run,
            });
            Ok(((), false))
        },
    )?;
    // Only a committed run reports its fallback: a job that is cancelled or
    // refused at the commit leaves no result the message could be about.
    if let Some(notice) = fallback {
        job.log(notice);
    }
    Ok(())
}

fn summarize_mimo(run: &secs_engine::MimoRun) -> MimoSummary {
    MimoSummary {
        stale: false,
        kind: if run.fir { "fir" } else { "iir" }.into(),
        fsiso: run.paths.fsiso,
        support_count: run.paths.paths.len(),
        fir_taps_total: run
            .paths
            .paths
            .iter()
            .map(|path| path.filter.fir_len_48k())
            .sum(),
        fir_taps_by_rate: crate::results::mimo_taps_by_rate(&run.paths, run.fir),
        notes: run.notes.clone(),
        notices: Vec::new(),
        input_count: run
            .paths
            .paths
            .iter()
            .map(|path| &path.input)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        scorecard: run
            .scorecard
            .iter()
            .map(|score| MimoChannelScore {
                role: score.role.clone(),
                after_mimo: metrics(score.after_mimo),
            })
            .collect(),
        late_energy: run
            .late_energy
            .iter()
            .map(|row| MimoLateEnergy {
                role: row.role.clone(),
                position: row.position,
                after_mimo_db: row.after_mimo_db,
            })
            .collect(),
        compute: run.compute.clone(),
    }
}

impl Snapshot {
    /// Reads every IR of the snapshot without the session lock, checking for
    /// cancellation between files and for replacement after reading.
    pub(crate) fn load(
        self,
        session: &Mutex<Session>,
        job: &JobContext,
        budget: &secs_compute::MemoryBudget,
    ) -> Result<Prepared, IpcError> {
        let loaded = self.project.load_measurements(session, job, budget)?;
        check_rc_agreement(&loaded.project, &self.settings, &loaded.values)?;
        let project = loaded.project;
        let keys = ProjectKeys::of(&project);
        Ok(Prepared {
            ticket: self.project.ticket,
            signature: keys.signature,
            target_key: keys.target,
            config_key: keys.config,
            project,
            project_settings: self.project_settings,
            settings: self.settings,
            measurements: loaded.values,
            measurement_notices: loaded.notices,
        })
    }
}

fn check_rc_agreement(
    project: &Project,
    settings: &CalibrationSettings,
    measurements: &MeasurementSet,
) -> Result<(), IpcError> {
    if settings.rc_hi.is_some()
        || settings.rc_hi_basis != secs_types::calibration::RcHiBasis::Agreement
    {
        return Ok(());
    }
    let mains: Vec<_> = project_groups(project)
        .into_iter()
        .filter(|(group, _)| group != "sub")
        .flat_map(|(_, roles)| roles)
        .collect();
    let measured = measurements
        .positions
        .iter()
        .filter(|(_, roles)| {
            roles
                .iter()
                .any(|(role, m)| mains.contains(role) && !m.samples.is_empty())
        })
        .count();
    let required = secs_types::rules::AGREEMENT_MIN_POSITIONS;
    if measured < required {
        return Err(IpcError::new(
            ErrorCode::EngineInput,
            format!("RC agreement requires at least {required} measured positions"),
        )
        .with_param("reason", "rc_agreement_positions")
        .with_param("measured", measured.to_string())
        .with_param("required", required.to_string()));
    }
    Ok(())
}

fn settings_notice(settings: &CalibrationSettings, background: bool) -> Notice {
    Notice {
        code: "calibration_settings".into(),
        params: [
            ("engine_key".into(), settings.engine_key()),
            ("background".into(), background.to_string()),
        ]
        .into(),
    }
}

pub(crate) fn xo_rec_key(project: &Project, settings: &CalibrationSettings) -> String {
    let mut settings = settings.clone();
    settings.xo.clear();
    let keys = ProjectKeys::of(project);
    [
        keys.signature,
        keys.target,
        keys.config,
        settings.engine_key(),
    ]
    .join("|")
}

fn background_threads(available: usize, background: bool) -> (usize, bool) {
    let available = available.max(1);
    if !background {
        (available, false)
    } else if available == 1 {
        (1, true)
    } else {
        ((available / 2).max(1), false)
    }
}

pub(crate) fn compute_context(job: &JobContext, background: bool) -> Context {
    let parallelism = std::thread::available_parallelism().map_or(1, |value| value.get());
    let (threads, paced) = background_threads(parallelism, background);
    let cancel = if paced {
        job.cancel().paced(std::time::Duration::from_millis(50))
    } else {
        job.cancel().clone()
    };
    Context::new(
        threads,
        MemoryBudget::from_probe(&FixedMemory(job.available_memory()), 0.5, 64 * 1024 * 1024),
        job.progress_sink(),
        cancel,
    )
}

pub(crate) fn project_groups(project: &Project) -> Vec<(String, Vec<String>)> {
    project
        .config
        .groups()
        .into_iter()
        .map(|(name, speakers)| {
            (
                name.to_owned(),
                speakers
                    .into_iter()
                    .map(|speaker| speaker.role.clone())
                    .collect(),
            )
        })
        .collect()
}

fn summarize(
    design: &Design,
    settings: &CalibrationSettings,
    late_energy: &[secs_engine::RoleLateEnergy],
) -> CalibrationSummary {
    let scorecard: Vec<_> = design
        .scores
        .iter()
        .map(|scores| ChannelScore {
            role: scores.role.clone(),
            before: metrics(scores.before),
            after: metrics(scores.after),
        })
        .collect();
    let late_energy = late_energy
        .iter()
        .map(|row| LateEnergy {
            role: row.role.clone(),
            position: row.position,
            before_db: row.before_db,
            after_db: row.after_db,
        })
        .collect();
    let count = scorecard.len().max(1) as f64;
    let average = |pick: fn(&MetricsSummary) -> f64, after: bool| {
        scorecard
            .iter()
            .map(|score| pick(if after { &score.after } else { &score.before }))
            .sum::<f64>()
            / count
    };
    CalibrationSummary {
        cached: false,
        stale: false,
        stale_reason: None,
        mode: settings.mode,
        ultra_ms: settings.ultra_ms,
        verdict: VerdictSummary {
            within_1db_before_pct: average(|value| value.in1_20, false),
            within_1db_after_pct: average(|value| value.in1_20, true),
            low_band_time_spread_before_ms: average(|value| value.gd_20, false),
            low_band_time_spread_after_ms: average(|value| value.gd_20, true),
            added_delay_ms: design.latency_ms(),
            position_spread_db: secs_engine::preview::sub_combine(design)
                .and_then(|view| view.seat)
                .map(|(_, after)| after),
        },
        scorecard,
        late_energy,
        latency_ms: design.latency_ms(),
        notes: design.notes.clone(),
        notices: Vec::new(),
        main_roles: design.main_roles().map(str::to_owned).collect(),
        sub_roles: design.sub_roles().map(str::to_owned).collect(),
    }
}

fn metrics(value: Metrics) -> MetricsSummary {
    MetricsSummary {
        level: value.level,
        in1_20: value.in1_20,
        in2_20: value.in2_20,
        in1_200: value.in1_200,
        in2_200: value.in2_200,
        in1_2000: value.in1_2000,
        in2_2000: value.in2_2000,
        turns: value.turns,
        gd_20: value.gd_20,
        gd_100: value.gd_100,
        gd_500: value.gd_500,
        gd24_abs: value.gd24_abs,
        gd24_abs_hz: value.gd24_abs_hz,
        gd24_max: value.gd24_max,
        gd24_span: value.gd24_span,
        gd_30: value.gd_30,
        pre_db: value.pre_db,
    }
}

pub(crate) fn engine_error(error: secs_engine::EngineError) -> IpcError {
    use secs_engine::EngineError;
    let failure = IpcError::new(ErrorCode::EngineInput, error.to_string());
    match error {
        EngineError::Cancelled => IpcError::new(ErrorCode::Cancelled, "cancelled"),
        EngineError::MeasurementSampleRate {
            position,
            role,
            actual_hz,
            expected_hz,
        } => failure
            .with_param("reason", "measurement_sample_rate")
            .with_param("position", position.to_string())
            .with_param("role", role)
            .with_param("actual_hz", actual_hz.to_string())
            .with_param("expected_hz", expected_hz.to_string()),
        EngineError::UnsupportedResamplingRate {
            position,
            role,
            actual_hz,
        } => failure
            .with_param("reason", "unsupported_resampling_rate")
            .with_param("position", position.to_string())
            .with_param("role", role)
            .with_param("actual_hz", actual_hz.to_string())
            .with_param("min_hz", secs_dsp::resample::MIN_RESAMPLE_RATE.to_string())
            .with_param("max_hz", secs_dsp::resample::MAX_RESAMPLE_RATE.to_string()),
        EngineError::InvalidMeasurement { position, role } => failure
            .with_param("reason", "invalid_measurement")
            .with_param("position", position.to_string())
            .with_param("role", role),
        EngineError::DuplicateMeasurement { position, role } => failure
            .with_param("reason", "duplicate_measurement")
            .with_param("position", position.to_string())
            .with_param("role", role),
        EngineError::MissingReferencePosition { position } => failure
            .with_param("reason", "missing_reference_position")
            .with_param("position", position.to_string()),
        EngineError::MissingMainMeasurement { position } => failure
            .with_param("reason", "missing_main_measurement")
            .with_param("position", position.to_string()),
        EngineError::Dsp(detail) => {
            IpcError::new(ErrorCode::Internal, detail.to_string()).with_param("reason", "dsp")
        }
        EngineError::Memory { requested, total } => failure
            .with_param("reason", "memory_budget")
            .with_param("requested", requested.to_string())
            .with_param("total", total.to_string()),
        EngineError::Solver(detail) => {
            IpcError::new(ErrorCode::Internal, detail).with_param("reason", "solver")
        }
        EngineError::MissingSubMeasurement { position, role } => failure
            .with_param("reason", "missing_sub_measurement")
            .with_param("position", position.to_string())
            .with_param("role", role),
        EngineError::SubFilterOrder { role, hp_hz, lp_hz } => failure
            .with_param("reason", "sub_filter_order")
            .with_param("role", role)
            .with_param("hp_hz", hp_hz.to_string())
            .with_param("lp_hz", lp_hz.to_string()),
        EngineError::IncompletePositions {
            usable,
            required,
            position,
            role,
        } => failure
            .with_param("reason", "incomplete_positions")
            .with_param("usable", usable.to_string())
            .with_param("required", required.to_string())
            .with_param("position", position.to_string())
            .with_param("role", role),
        EngineError::Input(_) => failure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secs_engine::{Measurement, Samples};
    use secs_project::MeasurementStore;

    fn snapshot_service() -> (Service, std::path::PathBuf) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "secs-settings-snapshot-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.secs");
        let mut project = Project::default();
        store_calibration(&mut project, &CalibrationSettings::default());
        MeasurementStore::new(&path, project).save().unwrap();
        let service = Service::new(crate::Deps::default());
        lock(&service.session).open(path).unwrap();
        (service, root)
    }

    #[test]
    fn calibration_snapshot_clamps_override_boost_like_settings_edit() {
        let (service, root) = snapshot_service();
        let settings = CalibrationSettings {
            boost_max_db: 1e6,
            ..Default::default()
        };
        assert_eq!(
            service
                .snapshot(Some(settings))
                .unwrap()
                .settings
                .boost_max_db,
            10.0
        );
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn run_override_checks_only_subs_present_in_the_design() {
        let mut project = Project {
            config: secs_project::SpeakerConfig::from_preset("2.2", "", false).unwrap(),
            measurements: secs_project::loads(
                r#"[{"pos":2,"ir":{"L":"l","SW1":"s1","SW2":"s2"}}]"#,
            )
            .unwrap(),
            ..Default::default()
        };
        let settings = CalibrationSettings {
            subs_manual: vec![(
                "SW2".into(),
                secs_types::calibration::SubEntry {
                    hp_hz: 90.0,
                    lp_hz: 80.0,
                    ..Default::default()
                },
            )],
            ..Default::default()
        };
        let resolve = |project: &Project| {
            resolve_run_settings(
                project,
                &CalibrationSettings::default(),
                Some(settings.clone()),
            )
        };
        // An IR can remain on disk after removing the speaker. Do not drop
        // the saved entry or alter its key while ignoring it for this run.
        project.config.set_sub_count(1);
        let resolved = resolve(&project).unwrap();
        assert_eq!(resolved.subs_manual, settings.subs_manual);
        assert_eq!(resolved.engine_key(), settings.engine_key());
        project.config.set_sub_count(2);
        let error = resolve(&project).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.params["field"], "subs_manual.SW2.hp_hz");
        assert_eq!(error.params["reason"], "sub_filter_order");
        // A configured sub measured only away from the reference is inactive too.
        project.measurements = secs_project::loads(
            r#"[{"pos":2,"ir":{"L":"l","SW1":"s1","SW2":"s2"}},
                {"pos":1,"ir":{"L":"l","SW1":"s1"}}]"#,
        )
        .unwrap();
        assert_eq!(resolve(&project).unwrap().subs_manual, settings.subs_manual);
        assert_eq!(settings.checked().unwrap_err().reason, "sub_filter_order");
    }

    #[test]
    fn calibration_snapshot_clamps_manual_subs_like_the_project_reader() {
        let (service, root) = snapshot_service();
        let settings = CalibrationSettings {
            room_volume_m3: Some(3.0),
            subs_manual: vec![(
                "SW1".into(),
                secs_types::calibration::SubEntry {
                    mode: "fixed".into(),
                    gain_db: 30.0,
                    delay_ms: 600.0,
                    ..Default::default()
                },
            )],
            ..Default::default()
        };
        let mut project = Project::default();
        store_calibration(&mut project, &settings);
        let actual = service.snapshot(Some(settings)).unwrap().settings;
        let sub = &actual.subs_manual[0].1;
        assert_eq!(
            (sub.gain_db, sub.delay_ms, actual.room_volume_m3),
            (20.0, 500.0, Some(5.0))
        );
        assert_eq!(
            actual.engine_key(),
            calibration_from_project(&project).engine_key()
        );
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn calibrate_params_settings_are_checked_like_edits() {
        let (service, root) = snapshot_service();
        let settings = CalibrationSettings {
            low_limit: secs_types::calibration::LowLimit::Manual { hz: 5.0 },
            ..Default::default()
        };
        let error = service.snapshot(Some(settings)).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.params["field"], "low_limit");
        assert_eq!(error.params["reason"], "low_limit_range");
        for m3 in [-1.0, f64::NAN, f64::INFINITY, 0.0] {
            let settings = CalibrationSettings {
                room_volume_m3: Some(m3),
                ..Default::default()
            };
            assert_eq!(
                service
                    .snapshot(Some(settings))
                    .unwrap()
                    .settings
                    .room_volume_m3,
                None
            );
        }
        lock(&service.session)
            .require_mut()
            .unwrap()
            .edit(|project| {
                store_calibration(
                    project,
                    &CalibrationSettings {
                        low_limit: secs_types::calibration::LowLimit::Manual { hz: 10.0 },
                        ..Default::default()
                    },
                );
            });
        assert_eq!(
            service
                .snapshot(None)
                .unwrap()
                .settings
                .low_limit
                .rc_start_hz(),
            10.0
        );
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn background_thread_selection_halves_parallelism_and_paces_one_cpu() {
        for (available, expected) in [
            (1, (1, true)),
            (2, (1, false)),
            (3, (1, false)),
            (8, (4, false)),
        ] {
            assert_eq!(background_threads(available, true), expected);
            assert_eq!(background_threads(available, false), (available, false));
        }
    }

    #[test]
    fn rc_agreement_counts_measured_mains_and_respects_manual_upper_limit() {
        let project = Project::from_preset("2.0").unwrap();
        let mut settings = CalibrationSettings {
            rc_hi_basis: secs_types::calibration::RcHiBasis::Agreement,
            ..Default::default()
        };
        let measurement = Measurement {
            samples: Samples::F64(vec![1.0].into()),
            sample_rate: 48000,
            t0: 0.0,
        };
        let mut measurements = MeasurementSet {
            positions: vec![
                (1, vec![("L".into(), measurement.clone())]),
                (2, vec![("L".into(), measurement.clone())]),
                (3, vec![("SW1".into(), measurement.clone())]),
            ],
        };
        let error = check_rc_agreement(&project, &settings, &measurements).unwrap_err();
        assert_eq!(error.code, ErrorCode::EngineInput);
        assert_eq!(error.params["reason"], "rc_agreement_positions");
        assert_eq!(error.params["measured"], "2");
        settings.rc_hi = Some(900.0);
        assert!(check_rc_agreement(&project, &settings, &measurements).is_ok());
        settings.rc_hi = None;
        measurements.positions[2].1.push(("L".into(), measurement));
        assert!(check_rc_agreement(&project, &settings, &measurements).is_ok());
    }

    #[test]
    fn engine_measurement_errors_preserve_context_and_diagnostic_details() {
        use secs_engine::EngineError;
        use serde_json::json;
        let cases = [
            (
                EngineError::MeasurementSampleRate {
                    position: 3,
                    role: "L".into(),
                    actual_hz: 44100,
                    expected_hz: 48000,
                },
                json!({"reason":"measurement_sample_rate","position":"3","role":"L","actual_hz":"44100","expected_hz":"48000"}),
                "invalid input: position 3 L: sample rate 44100 (expected 48000)",
            ),
            (
                EngineError::InvalidMeasurement {
                    position: 2,
                    role: "SW1".into(),
                },
                json!({"reason":"invalid_measurement","position":"2","role":"SW1"}),
                "invalid input: position 2 SW1: empty, silent or nonfinite IR",
            ),
            (
                EngineError::DuplicateMeasurement {
                    position: 4,
                    role: "R".into(),
                },
                json!({"reason":"duplicate_measurement","position":"4","role":"R"}),
                "invalid input: position 4: duplicate role R",
            ),
            (
                EngineError::MissingReferencePosition { position: 7 },
                json!({"reason":"missing_reference_position","position":"7"}),
                "invalid input: missing main position",
            ),
            (
                EngineError::MissingSubMeasurement {
                    position: 7,
                    role: "SW2".into(),
                },
                json!({"reason":"missing_sub_measurement","position":"7","role":"SW2"}),
                "invalid input: position 7: missing sub measurement SW2",
            ),
            (
                EngineError::SubFilterOrder {
                    role: "SW2".into(),
                    hp_hz: 90.5,
                    lp_hz: 80.0,
                },
                json!({"reason":"sub_filter_order","role":"SW2","hp_hz":"90.5","lp_hz":"80"}),
                "invalid input: sub_manual.SW2.hp_hz 90.5 Hz must be below lp_hz 80 Hz",
            ),
            (
                EngineError::IncompletePositions {
                    usable: 1,
                    required: 3,
                    position: 4,
                    role: "SW2".into(),
                },
                json!({"reason":"incomplete_positions","usable":"1","required":"3","position":"4","role":"SW2"}),
                "invalid input: 1 positions have every needed channel (need 3); position 4 has no SW2",
            ),
            (
                EngineError::MissingMainMeasurement { position: 5 },
                json!({"reason":"missing_main_measurement","position":"5"}),
                "invalid input: no measured main",
            ),
        ];
        for (error, params, detail) in cases {
            let error = engine_error(error);
            assert_eq!(error.code, ErrorCode::EngineInput);
            assert_eq!(serde_json::to_value(error.params).unwrap(), params);
            assert_eq!(error.detail, detail);
            assert!(!error.retryable);
        }
        // A similar-looking legacy string must not acquire an invented reason.
        let legacy = engine_error(EngineError::Input(
            "position 3 L: sample rate 44100 (expected 48000)".into(),
        ));
        assert_eq!(legacy.code, ErrorCode::EngineInput);
        assert!(legacy.params.is_empty());
        assert_eq!(
            legacy.detail,
            "invalid input: position 3 L: sample rate 44100 (expected 48000)"
        );
        let dsp = engine_error(EngineError::Dsp(secs_dsp::DspError::InvalidArgument(
            "invalid FFT length".into(),
        )));
        assert_eq!(dsp.code, ErrorCode::Internal);
        assert_eq!(dsp.detail, "invalid FFT length");
        assert_eq!(
            serde_json::to_value(dsp.params).unwrap(),
            json!({"reason":"dsp"})
        );
        let memory = engine_error(EngineError::Memory {
            requested: 2048,
            total: 1024,
        });
        assert_eq!(memory.code, ErrorCode::EngineInput);
        assert_eq!(
            serde_json::to_value(memory.params).unwrap(),
            json!({"reason":"memory_budget","requested":"2048","total":"1024"})
        );
        let solver = engine_error(EngineError::Solver("singular ridge system".into()));
        assert_eq!(solver.code, ErrorCode::Internal);
        assert_eq!(solver.detail, "singular ridge system");
        assert_eq!(
            serde_json::to_value(solver.params).unwrap(),
            json!({"reason":"solver"})
        );
        let cancelled = engine_error(EngineError::Cancelled);
        assert_eq!(cancelled.code, ErrorCode::Cancelled);
        assert_eq!(cancelled.detail, "cancelled");
        assert!(cancelled.params.is_empty());
    }

    #[test]
    fn unsupported_resampling_rate_has_a_distinct_actionable_reason() {
        let error = engine_error(secs_engine::EngineError::UnsupportedResamplingRate {
            position: 4,
            role: "SW2".into(),
            actual_hz: 1000,
        });
        assert_eq!(error.code, ErrorCode::EngineInput);
        assert_eq!(
            serde_json::to_value(error.params).unwrap(),
            serde_json::json!({
                "reason": "unsupported_resampling_rate", "position": "4", "role": "SW2",
                "actual_hz": "1000", "min_hz": "8000", "max_hz": "384000"
            })
        );
    }

    #[test]
    fn xo_sample_rate_failure_reaches_ipc_with_the_affected_measurement() {
        let project = Project::from_preset("2.1").unwrap();
        let groups = project_groups(&project);
        let inverted = project.config.inverted_mains();
        let view = ProjectView {
            groups: &groups,
            project_xo: &project.xo,
            target: &project.target,
            inverted: &inverted,
        };
        let measurements = MeasurementSet {
            positions: vec![(
                3,
                ["L", "R", "SW1"]
                    .into_iter()
                    .map(|role| {
                        (
                            role.into(),
                            Measurement {
                                samples: Samples::F64(vec![1.0].into()),
                                sample_rate: if role == "L" { 44100 } else { 48000 },
                                t0: 0.0,
                            },
                        )
                    })
                    .collect(),
            )],
        };
        let error = secs_engine::xo::recommend_xo(
            &view,
            &measurements,
            &CalibrationSettings::default(),
            &Tuning::default(),
            &secs_engine::xo::XO_CANDIDATES,
            &Context::serial(),
        )
        .map_err(engine_error)
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::EngineInput);
        assert_eq!(
            serde_json::to_value(error.params).unwrap(),
            serde_json::json!({
                "reason": "measurement_sample_rate", "position": "3", "role": "L",
                "actual_hz": "44100", "expected_hz": "48000",
            })
        );
        assert_eq!(
            error.detail,
            "invalid input: position 3 L: sample rate 44100 (expected 48000)"
        );
    }

    #[test]
    fn calculation_cleans_extra_bands_that_a_settings_edit_refuses() {
        use secs_types::calibration::RcBand;
        let band = |lo_hz| RcBand {
            lo_hz,
            hi_hz: 2000.0,
        };
        let settings = CalibrationSettings {
            rc_bands: [800.0, 9.0, 700.0, 300.0, 600.0, 400.0].map(band).to_vec(),
            ..Default::default()
        };
        assert_eq!(settings.clone().checked().unwrap_err().field, "rc_bands");
        let run = resolve_run_settings(
            &Project::default(),
            &CalibrationSettings::default(),
            Some(settings),
        )
        .unwrap();
        assert_eq!(run.rc_bands, [300.0, 400.0, 600.0, 700.0].map(band));
    }
}
