//! Reads a project's stored impulse responses.
//!
//! For computation, it removes the microphone and sound card curves attached to
//! a measurement (ADR 0015; docs/DEVIATIONS.md D45). Original-measurement export
//! keeps the stored samples unchanged (F19).
//!
//! This module owns the `calibration_curve_invalid` and
//! `calibration_roles_unmeasured` notices (D60), the read-measurements progress
//! stage, cancellation checks between files, and memory reservation for a whole
//! measurement set.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use secs_engine::{Measurement, MeasurementSet, Samples};
use secs_project::{MeasurementStore, Project, ProjectError, plan_from_project};
use secs_types::ipc::{ErrorCode, IpcError, Notice};

use crate::jobs::JobContext;
use crate::session::{ProjectSnapshot, Session};

#[derive(Debug)]
struct MeasurementRead {
    measurements: MeasurementSet,
    notices: Vec<Notice>,
}

pub(crate) struct LoadedOriginals<'a> {
    pub values: Vec<secs_export::Original>,
    pub(crate) _permit: secs_compute::MemoryPermit<'a>,
}

pub(crate) struct LoadedMeasurements {
    pub project: Project,
    pub values: MeasurementSet,
    pub notices: Vec<Notice>,
}

fn mic_curve(cal: &secs_mdat::CalInfo) -> Option<secs_audio::MicCalibration> {
    let frequencies = cal.freq.as_ref()?;
    let gains = cal.gain.as_ref()?;
    if frequencies.len() != gains.len() {
        return None;
    }
    let phase = cal
        .phase
        .as_ref()
        .filter(|phase| phase.len() == frequencies.len());
    let points = frequencies
        .iter()
        .zip(gains)
        .enumerate()
        .map(
            |(index, (&frequency, &gain_db))| secs_audio::CalibrationPoint {
                frequency: f64::from(frequency),
                gain_db: f64::from(gain_db),
                phase_degrees: phase.map(|values| f64::from(values[index])),
            },
        )
        .collect();
    secs_audio::MicCalibration::from_points(points).ok()
}

pub(crate) fn has_valid_meter_calibration(info: &secs_mdat::SourceInfo) -> bool {
    secs_project::attached_calibration(info)
        .meter
        .and_then(mic_curve)
        .is_some()
}

fn curve_arrays_present(cal: &secs_mdat::CalInfo) -> bool {
    matches!(
        (&cal.freq, &cal.gain),
        (Some(frequencies), Some(gains))
            if frequencies.len() >= 2 && frequencies.len() == gains.len()
    )
}

fn response_correction(info: &secs_mdat::SourceInfo) -> (secs_audio::ResponseCorrection, bool) {
    let attached = secs_project::attached_calibration(info);
    let meter = attached.meter.and_then(mic_curve);
    let invalid_meter = info
        .cal
        .iter()
        .find(|(name, cal)| name == "meterCal" && curve_arrays_present(cal))
        .is_some_and(|(_, cal)| mic_curve(cal).is_none());
    let mut invalid_other = info
        .cal
        .iter()
        .filter(|(name, cal)| name == "scCal" && curve_arrays_present(cal))
        .any(|(_, cal)| mic_curve(cal).is_none());
    let others = attached
        .others
        .into_iter()
        .filter_map(|cal| {
            let curve = mic_curve(cal);
            invalid_other |= curve.is_none();
            curve
        })
        .collect();
    (
        secs_audio::ResponseCorrection::new(meter, others, attached.c_weighted && !invalid_meter),
        invalid_meter || invalid_other,
    )
}

fn measurement_error(
    store: &mut MeasurementStore,
    role: &str,
    pos: i64,
    error: ProjectError,
) -> IpcError {
    let error = match error {
        ProjectError::IrPath { ref path, .. } => {
            crate::fs::bad_file(path, &error).with_param("reason", "ir_path")
        }
        error => {
            let path = store.ir_path_of(role, pos).unwrap_or_default();
            match error {
                ProjectError::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => {
                    crate::fs::read_failed(&path, io)
                }
                error => crate::fs::bad_file(&path, error).with_param("reason", "wav"),
            }
        }
    };
    error
        .with_param("role", role)
        .with_param("position", pos.to_string())
}

