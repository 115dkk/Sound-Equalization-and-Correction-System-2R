//! Read and write the calibration half of an upstream-compatible `.secs` file.

use secs_types::calibration::{
    BundleLayoutEntry, CalibrationSettings, LowLimit, OPTIONAL_PROJECT_SCALAR_KEYS,
    ProjectScalarInput, RcBand, ScalarValue, SubEntry, rc_band_is_valid,
};
use secs_types::rules::{CALIBRATION_LIMITS, KNOWN_KEYS, RC_LO_READ, SUB_LIMITS};

use crate::pyjson::Shape;
use crate::{Project, PyJson};

static SUB_ENTRY_SHAPE: Shape = Shape::Record {
    optional: &[],
    nested: &[],
};
static BUNDLE_LAYOUT_SHAPE: Shape = Shape::Record {
    optional: &[],
    nested: &[],
};
// Also exclude retired keys from unknown-field preservation (F16).
const HAND_WRITTEN_OPTIONAL_KEYS: &[&str] = &[
    "rc_bands",
    "xo_rec_key",
    "xo_rec_include",
    "input_hp_hz",
    "low_protect",
    "low_limit",
];
const OPTIONAL_KEY_COUNT: usize =
    OPTIONAL_PROJECT_SCALAR_KEYS.len() + HAND_WRITTEN_OPTIONAL_KEYS.len();
const fn calibration_optional_keys() -> [&'static str; OPTIONAL_KEY_COUNT] {
    let mut out = [""; OPTIONAL_KEY_COUNT];
    let mut index = 0;
    while index < OPTIONAL_PROJECT_SCALAR_KEYS.len() {
        out[index] = OPTIONAL_PROJECT_SCALAR_KEYS[index];
        index += 1;
    }
    let mut hand = 0;
    while hand < HAND_WRITTEN_OPTIONAL_KEYS.len() {
        out[index] = HAND_WRITTEN_OPTIONAL_KEYS[hand];
        index += 1;
        hand += 1;
    }
    out
}
const CALIBRATION_OPTIONAL_KEYS: [&str; OPTIONAL_KEY_COUNT] = calibration_optional_keys();

/// The `calibration` object [`store_calibration`] writes (F16). Its `xo` and
/// `xo_rec` maps are replaced; `subs_manual` and `bundle_layouts` keep only
/// the entries the settings still have.
pub(crate) static CALIBRATION_SHAPE: Shape = Shape::Record {
    // Written only for non-default policies, so stored values must not return.
    optional: &CALIBRATION_OPTIONAL_KEYS,
    nested: &[
        ("subs_manual", Shape::Map(&SUB_ENTRY_SHAPE)),
        ("bundle_layouts", Shape::Map(&BUNDLE_LAYOUT_SHAPE)),
    ],
};

fn low_limit(raw: &[(String, PyJson)]) -> LowLimit {
    let get = |key: &str| {
        raw.iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    };
    // Stored RC edges may predate the 20 Hz edit floor (ADR 0024, D48).
    let default = LowLimit::Off.rc_start_hz();
    let hz = num(get("rc_lo"), RC_LO_READ.0, RC_LO_READ.1).unwrap_or(default);
    match get("low_limit").and_then(PyJson::str) {
        Some("auto") => LowLimit::Auto,
        Some("manual") => LowLimit::Manual { hz },
        _ if get("low_protect").is_some_and(PyJson::is_truthy) => LowLimit::Auto,
        _ if hz != default => LowLimit::Manual { hz },
        _ => LowLimit::Off,
    }
}

fn limit_tag(value: LowLimit) -> Option<&'static str> {
    match value {
        LowLimit::Off => None,
        LowLimit::Auto => Some("auto"),
        // Only 20 Hz needs a tag to distinguish a manual guard from Off.
        LowLimit::Manual { hz } => (hz == LowLimit::Off.rc_start_hz()).then_some("manual"),
    }
}

/// Migrate only the affected keys even if the user saves without editing settings.
pub(crate) fn migrate_low_limit(raw: &mut Vec<(String, PyJson)>) {
    if !raw
        .iter()
        .any(|(k, _)| matches!(k.as_str(), "low_protect" | "low_limit" | "rc_lo"))
    {
        return;
    }
    let value = low_limit(raw);
    let tag = limit_tag(value);
    raw.retain(|(key, _)| key != "low_protect" && (key != "low_limit" || tag.is_some()));
    // Update in place so repeatedly opening a file never reorders its keys.
    let mut put = |key: &str, value: PyJson| {
        if let Some((_, current)) = raw.iter_mut().find(|(k, _)| k == key) {
            *current = value;
        } else {
            let predecessors = &KNOWN_KEYS[..KNOWN_KEYS.iter().position(|k| *k == key).unwrap()];
            let index = raw
                .iter()
                .rposition(|(k, _)| predecessors.contains(&k.as_str()))
                .map_or(0, |i| i + 1);
            raw.insert(index, (key.into(), value));
        }
    };
    put("rc_lo", PyJson::Float(value.rc_start_hz()));
    if let Some(tag) = tag {
        put("low_limit", PyJson::Str(tag.into()));
    }
}

