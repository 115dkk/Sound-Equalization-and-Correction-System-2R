//! Calibration screen edit rules from calibration.py and step_calibration.py
//! (upstream SECS 2, GPL-3.0-only). The project adapter owns normalization.
use secs_project::{Project, calibration_from_project, store_calibration};
use secs_types::calibration::{
    BundleLayoutEntry, CalibrationSettings, SubEntry, rc_band_is_valid, valid_rc_bands,
};
use secs_types::ipc::{CalibrationSettingsEditParams, ErrorCode, IpcError};
use secs_types::rules::CALIBRATION_LIMITS as LIMITS;
use secs_types::settings_edit::*;

use crate::{Service, lock};

fn invalid(detail: &str, params: impl IntoIterator<Item = (&'static str, String)>) -> IpcError {
    params.into_iter().fold(
        IpcError::new(ErrorCode::InvalidRequest, detail),
        |error, (key, value)| error.with_param(key, value),
    )
}

fn scalar_rule(
    kind: &str,
    limit: &str,
    policy: &str,
) -> &'static secs_types::rules::ScalarEditRule {
    let rule = secs_types::rules::SCALAR_EDITS
        .iter()
        .find(|rule| rule.kind == kind)
        .unwrap_or_else(|| panic!("{kind} has an exported scalar edit rule"));
    assert_eq!(rule.limit, limit, "{kind}");
    assert_eq!(rule.policy, policy, "{kind}");
    rule
}

fn clamp_scalar(kind: &str, limit: &str, value: f64, bounds: (f64, f64)) -> f64 {
    let _ = scalar_rule(kind, limit, "clamp");
    value.clamp(bounds.0, bounds.1)
}

fn validate_edit(edit: SettingEdit) -> Result<SettingEdit, IpcError> {
    CalibrationSettings::default().apply_scalar(&edit)?;
    match edit {
        SettingEdit::RcBands { bands } if bands.len() > LIMITS.rc_bands_max.1 as usize => {
            Err(invalid(
                "too many extra RC bands",
                [
                    ("field", "rc_bands".into()),
                    ("reason", "rc_band_count".into()),
                    ("max", LIMITS.rc_bands_max.1.to_string()),
                ],
            ))
        }
        SettingEdit::RcBands { bands } => {
            if let Some((index, band)) = bands
                .iter()
                .enumerate()
                .find(|(_, band)| !rc_band_is_valid(band))
            {
                return Err(invalid(
                    "an extra RC band is outside its range",
                    [
                        ("field", "rc_bands".into()),
                        ("reason", "rc_band_range".into()),
                        ("index", (index + 1).to_string()),
                        ("lo_hz", band.lo_hz.to_string()),
                        ("hi_hz", band.hi_hz.to_string()),
                    ],
                ));
            }
            Ok(SettingEdit::RcBands {
                bands: valid_rc_bands(&bands),
            })
        }
        edit => Ok(edit),
    }
}

fn validate_against_settings(
    settings: &CalibrationSettings,
    edit: &SettingEdit,
) -> Result<(), IpcError> {
    match edit {
        SettingEdit::LowLimit { value }
            if settings.rc_hi.is_some_and(|hi| value.rc_start_hz() >= hi) =>
        {
            Err(invalid(
                "Low limit must be below its manual upper limit",
                [
                    ("field", "low_limit".into()),
                    ("reason", "low_limit_above_hi".into()),
                    ("hi_hz", settings.rc_hi.unwrap().to_string()),
                ],
            ))
        }
        SettingEdit::RcHi { hz: Some(hz) } if *hz <= settings.low_limit.rc_start_hz() => {
            Err(invalid(
                "RC upper limit must be above its lower limit",
                [
                    ("field", "rc_hi".into()),
                    ("reason", "rc_hi_below_lo".into()),
                    ("lo_hz", settings.low_limit.rc_start_hz().to_string()),
                ],
            ))
        }
        _ => Ok(()),
    }
}

fn crossover(xo: &[(String, f64)], group: &str) -> Option<f64> {
    xo.iter()
        .find(|(name, hz)| name == group && *hz != 0.0)
        .map(|(_, hz)| *hz)
}

