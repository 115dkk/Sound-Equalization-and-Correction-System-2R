use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use secs_project::{
    DspProfile, Project, PyJson, SpeakerConfig, TargetCurve, TargetJson, calibration_from_project,
    dumps, loads, position_seconds, store_calibration,
};
use secs_types::calibration::{CalibrationSettings, mode_params};
use secs_types::ipc::*;
use secs_types::role::{role_group, role_label};
use secs_types::rules::{
    ARRANGEMENT_COUNTS, ARRANGEMENT_POINTS, CONFIG_GROUPS, TARGET_POINT_LIMITS, TargetPointLimits,
};

use crate::measure::store_devices;
use crate::settings_edit::{received_settings, shown_settings};
use crate::{Service, lock, session};

fn measurement_count(project: &Project) -> usize {
    match &project.measurements {
        PyJson::Array(entries) => entries.len(),
        _ => 0,
    }
}

fn confirm_required(project: &Project) -> IpcError {
    IpcError::new(
        ErrorCode::ConfirmRequired,
        "configuration change clears measurements",
    )
    .with_param("measurements", measurement_count(project).to_string())
}

fn clear_measurements(open: &mut session::OpenProject, arrangement_only: bool) -> Option<String> {
    let count = measurement_count(open.project());
    if count == 0 {
        return None;
    }
    let previous = open
        .edit(|project| std::mem::replace(&mut project.measurements, PyJson::Array(Vec::new())));
    Some(session::push_measurements_undo(
        open,
        previous,
        arrangement_only,
    ))
}

fn config_result(project: &Project) -> ConfigResult {
    let config = &project.config;
    let speakers = config
        .speakers
        .iter()
        .map(|speaker| ConfigSpeaker {
            role: speaker.role.clone(),
            size: speaker.size.clone(),
            bands: speaker
                .bands
                .iter()
                .map(|band| ConfigBand {
                    band: band.band.clone(),
                    out: band.out,
                    pol: band.pol.clone(),
                })
                .collect(),
        })
        .collect();
    let mut grouped: Vec<(String, Vec<usize>)> = Vec::new();
    for (index, speaker) in config.speakers.iter().enumerate() {
        let key = match role_group(&speaker.role) {
            "sub" => "서브",
            key => key,
        }
        .to_owned();
        if let Some((_, members)) = grouped.iter_mut().find(|(name, _)| *name == key) {
            members.push(index);
        } else {
            grouped.push((key, vec![index]));
        }
    }
    let mut groups = Vec::new();
    for (key, id) in CONFIG_GROUPS {
        if let Some((_, speaker_indices)) = grouped.iter().find(|(name, _)| name == key) {
            groups.push(ConfigGroup {
                id: id.into(),
                key: key.to_owned(),
                speaker_indices: speaker_indices.clone(),
            });
        }
    }
    for (key, speaker_indices) in grouped {
        if !CONFIG_GROUPS.iter().any(|(known, _)| *known == key) {
            groups.push(ConfigGroup {
                id: "other".into(),
                key,
                speaker_indices,
            });
        }
    }
    let outputs: Vec<_> = config
        .speakers
        .iter()
        .flat_map(|speaker| speaker.bands.iter().map(|band| band.out))
        .collect();
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for output in &outputs {
        if !seen.insert(*output) {
            duplicates.insert(*output);
        }
    }
    ConfigResult {
        speakers,
        preset: config.preset.clone(),
        device: config.device.clone(),
        groups,
        summary: ConfigSummary {
            speaker_count: config.speakers.len(),
            max_channel: outputs.iter().copied().max().unwrap_or(0),
            outputs,
            duplicate_outputs: duplicates.into_iter().collect(),
            sub_count: config.sub_count(),
        },
    }
}

fn dsp_fields(profile: &DspProfile) -> DspFields {
    DspFields {
        output_rate: profile.output_rate,
        output_rate_editable: matches!(profile.profile.as_str(), "camilla" | "custom"),
        fir_taps: profile.fir_taps,
        fir_budget: profile.fir_budget,
        iir_bands: profile.iir_bands,
        allpass_bands: profile.allpass_bands,
        bm_path_delays: profile.bm_path_delays,
    }
}