fn measured_ir_with_curve_status_from_source(
    store: &mut secs_project::MeasurementStore,
    role: &str,
    pos: i64,
    info: Option<&secs_mdat::SourceInfo>,
) -> Result<((Vec<f32>, u32), bool), IpcError> {
    let (samples, sample_rate) = store
        .ir_of(role, pos)
        .map_err(|error| measurement_error(store, role, pos, error))?;
    let invalid_curve = if let Some(info) = info {
        let (correction, invalid_curve) = response_correction(info);
        if !correction.is_empty() {
            let corrected = correction.apply(&samples, sample_rate).map_err(|error| {
                crate::ServiceError::ProjectMessage(format!(
                    "measurement response correction: {error}"
                ))
            })?;
            return Ok(((corrected, sample_rate), invalid_curve));
        }
        invalid_curve
    } else {
        false
    };
    // The engine owns mutable measurement samples; copy only at this boundary
    // when no microphone response correction has already made an owned buffer.
    Ok(((samples.to_vec(), sample_rate), invalid_curve))
}

fn load_measurements_progress(
    store: &mut secs_project::MeasurementStore,
    sources: &BTreeMap<u32, BTreeMap<String, Arc<secs_mdat::SourceInfo>>>,
    cancel: &secs_compute::CancelToken,
    progress: Option<&secs_compute::StageProgress<'_>>,
) -> Result<MeasurementRead, IpcError> {
    let mut read = read_measurements(store, sources, EVERY, cancel, progress)?;
    read.notices
        .extend(unmeasured_roles(store.project(), &read.measurements));
    read.notices
        .extend(incomplete_positions(store.project(), &read.measurements));
    read.notices.extend(position_levels(&read.measurements));
    read.notices
        .extend(store.records().into_iter().filter_map(|record| {
            let (imported, others): (Vec<_>, Vec<_>) = record
                .ir
                .iter()
                .filter(|(_, path)| !path.is_empty())
                .map(|(role, _)| role)
                .partition(|role| record.source.contains_key(*role));
            let native = others
                .iter()
                .any(|role| !record.spl_offset.contains_key(*role));
            (record.pos >= 0 && native && !imported.is_empty()).then(|| Notice {
                code: "calibration_mixed_sources".into(),
                params: [
                    ("position".into(), record.pos.to_string()),
                    (
                        "roles".into(),
                        imported
                            .into_iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join(","),
                    ),
                ]
                .into(),
            })
        }));
    Ok(read)
}

// Compare each speaker with itself so a subwoofer or a missing role cannot
// change a seat's reference. A pair has no majority: name both positions.
fn position_levels(measurements: &MeasurementSet) -> Option<Notice> {
    use secs_dsp::stats::median;
    if measurements.positions.len() < 2 {
        return None;
    }
    let mut levels = BTreeMap::<_, Vec<_>>::new();
    for (position, roles) in &measurements.positions {
        for (role, measurement) in roles {
            let ir = &measurement.samples;
            let energy = (0..ir.len()).map(|i| ir.at(i).powi(2)).sum::<f64>();
            if energy > 0.0 && energy.is_finite() {
                levels
                    .entry(role)
                    .or_default()
                    .push((*position, 10.0 * energy.log10()));
            }
        }
    }
    let mut offsets = BTreeMap::<_, Vec<_>>::new();
    for readings in levels.values().filter(|v| v.len() >= 2) {
        let reference = median(&readings.iter().map(|&(_, db)| db).collect::<Vec<_>>());
        for &(position, db) in readings {
            let offset = if readings.len() == 2 {
                2.0 * (db - reference)
            } else {
                db - reference
            };
            offsets.entry(position).or_default().push(offset);
        }
    }
    let mut positions = Vec::new();
    let mut largest = 0.0_f64;
    for (position, differences) in offsets {
        let difference = median(&differences).abs();
        if difference > 10.0 {
            positions.push(position.to_string());
            largest = largest.max(difference);
        }
    }
    (!positions.is_empty()).then(|| Notice {
        code: "calibration_position_levels".into(),
        params: [
            ("positions".into(), positions.join(",")),
            ("difference_db".into(), largest.round().to_string()),
        ]
        .into(),
    })
}