pub fn calibration_from_project(project: &Project) -> CalibrationSettings {
    let Some(raw) = project
        .extra
        .iter()
        .find(|(key, _)| key == "calibration")
        .map(|(_, value)| value)
        .and_then(PyJson::object)
    else {
        return CalibrationSettings::default();
    };
    let mut out = CalibrationSettings::default();
    let get = |key: &str| {
        raw.iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    };

    out.low_limit = low_limit(raw);
    out.rc_bands = rc_bands(get("rc_bands"));
    out.room_dims_m = room_dims(get("room_dims_m"));
    out.xo = xo_map(get("xo"));
    out.xo_rec = xo_map(get("xo_rec"));
    if let Some(manual) = get("subs_manual").and_then(PyJson::object) {
        out.subs_manual = manual
            .iter()
            .filter_map(|(role, value)| {
                value.object().map(|entry| (role.clone(), sub_entry(entry)))
            })
            .collect();
    }
    if let Some(layouts) = get("bundle_layouts").and_then(PyJson::object) {
        out.bundle_layouts = layouts
            .iter()
            .filter(|(bundle, value)| {
                matches!(bundle.as_str(), "A" | "B") && value.object().is_some()
            })
            .map(|(bundle, value)| (bundle.clone(), bundle_layout_entry(value.object().unwrap())))
            .collect();
    }
    for &key in KNOWN_KEYS {
        let input = get(key).map(|value| ProjectScalarInput {
            number: as_float(value),
            integer: match value {
                PyJson::Int(value) => value.parse().ok(),
                PyJson::Float(value) if value.is_finite() && value.fract() == 0.0 => {
                    Some(*value as i64)
                }
                _ => None,
            },
            text: value.str(),
            truthy: value.is_truthy(),
        });
        out.load_project_scalar(key, input, raw.is_empty());
    }
    out
}

pub fn store_calibration(project: &mut Project, settings: &CalibrationSettings) {
    let value = calibration_json(settings);
    if let Some((_, old)) = project
        .extra
        .iter_mut()
        .find(|(key, _)| key == "calibration")
    {
        *old = value;
    } else {
        project.extra.push(("calibration".into(), value));
    }
}

fn calibration_json(settings: &CalibrationSettings) -> PyJson {
    let mut values = Vec::new();
    for &key in KNOWN_KEYS {
        let value = if let Some(value) = settings.project_scalar(key) {
            match value {
                ScalarValue::LowLimit(_) => unreachable!("low_limit spans two project keys"),
                ScalarValue::Bool(value) => PyJson::Bool(value),
                ScalarValue::Number(value) => PyJson::Float(value),
                ScalarValue::OptionalNumber(value) => optional_float(value),
                ScalarValue::Integer(value) => PyJson::Int(value.to_string()),
                ScalarValue::Text(value) => PyJson::Str(value),
            }
        } else {
            match key {
                "rc_lo" => PyJson::Float(settings.low_limit.rc_start_hz()),
                "low_limit" => match limit_tag(settings.low_limit) {
                    Some(tag) => PyJson::Str(tag.into()),
                    None => continue,
                },
                "room_dims_m" => settings.room_dims_m.map_or(PyJson::Null, |dims| {
                    PyJson::Array(dims.into_iter().map(PyJson::Float).collect())
                }),
                "xo" => f64_map(&settings.xo),
                "xo_rec" => f64_map(&settings.xo_rec),
                "subs_manual" => PyJson::Object(
                    settings
                        .subs_manual
                        .iter()
                        .map(|(role, entry)| (role.clone(), sub_json(entry)))
                        .collect(),
                ),
                "bundle_layouts" => PyJson::Object(
                    settings
                        .bundle_layouts
                        .iter()
                        .map(|(bundle, entry)| {
                            (
                                bundle.clone(),
                                PyJson::Object(vec![
                                    ("kind".into(), PyJson::Str(entry.kind.clone())),
                                    ("rear_trim_ms".into(), PyJson::Float(entry.rear_trim_ms)),
                                ]),
                            )
                        })
                        .collect(),
                ),
                "rc_bands" if !settings.rc_bands.is_empty() => PyJson::Array(
                    settings
                        .rc_bands
                        .iter()
                        .map(|band| {
                            PyJson::Array(vec![
                                PyJson::Float(band.lo_hz),
                                PyJson::Float(band.hi_hz),
                            ])
                        })
                        .collect(),
                ),
                _ => continue,
            }
        };
        values.push((key.into(), value));
    }
    PyJson::Object(values)
}

