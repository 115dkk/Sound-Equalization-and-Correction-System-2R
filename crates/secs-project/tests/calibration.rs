#![forbid(unsafe_code)]

use secs_oracle::Fixture;
use secs_project::{Project, calibration_from_project, dumps, loads, store_calibration};
use secs_types::calibration::{LowLimit, SampleRatePolicy};
use serde_json::Value;

#[test]
fn calibration_parse_store_and_saved_bytes_match_oracle() {
    for fixture in Fixture::all("calibration", "project_") {
        let expected = fixture.outputs();
        let input = &fixture.inputs()["calibration"];
        let mut project = Project::from_preset("2.0").unwrap();
        project
            .extra
            .push(("keep".into(), loads(r#"{"unknown":1}"#).unwrap()));
        if !fixture.id.ends_with("project_missing") {
            project
                .extra
                .push(("calibration".into(), loads(&input.to_string()).unwrap()));
        }
        let settings = calibration_from_project(&project);
        let mut actual = serde_json::to_value(&settings).unwrap();
        assert_eq!(actual["sample_rate_policy"], "reject");
        let object = actual.as_object_mut().unwrap();
        object.remove("sample_rate_policy");
        assert_eq!(object.remove("rc_hi_basis"), Some("strict".into()));
        assert_eq!(object.remove("rc_hi_transition"), Some(1.into()));
        assert_eq!(object.remove("rc_bands"), Some(Value::Array(vec![])));
        // Compare the tagged setting in upstream vocabulary, including the
        // 10 Hz floor in project_scalars. Neither oracle mode enables Auto.
        let limit = object.remove("low_limit").unwrap();
        let edge = match limit["kind"].as_str() {
            Some("off") => Value::from(20.0),
            Some("manual") => limit["hz"].clone(),
            _ => panic!("unexpected oracle low limit: {limit}"),
        };
        object.insert("rc_lo".into(), edge);
        assert_eq!(object.remove("lf_align"), Some(false.into()));
        assert_eq!(object.remove("mode_decay"), Some(false.into()));
        assert_eq!(object.remove("hf_phase"), Some(false.into()));
        assert_eq!(object.remove("dip_limit"), Some(false.into()));
        assert_eq!(object.remove("main_delay_off"), Some(false.into()));
        assert_eq!(
            object.remove("peq_analytic_derivatives"),
            Some(false.into())
        );
        assert_eq!(
            object.remove("mimo_iir_analytic_derivatives"),
            Some(false.into())
        );
        assert_eq!(object.remove("mimo_seat_guard"), Some(false.into()));
        assert_eq!(object.remove("mimo_early_ms"), Some(60.0.into()));
        if settings.xo_rec_include {
            assert_eq!(object.remove("xo_rec_include"), None);
        } else {
            assert_eq!(object.remove("xo_rec_include"), Some(false.into()));
        }
        assert_eq!(actual, expected["settings"]);
        store_calibration(&mut project, &settings);
        if !settings.xo_rec_include {
            assert!(project.save_text().contains("xo_rec_include"));
            // Upstream has no such key; everything else is its bytes.
            let mut extra = project.extra.iter_mut();
            let (_, stored) = extra.find(|(key, _)| key == "calibration").unwrap();
            let stored = stored.object_mut().unwrap();
            stored.retain(|(key, _)| key != "xo_rec_include");
        }
        assert_eq!(project.save_text(), expected["saved"].as_str().unwrap());
        let json: Value = serde_json::from_str(&dumps(&project.to_json())).unwrap();
        assert_eq!(json["keep"], expected["extra_keep"]);
    }
}

#[test]
fn low_limit_round_trip_and_default_project_bytes() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    assert_eq!(settings.low_limit, LowLimit::Off);
    store_calibration(&mut project, &settings);
    let baseline = project.save_text();
    for (limit, tag, hz) in [
        (LowLimit::Off, None, 20.0),
        (LowLimit::Auto, Some("auto"), 20.0),
        (LowLimit::Manual { hz: 20.0 }, Some("manual"), 20.0),
        (LowLimit::Manual { hz: 15.0 }, None, 15.0),
        (LowLimit::Manual { hz: 38.5 }, None, 38.5),
        (LowLimit::Manual { hz: 40.0 }, None, 40.0),
    ] {
        settings.low_limit = limit;
        store_calibration(&mut project, &settings);
        let saved = project.save_text();
        let json: Value = serde_json::from_str(&saved).unwrap();
        let raw = &json["calibration"];
        assert_eq!(raw.get("low_limit"), tag.map(Value::from).as_ref());
        assert_eq!(raw["rc_lo"], hz);
        assert!(raw.get("low_protect").is_none());
        let mut loaded = Project::load_text(&saved).unwrap();
        assert_eq!(calibration_from_project(&loaded), settings);
        assert_eq!(loaded.save_text(), saved);
        settings.low_limit = LowLimit::Off;
        store_calibration(&mut loaded, &settings);
        assert_eq!(loaded.save_text(), baseline);
    }
}

#[test]
fn low_limit_legacy_table_and_unknown_tag() {
    for (protect, edge, expected) in [
        (false, -1, LowLimit::Manual { hz: 10.0 }),
        (false, 15, LowLimit::Manual { hz: 15.0 }),
        (true, 15, LowLimit::Auto),
        (false, 20, LowLimit::Off),
        (false, 40, LowLimit::Manual { hz: 40.0 }),
        (true, 20, LowLimit::Auto),
        (true, 40, LowLimit::Auto),
    ] {
        for tag in [None, Some("future")] {
            let mut raw = serde_json::json!({"rc_lo":edge});
            if protect {
                raw["low_protect"] = true.into();
            }
            if let Some(t) = tag {
                raw["low_limit"] = t.into();
            }
            let project =
                Project::load_text(&serde_json::json!({"calibration":raw}).to_string()).unwrap();
            assert_eq!(calibration_from_project(&project).low_limit, expected);
            let saved = project.save_text();
            assert!(!saved.contains("low_protect"));
            assert_eq!(
                calibration_from_project(&Project::load_text(&saved).unwrap()).low_limit,
                expected
            );
            let json: Value = serde_json::from_str(&saved).unwrap();
            assert_eq!(json["calibration"]["rc_lo"], expected.rc_start_hz());
            assert_eq!(
                json["calibration"].get("low_limit"),
                protect.then_some(&Value::from("auto"))
            );
        }
    }
    let explicit = Project::load_text(
        r#"{"calibration":{"low_limit":"manual","rc_lo":30,"low_protect":true}}"#,
    )
    .unwrap();
    assert_eq!(
        calibration_from_project(&explicit).low_limit,
        LowLimit::Manual { hz: 30.0 }
    );
}

#[test]
fn lf_align_and_mode_decay_round_trip_and_legacy_default() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    assert!(!settings.lf_align);
    assert!(!settings.mode_decay);
    store_calibration(&mut project, &settings);
    let baseline = project.save_text();
    assert!(!baseline.contains("lf_align"));
    assert!(!baseline.contains("mode_decay"));

    settings.lf_align = true;
    settings.mode_decay = true;
    store_calibration(&mut project, &settings);
    let saved = project.save_text();
    let saved_json: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved_json["calibration"]["lf_align"], true);
    assert_eq!(saved_json["calibration"]["mode_decay"], true);
    let mut reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    let mut parsed = calibration_from_project(&reopened);
    assert!(parsed.lf_align);
    assert!(parsed.mode_decay);

    parsed.lf_align = false;
    parsed.mode_decay = false;
    store_calibration(&mut reopened, &parsed);
    assert_eq!(reopened.save_text(), baseline);
}