/// Whether to read the measurement of a role at a position.
type Wanted<'a> = &'a dyn Fn(i64, &str) -> bool;
const EVERY: Wanted<'static> = &|_, _| true;

/// Reads the `wanted` measurements. Whether a configured speaker is missing
/// can be told only from the whole set, so [`unmeasured_roles`] is not asked
/// here.
fn read_measurements(
    store: &mut secs_project::MeasurementStore,
    sources: &BTreeMap<u32, BTreeMap<String, Arc<secs_mdat::SourceInfo>>>,
    wanted: Wanted<'_>,
    cancel: &secs_compute::CancelToken,
    progress: Option<&secs_compute::StageProgress<'_>>,
) -> Result<MeasurementRead, IpcError> {
    let mut positions = Vec::new();
    let mut notices = Vec::new();
    for record in store.records() {
        if record.pos < 0 {
            continue;
        }
        let mut roles = Vec::new();
        for role in record.ir.keys().filter(|role| wanted(record.pos, role)) {
            // The project reader bounds each WAV to MAX_IR_BYTES but reads it in
            // one call, so cancellation is checked between files.
            if cancel.is_cancelled() {
                return Err(IpcError::new(ErrorCode::Cancelled, "cancelled"));
            }
            let source = u32::try_from(record.pos)
                .ok()
                .and_then(|position| sources.get(&position))
                .and_then(|by_role| by_role.get(role));
            let ((samples, sample_rate), invalid_curve) =
                measured_ir_with_curve_status_from_source(
                    store,
                    role,
                    record.pos,
                    source.map(Arc::as_ref),
                )?;
            if invalid_curve {
                notices.push(Notice {
                    code: "calibration_curve_invalid".into(),
                    params: [
                        ("role".into(), role.clone()),
                        ("position".into(), record.pos.to_string()),
                    ]
                    .into(),
                });
            }
            roles.push((
                role.clone(),
                Measurement {
                    samples: Samples::F32(samples.into()),
                    sample_rate,
                    t0: record.t0.get(role).copied().unwrap_or(0.0),
                },
            ));
            if let Some(progress) = progress {
                progress.advance(1);
            }
        }
        if !roles.is_empty() {
            positions.push((record.pos as u32, roles));
        }
    }
    if cancel.is_cancelled() {
        return Err(IpcError::new(ErrorCode::Cancelled, "cancelled"));
    }
    positions.sort_by_key(|(position, _)| *position);
    Ok(MeasurementRead {
        measurements: MeasurementSet { positions },
        notices,
    })
}

/// The engine calibrates, and the exports carry, only the roles measured at
/// the reference position, the lowest one (`secs_engine::calibrate`). A
/// configured speaker missing there would drop out without a word, even
/// when other positions have it (docs/DEVIATIONS.md D60).
fn unmeasured_roles(project: &Project, measurements: &MeasurementSet) -> Option<Notice> {
    let (_, reference) = measurements.positions.first()?;
    let measured = reference
        .iter()
        .map(|(role, _)| role.as_str())
        .collect::<BTreeSet<_>>();
    let missing = project
        .config
        .speakers
        .iter()
        .map(|speaker| speaker.role.as_str())
        .filter(|role| !measured.contains(role))
        .collect::<Vec<_>>();
    (!missing.is_empty()).then(|| Notice {
        code: "calibration_roles_unmeasured".into(),
        params: [("roles".into(), missing.join(","))].into(),
    })
}