fn sub_json(entry: &SubEntry) -> PyJson {
    PyJson::Object(vec![
        ("mode".into(), PyJson::Str(entry.mode.clone())),
        ("bundle".into(), PyJson::Str(entry.bundle.clone())),
        ("gain_db".into(), PyJson::Float(entry.gain_db)),
        ("delay_ms".into(), PyJson::Float(entry.delay_ms)),
        ("polarity".into(), PyJson::Int(entry.polarity.to_string())),
        (
            "allpass".into(),
            PyJson::Array(
                entry
                    .allpass
                    .iter()
                    .map(|&(frequency, q)| {
                        PyJson::Array(vec![PyJson::Float(frequency), PyJson::Float(q)])
                    })
                    .collect(),
            ),
        ),
        ("mimo_support".into(), PyJson::Bool(entry.mimo_support)),
        ("hp_hz".into(), PyJson::Float(entry.hp_hz)),
        ("lp_hz".into(), PyJson::Float(entry.lp_hz)),
        (
            "peq".into(),
            PyJson::Array(
                entry
                    .peq
                    .iter()
                    .map(|&(frequency, q, gain)| {
                        PyJson::Array(vec![
                            PyJson::Float(frequency),
                            PyJson::Float(q),
                            PyJson::Float(gain),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("hp_type".into(), PyJson::Str(entry.hp_type.clone())),
        ("lp_type".into(), PyJson::Str(entry.lp_type.clone())),
        ("dba_row".into(), PyJson::Str(entry.dba_row.clone())),
    ])
}

fn sub_entry(value: &[(String, PyJson)]) -> SubEntry {
    let get = |key: &str| {
        value
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    };
    let mode = get("mode")
        .and_then(PyJson::str)
        .filter(|mode| matches!(*mode, "auto" | "fixed" | "bundle"))
        .unwrap_or("auto");
    let bundle = get("bundle")
        .and_then(PyJson::str)
        .filter(|bundle| matches!(*bundle, "A" | "B"))
        .unwrap_or("A");
    let mut allpass = Vec::new();
    if let Some(items) = get("allpass").and_then(PyJson::array) {
        for item in items {
            let Some(values) = item.array() else { continue };
            if values.len() < 2 {
                continue;
            }
            let (Some(frequency), Some(q)) = (as_float(&values[0]), as_float(&values[1])) else {
                continue;
            };
            if frequency.is_finite() && q.is_finite() && frequency > 0.0 {
                allpass.push((
                    frequency.clamp(SUB_LIMITS.ap_hz.0, SUB_LIMITS.ap_hz.1),
                    q.clamp(SUB_LIMITS.ap_q.0, SUB_LIMITS.ap_q.1),
                ));
            }
        }
    }
    allpass.truncate(2);
    let mut peq = Vec::new();
    if let Some(items) = get("peq").and_then(PyJson::array) {
        for item in items {
            let Some(values) = item.array() else { continue };
            if values.len() < 3 {
                continue;
            }
            let (Some(frequency), Some(q), Some(gain)) = (
                as_float(&values[0]),
                as_float(&values[1]),
                as_float(&values[2]),
            ) else {
                continue;
            };
            if frequency.is_finite() && q.is_finite() && gain.is_finite() && frequency > 0.0 {
                peq.push((
                    frequency.clamp(SUB_LIMITS.ap_hz.0, SUB_LIMITS.ap_hz.1),
                    q.clamp(SUB_LIMITS.ap_q.0, SUB_LIMITS.ap_q.1),
                    gain.clamp(SUB_LIMITS.peq_gain.0, SUB_LIMITS.peq_gain.1),
                ));
            }
        }
    }
    peq.truncate(3);
    let corner = |key| {
        let value = num(get(key), 0.0, SUB_LIMITS.filter_hz.1).unwrap_or(0.0);
        if value <= 0.0 {
            0.0
        } else {
            value.max(SUB_LIMITS.filter_hz.0)
        }
    };
    SubEntry {
        mode: mode.into(),
        bundle: bundle.into(),
        gain_db: num(get("gain_db"), SUB_LIMITS.gain.0, SUB_LIMITS.gain.1).unwrap_or(0.0),
        delay_ms: num(get("delay_ms"), SUB_LIMITS.delay.0, SUB_LIMITS.delay.1).unwrap_or(0.0),
        polarity: if num(get("polarity"), -1.0, 1.0).unwrap_or(1.0) < 0.0 {
            -1
        } else {
            1
        },
        allpass,
        mimo_support: get("mimo_support").is_none_or(PyJson::is_truthy),
        hp_hz: corner("hp_hz"),
        lp_hz: corner("lp_hz"),
        peq,
        hp_type: band_type(get("hp_type")).into(),
        lp_type: band_type(get("lp_type")).into(),
        dba_row: match get("dba_row").and_then(PyJson::str) {
            Some("rear") => "rear",
            _ => "front",
        }
        .into(),
    }
}

fn bundle_layout_entry(value: &[(String, PyJson)]) -> BundleLayoutEntry {
    let get = |key: &str| {
        value
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    };
    BundleLayoutEntry {
        kind: get("kind")
            .and_then(PyJson::str)
            .filter(|kind| matches!(*kind, "values" | "dba" | "multi"))
            .unwrap_or("values")
            .into(),
        rear_trim_ms: num(
            get("rear_trim_ms"),
            CALIBRATION_LIMITS.rear_trim.0,
            CALIBRATION_LIMITS.rear_trim.1,
        )
        .unwrap_or(0.0),
    }
}

fn rc_bands(value: Option<&PyJson>) -> Vec<RcBand> {
    let mut bands: Vec<_> = value
        .and_then(PyJson::array)
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let edges = value.array()?;
            if edges.len() != 2 {
                return None;
            }
            let band = RcBand {
                lo_hz: as_float(&edges[0])?,
                hi_hz: as_float(&edges[1])?,
            };
            rc_band_is_valid(&band).then_some(band)
        })
        .collect();
    bands.sort_by(|left, right| left.lo_hz.total_cmp(&right.lo_hz));
    bands.truncate(CALIBRATION_LIMITS.rc_bands_max.1 as usize);
    bands
}

fn num(value: Option<&PyJson>, low: f64, high: f64) -> Option<f64> {
    let value = as_float(value?)?;
    value.is_finite().then(|| value.clamp(low, high))
}

fn as_float(value: &PyJson) -> Option<f64> {
    match value {
        PyJson::Int(value) | PyJson::Str(value) => value.parse().ok(),
        PyJson::Float(value) => Some(*value),
        PyJson::Bool(value) => Some(if *value { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn room_dims(value: Option<&PyJson>) -> Option<[f64; 3]> {
    let value = value?.array()?;
    if value.len() != 3 {
        return None;
    }
    let dims = [
        as_float(&value[0])?,
        as_float(&value[1])?,
        as_float(&value[2])?,
    ];
    dims.iter()
        .all(|dim| {
            dim.is_finite()
                && (CALIBRATION_LIMITS.dim_valid.0..=CALIBRATION_LIMITS.dim_valid.1).contains(dim)
        })
        .then_some(dims)
}

fn xo_map(value: Option<&PyJson>) -> Vec<(String, f64)> {
    value
        .and_then(PyJson::object)
        .into_iter()
        .flatten()
        .filter_map(|(group, value)| {
            as_float(value)
                .filter(|value| value.is_finite())
                .map(|value| {
                    (
                        group.clone(),
                        value.clamp(CALIBRATION_LIMITS.xo.0, CALIBRATION_LIMITS.xo.1),
                    )
                })
        })
        .collect()
}

fn band_type(value: Option<&PyJson>) -> &'static str {
    match value.and_then(PyJson::str) {
        Some("LR12") => "LR12",
        Some("LR48") => "LR48",
        Some("BW12") => "BW12",
        Some("BW24") => "BW24",
        _ => "LR24",
    }
}

fn optional_float(value: Option<f64>) -> PyJson {
    value.map_or(PyJson::Null, PyJson::Float)
}

fn f64_map(values: &[(String, f64)]) -> PyJson {
    PyJson::Object(
        values
            .iter()
            .map(|(key, value)| (key.clone(), PyJson::Float(*value)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_optional_keys_are_derived_and_keep_the_existing_set() {
        let mut actual = CALIBRATION_OPTIONAL_KEYS.to_vec();
        actual.sort_unstable();
        let mut expected = vec![
            "sample_rate_policy",
            "low_protect",
            "low_limit",
            "lf_align",
            "mode_decay",
            "hf_phase",
            "dip_limit",
            "main_delay_off",
            "input_hp_hz",
            "rc_hi_basis",
            "rc_hi_transition",
            "rc_bands",
            "peq_analytic_derivatives",
            "mimo_iir_analytic_derivatives",
            "mimo_seat_guard",
            "mimo_early_ms",
            "xo_rec_key",
            "xo_rec_include",
        ];
        expected.sort_unstable();
        assert_eq!(actual, expected);
    }
}