/// The older top-level crossovers the engine uses because the group has none
/// of its own in `calibration.xo` (`resolve_xo`).
fn older_crossovers(project: &Project) -> Vec<(String, f64)> {
    let own = calibration_from_project(project).xo;
    let groups = project.config.groups().into_iter();
    groups
        .filter(|(group, _)| *group != "sub" && crossover(&own, group).is_none())
        .filter_map(|(group, _)| Some((group.to_owned(), crossover(&project.xo, group)?)))
        .collect()
}

/// The settings a request answers with: the stored ones, with the older
/// crossovers the engine uses. They are not stored, because that would change
/// `engine_key` and make the results stale.
pub(crate) fn shown_settings(project: &Project) -> CalibrationSettings {
    let mut settings = calibration_from_project(project);
    for (group, hz) in older_crossovers(project) {
        put(&mut settings.xo, group, hz);
    }
    settings
}

/// Settings a client sends, without the older crossovers `shown_settings`
/// added: sent back unchanged, they are the project's own again.
pub(crate) fn received_settings(
    project: &Project,
    mut settings: CalibrationSettings,
) -> CalibrationSettings {
    for older in older_crossovers(project) {
        settings.xo.retain(|entry| *entry != older);
    }
    settings
}

impl Service {
    pub(crate) fn calibration_settings_edit(
        &self,
        params: CalibrationSettingsEditParams,
    ) -> Result<CalibrationSettings, IpcError> {
        let edit = validate_edit(params.edit)?;
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        let mut settings = calibration_from_project(open.project());
        validate_against_settings(&settings, &edit)?;
        apply(&mut settings, edit, open.project());
        open.edit(|project| store_calibration(project, &settings));
        Ok(shown_settings(open.project()))
    }
}

fn sub(s: &CalibrationSettings, role: &str) -> SubEntry {
    s.subs_manual
        .iter()
        .find(|(r, _)| r == role)
        .map(|(_, e)| e.clone())
        .unwrap_or_default()
}

fn layout(s: &CalibrationSettings, bundle: &str) -> String {
    s.bundle_layouts
        .iter()
        .find(|(b, _)| b == bundle)
        .map(|(_, e)| e.kind.clone())
        .unwrap_or_else(|| "values".into())
}

fn members(s: &CalibrationSettings, bundle: &str) -> Vec<String> {
    s.subs_manual
        .iter()
        .filter(|(_, e)| e.mode == "bundle" && e.bundle == bundle)
        .map(|(r, _)| r.clone())
        .collect()
}

fn put<T>(items: &mut Vec<(String, T)>, key: String, value: T) {
    if let Some((_, entry)) = items.iter_mut().find(|(k, _)| *k == key) {
        *entry = value;
    } else {
        items.push((key, value));
    }
}

fn normalized(entry: SubEntry) -> SubEntry {
    let mut project = Project::default();
    let settings = CalibrationSettings {
        subs_manual: vec![("sub".into(), entry)],
        ..Default::default()
    };
    store_calibration(&mut project, &settings);
    calibration_from_project(&project).subs_manual.remove(0).1
}

fn share_filters(s: &mut CalibrationSettings, role: &str, active_subs: &[&str]) {
    let e = sub(s, role);
    if e.mode != "bundle" || layout(s, &e.bundle) == "values" {
        return;
    }
    if !active_subs.contains(&role) {
        return;
    }
    for (r, other) in &mut s.subs_manual {
        if r != role
            && active_subs.contains(&r.as_str())
            && other.mode == "bundle"
            && other.bundle == e.bundle
        {
            other.hp_hz = e.hp_hz;
            other.hp_type.clone_from(&e.hp_type);
            other.lp_hz = e.lp_hz;
            other.lp_type.clone_from(&e.lp_type);
            other.peq.clone_from(&e.peq);
        }
    }
}