/// The other positions that lack a channel the reference position has. The
/// room correction and MIMO leave such a position out of the mains it affects
/// (docs/DEVIATIONS.md).
fn incomplete_positions(project: &Project, measurements: &MeasurementSet) -> Option<Notice> {
    let ((_, reference), others) = measurements.positions.split_first()?;
    let expected: Vec<_> = reference
        .iter()
        .map(|(role, _)| role.as_str())
        .filter(|role| {
            let speakers = &project.config.speakers;
            speakers.iter().any(|speaker| speaker.role == *role)
        })
        .collect();
    let missing: Vec<_> = others
        .iter()
        .filter_map(|(position, roles)| {
            let gaps: Vec<_> = expected
                .iter()
                .copied()
                .filter(|role| !roles.iter().any(|(name, _)| name == role))
                .collect();
            (!gaps.is_empty()).then(|| format!("{position}:{}", gaps.join(",")))
        })
        .collect();
    (!missing.is_empty()).then(|| Notice {
        code: "calibration_positions_incomplete".into(),
        params: [("missing".into(), missing.join(";"))].into(),
    })
}

fn measurement_bytes(path: &Path, project: &Project, wanted: Wanted<'_>) -> Result<u64, IpcError> {
    let mut bytes = 0_u64;
    let mut store = MeasurementStore::new(path, project.clone());
    for record in store.records() {
        for (role, _) in record
            .ir
            .iter()
            .filter(|(role, raw)| !raw.is_empty() && wanted(record.pos, role))
        {
            let file_bytes = store
                .ir_path_of(role, record.pos)
                .and_then(|wav| fs::metadata(wav).map_err(ProjectError::from))
                .map_err(|error| measurement_error(&mut store, role, record.pos, error))?
                .len()
                .saturating_mul(12);
            bytes = bytes.saturating_add(file_bytes);
        }
    }
    Ok(bytes)
}

fn reserve_measurements<'a>(
    path: &Path,
    project: &Project,
    wanted: Wanted<'_>,
    cancel: &secs_compute::CancelToken,
    budget: &'a secs_compute::MemoryBudget,
) -> Result<secs_compute::MemoryPermit<'a>, IpcError> {
    budget
        .acquire(measurement_bytes(path, project, wanted)?, cancel)
        .map_err(|error| match error {
            secs_compute::MemoryError::Cancelled => {
                IpcError::new(ErrorCode::Cancelled, "cancelled")
            }
            secs_compute::MemoryError::TooLarge { requested, total } => {
                IpcError::new(ErrorCode::EngineInput, error.to_string())
                    .with_param("reason", "memory_budget")
                    .with_param("requested", requested.to_string())
                    .with_param("total", total.to_string())
            }
        })
}

impl ProjectSnapshot {
    pub(crate) fn measured_ir(&self, role: &str, pos: i64) -> Result<(Vec<f32>, u32), IpcError> {
        let mut store = MeasurementStore::new(&self.path, self.project.clone());
        let source = u32::try_from(pos)
            .ok()
            .and_then(|position| self.sources.get(&position))
            .and_then(|by_role| by_role.get(role));
        measured_ir_with_curve_status_from_source(&mut store, role, pos, source.map(Arc::as_ref))
            .map(|(measurement, _)| measurement)
    }

    pub(crate) fn load_measurements(
        &self,
        session: &Mutex<Session>,
        job: &JobContext,
        budget: &secs_compute::MemoryBudget,
    ) -> Result<LoadedMeasurements, IpcError> {
        let permit = reserve_measurements(&self.path, &self.project, EVERY, job.cancel(), budget)?;
        let mut store = MeasurementStore::new(&self.path, self.project.clone());
        let total = store
            .records()
            .iter()
            .filter(|record| record.pos >= 0)
            .map(|record| record.ir.len())
            .sum::<usize>();
        let progress = (total > 0)
            .then(|| job.stage(secs_types::rules::stage::READ_MEASUREMENTS, total as u64));
        let loaded =
            load_measurements_progress(&mut store, &self.sources, job.cancel(), progress.as_ref())?;
        // A failed re-record can restore all metadata and WAVs after this
        // read paired replacement samples with the old metadata.
        if self.recorded_again(session).is_some() {
            return Err(IpcError::new(
                ErrorCode::StaleInputs,
                "project changed while computing",
            ));
        }
        drop(permit);
        Ok(LoadedMeasurements {
            project: self.project.clone(),
            values: loaded.measurements,
            notices: loaded.notices,
        })
    }