fn dsp_result(project: &Project) -> DspResult {
    let fields = dsp_fields(&project.dsp);
    let taps = project.dsp.fir_taps;
    let output_rate = match project.dsp.output_rate {
        OutputRateChoice::Auto => secs_types::rules::DESIGN_RATE,
        OutputRateChoice::Fixed(rate) => rate,
    };
    DspResult {
        profile: project.dsp.profile.clone(),
        name: project.dsp.name.clone(),
        fields,
        presets: DspProfile::presets()
            .into_iter()
            .map(|(key, preset)| DspPreset {
                key: key.into(),
                name: preset.name.clone(),
                fields: dsp_fields(&preset),
            })
            .collect(),
        window_ms: taps as f64 / f64::from(output_rate) * 1000.0,
        resolution_hz: f64::from(output_rate) / taps.max(1) as f64,
    }
}

fn layout_points(count: usize) -> Vec<LayoutPoint> {
    ARRANGEMENT_POINTS
        .into_iter()
        .take(count)
        .enumerate()
        .map(|(index, (x_cm, y_cm, height))| LayoutPoint {
            position: index + 1,
            x_cm,
            y_cm,
            height,
        })
        .collect()
}

fn extra<'a>(project: &'a Project, key: &str) -> Option<&'a PyJson> {
    project
        .extra
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

fn string(value: Option<&PyJson>, default: &str) -> String {
    match value {
        Some(PyJson::Str(value)) => value.clone(),
        Some(PyJson::Int(value)) => value.clone(),
        _ => default.into(),
    }
}

fn integer(value: Option<&PyJson>, default: i64) -> i64 {
    match value {
        Some(PyJson::Int(value) | PyJson::Str(value)) => value.parse().unwrap_or(default),
        Some(PyJson::Float(value)) if value.is_finite() => *value as i64,
        _ => default,
    }
}

fn layout_result(project: &Project) -> LayoutResult {
    let devices = extra(project, "devices").and_then(PyJson::object);
    let get = |key: &str| {
        devices.and_then(|values| {
            values
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value)
        })
    };
    let count = integer(extra(project, "array"), 9) as usize;
    let stored_role = string(get("timing_ref_role"), "");
    let roles = secs_project::measurement_roles(project);
    let role = if roles.iter().any(|(role, _)| role == &stored_role) {
        stored_role
    } else {
        secs_project::default_ref_role(project)
    };
    LayoutResult {
        count: if ARRANGEMENT_COUNTS.contains(&count) {
            count
        } else {
            9
        },
        start_delay: string(extra(project, "start_delay"), "끄기"),
        timing: LayoutTiming {
            reference: string(get("timing_reference"), "acoustic"),
            role,
            output: integer(get("timing_ref_output"), 1),
        },
        arrangements: ARRANGEMENT_COUNTS
            .into_iter()
            .map(|count| LayoutArrangement {
                count,
                points: layout_points(count),
            })
            .collect(),
    }
}

pub(crate) fn set_extra(project: &mut Project, key: &str, value: PyJson) {
    if let Some((_, old)) = project.extra.iter_mut().find(|(name, _)| name == key) {
        *old = value;
    } else {
        project.extra.push((key.into(), value));
    }
}

/// The presets the screen offers, in its order: the curve a new project starts
/// on, then upstream's three (`target_editor.TARGET_PRESETS`). Upstream has no
/// name for the first, so its untouched project reads as 사용자 지정 (U21).
fn target_presets() -> Vec<(&'static str, TargetCurve)> {
    let mut upstream = TargetCurve::presets();
    std::iter::once(("default", TargetCurve::default()))
        .chain(
            ["flat", "harman", "cinema"]
                .into_iter()
                .filter_map(|key| upstream.remove(key).map(|target| (key, target))),
        )
        .collect()
}

/// The preset whose points the target has, `None` for 사용자 지정 (upstream
/// `target_editor.preset_of`). Upstream's menu never reads the stored
/// `bc.target_preset`: a new project keeps `"flat"` there beside non-flat
/// default points.
fn preset_of(target: &TargetCurve) -> Option<String> {
    fn sorted(mut points: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
        points.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        points
    }
    let points = sorted(target.points.clone());
    target_presets()
        .into_iter()
        .find(|(_, preset)| sorted(preset.points.clone()) == points)
        .map(|(key, _)| key.to_owned())
}