fn set_sub(
    s: &mut CalibrationSettings,
    role: String,
    entry: SubEntry,
    joining: bool,
    filters: bool,
    active_subs: &[&str],
) {
    let entry = normalized(entry);
    let bundle = entry.bundle.clone();
    put(&mut s.subs_manual, role.clone(), entry);
    if joining {
        let others: Vec<_> = members(s, &bundle)
            .into_iter()
            .filter(|r| r != &role && active_subs.contains(&r.as_str()))
            .collect();
        if let Some(first) = others.first() {
            share_filters(s, first, active_subs);
            return;
        }
        if !s.bundle_layouts.iter().any(|(b, _)| b == &bundle) {
            s.bundle_layouts
                .push((bundle, BundleLayoutEntry::default()));
        }
    }
    if filters {
        share_filters(s, &role, active_subs);
    }
}

fn patch_sub(s: &mut CalibrationSettings, role: String, patch: SubPatch, active_subs: &[&str]) {
    let filters = patch.hp_hz.is_some()
        || patch.hp_type.is_some()
        || patch.lp_hz.is_some()
        || patch.lp_type.is_some()
        || patch.peq.is_some();
    let mut e = sub(s, &role);
    if let Some(v) = patch.gain_db {
        e.gain_db = v;
    }
    if let Some(v) = patch.delay_ms {
        e.delay_ms = v;
    }
    if let Some(v) = patch.polarity {
        e.polarity = if v < 0.0 { -1 } else { 1 };
    }
    if let Some(v) = patch.allpass {
        e.allpass = v;
    }
    if let Some(v) = patch.mimo_support {
        e.mimo_support = v;
    }
    if let Some(v) = patch.hp_hz {
        e.hp_hz = v;
    }
    if let Some(v) = patch.lp_hz {
        e.lp_hz = v;
    }
    if let Some(v) = patch.peq {
        e.peq = v;
    }
    if let Some(v) = patch.hp_type {
        e.hp_type = v;
    }
    if let Some(v) = patch.lp_type {
        e.lp_type = v;
    }
    if let Some(v) = patch.dba_row {
        e.dba_row = v;
    }
    set_sub(s, role, e, false, filters, active_subs);
}

fn set_layout(
    s: &mut CalibrationSettings,
    bundle: String,
    kind: Option<SubLayout>,
    trim: Option<f64>,
    active_subs: &[&str],
) {
    let mut e = s
        .bundle_layouts
        .iter()
        .find(|(b, _)| b == &bundle)
        .map(|(_, e)| e.clone())
        .unwrap_or_default();
    if let Some(kind) = kind {
        e.kind = match kind {
            SubLayout::Values => "values",
            SubLayout::Dba => "dba",
            SubLayout::Multi => "multi",
        }
        .into();
    }
    if let Some(trim) = trim {
        e.rear_trim_ms = clamp_scalar("rear_trim", "rear_trim", trim, LIMITS.rear_trim);
    }
    put(&mut s.bundle_layouts, bundle.clone(), e);
    if let Some(first) = members(s, &bundle)
        .iter()
        .find(|r| active_subs.contains(&r.as_str()))
    {
        share_filters(s, first, active_subs);
    }
}

fn infra_state(s: &CalibrationSettings, roles: &[String]) -> (Option<String>, f64) {
    let lows: Vec<_> = roles
        .iter()
        .filter(|r| {
            let e = sub(s, r);
            e.lp_hz > 0.0 && e.hp_hz == 0.0
        })
        .collect();
    if let Some(first) = lows.first()
        && roles
            .iter()
            .filter(|r| !lows.contains(r))
            .all(|r| sub(s, r).hp_hz > 0.0)
    {
        return (Some((*first).clone()), sub(s, first).lp_hz);
    }
    (None, 0.0)
}