#[test]
fn hf_phase_round_trip_and_legacy_default() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    assert!(!settings.hf_phase);
    store_calibration(&mut project, &settings);
    let baseline = project.save_text();
    assert!(!baseline.contains("hf_phase"));

    settings.hf_phase = true;
    store_calibration(&mut project, &settings);
    let saved = project.save_text();
    let saved_json: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved_json["calibration"]["hf_phase"], true);
    let mut reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    let mut parsed = calibration_from_project(&reopened);
    assert!(parsed.hf_phase);

    parsed.hf_phase = false;
    store_calibration(&mut reopened, &parsed);
    assert_eq!(reopened.save_text(), baseline);
}

#[test]
fn main_delay_off_round_trip_and_legacy_default() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    assert!(!settings.main_delay_off);
    store_calibration(&mut project, &settings);
    let baseline = project.save_text();
    assert!(!baseline.contains("main_delay_off"));

    settings.main_delay_off = true;
    store_calibration(&mut project, &settings);
    let saved = project.save_text();
    let saved_json: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved_json["calibration"]["main_delay_off"], true);
    let mut reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    let mut parsed = calibration_from_project(&reopened);
    assert!(parsed.main_delay_off);

    parsed.main_delay_off = false;
    store_calibration(&mut reopened, &parsed);
    assert_eq!(reopened.save_text(), baseline);
}