fn set_target_preset(project: &mut Project, preset: Option<&str>) {
    if !matches!(project.bc, PyJson::Object(_)) {
        project.bc = PyJson::Object(Vec::new());
    }
    let PyJson::Object(values) = &mut project.bc else {
        unreachable!()
    };
    let value = PyJson::Str(preset.unwrap_or("").into());
    if let Some((_, old)) = values.iter_mut().find(|(name, _)| name == "target_preset") {
        *old = value;
    } else {
        values.push(("target_preset".into(), value));
    }
}

fn target_result(project: &Project) -> TargetResult {
    TargetResult {
        points: project.target.points.clone(),
        preset: preset_of(&project.target),
        presets: target_presets()
            .into_iter()
            .map(|(key, target)| (key.into(), target.points))
            .collect(),
    }
}

fn checked_target(points: Vec<(f64, f64)>) -> Result<TargetCurve, IpcError> {
    if points.len() < TARGET_POINT_LIMITS.min_points {
        return Err(IpcError::invalid(
            "points",
            "at least two target points are required",
        ));
    }
    if points
        .iter()
        .any(|(frequency, level)| !frequency.is_finite() || !level.is_finite())
    {
        return Err(IpcError::invalid("points", "target points must be finite"));
    }
    Ok(TargetCurve::new(
        points
            .into_iter()
            .map(|(frequency, level)| {
                let TargetPointLimits { hz, db, .. } = TARGET_POINT_LIMITS;
                (frequency.clamp(hz.0, hz.1), level.clamp(db.0, db.1))
            })
            .collect(),
    ))
}

/// Reads a target curve file. An error of the code `project_io` alone would
/// speak of the project's own file, so its `reason` names what this one is.
fn read_target(path: &Path) -> Result<TargetCurve, IpcError> {
    let bad_file = |error: &dyn std::fmt::Display| crate::fs::bad_file(path, error);
    let read = || {
        let bytes = crate::fs::read_small(path)?;
        let text = std::str::from_utf8(&bytes).map_err(|error| bad_file(&error))?;
        let raw = loads(text).map_err(|error| bad_file(&error))?;
        let parsed = TargetCurve::from_json(raw).map_err(|error| bad_file(&error))?;
        checked_target(parsed.points).map_err(|error| bad_file(&error.detail))
    };
    read().map_err(|error| match error.code {
        // Says already which file may not be read.
        ErrorCode::PermissionDenied => error,
        _ => error.with_param("reason", "target_file"),
    })
}

/// Writes a file the user chose a path for; see [`read_target`] on `reason`.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), IpcError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|error| crate::fs::io_failure(path, &error, ErrorCode::ProjectIo))
        .and_then(|()| crate::fs::write_atomic(path, bytes, ErrorCode::ProjectIo))
        .map_err(|error| error.with_param("reason", "file_write"))
}

/// Seconds one position of a native measurement takes: every channel plays once
/// in one sequence, whatever repetitions and timing reference are stored for
/// REW (U15). `None` for a project that has not chosen the native method, or
/// whose sequence the measurement would refuse.
fn native_position_seconds(project: &Project) -> Option<f64> {
    let devices = project.extra.iter().find(|(key, _)| key == "devices")?;
    if devices.1.get("method").and_then(PyJson::str) != Some("native") {
        return None;
    }
    let settings = crate::measure::MeasurementSettings::from_project(project).ok()?;
    let plan = crate::measure::plan_for(project, &settings);
    let sample_rate = u32::try_from(plan.sample_rate)
        .ok()
        .filter(|rate| *rate > 0)?;
    let frames = secs_audio::measurement::sequence_frames(
        sample_rate,
        settings.window,
        secs_audio::estimator::sweep_length_samples(&plan.sweep_length).ok()?,
        plan.roles.len(),
    )?;
    let delay = crate::measurement::start_delay(project) as f64;
    Some(delay + frames as f64 / f64::from(sample_rate))
}

impl Service {
    pub(crate) fn config_get(&self) -> Result<ConfigResult, IpcError> {
        let session = lock(&self.session);
        Ok(config_result(session.require()?.project()))
    }