fn set_infra(
    s: &mut CalibrationSettings,
    role: Option<String>,
    hz: f64,
    typ: &str,
    roles: &[String],
    active_subs: &[&str],
) {
    let (before, old_hz) = infra_state(s, roles);
    let Some(role) = role.filter(|r| !r.is_empty()) else {
        if let Some(before) = before {
            for r in roles {
                let mut e = sub(s, r);
                if r == &before {
                    e.lp_hz = 0.0;
                } else if e.hp_hz == old_hz {
                    e.hp_hz = 0.0;
                } else {
                    continue;
                }
                set_sub(s, r.clone(), e, false, true, active_subs);
            }
        }
        return;
    };
    let hz = hz.clamp(LIMITS.infra_hz.0, LIMITS.infra_hz.1);
    let e = sub(s, &role);
    let mut group = if e.mode == "bundle" && layout(s, &e.bundle) != "values" {
        members(s, &e.bundle)
    } else {
        vec![]
    };
    group.push(role);
    for r in roles {
        let mut e = sub(s, r);
        if group.contains(r) {
            e.lp_hz = hz;
            e.lp_type = typ.into();
            e.hp_hz = 0.0;
        } else {
            if before.as_ref() == Some(r) || (e.lp_hz > 0.0 && e.lp_hz < 2.0 * hz.max(old_hz)) {
                e.lp_hz = 0.0;
            }
            e.hp_hz = hz;
            e.hp_type = typ.into();
        }
        set_sub(s, r.clone(), e, false, true, active_subs);
    }
}

fn volume(dims: Option<[f64; 3]>) -> Option<f64> {
    let (lo, hi) = LIMITS.dim_valid;
    dims.filter(|d| d.iter().all(|v| v.is_finite() && (lo..=hi).contains(v)))
        .map(|d| d[0] * d[1] * d[2])
}

fn apply(s: &mut CalibrationSettings, edit: SettingEdit, project: &Project) {
    if s.apply_scalar(&edit).expect("validated scalar edit")
        == secs_types::calibration::Applied::Applied
    {
        if matches!(edit, SettingEdit::RoomVolume { .. })
            && !volume(s.room_dims_m)
                .zip(s.room_volume_m3)
                .is_some_and(|(a, b)| (a - b).abs() <= 0.5)
        {
            s.room_dims_m = None;
        }
        return;
    }
    let active_subs: Vec<&str> = project
        .config
        .speakers
        .iter()
        .filter(|sp| sp.size == "sub")
        .map(|sp| sp.role.as_str())
        .collect();
    match edit {
        SettingEdit::RcBands { bands } => s.rc_bands = bands,
        SettingEdit::RoomDims { dims } => {
            let dims = dims.map(|v| v.clamp(LIMITS.dim.0, LIMITS.dim.1));
            s.room_dims_m = volume(Some(dims)).map(|_| dims);
            if let Some(v) = volume(s.room_dims_m) {
                // Python round(v, 1) rounds the original binary value to a decimal.
                s.room_volume_m3 = Some(
                    format!("{v:.1}")
                        .parse::<f64>()
                        .unwrap()
                        .min(LIMITS.volume.1),
                );
            }
        }
        SettingEdit::Xo { group, hz } => {
            let groups = project.config.groups();
            if groups.iter().any(|(g, _)| *g == "sub")
                && groups.iter().any(|(g, _)| *g == group && *g != "sub")
            {
                let hz = clamp_scalar("xo", "xo", hz, LIMITS.xo).round_ties_even();
                let changed =
                    s.xo.iter()
                        .find(|(stored_group, _)| stored_group == &group)
                        .is_none_or(|(_, stored_hz)| *stored_hz != hz);
                put(&mut s.xo, group, hz);
                if changed {
                    s.xo_rec_include = false;
                }
            }
        }
        SettingEdit::Infra {
            role,
            hz,
            typ,
            subs,
        } => set_infra(s, role, hz, typ.name(), &subs, &active_subs),
        SettingEdit::SubMode { role, mode } => {
            let mut e = sub(s, &role);
            let (kind, bundle) = match mode {
                SubModeChoice::Auto => ("auto", e.bundle.clone()),
                SubModeChoice::Fixed => ("fixed", e.bundle.clone()),
                SubModeChoice::BundleA => ("bundle", "A".into()),
                SubModeChoice::BundleB => ("bundle", "B".into()),
            };
            let joining = kind == "bundle" && (e.mode != "bundle" || e.bundle != bundle);
            e.mode = kind.into();
            e.bundle = bundle;
            set_sub(s, role, e, joining, false, &active_subs);
        }
        SettingEdit::SubLayout { bundle, layout } => {
            set_layout(s, bundle, Some(layout), None, &active_subs)
        }
        SettingEdit::RearTrim { bundle, ms } => set_layout(s, bundle, None, Some(ms), &active_subs),
        SettingEdit::Sub { role, patch } => patch_sub(s, role, patch, &active_subs),
        SettingEdit::SubBandType { role, band, typ } => {
            let e = sub(s, &role);
            let (hz, typ) = match typ {
                BandTypeChoice::Off(_) => (0.0, None),
                BandTypeChoice::Band(typ) => {
                    let (current, default) = match band {
                        SubBand::Hp => (e.hp_hz, 20.0),
                        SubBand::Lp => (e.lp_hz, 80.0),
                    };
                    (
                        if current > 0.0 { current } else { default },
                        Some(typ.name().into()),
                    )
                }
            };
            patch_sub(
                s,
                role,
                match band {
                    SubBand::Hp => SubPatch {
                        hp_hz: Some(hz),
                        hp_type: typ,
                        ..Default::default()
                    },
                    SubBand::Lp => SubPatch {
                        lp_hz: Some(hz),
                        lp_type: typ,
                        ..Default::default()
                    },
                },
                &active_subs,
            );
        }
        _ => unreachable!("scalar edit handled above"),
    }
}