#[test]
fn dip_limit_round_trip_and_legacy_default() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    assert!(!settings.dip_limit);
    store_calibration(&mut project, &settings);
    let baseline = project.save_text();
    assert!(!baseline.contains("dip_limit"));

    settings.dip_limit = true;
    store_calibration(&mut project, &settings);
    let saved = project.save_text();
    let saved_json: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved_json["calibration"]["dip_limit"], true);
    let mut reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    let mut parsed = calibration_from_project(&reopened);
    assert!(parsed.dip_limit);

    parsed.dip_limit = false;
    store_calibration(&mut reopened, &parsed);
    assert_eq!(reopened.save_text(), baseline);
}

#[test]
fn fresh_and_legacy_support_limits_round_trip() {
    // Existing `.secs` files with missing, null, empty, or partial calibration
    // sections keep the legacy defaults (`dip_limit = false`, `mimo_max_supports = 0`).
    for raw in [
        None,
        Some("null"),
        Some("{}"),
        Some(r#"{"mimo_max_supports":0}"#),
        Some(r#"{"rc_lo":20}"#),
    ] {
        let mut project = Project::from_preset("2.1").unwrap();
        if let Some(raw) = raw {
            project
                .extra
                .push(("calibration".into(), loads(raw).unwrap()));
        }
        let settings = calibration_from_project(&project);
        assert_eq!(settings.mimo_max_supports, 0, "{raw:?}");
        assert!(!settings.dip_limit, "{raw:?}");
        store_calibration(&mut project, &settings);
        let saved = project.save_text();
        let json: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(json["calibration"]["mimo_max_supports"], 0, "{raw:?}");
        assert_eq!(json["calibration"].get("dip_limit"), None, "{raw:?}");
        let reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
        assert_eq!(calibration_from_project(&reopened), settings, "{raw:?}");
    }

    // Storing `CalibrationSettings::new_project()` (as `Session::create` does)
    // persists the safe new-project defaults across save and reopen.
    let fresh = secs_types::calibration::CalibrationSettings::new_project();
    assert!(fresh.dip_limit);
    assert_eq!(fresh.mimo_max_supports, 4);
    let mut project = Project::from_preset("2.1").unwrap();
    store_calibration(&mut project, &fresh);
    let saved = project.save_text();
    let json: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(json["calibration"]["mimo_max_supports"], 4);
    assert_eq!(json["calibration"]["dip_limit"], true);
    let reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    assert_eq!(calibration_from_project(&reopened), fresh);
}

#[test]
fn calibration_wrong_top_level_uses_defaults() {
    let project = Project::from_json(loads(r#"{"extra":{"calibration":[]}}"#).unwrap()).unwrap();
    assert_eq!(
        calibration_from_project(&project),
        secs_types::calibration::CalibrationSettings::default()
    );
}

#[test]
fn sample_rate_policy_round_trips_and_default_preserves_saved_bytes() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    assert_eq!(settings.sample_rate_policy, SampleRatePolicy::Reject);
    store_calibration(&mut project, &settings);
    let default_text = project.save_text();
    assert!(!default_text.contains("sample_rate_policy"));
    settings.sample_rate_policy = SampleRatePolicy::Resample;
    store_calibration(&mut project, &settings);
    let reopened = Project::from_json(loads(&project.save_text()).unwrap()).unwrap();
    assert_eq!(
        calibration_from_project(&reopened).sample_rate_policy,
        SampleRatePolicy::Resample
    );
    settings.sample_rate_policy = SampleRatePolicy::Reject;
    store_calibration(&mut project, &settings);
    assert_eq!(project.save_text(), default_text);
}

#[test]
fn analytic_derivative_settings_round_trip_and_defaults_preserve_saved_bytes() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    store_calibration(&mut project, &settings);
    let default_text = project.save_text();
    assert!(!settings.peq_analytic_derivatives);
    assert!(!settings.mimo_iir_analytic_derivatives);

    settings.peq_analytic_derivatives = true;
    settings.mimo_iir_analytic_derivatives = true;
    store_calibration(&mut project, &settings);
    let saved = project.save_text();
    assert!(saved.contains("peq_analytic_derivatives"));
    assert!(saved.contains("mimo_iir_analytic_derivatives"));
    let reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    let reopened = calibration_from_project(&reopened);
    assert!(reopened.peq_analytic_derivatives);
    assert!(reopened.mimo_iir_analytic_derivatives);

    settings.peq_analytic_derivatives = false;
    settings.mimo_iir_analytic_derivatives = false;
    store_calibration(&mut project, &settings);
    assert_eq!(project.save_text(), default_text);
}

#[test]
fn mimo_seat_guard_round_trip_and_legacy_default() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    store_calibration(&mut project, &settings);
    let baseline = project.save_text();
    assert!(!settings.mimo_seat_guard);
    assert!(!baseline.contains("mimo_seat_guard"));

    settings.mimo_seat_guard = true;
    store_calibration(&mut project, &settings);
    let saved = project.save_text();
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap()["calibration"]["mimo_seat_guard"],
        true
    );
    let reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    assert!(calibration_from_project(&reopened).mimo_seat_guard);

    settings.mimo_seat_guard = false;
    store_calibration(&mut project, &settings);
    assert_eq!(project.save_text(), baseline);
}