    pub(crate) fn config_apply_preset(
        &self,
        params: ConfigPresetParams,
    ) -> Result<ConfigMutationResult, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        self.refuse_while_measuring()?;
        if measurement_count(open.project()) > 0 && !params.confirm {
            return Err(confirm_required(open.project()));
        }
        let current = &open.project().config;
        let config = if params.preset == "custom" {
            SpeakerConfig {
                speakers: Vec::new(),
                device: current.device.clone(),
                preset: "custom".into(),
                biamp_default: false,
            }
        } else {
            SpeakerConfig::from_preset(&params.preset, &current.device, false)
                .map_err(|error| IpcError::invalid("preset", error.to_string()))?
        };
        let undo_token = clear_measurements(open, false);
        open.edit(|project| project.config = config);
        Ok(ConfigMutationResult {
            config: config_result(open.project()),
            undo_token,
        })
    }

    pub(crate) fn config_set_sub_count(
        &self,
        params: ConfigSubCountParams,
    ) -> Result<ConfigMutationResult, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        let requested = params.count.clamp(0, 8) as usize;
        let changed = open.project().config.sub_count() != requested;
        if changed {
            self.refuse_while_measuring()?;
        }
        if changed && measurement_count(open.project()) > 0 && !params.confirm {
            return Err(confirm_required(open.project()));
        }
        let undo_token = if changed {
            clear_measurements(open, false)
        } else {
            None
        };
        open.edit(|project| project.config.set_sub_count(params.count));
        Ok(ConfigMutationResult {
            config: config_result(open.project()),
            undo_token,
        })
    }

    pub(crate) fn config_set_speaker(
        &self,
        params: ConfigSetSpeakerParams,
    ) -> Result<ConfigResult, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        open.edit_if(|project| {
            let result = project.config.set_speaker(
                params.index,
                params.role,
                params.size,
                params.band_index,
                params.out,
                params.pol,
            );
            let changed = result.is_ok();
            (result, changed)
        })
        .map_err(|error| IpcError::invalid("speaker", error.to_string()))?;
        Ok(config_result(open.project()))
    }

    pub(crate) fn config_add_speaker(&self) -> Result<ConfigResult, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        open.edit_if(|project| {
            let result = project.config.add_speaker();
            let changed = result.is_ok();
            (result, changed)
        })
        .map_err(|error| IpcError::invalid("speaker", error.to_string()))?;
        Ok(config_result(open.project()))
    }

    pub(crate) fn config_remove_speaker(
        &self,
        params: ConfigIndexParams,
    ) -> Result<ConfigResult, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        open.edit_if(|project| {
            let result = project.config.remove_speaker(params.index);
            let changed = result.is_ok();
            (result, changed)
        })
        .map_err(|error| IpcError::invalid("index", error.to_string()))?;
        Ok(config_result(open.project()))
    }

    pub(crate) fn config_renumber(&self) -> Result<ConfigResult, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        open.edit(|project| project.config.renumber());
        Ok(config_result(open.project()))
    }

    pub(crate) fn config_validate(&self) -> Result<Vec<Notice>, IpcError> {
        let session = lock(&self.session);
        Ok(session.require()?.project().config.validation_notices())
    }

    pub(crate) fn patch_sheet_csv(&self, params: PathParams) -> Result<PathResult, IpcError> {
        let session = lock(&self.session);
        let project = session.require()?.project();
        let mut text = String::from("역할,이름,크기,대역,측정 출력,극성\n");
        for speaker in &project.config.speakers {
            for band in &speaker.bands {
                text.push_str(&format!(
                    "{},{},{},{},{},{}\n",
                    speaker.role,
                    role_label(&speaker.role),
                    speaker.size,
                    band.band,
                    band.out,
                    band.pol
                ));
            }
        }
        let path = PathBuf::from(params.path);
        let mut bytes = vec![0xef, 0xbb, 0xbf];
        bytes.extend_from_slice(text.as_bytes());
        write_file(&path, &bytes)?;
        Ok(PathResult {
            path: path.to_string_lossy().into_owned(),
        })
    }

    pub(crate) fn dsp_get(&self) -> Result<DspResult, IpcError> {
        let session = lock(&self.session);
        Ok(dsp_result(session.require()?.project()))
    }

    pub(crate) fn dsp_set(&self, params: DspSetParams) -> Result<DspResult, IpcError> {
        if params.preset.is_some() == params.fields.is_some() {
            return Err(IpcError::invalid(
                "dsp",
                "exactly one of preset or fields is required",
            ));
        }
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        if let Some(preset) = params.preset {
            let mut presets = DspProfile::presets();
            let dsp = presets
                .remove(preset.as_str())
                .ok_or_else(|| IpcError::invalid("preset", "unknown DSP preset"))?;
            open.edit(|project| project.dsp = dsp);
        } else if let Some(fields) = params.fields {
            if let OutputRateChoice::Fixed(rate) = fields.output_rate
                && !secs_dsp::rate::is_output_rate(rate)
            {
                return Err(IpcError::invalid(
                    "output_rate",
                    "unsupported output sample rate",
                ));
            }
            let current = &open.project().dsp;
            if fields.output_rate != current.output_rate
                && !matches!(current.profile.as_str(), "camilla" | "custom")
            {
                return Err(IpcError::invalid(
                    "output_rate",
                    "this DSP preset has a fixed output sample rate",
                ));
            }
            if [
                fields.fir_taps,
                fields.fir_budget,
                fields.iir_bands,
                fields.allpass_bands,
                fields.bm_path_delays,
            ]
            .into_iter()
            .any(|value| value < 0)
            {
                return Err(IpcError::invalid(
                    "fields",
                    "DSP fields must be non-negative",
                ));
            }
            // Changing only the output rate keeps the preset (camilla stays
            // camilla); any other field makes the profile custom.
            let only_rate = fields.fir_taps == current.fir_taps
                && fields.fir_budget == current.fir_budget
                && fields.iir_bands == current.iir_bands
                && fields.allpass_bands == current.allpass_bands
                && fields.bm_path_delays == current.bm_path_delays;
            open.edit(|project| {
                let dsp = &mut project.dsp;
                if !only_rate {
                    dsp.profile = "custom".into();
                }
                dsp.output_rate = fields.output_rate;
                dsp.fir_taps = fields.fir_taps;
                dsp.fir_budget = fields.fir_budget;
                dsp.iir_bands = fields.iir_bands;
                dsp.allpass_bands = fields.allpass_bands;
                dsp.bm_path_delays = fields.bm_path_delays;
            });
        }
        Ok(dsp_result(open.project()))
    }

    pub(crate) fn layout_get(&self) -> Result<LayoutResult, IpcError> {
        let session = lock(&self.session);
        Ok(layout_result(session.require()?.project()))
    }

    pub(crate) fn layout_set(
        &self,
        params: LayoutSetParams,
    ) -> Result<LayoutMutationResult, IpcError> {
        if let Some(count) = params.count
            && !ARRANGEMENT_COUNTS.contains(&count)
        {
            return Err(IpcError::invalid(
                "count",
                "arrangement must be 1, 9, 13, or 17",
            ));
        }
        if let Some(delay) = params.start_delay.as_deref()
            && !secs_types::rules::START_DELAYS.contains(&delay)
        {
            return Err(IpcError::invalid("start_delay", "unknown start delay"));
        }
        if let Some(timing) = &params.timing {
            if !["acoustic", "loopback", "none"].contains(&timing.reference.as_str()) {
                return Err(IpcError::invalid(
                    "timing.reference",
                    "unknown timing reference",
                ));
            }
            if timing.output < 1 {
                return Err(IpcError::invalid(
                    "timing.output",
                    "output must be positive",
                ));
            }
        }
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        let old_count = layout_result(open.project()).count;
        let arrangement_changed = params.count.is_some_and(|count| count != old_count);
        if arrangement_changed {
            self.refuse_while_measuring()?;
        }
        if arrangement_changed && measurement_count(open.project()) > 0 && !params.confirm {
            return Err(confirm_required(open.project()));
        }
        let undo_token = if arrangement_changed {
            clear_measurements(open, true)
        } else {
            None
        };
        open.edit(|project| {
            if let Some(count) = params.count {
                set_extra(project, "array", PyJson::Int(count.to_string()));
            }
            if let Some(delay) = params.start_delay {
                set_extra(project, "start_delay", PyJson::Str(delay));
            }
            if let Some(timing) = params.timing {
                store_devices(
                    project,
                    vec![
                        ("timing_reference".into(), PyJson::Str(timing.reference)),
                        ("timing_ref_role".into(), PyJson::Str(timing.role)),
                        (
                            "timing_ref_output".into(),
                            PyJson::Int(timing.output.to_string()),
                        ),
                    ],
                );
            }
        });
        Ok(LayoutMutationResult {
            layout: layout_result(open.project()),
            undo_token,
        })
    }

    pub(crate) fn position_estimate(&self) -> Result<PositionEstimateResult, IpcError> {
        let session = lock(&self.session);
        let project = session.require()?.project();
        let positions = layout_result(project).count;
        let per_position_seconds =
            native_position_seconds(project).unwrap_or_else(|| position_seconds(project));
        Ok(PositionEstimateResult {
            positions,
            per_position_seconds,
            total_seconds: positions as f64 * per_position_seconds,
        })
    }

    pub(crate) fn target_get(&self) -> Result<TargetResult, IpcError> {
        let session = lock(&self.session);
        Ok(target_result(session.require()?.project()))
    }

    pub(crate) fn target_set_points(
        &self,
        params: TargetPointsParams,
    ) -> Result<TargetResult, IpcError> {
        let target = checked_target(params.points)?;
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        open.edit(|project| {
            project.target = target;
            set_target_preset(project, None);
        });
        Ok(target_result(open.project()))
    }

    pub(crate) fn target_apply_preset(
        &self,
        params: TargetPresetParams,
    ) -> Result<TargetResult, IpcError> {
        let (_, target) = target_presets()
            .into_iter()
            .find(|(key, _)| *key == params.preset)
            .ok_or_else(|| IpcError::invalid("preset", "unknown target preset"))?;
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        open.edit(|project| {
            project.target = target;
            set_target_preset(project, Some(&params.preset));
        });
        Ok(target_result(open.project()))
    }

    pub(crate) fn target_save(&self, params: PathParams) -> Result<PathResult, IpcError> {
        let session = lock(&self.session);
        let project = session.require()?.project();
        let path = PathBuf::from(params.path);
        let text = dumps(&project.target.to_json());
        write_file(&path, text.as_bytes())?;
        Ok(PathResult {
            path: path.to_string_lossy().into_owned(),
        })
    }

    pub(crate) fn target_load(&self, params: PathParams) -> Result<TargetResult, IpcError> {
        let path = PathBuf::from(params.path);
        let target = read_target(&path)?;
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        open.edit(|project| {
            project.target = target;
            set_target_preset(project, None);
        });
        Ok(target_result(open.project()))
    }

    pub(crate) fn calibration_settings_get(&self) -> Result<CalibrationSettings, IpcError> {
        let session = lock(&self.session);
        Ok(shown_settings(session.require()?.project()))
    }

    pub(crate) fn calibration_settings_set(
        &self,
        params: CalibrationSettingsParams,
    ) -> Result<CalibrationSettings, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        let open_project = open.project();
        // Strip inherited values before checked() rounds new crossover edits.
        let mut settings = received_settings(open_project, params.settings).checked()?;
        settings.keep_sent_xo(&calibration_from_project(open_project));
        open.edit(|project| store_calibration(project, &settings));
        Ok(shown_settings(open.project()))
    }

    pub(crate) fn mode_spec(&self, params: ModeSpecParams) -> ModeSpecResult {
        let values = mode_params(params.mode, params.ultra_ms.unwrap_or(200.0));
        ModeSpecResult {
            rc_filter: if values.taps == 0 {
                "iir".into()
            } else {
                "iir_fir".into()
            },
            fir_taps: values.taps,
            fir_taps_by_rate: secs_types::rules::OUTPUT_RATES
                .into_iter()
                .map(|rate| RateTaps {
                    rate,
                    taps: secs_dsp::rate::taps_at(values.taps, rate),
                })
                .collect(),
            peq_bands: values.peq_bands,
            mimo_filter: if params.mimo_fir == Some(true) {
                "fir".into()
            } else {
                "iir".into()
            },
            lift_ms: values.lift_ms,
            phase_frac: values.phase_frac,
            max_latency_ms: values.max_latency_ms,
        }
    }

    pub(crate) fn app_settings_get(&self) -> AppSettings {
        self.app_settings.get()
    }

    pub(crate) fn app_settings_set(
        &self,
        params: AppSettingsParams,
    ) -> Result<AppSettings, IpcError> {
        self.management
            .store(|stored| {
                // A client may send settings it read before the path was chosen.
                let rew_executable = stored.rew_executable.take();
                stored.clone_from(&params.settings);
                stored.rew_executable = rew_executable;
            })
            .map(|revised| revised.settings)
    }

    /// Opens `releases/tag/v<version>` of this repository. Only a plain
    /// release version reaches the URL, so the screen cannot open anything else.
    pub(crate) fn open_release_page(&self, version: &str) -> Result<(), IpcError> {
        if !is_release_version(version) {
            return Err(IpcError::invalid("version", "not a release version"));
        }
        self.deps.host.open_release_page(&format!(
            "https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R/releases/tag/v{version}"
        ))
    }

    /// Adds what the service owns to an adapter's update status.
    pub(crate) fn update_status(
        &self,
        mut status: secs_types::ipc::UpdateStatus,
    ) -> secs_types::ipc::UpdateStatus {
        status.current = self.deps.app_version.to_string();
        status.policy = self.app_settings.updates();
        status
    }
}

