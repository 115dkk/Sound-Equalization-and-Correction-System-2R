#![forbid(unsafe_code)]
//! Calibration rules against the recorded upstream answers. These live outside
//! `src` because a published crate reads no file its package does not hold
//! (ADR 0016).

use secs_types::calibration::{CalibrationSettings, Mode, mode_params};

fn golden(case: &str) -> serde_json::Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../oracle/goldens/calibration")
        .join(format!("{case}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap()
}

#[test]
fn mode_params_match_upstream() {
    let fixture: serde_json::Value = golden("mode_params");
    for row in fixture["outputs"]["rows"].as_array().unwrap() {
        let mode = match row["mode"].as_str().unwrap() {
            "zero" => Mode::Zero,
            "mixed" => Mode::Mixed,
            "linear" => Mode::Linear,
            "ultra" => Mode::Ultra,
            _ => unreachable!(),
        };
        let actual = mode_params(mode, row["ultra_ms"].as_f64().unwrap());
        let expected = &row["params"];
        assert_eq!(actual.taps as u64, expected["taps"].as_u64().unwrap());
        assert_eq!(actual.lift_ms, expected["lift_ms"].as_f64().unwrap());
        assert_eq!(
            actual.peq_bands.map(|value| value as u64),
            expected
                .get("peq_bands")
                .and_then(serde_json::Value::as_u64)
        );
        assert_eq!(
            actual.phase_frac,
            expected
                .get("phase_frac")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(6.0)
        );
        assert_eq!(
            actual.max_latency_ms,
            expected["max_latency_ms"].as_f64().unwrap()
        );
    }
}

#[test]
fn keys_have_upstream_exclusions() {
    let fixture: serde_json::Value = golden("keys");
    let settings: Vec<_> = fixture["inputs"]["settings"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str(),
                serde_json::from_value::<CalibrationSettings>(value.clone()).unwrap(),
            )
        })
        .collect();

    for (kind, key) in [
        (
            "engine",
            CalibrationSettings::engine_key as fn(&CalibrationSettings) -> String,
        ),
        ("manual", CalibrationSettings::manual_key),
        ("mimo", CalibrationSettings::mimo_key),
    ] {
        let expected = fixture["outputs"][kind].as_object().unwrap();
        for (left_name, left) in &settings {
            for (right_name, right) in &settings {
                assert_eq!(
                    key(left) == key(right),
                    expected[*left_name] == expected[*right_name],
                    "{kind} key equality differs for {left_name} and {right_name}"
                );
            }
        }
    }
}