#[cfg(test)]
mod tests {
    use secs_project::SpeakerConfig;
    use secs_types::chain::BandType;

    use super::*;

    /// Reads back the value one edit stored.
    type Read = fn(f64) -> f64;

    const FAR: f64 = 1e9;

    fn edited(edit: SettingEdit) -> CalibrationSettings {
        let project = Project {
            config: SpeakerConfig::from_preset("2.1", "", false).unwrap(),
            ..Project::default()
        };
        let mut s = calibration_from_project(&project);
        apply(&mut s, edit, &project);
        s
    }

    fn entry<T: Clone>(items: &[(String, T)], key: &str) -> T {
        items.iter().find(|(k, _)| k == key).unwrap().1.clone()
    }

    /// Every clamp lands on the rule constant at both edges.
    #[test]
    fn clamps_land_on_the_rule_limits() {
        let edges: [(&str, (f64, f64), Read); 14] = [
            ("ultra_ms", LIMITS.ultra_ms, |v| {
                edited(SettingEdit::UltraMs { ms: v }).ultra_ms
            }),
            ("boost", LIMITS.boost, |v| {
                edited(SettingEdit::BoostMax { db: v }).boost_max_db
            }),
            ("xo", LIMITS.xo, |v| {
                let group = "프론트".to_owned();
                entry(&edited(SettingEdit::Xo { group, hz: v }).xo, "프론트")
            }),
            ("xo_peq lo", LIMITS.xo_peq, |v| {
                let edit = SettingEdit::XoPeq {
                    on: None,
                    lo: Some(v),
                    hi: None,
                };
                edited(edit).xo_peq_lo
            }),
            ("xo_peq hi", LIMITS.xo_peq, |v| {
                let edit = SettingEdit::XoPeq {
                    on: None,
                    lo: None,
                    hi: Some(v),
                };
                edited(edit).xo_peq_hi
            }),
            ("infra_hz", LIMITS.infra_hz, |v| {
                let edit = SettingEdit::Infra {
                    role: Some("SW1".into()),
                    hz: v,
                    typ: BandType::Lr24,
                    subs: vec!["SW1".into()],
                };
                sub(&edited(edit), "SW1").lp_hz
            }),
            ("infra_boost", LIMITS.infra_boost, |v| {
                edited(SettingEdit::InfraBoost { db: v }).infra_boost_max_db
            }),
            ("rear_trim", LIMITS.rear_trim, |v| {
                let edit = SettingEdit::RearTrim {
                    bundle: "A".into(),
                    ms: v,
                };
                entry(&edited(edit).bundle_layouts, "A").rear_trim_ms
            }),
            ("main_delay", LIMITS.main_delay, |v| {
                edited(SettingEdit::MainDelay { ms: v }).sub_main_delay_ms
            }),
            ("fsiso", LIMITS.fsiso, |v| {
                edited(SettingEdit::Fsiso { hz: v }).fsiso
            }),
            ("mimo_low", LIMITS.mimo_low, |v| {
                edited(SettingEdit::MimoLow { hz: Some(v) })
                    .mimo_low
                    .unwrap()
            }),
            ("mimo_max", LIMITS.mimo_max, |v| {
                edited(SettingEdit::MimoMax { count: v }).mimo_max_supports as f64
            }),
            // At or below the low end the volume is cleared.
            ("volume", LIMITS.volume, |v| {
                let volume = edited(SettingEdit::RoomVolume { m3: v }).room_volume_m3;
                volume.unwrap_or(LIMITS.volume.0)
            }),
            // A low-edge dimension yields no room, so the other two sit at the high edge.
            ("dim", LIMITS.dim, |v| {
                let high = LIMITS.dim.1;
                let room = edited(SettingEdit::RoomDims {
                    dims: [v, high, high],
                });
                room.room_dims_m.map_or(LIMITS.dim.0, |d| d[0])
            }),
        ];
        for (name, (lo, hi), read) in edges {
            assert_eq!(read(-FAR), lo, "{name} low edge");
            assert_eq!(read(FAR), hi, "{name} high edge");
        }
    }