/// `MAJOR.MINOR.PATCH`, optionally followed by `-` and dot-separated
/// alphanumeric identifiers: the versions release.yml tags.
fn is_release_version(version: &str) -> bool {
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit())
        })
        && pre.is_none_or(|pre| {
            !pre.is_empty()
                && pre.len() <= 32
                && pre
                    .split('.')
                    .all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()))
        })
}

#[cfg(test)]
mod calibration_settings_tests {
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::{Deps, NoEvents};

    fn call(service: &Service, request: Request) -> Envelope {
        service.call(request, Arc::new(NoEvents))
    }

    #[test]
    fn calibration_settings_set_refuses_out_of_range_without_marking_dirty() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "secs-calibration-settings-set-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let service = Service::new(Deps::default());
        assert!(matches!(
            call(
                &service,
                Request::ProjectNew(ProjectNewParams {
                    path: root.join("room.secs").to_string_lossy().into_owned(),
                    preset: "2.0".into(),
                    sub_count: 0,
                    sample: false,
                    tutorial: false,
                })
            ),
            Envelope::Ok(_)
        ));

        let settings = CalibrationSettings {
            low_limit: secs_types::calibration::LowLimit::Manual {
                hz: secs_types::rules::CALIBRATION_LIMITS.low_limit.0 - 1.0,
            },
            ..Default::default()
        };
        let Envelope::Err(error) = call(
            &service,
            Request::CalibrationSettingsSet(CalibrationSettingsParams { settings }),
        ) else {
            panic!("out-of-range settings must be refused")
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(
            error.params.get("field").map(String::as_str),
            Some("low_limit")
        );

        let Envelope::Ok(response) = call(&service, Request::ProjectInfo) else {
            panic!("project info must succeed")
        };
        let Response::ProjectInfo(info) = *response else {
            panic!("project info response expected")
        };
        assert!(!info.dirty);
        let Envelope::Ok(response) = call(&service, Request::CalibrationSettingsGet) else {
            panic!("settings get must succeed")
        };
        let Response::CalibrationSettingsGet(stored) = *response else {
            panic!("settings response expected")
        };
        assert_eq!(stored.low_limit, CalibrationSettings::default().low_limit);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod release_version_tests {
    use super::is_release_version;

    #[test]
    fn only_plain_release_versions_reach_the_release_url() {
        for ok in ["0.36.0", "1.0.0", "1.2.3-rc.1", "10.20.30"] {
            assert!(is_release_version(ok), "{ok}");
        }
        for bad in [
            "",
            "v0.36.0",
            "0.36",
            "0.36.0.1",
            "0.36.0-",
            "0.36.0-rc..1",
            "0.36.0/../x",
            "0.36.0?x",
            "0.36.0#x",
            "0.36.0-rc 1",
            "a.b.c",
            "0.36.0+build",
        ] {
            assert!(!is_release_version(bad), "{bad}");
        }
    }
}