#[test]
fn mimo_early_round_trip_and_legacy_default() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    store_calibration(&mut project, &settings);
    let baseline = project.save_text();
    assert_eq!(settings.mimo_early_ms, 60.0);
    assert!(!baseline.contains("mimo_early_ms"));

    settings.mimo_early_ms = 20.0;
    store_calibration(&mut project, &settings);
    let saved = project.save_text();
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap()["calibration"]["mimo_early_ms"],
        20.0
    );
    let reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    assert_eq!(calibration_from_project(&reopened).mimo_early_ms, 20.0);

    settings.mimo_early_ms = 60.0;
    store_calibration(&mut project, &settings);
    assert_eq!(project.save_text(), baseline);

    let legacy =
        Project::from_json(loads(r#"{"extra":{"calibration":{"mimo_on":true}}}"#).unwrap())
            .unwrap();
    assert_eq!(calibration_from_project(&legacy).mimo_early_ms, 60.0);
}

#[test]
fn invalid_or_unknown_sample_rate_policy_uses_reject() {
    for value in [
        r#""reject""#,
        r#""future_policy""#,
        r#""Resample""#,
        "true",
        "1",
        "null",
        "[]",
        "{}",
    ] {
        let json = format!(r#"{{"extra":{{"calibration":{{"sample_rate_policy":{value}}}}}}}"#);
        let mut project = Project::from_json(loads(&json).unwrap()).unwrap();
        let settings = calibration_from_project(&project);
        assert_eq!(
            settings.sample_rate_policy,
            SampleRatePolicy::Reject,
            "{value}"
        );
        store_calibration(&mut project, &settings);
        assert!(
            !project.save_text().contains("sample_rate_policy"),
            "{value}"
        );
    }
}

#[test]
fn rc_upper_round_trip_and_legacy_unknown_defaults() {
    use secs_types::calibration::{CalibrationSettings, RcHiBasis};
    for basis in [RcHiBasis::Strict, RcHiBasis::Lenient, RcHiBasis::Agreement] {
        for factor in [1, 2, 4] {
            let mut project = Project::from_preset("2.0").unwrap();
            let settings = CalibrationSettings {
                rc_hi_basis: basis,
                rc_hi_transition: factor,
                ..Default::default()
            };
            store_calibration(&mut project, &settings);
            let saved = project.save_text();
            let reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
            assert_eq!(calibration_from_project(&reopened), settings);
            // The upstream writer ignores unknown calibration keys. Removing
            // the two additions reproduces its strict ×1 interpretation.
            let mut upstream = reopened;
            let (_, secs_project::PyJson::Object(fields)) = upstream
                .extra
                .iter_mut()
                .find(|(key, _)| key == "calibration")
                .unwrap()
            else {
                panic!()
            };
            fields.retain(|(key, _)| key != "rc_hi_basis" && key != "rc_hi_transition");
            let legacy = calibration_from_project(&upstream);
            assert_eq!(legacy.rc_hi_basis, RcHiBasis::Strict);
            assert_eq!(legacy.rc_hi_transition, 1);
        }
    }
    for (basis, factor) in [
        ("\"future\"", "3"),
        ("null", "null"),
        ("[]", "[]"),
        ("true", "true"),
        ("1", "\"2\""),
        ("\"LENIENT\"", "2.5"),
        ("{}", "-4"),
        ("\"strict\"", "256"),
    ] {
        let mut project = Project::from_preset("2.0").unwrap();
        project.extra.push((
            "calibration".into(),
            loads(&format!(
                "{{\"rc_hi_basis\":{basis},\"rc_hi_transition\":{factor}}}"
            ))
            .unwrap(),
        ));
        let settings = calibration_from_project(&project);
        assert_eq!(settings.rc_hi_basis, RcHiBasis::Strict);
        assert_eq!(settings.rc_hi_transition, 1);
        store_calibration(&mut project, &settings);
        assert!(!project.save_text().contains("rc_hi_basis"));
        assert!(!project.save_text().contains("rc_hi_transition"));
    }
}

#[test]
fn a_file_and_a_request_keep_the_same_extra_bands() {
    // audit #266 TD-335: five valid bands, two of them sharing a lower edge
    // where the list is cut to four. The written order must not decide.
    let raw = r#"{"extra":{"calibration":{"rc_bands":[[4000,9000],[4000,4500],[3000,3500],[2000,2500],[1000,1500]]}}}"#;
    let project = Project::from_json(loads(raw).unwrap()).unwrap();
    let kept: Vec<_> = calibration_from_project(&project)
        .rc_bands
        .iter()
        .map(|band| (band.lo_hz, band.hi_hz))
        .collect();
    assert_eq!(
        kept,
        [
            (1000.0, 1500.0),
            (2000.0, 2500.0),
            (3000.0, 3500.0),
            (4000.0, 4500.0),
        ]
    );
}

#[test]
fn rc_bands_round_trip_filter_sort_trim_and_clear() {
    use secs_types::calibration::{CalibrationSettings, RcBand};

    let bands = vec![
        RcBand {
            lo_hz: 1_000.0,
            hi_hz: 2_000.0,
        },
        RcBand {
            lo_hz: 15_000.0,
            hi_hz: 20_000.0,
        },
    ];
    let mut project = Project::from_preset("2.0").unwrap();
    let settings = CalibrationSettings {
        rc_bands: bands.clone(),
        ..Default::default()
    };
    store_calibration(&mut project, &settings);
    let saved = project.save_text();
    let saved_json: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(
        saved_json["calibration"]["rc_bands"],
        serde_json::json!([[1_000.0, 2_000.0], [15_000.0, 20_000.0]])
    );
    let reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    assert_eq!(calibration_from_project(&reopened).rc_bands, bands);

    let mut cleared = calibration_from_project(&reopened);
    cleared.rc_bands.clear();
    let mut reopened = reopened;
    store_calibration(&mut reopened, &cleared);
    assert!(!reopened.save_text().contains("rc_bands"));

    let raw = r#"{"extra":{"calibration":{"rc_lo":15,"rc_bands":[[5000,6000],[10,100],[4000,4500],[3000,3500],[2000,2500],[1000,1500],[9000,8000],[15000,"NaN"],[20,30,40]]}}}"#;
    let project = Project::from_json(loads(raw).unwrap()).unwrap();
    let parsed = calibration_from_project(&project);
    assert_eq!(parsed.low_limit.rc_start_hz(), 15.0);
    assert_eq!(
        parsed.rc_bands,
        [
            RcBand {
                lo_hz: 1_000.0,
                hi_hz: 1_500.0,
            },
            RcBand {
                lo_hz: 2_000.0,
                hi_hz: 2_500.0,
            },
            RcBand {
                lo_hz: 3_000.0,
                hi_hz: 3_500.0,
            },
            RcBand {
                lo_hz: 4_000.0,
                hi_hz: 4_500.0,
            },
        ]
    );
}

#[test]
fn xo_recommendation_metadata_round_trips_and_defaults_are_compatible() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    assert!(settings.xo_rec_include);
    assert!(settings.xo_rec_key.is_empty());
    store_calibration(&mut project, &settings);
    let baseline = project.save_text();
    assert!(!baseline.contains("xo_rec_key"));
    assert!(!baseline.contains("xo_rec_include"));

    settings.xo_rec = vec![("프론트".into(), 80.0)];
    settings.xo_rec_key = "measurement|target|config|settings".into();
    settings.xo_rec_include = false;
    store_calibration(&mut project, &settings);
    let saved = project.save_text();
    let reopened = Project::from_json(loads(&saved).unwrap()).unwrap();
    let parsed = calibration_from_project(&reopened);
    assert_eq!(parsed.xo_rec_key, settings.xo_rec_key);
    assert_eq!(parsed.xo_rec, settings.xo_rec);
    assert!(!parsed.xo_rec_include);

    let legacy =
        Project::from_json(loads(r#"{"extra":{"calibration":{"xo_rec":{"프론트":80}}}}"#).unwrap())
            .unwrap();
    let legacy = calibration_from_project(&legacy);
    assert!(legacy.xo_rec_include);
    assert!(legacy.xo_rec_key.is_empty());

    let matching = Project::from_json(
        loads(
            r#"{"extra":{"calibration":{"xo":{"센터":100,"프론트":80},"xo_rec":{"프론트":80,"센터":100}}}}"#,
        )
        .unwrap(),
    )
    .unwrap();
    assert!(calibration_from_project(&matching).xo_rec_include);

    let manual = Project::from_json(
        loads(r#"{"extra":{"calibration":{"xo":{"프론트":90},"xo_rec":{"프론트":80}}}}"#).unwrap(),
    )
    .unwrap();
    assert!(!calibration_from_project(&manual).xo_rec_include);
}

#[test]
fn removed_input_hp_is_ignored_even_without_a_settings_edit() {
    for value in ["null", "27", "{}"] {
        let mut project = Project::load_text(&format!(
            r#"{{"calibration":{{"input_hp_hz":{value},"future":1}}}}"#
        ))
        .unwrap();
        assert!(project.had_input_hp());
        let settings = calibration_from_project(&project);
        assert_eq!(
            settings,
            calibration_from_project(
                &Project::load_text(r#"{"calibration":{"future":1}}"#).unwrap()
            )
        );
        assert!(!project.save_text().contains("input_hp_hz"));
        store_calibration(&mut project, &settings);
        let saved = project.save_text();
        assert!(!saved.contains("input_hp_hz"));
        assert!(saved.contains("future"));
        assert!(!Project::load_text(&saved).unwrap().had_input_hp());
    }
}

#[test]
fn xo_rec_include_survives_a_crossover_that_differs_from_the_recommendation() {
    let front = ("프론트".to_owned(), 80.0);
    for xo in [
        vec![("프론트".to_owned(), 90.0)],
        vec![front.clone(), ("센터".to_owned(), 100.0)],
    ] {
        for include in [true, false] {
            let mut project = Project::from_preset("2.1").unwrap();
            let mut settings = calibration_from_project(&project);
            settings.xo.clone_from(&xo);
            settings.xo_rec = vec![front.clone()];
            settings.xo_rec_include = include;
            store_calibration(&mut project, &settings);
            let reopened = Project::load_text(&project.save_text()).unwrap();
            assert_eq!(
                calibration_from_project(&reopened).xo_rec_include,
                include,
                "{xo:?}"
            );
        }
    }
}