    #[test]
    fn xo_edit_turns_off_recommendation_inclusion_and_toggle_stores_it() {
        let manual = edited(SettingEdit::Xo {
            group: "프론트".into(),
            hz: 80.0,
        });
        assert!(!manual.xo_rec_include);
        let enabled = edited(SettingEdit::XoRecInclude { on: true });
        assert!(enabled.xo_rec_include);
        let disabled = edited(SettingEdit::XoRecInclude { on: false });
        assert!(!disabled.xo_rec_include);

        let project = Project {
            config: SpeakerConfig::from_preset("2.1", "", false).unwrap(),
            ..Project::default()
        };
        let mut unchanged = calibration_from_project(&project);
        unchanged.xo = vec![("프론트".into(), 80.0)];
        apply(
            &mut unchanged,
            SettingEdit::Xo {
                group: "프론트".into(),
                hz: 80.0,
            },
            &project,
        );
        assert!(unchanged.xo_rec_include);
        apply(
            &mut unchanged,
            SettingEdit::Xo {
                group: "프론트".into(),
                hz: 81.0,
            },
            &project,
        );
        assert!(!unchanged.xo_rec_include);
    }

    #[test]
    fn room_dimensions_yield_a_volume_only_within_the_valid_range() {
        let room = |d: f64| edited(SettingEdit::RoomDims { dims: [d; 3] });
        let (lo, hi) = LIMITS.dim_valid;
        assert_eq!(room(lo).room_dims_m, Some([lo; 3]));
        assert_eq!(room(hi).room_dims_m, Some([hi; 3]));
        assert_eq!(room(hi).room_volume_m3, Some(LIMITS.volume.1));
        assert_eq!(room(lo - 0.01).room_dims_m, None);
        let cleared = edited(SettingEdit::RoomVolume {
            m3: LIMITS.volume.0,
        });
        assert_eq!(cleared.room_volume_m3, None);
    }

    fn assert_invalid(error: IpcError, expected: serde_json::Value) {
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(serde_json::to_value(error.params).unwrap(), expected);
    }

