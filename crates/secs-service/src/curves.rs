#[cfg(test)]
#[path = "curves_tests.rs"]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use secs_engine::{
    Design,
    preview::{XoPreview, sub_combine},
};
use secs_project::{
    MeasurementRecord, Project, TargetCurve, calibration_from_project, store_calibration,
};
use secs_types::{
    calibration::CalibrationSettings,
    ipc::*,
    role::{RoleKind, role_kind},
};

use crate::compute::ComputeIdentity;
use crate::session::{OpenProject, ProjectSnapshot, ProjectTicket};
use crate::{Service, lock};

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) struct CurveCacheKey {
    ticket: ProjectTicket,
    role: String,
    position: i64,
    uuid: Option<String>,
    ir: String,
    calibration: Option<u64>,
}

pub(crate) type CurvesCache = Mutex<HashMap<CurveCacheKey, Arc<Vec<f64>>>>;

struct CurvesInput {
    subs_only: bool,
    stale: bool,
    project_settings: CalibrationSettings,
    target: TargetCurve,
    project_xo: Vec<(String, f64)>,
    run: Option<(Arc<Design>, CalibrationSettings)>,
    mimo_spl: Vec<(String, Vec<f64>)>,
    measurement: Option<(ProjectSnapshot, String)>,
}

#[cfg(test)]
use secs_engine::Design as display;

fn axes(frequency_hz: [f64; 2], value: [f64; 2], unit: &str) -> CurveAxes {
    CurveAxes {
        frequency_hz,
        value,
        unit: unit.into(),
    }
}
fn series(kind: &str, role: Option<&str>, values: &[f64], offset: f64) -> ResultCurve {
    ResultCurve {
        kind: kind.into(),
        role: role.map(str::to_owned),
        values: values.iter().map(|v| v - offset).collect(),
    }
}
fn band_values(grid: &[f64], values: &[f64], lo: f64, hi: f64) -> Vec<f64> {
    grid.iter()
        .zip(values)
        .filter(|(f, _)| (lo..=hi).contains(*f))
        .map(|(_, v)| *v)
        .collect()
}

fn input_hp_spl(grid: &[f64], hz: f64) -> Vec<f64> {
    secs_dsp::response::band_filter(grid, hz, "HP", "BW48")
        .expect("BW48 is a fixed input high-pass type")
        .into_iter()
        .map(|value| 20.0 * secs_dsp::response::magnitude(value).log10())
        .collect()
}

fn input_hp_group_delay(grid: &[f64], hz: f64) -> Vec<f64> {
    use std::f64::consts::PI;

    let response = secs_dsp::response::band_filter(grid, hz, "HP", "BW48")
        .expect("BW48 is a fixed input high-pass type");
    let mut phase: Vec<_> = response.into_iter().map(|value| value.arg()).collect();
    for index in 1..phase.len() {
        let delta = phase[index] - phase[index - 1];
        phase[index] -= ((delta + PI) / (2.0 * PI)).floor() * 2.0 * PI;
    }
    let omega: Vec<_> = grid.iter().map(|frequency| 2.0 * PI * frequency).collect();
    let mut delay = vec![0.0; grid.len()];
    delay[0] = -(phase[1] - phase[0]) / (omega[1] - omega[0]) * 1000.0;
    let last = grid.len() - 1;
    delay[last] = -(phase[last] - phase[last - 1]) / (omega[last] - omega[last - 1]) * 1000.0;
    for index in 1..last {
        let left = omega[index] - omega[index - 1];
        let right = omega[index + 1] - omega[index];
        let derivative = -right / (left * (left + right)) * phase[index - 1]
            + (right - left) / (left * right) * phase[index]
            + left / (right * (left + right)) * phase[index + 1];
        delay[index] = -derivative * 1000.0;
    }
    delay
}

fn add_adjustment(curves: &mut [ResultCurve], kinds: &[&str], adjustment: &[f64]) {
    for curve in curves
        .iter_mut()
        .filter(|curve| kinds.contains(&curve.kind.as_str()))
    {
        for (value, add) in curve.values.iter_mut().zip(adjustment) {
            *value += add;
        }
    }
}