    /// The measurements at the `wanted` positions and roles, and no other file.
    pub(crate) fn load_selected(
        &self,
        wanted: &BTreeSet<(i64, &str)>,
        cancel: &secs_compute::CancelToken,
        budget: &secs_compute::MemoryBudget,
    ) -> Result<MeasurementSet, IpcError> {
        let wanted = |position: i64, role: &str| wanted.contains(&(position, role));
        let _permit = reserve_measurements(&self.path, &self.project, &wanted, cancel, budget)?;
        let mut store = MeasurementStore::new(&self.path, self.project.clone());
        read_measurements(&mut store, &self.sources, &wanted, cancel, None)
            .map(|read| read.measurements)
    }

    pub(crate) fn records(&self) -> Vec<secs_project::MeasurementRecord> {
        MeasurementStore::new(&self.path, self.project.clone()).records()
    }

    pub(crate) fn load_originals<'a>(
        &self,
        job: &JobContext,
        budget: &'a secs_compute::MemoryBudget,
    ) -> Result<LoadedOriginals<'a>, IpcError> {
        self.log_source_warnings(job);
        let mut store = MeasurementStore::new(&self.path, self.project.clone());
        let mut records = store.records();
        records.sort_by_key(|record| record.pos);
        let project = store.project().clone();
        let plan_roles = plan_from_project(&project, std::iter::empty()).roles;
        let total = records
            .iter()
            .map(|record| record.ir.values().filter(|path| !path.is_empty()).count())
            .sum::<usize>();
        let permit = reserve_measurements(&self.path, &project, EVERY, job.cancel(), budget)?;
        let mut originals = Vec::with_capacity(total);
        let progress = (total > 0)
            .then(|| job.stage(secs_types::rules::stage::READ_MEASUREMENTS, total as u64));
        for record in records {
            let position = u32::try_from(record.pos).map_err(|_| {
                IpcError::new(
                    ErrorCode::ProjectIo,
                    format!("invalid measurement position {}", record.pos),
                )
            })?;
            let mut roles = record.ir.keys().cloned().collect::<Vec<_>>();
            roles.sort_by_key(|role| {
                plan_roles
                    .iter()
                    .position(|planned| planned == role)
                    .unwrap_or(plan_roles.len())
            });
            for role in roles {
                job.cancel()
                    .check()
                    .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?;
                let raw = record.ir.get(&role).cloned().unwrap_or_default();
                if raw.is_empty() {
                    continue;
                }
                let (samples, sample_rate) = store
                    .ir_of(&role, record.pos)
                    .map_err(|error| measurement_error(&mut store, &role, record.pos, error))?;
                // The bounded WAV reader consumes one whole file. Check on both
                // sides of every file, so cancellation is delayed by at most one
                // MAX_IR_BYTES read rather than by the whole measurement set.
                if let Some(progress) = &progress {
                    progress.advance(1);
                }
                job.cancel()
                    .check()
                    .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?;
                let source_info = self
                    .sources
                    .get(&position)
                    .and_then(|by_role| by_role.get(&role))
                    .map(|source| source.as_ref().clone());
                originals.push(secs_export::Original {
                    position,
                    role: role.clone(),
                    item: secs_mdat::MeasurementInput {
                        title: crate::side_mdat::title(&role, record.pos),
                        notes: crate::side_mdat::notes(record.pos),
                        sample_rate_hz: sample_rate,
                        samples: samples.iter().copied().map(f64::from).collect(),
                        start_time_s: record.t0.get(&role).copied().unwrap_or(0.0),
                        spl_offset_db: record.spl_offset.get(&role).copied(),
                        source_info,
                        computed: false,
                    },
                });
            }
        }
        Ok(LoadedOriginals {
            values: originals,
            _permit: permit,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use secs_mdat::{CalInfo, SourceInfo};
    use secs_project::MeasurementResult;
    use secs_types::ipc::{JobEvent, JobKind, JobResult};

    use super::*;
    use crate::{EventSink, jobs::JobRegistry, lock};

    #[derive(Debug)]
    struct ReplaceThenRestore {
        session: Arc<Mutex<Session>>,
        original: MeasurementResult,
        finished: mpsc::Sender<Option<IpcError>>,
    }

    impl EventSink for ReplaceThenRestore {
        fn send(&self, event: JobEvent) {
            match event {
                JobEvent::Progress {
                    stage,
                    done,
                    total: 1,
                    ..
                } if stage == secs_types::rules::stage::READ_MEASUREMENTS => {
                    // Stage start and completion are always sent. Put a new WAV
                    // in place before the read and restore the recording after it.
                    let mut recording = self.original.clone();
                    if done == 0 {
                        recording.ir[0] = 0.75;
                        recording.t0_s = 0.25;
                    }
                    lock(&self.session)
                        .require_mut()
                        .unwrap()
                        .store_mut()
                        .record(recording, None)
                        .unwrap();
                }
                JobEvent::Finished { error, .. } => self.finished.send(error).unwrap(),
                _ => {}
            }
        }
    }

    #[test]
    fn load_measurements_rejects_a_recording_replaced_and_restored_during_read() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "secs-service-restored-read-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("room.secs");
        let mut original = stored_result("L", 1, vec![0.25], None);
        original.t0_s = 0.125;
        let mut store = MeasurementStore::new(&path, Project::from_preset("2.0").unwrap());
        store.record(original.clone(), None).unwrap();
        let wav = secs_project::ir_file(&path, "L", 1);
        let original_bytes = fs::read(&wav).unwrap();

        let mut session = Session::default();
        session.open(path).unwrap();
        let snapshot = session.snapshot().unwrap();
        let records = snapshot.project.measurements.clone();
        let session = Arc::new(Mutex::new(session));
        let (finished, outcome) = mpsc::channel();
        let registry = JobRegistry::default();
        let worker_session = Arc::clone(&session);
        registry
            .start(
                JobKind::Calibrate,
                Arc::new(ReplaceThenRestore {
                    session: Arc::clone(&session),
                    original,
                    finished,
                }),
                Arc::new(secs_compute::FixedMemory(u64::MAX)),
                move |job| {
                    let budget = secs_compute::MemoryBudget::new(u64::MAX);
                    snapshot.load_measurements(&worker_session, &job, &budget)?;
                    Ok(JobResult::Stopped)
                },
            )
            .unwrap();
        let error = outcome.recv_timeout(Duration::from_secs(10)).unwrap();
        let restored = lock(&session).snapshot().unwrap().project.measurements;
        let restored_bytes = fs::read(wav).unwrap();
        fs::remove_dir_all(root).unwrap();

        assert_eq!(restored, records);
        assert_eq!(restored_bytes, original_bytes);
        assert_eq!(error.map(|error| error.code), Some(ErrorCode::StaleInputs));
    }

    /// Reads a stored IR with the source the store holds, as the loaders do.
    fn measured_ir(store: &mut MeasurementStore, role: &str, pos: i64) -> (Vec<f32>, u32) {
        let source = store.source_of(role, pos);
        measured_ir_with_curve_status_from_source(store, role, pos, source.as_deref())
            .unwrap()
            .0
    }
    #[test]
    fn measurement_budget_rejects_an_existing_file_outside_the_project() {
        let root = std::env::temp_dir().join(format!("secs-budget-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("room.secs");
        let mut store = MeasurementStore::new(&path, Project::from_preset("2.0").unwrap());
        store
            .record(stored_result("L", 1, vec![1.0], None), None)
            .unwrap();
        let other = root.join("other.secs");
        let result = measurement_bytes(&other, store.project(), EVERY);
        fs::remove_dir_all(root).unwrap();
        assert!(
            result.is_err(),
            "read metadata outside other.irs: {result:?}"
        );
    }

    fn level_notices(name: &str, results: Vec<MeasurementResult>) -> Vec<Notice> {
        let root = std::env::temp_dir().join(format!("secs-level-{name}-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let mut store =
            MeasurementStore::new(root.join("room.secs"), Project::from_preset("2.0").unwrap());
        for result in results {
            store.record(result, None).unwrap();
        }
        let read = load_measurements_progress(
            &mut store,
            &BTreeMap::new(),
            &secs_compute::CancelToken::new(),
            None,
        )
        .unwrap();
        fs::remove_dir_all(root).unwrap();
        read.notices
    }

    #[test]
    fn calibration_names_positions_measured_at_another_level() {
        let compare = |levels: &[f32]| {
            let results = levels
                .iter()
                .enumerate()
                .flat_map(|(i, &level)| {
                    ["L", "R"].map(|role| stored_result(role, i as i64 + 1, vec![level, 0.0], None))
                })
                .collect();
            level_notices("positions", results)
        };
        let mut levels = [1.0; 9];
        levels[0] = 0.1;
        let notes = compare(&levels);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].code, "calibration_position_levels");
        assert_eq!(notes[0].params["positions"], "1");
        assert_eq!(notes[0].params["difference_db"], "20");
        levels[0] = 0.5;
        assert!(compare(&levels).is_empty());
        assert!(compare(&[0.1; 9]).is_empty());
        let pair = compare(&[0.2, 1.0]);
        assert_eq!(pair[0].params["positions"], "1,2");
        assert_eq!(pair[0].params["difference_db"], "14");
    }

    #[test]
    fn calibration_names_imported_roles_mixed_with_native_measurements() {
        let mut left = stored_result("L", 1, vec![1.0], None);
        let mut right = stored_result("R", 1, vec![1.0], None);
        right.source = Some("a.mdat".into());
        let check = |left: &MeasurementResult, right: &MeasurementResult| {
            level_notices("sources", vec![left.clone(), right.clone()])
        };
        let notes = check(&left, &right);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].code, "calibration_mixed_sources");
        assert_eq!(notes[0].params["position"], "1");
        assert_eq!(notes[0].params["roles"], "R");
        left.source = Some("b.mdat".into());
        assert!(check(&left, &right).is_empty());
        left.source = None;
        left.spl_offset_db = Some(100.0);
        assert!(check(&left, &right).is_empty());
    }

    fn response_source(frequencies: Vec<f32>, gains: Vec<f32>) -> SourceInfo {
        SourceInfo {
            cal: vec![(
                "meterCal".into(),
                CalInfo {
                    inverse_c_selected: false,
                    source_name: "mic.cal".into(),
                    source_path: "mic.cal".into(),
                    freq: Some(frequencies),
                    gain: Some(gains),
                    phase: None,
                    boxed: Vec::new(),
                },
            )],
            ..SourceInfo::default()
        }
    }

    fn stored_result(
        role: &str,
        position: i64,
        samples: Vec<f32>,
        source_info: Option<SourceInfo>,
    ) -> MeasurementResult {
        MeasurementResult {
            role: role.into(),
            pos: position,
            ir: samples,
            sample_rate: 48_000,
            t0_s: 0.0,
            spl_db: None,
            spl_offset_db: None,
            snr_db: None,
            uuid: None,
            source: None,
            source_info,
        }
    }

    /// A 2.2 project whose file brought only L and R (the 2026-11-08 forum
    /// report: "SUB L" and "SUB R" stayed unassigned): the engine calibrates
    /// the measured roles and the export leaves the subs out, so the result
    /// says which configured speakers it calibrated without.
    #[test]
    fn calibration_names_configured_speakers_without_a_measurement() {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "secs-service-unmeasured-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut store =
            MeasurementStore::new(root.join("room.secs"), Project::from_preset("2.2").unwrap());
        let impulse = vec![1.0, 0.5, 0.25, 0.125];
        for role in ["L", "R"] {
            store
                .record(stored_result(role, 1, impulse.clone(), None), None)
                .unwrap();
        }
        let cancel = secs_compute::CancelToken::new();
        let unmeasured = |store: &mut MeasurementStore| {
            load_measurements_progress(store, &BTreeMap::new(), &cancel, None)
                .unwrap()
                .notices
                .into_iter()
                .filter(|notice| notice.code == "calibration_roles_unmeasured")
                .collect::<Vec<_>>()
        };
        let notices = unmeasured(&mut store);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].params["roles"], "SW1,SW2");

        store
            .record(stored_result("SW1", 2, impulse.clone(), None), None)
            .unwrap();
        let notices = unmeasured(&mut store);
        assert_eq!(
            notices[0].params["roles"], "SW1,SW2",
            "the engine takes only the roles measured at the reference position (TD-289)"
        );

        for role in ["SW1", "SW2"] {
            store
                .record(stored_result(role, 1, impulse.clone(), None), None)
                .unwrap();
        }
        assert!(unmeasured(&mut store).is_empty());
        let notices = load_measurements_progress(&mut store, &BTreeMap::new(), &cancel, None)
            .unwrap()
            .notices;
        assert_eq!(
            notices
                .iter()
                .find(|n| n.code == "calibration_positions_incomplete")
                .expect("missing seat notice")
                .params["missing"],
            "2:L,R,SW2"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn attached_calibration_is_removed_before_the_engine() {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "secs-service-calibration-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("room.secs");
        let mut store = MeasurementStore::new(&path, Project::default());
        let raw = vec![0.25, -0.5, 0.125, 0.75];
        store
            .record(
                stored_result(
                    "L",
                    1,
                    raw.clone(),
                    Some(response_source(vec![20.0, 20_000.0], vec![6.0, 6.0])),
                ),
                None,
            )
            .unwrap();
        let (corrected, rate) = measured_ir(&mut store, "L", 1);
        assert_eq!(rate, 48_000);
        let scale = 10_f64.powf(-6.0 / 20.0);
        for (&actual, &input) in corrected.iter().zip(&raw) {
            let expected = f64::from(input) * scale;
            assert!(
                (f64::from(actual) - expected).abs() <= expected.abs() * 1e-6 + 1e-8,
                "{actual} != {expected}"
            );
        }

        store
            .record(stored_result("R", 1, raw.clone(), None), None)
            .unwrap();
        let untouched = measured_ir(&mut store, "R", 1).0;
        assert_eq!(
            untouched
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            raw.iter().map(|value| value.to_bits()).collect::<Vec<_>>()
        );

        store
            .record(
                stored_result(
                    "L",
                    2,
                    raw.clone(),
                    Some(response_source(vec![100.0, 20.0], vec![6.0, 6.0])),
                ),
                None,
            )
            .unwrap();
        let invalid = measured_ir(&mut store, "L", 2).0;
        assert_eq!(
            invalid
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            raw.iter().map(|value| value.to_bits()).collect::<Vec<_>>()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn split_main_band_measurements_do_not_count_as_full_range() {
        let project = Project::from_preset("2.0").unwrap();
        let roles = ["L:LF", "L:HF", "R"]
            .into_iter()
            .map(|role| {
                (
                    role.to_string(),
                    Measurement {
                        samples: Samples::F32(vec![1.0].into()),
                        sample_rate: 48_000,
                        t0: 0.0,
                    },
                )
            })
            .collect();
        let inputs = MeasurementSet {
            positions: vec![(1, roles)],
        };
        assert_eq!(
            unmeasured_roles(&project, &inputs).unwrap().params["roles"],
            "L"
        );
    }
}