    #[test]
    fn rc_band_edits_reject_invalid_values_and_sort_valid_bands() {
        use secs_types::calibration::RcBand;

        for (edit, expected) in [
            (
                SettingEdit::LowLimit {
                    value: secs_types::calibration::LowLimit::Manual { hz: 19.0 },
                },
                serde_json::json!({"field":"low_limit","reason":"low_limit_range","min":"20","max":"200"}),
            ),
            (
                SettingEdit::RcHi { hz: Some(20_001.0) },
                serde_json::json!({"field":"rc_hi","reason":"rc_hi_range","min":"100","max":"20000"}),
            ),
            (
                SettingEdit::RcBands {
                    bands: vec![
                        RcBand {
                            lo_hz: 20.0,
                            hi_hz: 30.0
                        };
                        5
                    ],
                },
                serde_json::json!({"field":"rc_bands","reason":"rc_band_count","max":"4"}),
            ),
            (
                SettingEdit::RcBands {
                    bands: vec![
                        RcBand {
                            lo_hz: 20.0,
                            hi_hz: 30.0,
                        },
                        RcBand {
                            lo_hz: f64::NAN,
                            hi_hz: 100.0,
                        },
                    ],
                },
                serde_json::json!({"field":"rc_bands","reason":"rc_band_range","index":"2","lo_hz":"NaN","hi_hz":"100"}),
            ),
            (
                SettingEdit::RcBands {
                    bands: vec![RcBand {
                        lo_hz: 100.0,
                        hi_hz: 100.0,
                    }],
                },
                serde_json::json!({"field":"rc_bands","reason":"rc_band_range","index":"1","lo_hz":"100","hi_hz":"100"}),
            ),
        ] {
            assert_invalid(validate_edit(edit).unwrap_err(), expected);
        }

        let edit = validate_edit(SettingEdit::RcBands {
            bands: vec![
                RcBand {
                    lo_hz: 15_000.0,
                    hi_hz: 20_000.0,
                },
                RcBand {
                    lo_hz: 1_000.0,
                    hi_hz: 2_000.0,
                },
            ],
        })
        .unwrap();
        let SettingEdit::RcBands { bands } = edit else {
            panic!()
        };
        assert_eq!(
            bands.iter().map(|band| band.lo_hz).collect::<Vec<_>>(),
            [1_000.0, 15_000.0]
        );
        assert!(matches!(
            validate_edit(SettingEdit::RcBands { bands: vec![] }).unwrap(),
            SettingEdit::RcBands { bands } if bands.is_empty()
        ));
    }

    #[test]
    fn rc_primary_band_edits_reject_crossed_manual_edges() {
        let settings = CalibrationSettings {
            low_limit: secs_types::calibration::LowLimit::Manual { hz: 120.0 },
            rc_hi: Some(150.0),
            ..Default::default()
        };
        assert_invalid(
            validate_against_settings(
                &settings,
                &SettingEdit::LowLimit {
                    value: secs_types::calibration::LowLimit::Manual { hz: 150.0 },
                },
            )
            .unwrap_err(),
            serde_json::json!({"field":"low_limit","reason":"low_limit_above_hi","hi_hz":"150"}),
        );
        assert_invalid(
            validate_against_settings(&settings, &SettingEdit::RcHi { hz: Some(120.0) })
                .unwrap_err(),
            serde_json::json!({"field":"rc_hi","reason":"rc_hi_below_lo","lo_hz":"120"}),
        );
    }

    #[test]
    fn single_sub_filter_edits_do_not_mutate_inactive_bundled_subs() {
        let mut two_subs = Project {
            config: SpeakerConfig::from_preset("2.2", "", false).unwrap(),
            ..Project::default()
        };
        let mut s = CalibrationSettings::default();
        for role in ["SW1", "SW2"] {
            apply(
                &mut s,
                SettingEdit::SubMode {
                    role: role.into(),
                    mode: SubModeChoice::BundleA,
                },
                &two_subs,
            );
        }
        apply(
            &mut s,
            SettingEdit::SubLayout {
                bundle: "A".into(),
                layout: SubLayout::Dba,
            },
            &two_subs,
        );
        apply(
            &mut s,
            SettingEdit::Sub {
                role: "SW1".into(),
                patch: SubPatch {
                    hp_hz: Some(25.0),
                    ..Default::default()
                },
            },
            &two_subs,
        );
        // Active bundled peers share filters when both subs are present.
        assert_eq!(sub(&s, "SW1").hp_hz, 25.0);
        assert_eq!(sub(&s, "SW2").hp_hz, 25.0);

        // Dropping the speaker config to 1 sub keeps SW2's saved entry untouched
        // when editing SW1's protection filters.
        two_subs.config.set_sub_count(1);
        apply(
            &mut s,
            SettingEdit::Sub {
                role: "SW1".into(),
                patch: SubPatch {
                    hp_hz: Some(35.0),
                    peq: Some(vec![(45.0, 2.0, -3.0)]),
                    ..Default::default()
                },
            },
            &two_subs,
        );
        assert_eq!(sub(&s, "SW1").hp_hz, 35.0);
        assert_eq!(sub(&s, "SW1").peq, vec![(45.0, 2.0, -3.0)]);
        assert_eq!(sub(&s, "SW2").hp_hz, 25.0);
        assert!(sub(&s, "SW2").peq.is_empty());
    }
}