fn extra_bands(settings: &CalibrationSettings) -> Vec<(f64, f64)> {
    let mut bands: Vec<_> = settings
        .rc_bands
        .iter()
        .map(|band| (band.lo_hz, band.hi_hz))
        .collect();
    bands.sort_by(|left, right| left.0.total_cmp(&right.0));
    bands
}
fn offset(design: &Design) -> f64 {
    let target = design.target.sample(&Design::spl_grid());
    Design::percentile(
        &design
            .target_display
            .iter()
            .zip(target)
            .map(|(v, t)| v - t)
            .collect::<Vec<_>>(),
        50.0,
    )
}

fn lowest_measured_position(records: &[MeasurementRecord], role: &str) -> Option<i64> {
    records
        .iter()
        .filter(|record| record.ir.contains_key(role))
        .map(|record| record.pos)
        .min()
}

fn measurement_reference(
    project: &Project,
    records: &[MeasurementRecord],
) -> Option<CurveReference> {
    let groups = crate::calibration::project_groups(project);
    if let Some((role, position)) = groups
        .iter()
        .filter(|(group, _)| group != "sub")
        .flat_map(|(_, roles)| roles)
        .find_map(|role| {
            lowest_measured_position(records, role).map(|lowest| {
                let at_main = records
                    .iter()
                    .any(|record| record.pos == 1 && record.ir.contains_key(role));
                let position = if at_main { 1 } else { lowest };
                (role.clone(), position)
            })
        })
    {
        return Some(CurveReference {
            role,
            position,
            band: CurveReferenceBand::Mid,
        });
    }
    groups
        .iter()
        .filter(|(group, _)| group == "sub")
        .flat_map(|(_, roles)| roles)
        .find_map(|role| {
            lowest_measured_position(records, role).map(|position| CurveReference {
                role: role.clone(),
                position,
                band: CurveReferenceBand::Sub,
            })
        })
}

fn sub_reference(curve: &[f64]) -> f64 {
    let band: Vec<_> = Design::measurement_grid()
        .into_iter()
        .zip(curve)
        .filter(|(frequency, _)| (40.0..=120.0).contains(frequency))
        .map(|(_, value)| *value)
        .collect();
    secs_dsp::pairwise_sum(&band) / band.len() as f64
}

fn curves_input(
    open: &OpenProject,
    ticket: ProjectTicket,
    params: &ResultCurvesParams,
    compute_key: &ComputeIdentity,
) -> Result<CurvesInput, IpcError> {
    // The BA tab shows the last subs-only run while there is one, as
    // upstream's `_draw_subs` does (`source = sub_run or run`).
    let subs_only = params.tab == ResultTab::Ba && open.results.subs().is_some();
    let run = if subs_only {
        open.results.subs()
    } else {
        open.results.live_calibration()
    };
    let project = open.project();
    let stale = run.is_some_and(|run| crate::results::calibration_stale(run, project));
    let project_settings = calibration_from_project(project);
    let mimo_spl = if params.tab == ResultTab::Spl && run.is_some() {
        match open.results.mimo(project, compute_key).shown() {
            Some(crate::results::MimoView::Live(mimo)) => mimo.run.spl_mimo.clone(),
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let measurement = if params.tab == ResultTab::Spl && run.is_none() {
        let roles = open
            .store()
            .records()
            .into_iter()
            .find(|record| record.pos == 1)
            .map(|record| record.ir)
            .unwrap_or_default();
        let role = params.channel.clone().or_else(|| {
            project
                .config
                .speakers
                .iter()
                .find(|speaker| roles.contains_key(&speaker.role))
                .map(|speaker| speaker.role.clone())
        });
        role.filter(|role| roles.contains_key(role))
            .map(|role| (ProjectSnapshot::of(ticket, open), role))
    } else {
        None
    };
    Ok(CurvesInput {
        subs_only,
        stale,
        project_settings,
        target: project.target.clone(),
        project_xo: project.xo.clone(),
        run: run.map(|run| (run.shared_design(), run.settings.clone())),
        mimo_spl,
        measurement,
    })
}

/// Computes curves from the values copied while the project was locked.
///
/// If the project changes after that lock is released, this request still
/// answers from its snapshot. It deliberately does not re-check the ticket.
fn curves_from(
    input: CurvesInput,
    params: ResultCurvesParams,
) -> Result<ResultCurvesResult, IpcError> {
    let CurvesInput {
        subs_only,
        stale,
        project_settings,
        target,
        project_xo,
        run,
        mimo_spl,
        measurement,
    } = input;
    let mut result = ResultCurvesResult {
        tab: params.tab,
        grid: Vec::new(),
        curves: Vec::new(),
        stale,
        subs_only,
        axes: match params.tab {
            ResultTab::Spl => axes([5.0, 20000.0], [-30.0, 15.0], "db"),
            ResultTab::Gd => axes([5.0, 5000.0], [-10.0, 100.0], "ms"),
            ResultTab::Xo => axes([5.0, 500.0], [-30.0, 12.0], "db"),
            ResultTab::Ba => axes([5.0, 300.0], [-40.0, 6.0], "db"),
        },
        rc_band_hz: matches!(params.tab, ResultTab::Spl | ResultTab::Gd).then(|| {
            run.as_ref().map_or(
                (project_settings.rc_lo, project_settings.rc_hi),
                |(design, settings)| (settings.rc_lo, Some(design.rc_hi)),
            )
        }),
        rc_bands_hz: if matches!(params.tab, ResultTab::Spl | ResultTab::Gd) {
            run.as_ref().map_or_else(
                || extra_bands(&project_settings),
                |(_, settings)| extra_bands(settings),
            )
        } else {
            Vec::new()
        },
        xo_hz: None,
    };
    let Some((design, _run_settings)) = run else {
        if params.tab == ResultTab::Spl
            && let Some((snapshot, role)) = measurement
        {
            let (samples, rate) = snapshot.measured_ir(&role, 1)?;
            let curve = Design::measurement_spl(
                &samples
                    .iter()
                    .map(|&value| f64::from(value))
                    .collect::<Vec<_>>(),
                rate as f64,
            );
            result.grid = Design::spl_grid();
            let sampled_target = target.sample(&result.grid);
            let level = Design::percentile(&band_values(&result.grid, &curve, 200.0, 2000.0), 50.0)
                - Design::percentile(
                    &band_values(&result.grid, &sampled_target, 200.0, 2000.0),
                    50.0,
                );
            let mid =
                Design::percentile(&band_values(&result.grid, &curve, 20.0, 20000.0), 50.0) - level;
            result.axes.value = [mid - 30.0, mid + 15.0];
            result.curves = vec![
                series("before", None, &curve, level),
                series("target", None, &sampled_target, 0.0),
            ];
        }
        return Ok(result);
    };
    let design = design.as_ref();
    let offset = offset(design);
    let role = params
        .channel
        .as_deref()
        .or_else(|| design.scores.first().map(|score| score.role.as_str()));
    match params.tab {
        ResultTab::Spl | ResultTab::Gd => {
            let Some(score) = design
                .scores
                .iter()
                .find(|score| Some(score.role.as_str()) == role)
            else {
                return Ok(result);
            };
            if params.tab == ResultTab::Spl {
                result.grid = Design::spl_grid();
                result.curves = vec![
                    series("before", None, &score.spl_before, offset),
                    series("after", None, &score.spl_after, offset),
                    series("target", None, &target.sample(&result.grid), 0.0),
                ];
                if let Some((_, values)) = mimo_spl.iter().find(|(role, _)| role == &score.role) {
                    result.curves.push(series("mimo", None, values, offset));
                }
                let mid = Design::percentile(
                    &band_values(&result.grid, &design.target_display, 20.0, 20000.0),
                    50.0,
                ) - offset;
                result.axes.value = [mid - 30.0, mid + 15.0];
            } else {
                result.grid = Design::gd_grid();
                result.curves = vec![
                    series("before", None, &score.gd_before, 0.0),
                    series("after", None, &score.gd_after, 0.0),
                ];
                let both: Vec<_> = score
                    .gd_before
                    .iter()
                    .chain(&score.gd_after)
                    .copied()
                    .filter(|value| value.is_finite())
                    .collect();
                if !both.is_empty() {
                    result.axes.value = [
                        (Design::percentile(&both, 1.0) - 5.0).clamp(-50.0, -5.0),
                        (Design::percentile(&both, 99.0) + 10.0).clamp(30.0, 400.0),
                    ];
                }
            }
        }
        ResultTab::Xo => {
            let group = params.group.as_deref().or_else(|| {
                design
                    .groups
                    .iter()
                    .find(|(group, roles)| {
                        group != "sub" && role.is_some_and(|role| roles.iter().any(|r| r == role))
                    })
                    .map(|(group, _)| group.as_str())
            });
            if let Some(group) =
                group.filter(|group| design.groups.iter().any(|(name, _)| name == group))
                && design.has_sub_design()
            {
                let hz = params.xo_hz.unwrap_or_else(|| {
                    project_settings
                        .xo
                        .iter()
                        .chain(&project_xo)
                        .find(|(name, _)| name == group)
                        .map_or(80.0, |(_, hz)| *hz)
                });
                let view = XoPreview::new(design).curves(
                    design,
                    group,
                    hz,
                    params.corrected.unwrap_or(true),
                    role,
                );
                let mid = Design::percentile(&view.target, 50.0) - offset;
                result.axes.value = [mid - 30.0, mid + 12.0];
                result.grid = view.grid;
                result.xo_hz = Some(hz);
                result.curves = vec![
                    series("target", None, &view.target, offset),
                    series("main", None, &view.main, offset),
                    series("sub", None, &view.sub, offset),
                    series("sum", None, &view.sum, offset),
                ];
            }
        }
        ResultTab::Ba => {
            if let Some(view) = sub_combine(design) {
                result.grid = view.grid;
                result
                    .curves
                    .push(series("target", None, &target.sample(&result.grid), 0.0));
                for (role, before) in &view.before {
                    result
                        .curves
                        .push(series("before", Some(role), before, offset));
                    if let Some((_, after)) = view.after.iter().find(|(name, _)| name == role) {
                        result
                            .curves
                            .push(series("after", Some(role), after, offset));
                    }
                }
                result
                    .curves
                    .push(series("sum_before", None, &view.sum_before, offset));
                result
                    .curves
                    .push(series("sum_after", None, &view.sum_after, offset));
                let top = band_values(&result.grid, &view.sum_before, view.band.0, view.band.1)
                    .into_iter()
                    .chain(band_values(
                        &result.grid,
                        &view.sum_after,
                        view.band.0,
                        view.band.1,
                    ))
                    .reduce(f64::max)
                    .unwrap_or(0.0)
                    - offset;
                result.axes.value = [top - 40.0, top + 6.0];
            }
        }
    }
    if let Some(hz) = design.signal_chain().input_hp_hz {
        match params.tab {
            ResultTab::Spl | ResultTab::Ba => {
                let adjustment = input_hp_spl(&result.grid, hz);
                add_adjustment(
                    &mut result.curves,
                    &["after", "target", "sum_after"],
                    &adjustment,
                );
            }
            ResultTab::Gd => {
                let adjustment = input_hp_group_delay(&result.grid, hz);
                add_adjustment(&mut result.curves, &["after"], &adjustment);
            }
            ResultTab::Xo => {}
        }
    }
    Ok(result)
}

impl Service {
    pub(crate) fn measurement_curves(
        &self,
        params: MeasurementCurvesParams,
    ) -> Result<MeasurementCurvesResult, IpcError> {
        let (snapshot, entries, reference) = {
            let session = lock(&self.session);
            let ticket = session.ticket()?;
            let open = session.require().map_err(IpcError::from)?;
            let records = open.store().records();
            let reference = measurement_reference(open.project(), &records);
            let entries = records
                .iter()
                .flat_map(|record| {
                    record.ir.iter().map(move |(role, ir)| {
                        let calibration = open
                            .project()
                            .measurement_calibration
                            .get(&(record.pos, role.clone()))
                            .copied();
                        let uuid = record.uuid.get(role).cloned().flatten();
                        (
                            CurveCacheKey {
                                ticket,
                                role: role.clone(),
                                position: record.pos,
                                uuid,
                                ir: ir.clone(),
                                calibration,
                            },
                            role.clone(),
                            record.pos,
                        )
                    })
                })
                .collect::<Vec<_>>();
            (
                crate::session::ProjectSnapshot::of(ticket, open),
                entries,
                reference,
            )
        };

        let active = entries
            .iter()
            .map(|(key, _, _)| key.clone())
            .collect::<HashSet<_>>();
        let mut values = HashMap::new();
        {
            let mut cache = lock(&self.curves_cache);
            cache.retain(|key, _| active.contains(key));
            for (key, _, _) in &entries {
                if let Some(curve) = cache.get(key) {
                    values.insert(key.clone(), Arc::clone(curve));
                }
            }
        }

        let context = secs_compute::Context::new(
            std::thread::available_parallelism().map_or(1, |v| v.get()),
            secs_compute::MemoryBudget::from_probe(
                self.deps.memory.as_ref(),
                0.5,
                64 * 1024 * 1024,
            ),
            Arc::new(secs_compute::NoProgress),
            secs_compute::CancelToken::new(),
        );
        let missing = entries
            .iter()
            .filter(|(key, _, _)| !values.contains_key(key))
            .cloned()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            let loaded = snapshot.load_measurements_with(context.cancel(), context.budget())?;
            let inputs = missing
                .into_iter()
                .map(|(key, role, position)| {
                    let position_u32 = u32::try_from(position).map_err(|_| {
                        IpcError::new(ErrorCode::ProjectIo, "invalid measurement position")
                            .with_param("position", position.to_string())
                    })?;
                    let measurement = loaded.values.get(position_u32, &role).ok_or_else(|| {
                        IpcError::new(
                            ErrorCode::ProjectIo,
                            "measurement disappeared while loading",
                        )
                        .with_param("role", role.clone())
                        .with_param("position", position.to_string())
                    })?;
                    let samples = (0..measurement.samples.len())
                        .map(|index| measurement.samples.at(index))
                        .collect::<Vec<_>>();
                    Ok((key, samples, measurement.sample_rate))
                })
                .collect::<Result<Vec<_>, IpcError>>()?;
            let smoothed = context
                .map(inputs, |(key, samples, rate)| {
                    let curve = Arc::new(Design::smoothed_db(&samples, rate as f64));
                    (key, curve)
                })
                .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?;
            let mut cache = lock(&self.curves_cache);
            for (key, curve) in smoothed {
                values.insert(key.clone(), Arc::clone(&curve));
                cache.insert(key, curve);
            }
        }

        let mut curves = entries
            .into_iter()
            .map(|(key, role, position)| {
                let kind = match role_kind(&role) {
                    RoleKind::Main => "main",
                    RoleKind::Sub => "sub",
                    RoleKind::Top | RoleKind::Height => "top",
                };
                MeasurementCurve {
                    kind: kind.into(),
                    role,
                    position,
                    values: values
                        .remove(&key)
                        .expect("every measurement curve was loaded")
                        .as_ref()
                        .clone(),
                }
            })
            .collect::<Vec<_>>();
        if let Some(value) = reference.as_ref().and_then(|reference| {
            curves
                .iter()
                .find(|curve| curve.role == reference.role && curve.position == reference.position)
                .map(|curve| match reference.band {
                    CurveReferenceBand::Mid => Design::midrange_reference(&curve.values),
                    CurveReferenceBand::Sub => sub_reference(&curve.values),
                })
        }) {
            for curve in &mut curves {
                curve.values.iter_mut().for_each(|sample| *sample -= value);
            }
        }
        curves.retain(|curve| {
            params
                .positions
                .as_ref()
                .is_none_or(|positions| positions.contains(&curve.position))
                && params
                    .roles
                    .as_ref()
                    .is_none_or(|roles| roles.contains(&curve.role))
        });
        Ok(MeasurementCurvesResult {
            grid: Design::measurement_grid(),
            curves,
            reference,
            axes: axes([5.0, 22000.0], [-35.0, 20.0], "db"),
        })
    }

    pub(crate) fn result_curves(
        &self,
        params: ResultCurvesParams,
    ) -> Result<ResultCurvesResult, IpcError> {
        if params.xo_hz.is_some_and(|hz| !hz.is_finite() || hz <= 0.0) {
            return Err(IpcError::new(
                ErrorCode::InvalidRequest,
                "XO frequency must be finite and positive",
            ));
        }
        let compute_key = ComputeIdentity::from(&self.acceleration().status);
        let input = {
            let session = lock(&self.session);
            let ticket = session.ticket()?;
            let open = session.require().map_err(IpcError::from)?;
            curves_input(open, ticket, &params, &compute_key)?
        };
        curves_from(input, params)
    }

    pub(crate) fn result_lines(&self) -> Result<ResultLinesResult, IpcError> {
        self.read_open(|open, compute_key| {
            let project = open.project();
            let summary = open.results.summary(project, compute_key);
            let live_mimo = match open.results.mimo(project, compute_key).shown() {
                Some(crate::results::MimoView::Live(result)) => Some(result),
                _ => None,
            };
            let (stale, channels, total_delay_ms, rc_limit, rc) =
                open.results.live_calibration().map_or_else(
                    || (false, Vec::new(), None, None, Vec::new()),
                    |run| {
                        let design = run.design();
                        let mimo = live_mimo;
                        let channels = design
                            .scores
                            .iter()
                            .filter_map(|score| {
                                let main = design.main_channels().find(|m| m.role == score.role)?;
                                Some(ChannelResultLine {
                                    role: score.role.clone(),
                                    within_1db_pct: [score.before.in1_20, score.after.in1_20],
                                    gd_spread_ms: [score.before.gd_20, score.after.gd_20],
                                    peq_count: main.input_peq.len(),
                                    fir_taps: (main.fir.len() > 1).then_some(main.fir.len()),
                                    xo_hz: main.xo_hz,
                                    mimo_support_count: mimo.map(|m| {
                                        m.run
                                            .paths
                                            .paths
                                            .iter()
                                            .filter(|p| p.input == score.role)
                                            .count()
                                    }),
                                })
                            })
                            .collect();
                        // The design's own rc_limit note carries the basis and its
                        // evidence (ADR 0021); a design without one gets today's line.
                        let rc_note = design
                            .notes
                            .iter()
                            .find(|note| matches!(note, secs_engine::Note::RcLimit { .. }));
                        let rc_limit = match rc_note {
                            Some(note) => RcCeiling::Note { note: note.clone() },
                            None => RcCeiling::Legacy {
                                hz: design.rc_hi,
                                auto: design.rc_auto,
                                schroeder_hz: design.schroeder_hz,
                            },
                        };
                        let mut rc = Vec::new();
                        let band_hz = match rc_note {
                            Some(secs_engine::Note::RcLimit { band_hz, .. }) => *band_hz,
                            _ => None,
                        };
                        // The room volume decides only the two Schroeder bases.
                        if design.rc_auto
                            && run.settings.rc_hi_basis
                                != secs_types::calibration::RcHiBasis::Agreement
                        {
                            rc.push(match run.settings.room_volume_m3.filter(|v| *v != 0.0) {
                                Some(volume) => {
                                    notice("rc_room_volume", [("volume_m3", volume.to_string())])
                                }
                                None => notice("rc_no_room_volume", []),
                            });
                            let factor = f64::from(run.settings.rc_hi_transition);
                            let value = match (design.schroeder_hz, band_hz) {
                                (Some(strict), Some(band)) => Some(strict.max(band)),
                                (strict, band) => strict.or(band),
                            };
                            if run.settings.room_volume_m3.is_some_and(|v| v != 0.0)
                                && value.is_some_and(|v| v * factor > design.rc_hi + 0.5)
                            {
                                rc.push(notice("rc_auto_cap", [("hz", design.rc_hi.to_string())]));
                            }
                        }
                        (
                            crate::results::calibration_stale(run, project),
                            channels,
                            Some(design.latency_ms()),
                            Some(rc_limit),
                            rc,
                        )
                    },
                );
            // BA lines come from the last subs-only run while there is one, like
            // the BA curves (`source = sub_run or run`).
            let ba = open
                .results
                .subs()
                .or(open.results.live_calibration())
                .and_then(|ba_run| {
                    let ba_design = ba_run.design();
                    let ba_stale = crate::results::calibration_stale(ba_run, project);
                    sub_combine(ba_design).map(|view| {
                        let warnings =
                            secs_export::sub_filter_warnings(&ba_run.settings, &view.subs)
                                .into_iter()
                                .chain(secs_export::sub_gain_warnings(ba_design))
                                .map(warning)
                                .collect();
                        let mut layouts: Vec<_> = view
                            .layout_info
                            .iter()
                            .map(|(bundle, info)| SubLayoutLine {
                                bundle: bundle.clone(),
                                kind: format!("{:?}", info.kind).to_lowercase(),
                                members: info.members.clone(),
                                front: info.front.clone(),
                                rear: info.rear.clone(),
                                rear_ms: info.rear_ms,
                                auto_ms: info.auto_ms,
                                trim_ms: info.trim_ms,
                                peq: info.peq.clone(),
                            })
                            .collect();
                        layouts.sort_by(|a, b| a.bundle.cmp(&b.bundle));
                        SubResultLines {
                            stale: ba_stale,
                            subs_only: open.results.subs().is_some(),
                            band_hz: [view.band.0, view.band.1],
                            flatness_db: [view.flat.0, view.flat.1],
                            seat_spread_db: view.seat.map(|(a, b)| [a, b]),
                            positions: view.positions,
                            rows: ba_design
                                .signal_chain()
                                .subs
                                .iter()
                                .map(|s| SubResultRow {
                                    role: s.role.clone(),
                                    mode: s.mode.clone(),
                                    gain_db: s.gain_db,
                                    delay_ms: s.delay_ms,
                                    polarity: s.polarity,
                                    allpass: s.allpass.clone(),
                                    high_pass: (s.hp_hz, s.hp_type.name().into()),
                                    low_pass: (s.lp_hz, s.lp_type.name().into()),
                                    peq: s.peq.clone(),
                                })
                                .collect(),
                            layouts,
                            warnings,
                        }
                    })
                });
            let (notes, notices) = summary.calibration.map_or_else(
                || (Vec::new(), Vec::new()),
                |value| (value.notes, value.notices),
            );
            ResultLinesResult {
                stale,
                channels,
                total_delay_ms,
                notes,
                notices,
                rc_limit,
                rc,
                ba,
            }
        })
    }

    pub(crate) fn sub_warnings(&self) -> Result<Vec<Notice>, IpcError> {
        let session = lock(&self.session);
        let project = session.require()?.project();
        let settings = calibration_from_project(project);
        let roles = project
            .config
            .groups()
            .into_iter()
            .find(|(group, _)| *group == "sub")
            .map(|(_, speakers)| {
                speakers
                    .into_iter()
                    .map(|s| s.role.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // Upstream sub_gain_warnings needs a completed run, not manual settings.
        Ok(secs_export::sub_filter_warnings(&settings, &roles)
            .into_iter()
            .map(warning)
            .collect())
    }

    pub(crate) fn sub_take_values(&self) -> Result<CalibrationSettings, IpcError> {
        let mut session = lock(&self.session);
        let open = session.require_mut().map_err(IpcError::from)?;
        let run = open.results.live_calibration().ok_or_else(|| {
            IpcError::new(
                ErrorCode::EngineInput,
                "calibration must run before taking sub values",
            )
        })?;
        let mut settings = calibration_from_project(open.project());
        take_values(&mut settings, run.design());
        open.edit(|project| store_calibration(project, &settings));
        Ok(settings)
    }
}

fn take_values(settings: &mut CalibrationSettings, design: &Design) {
    for sub in design.sub_channels() {
        if !settings.subs_manual.iter().any(|(r, _)| r == &sub.role) {
            settings
                .subs_manual
                .push((sub.role.clone(), Default::default()));
        }
        let entry = &mut settings
            .subs_manual
            .iter_mut()
            .find(|(r, _)| r == &sub.role)
            .unwrap()
            .1;
        entry.gain_db = sub.gain_db;
        entry.delay_ms = sub.delay_ms;
        entry.polarity = sub.polarity;
        entry.allpass = sub.allpass.clone();
    }
    settings.sub_main_delay_ms = design.signal_chain().main_extra_ms;
    // set_sub calls sub_entry upstream: reuse the project's normalization
    // rather than duplicating the manual-setting bounds here.
    let mut project = Project::default();
    store_calibration(&mut project, settings);
    let normalized = calibration_from_project(&project);
    settings.subs_manual = normalized.subs_manual;
}

fn notice<const N: usize>(code: &str, params: [(&str, String); N]) -> Notice {
    Notice {
        code: code.into(),
        params: params.into_iter().map(|(k, v)| (k.into(), v)).collect(),
    }
}
fn warning(warning: secs_export::SubWarning) -> Notice {
    match warning {
        secs_export::SubWarning::NarrowBand { role, hp_hz, lp_hz } => notice(
            "sub_narrow_band",
            [
                ("role", role),
                ("hp_hz", hp_hz.to_string()),
                ("lp_hz", lp_hz.to_string()),
            ],
        ),
        secs_export::SubWarning::HighGain { role, gain_db } => notice(
            "sub_high_gain",
            [("role", role), ("gain_db", gain_db.to_string())],
        ),
    }
}
