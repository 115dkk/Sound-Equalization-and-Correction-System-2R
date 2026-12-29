#![forbid(unsafe_code)]

use secs_service::{Deps, NoEvents, Service};
use secs_types::{calibration::CalibrationSettings, ipc::*};
use serde_json::Value;
use std::{fs, path::PathBuf, sync::Arc};

fn call(service: &Service, request: Request) -> Response {
    match service.call(request, Arc::new(NoEvents)) {
        Envelope::Ok(response) => *response,
        Envelope::Err(error) => panic!("{error:?}"),
    }
}

#[test]
fn settings_edits_and_sub_warnings_replay_upstream_oracle() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../oracle/goldens/service_settings_edit");
    for name in ["limits", "room", "groups", "sub_limits", "infra"] {
        let fixture: Value =
            serde_json::from_slice(&fs::read(fixtures.join(format!("{name}.json"))).unwrap())
                .unwrap();
        let root = std::env::temp_dir().join(format!("secs-edit-{}-{name}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let service = Service::new(Deps::default());
        call(
            &service,
            Request::ProjectNew(ProjectNewParams {
                path: root.join("edit.secs").to_string_lossy().into_owned(),
                preset: "2.1".into(),
                sub_count: 4,
                sample: false,
                tutorial: false,
            }),
        );
        // Replay the edits from the upstream initial state (`Default`). New
        // project defaults are checked separately in the service config tests.
        call(
            &service,
            Request::CalibrationSettingsSet(CalibrationSettingsParams {
                settings: CalibrationSettings::default(),
            }),
        );
        let mut xo_rec_include = true;
        for (index, (edit, expected)) in fixture["inputs"]["edits"]
            .as_array()
            .unwrap()
            .iter()
            .zip(fixture["outputs"]["steps"].as_array().unwrap())
            .enumerate()
        {
            // Translate the oracle's old edit name, not its expected value.
            let edit = if edit["kind"] == "rc_lo" {
                serde_json::json!({"kind":"low_limit","value":{"kind":"manual","hz":edit["hz"]}})
            } else {
                edit.clone()
            };
            let request: Request = serde_json::from_value(serde_json::json!({
                "method": "calibration_settings_edit", "params": {"edit": edit}
            }))
            .unwrap();
            let rejects_rc_clamp = name == "limits" && (3..=8).contains(&index);
            let settings = if rejects_rc_clamp {
                assert!(matches!(
                    service.call(request, Arc::new(NoEvents)),
                    Envelope::Err(error) if error.code == ErrorCode::InvalidRequest
                ));
                let Response::CalibrationSettingsGet(settings) =
                    call(&service, Request::CalibrationSettingsGet)
                else {
                    panic!()
                };
                settings
            } else {
                let Response::CalibrationSettingsEdit(settings) = call(&service, request) else {
                    panic!()
                };
                settings
            };
            let mut expected_settings: CalibrationSettings =
                serde_json::from_value(expected["settings"].clone()).unwrap();
            if let Some(hz) = expected["settings"]["rc_lo"]
                .as_f64()
                .filter(|hz| *hz > 20.0)
            {
                expected_settings.low_limit = secs_types::calibration::LowLimit::Manual { hz };
            }
            if name == "limits" && index >= 3 {
                assert_eq!(settings.low_limit.rc_start_hz(), 20.0);
                assert_eq!(settings.rc_hi, None);
                expected_settings.low_limit = settings.low_limit;
                expected_settings.rc_hi = settings.rc_hi;
            }
            if edit["kind"] == "xo" {
                xo_rec_include = false;
                assert!(!settings.xo_rec_include);
            }
            expected_settings.xo_rec_include = xo_rec_include;
            assert_eq!(
                serde_json::to_value(&settings).unwrap(),
                serde_json::to_value(&expected_settings).unwrap(),
                "{name}/{index}: {edit}"
            );
            let Response::CalibrationSettingsGet(stored) =
                call(&service, Request::CalibrationSettingsGet)
            else {
                panic!()
            };
            assert_eq!(stored, settings);
            let Response::ProjectInfo(info) = call(&service, Request::ProjectInfo) else {
                panic!()
            };
            assert!(info.dirty);
            let Response::SubWarnings(warnings) = call(&service, Request::SubWarnings) else {
                panic!()
            };
            let rendered: Vec<_> = warnings
                .iter()
                .map(|n| {
                    assert_eq!(n.code, "sub_narrow_band");
                    format!(
                        "{}: HP {} Hz, LP {} Hz — 통과 대역이 거의 없습니다",
                        n.params["role"], n.params["hp_hz"], n.params["lp_hz"]
                    )
                })
                .collect();
            let expected_warnings: Vec<String> =
                serde_json::from_value(expected["filter_warnings"].clone()).unwrap();
            assert_eq!(rendered, expected_warnings, "{name}/{index}");
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn an_old_project_crossover_is_shown_without_being_stored() {
    use secs_types::settings_edit::SettingEdit;
    let root = std::env::temp_dir().join(format!("secs-old-xo-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("old.secs");
    // Older SECS 2 projects keep the crossover at the top level, not in `calibration.xo`.
    let mut project = secs_project::Project::from_preset("5.1").unwrap();
    let mains: Vec<String> = project
        .config
        .groups()
        .into_iter()
        .filter(|(group, _)| *group != "sub")
        .map(|(group, _)| group.to_owned())
        .collect();
    let first = mains[0].clone();
    project.xo = vec![
        (first.clone(), 100.0),
        (mains[1].clone(), 0.0),
        ("sub".into(), 70.0),
    ];
    secs_project::MeasurementStore::new(&path, project)
        .save()
        .unwrap();
    let service = Service::new(Deps::default());
    call(
        &service,
        Request::ProjectOpen(ProjectPathParams {
            path: path.to_string_lossy().into_owned(),
        }),
    );
    let Response::CalibrationSettingsGet(shown) = call(&service, Request::CalibrationSettingsGet)
    else {
        panic!()
    };
    assert_eq!(shown.xo, [(first.clone(), 100.0)]);

    let edit = |edit| {
        let Response::CalibrationSettingsEdit(settings) = call(
            &service,
            Request::CalibrationSettingsEdit(CalibrationSettingsEditParams { edit }),
        ) else {
            panic!()
        };
        settings
    };
    // An unrelated edit answers with it too, and the file still has none of its own.
    assert_eq!(edit(SettingEdit::MimoOn { on: true }).xo, shown.xo);
    call(
        &service,
        Request::ProjectSave(ProjectSaveParams { path: None }),
    );
    let saved = secs_project::MeasurementStore::open(&path).unwrap();
    assert!(
        secs_project::calibration_from_project(saved.project())
            .xo
            .is_empty()
    );

    // The project's own setting wins once there is one.
    let edited = edit(SettingEdit::Xo {
        group: first.clone(),
        hz: 80.0,
    });
    assert_eq!(edited.xo, [(first, 80.0)]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_fractional_project_crossover_round_trips_before_new_values_are_rounded() {
    let root = std::env::temp_dir().join(format!("secs-fractional-xo-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("old.secs");
    let mut project = secs_project::Project::from_preset("2.1").unwrap();
    let group = project.config.groups()[0].0.to_owned();
    project.xo = vec![(group.clone(), 87.5)];
    secs_project::MeasurementStore::new(&path, project)
        .save()
        .unwrap();
    let service = Service::new(Deps::default());
    call(
        &service,
        Request::ProjectOpen(ProjectPathParams {
            path: path.to_string_lossy().into_owned(),
        }),
    );
    let Response::CalibrationSettingsGet(shown) = call(&service, Request::CalibrationSettingsGet)
    else {
        panic!()
    };
    let set = |settings| {
        let Response::CalibrationSettingsSet(stored) = call(
            &service,
            Request::CalibrationSettingsSet(CalibrationSettingsParams { settings }),
        ) else {
            panic!()
        };
        stored
    };
    let mut sent = set(shown);
    assert_eq!(sent.xo, [(group.clone(), 87.5)]);
    call(
        &service,
        Request::ProjectSave(ProjectSaveParams { path: None }),
    );
    let saved = secs_project::MeasurementStore::open(&path).unwrap();
    assert!(
        secs_project::calibration_from_project(saved.project())
            .xo
            .is_empty()
    );
    sent.xo[0].1 = 91.6;
    assert_eq!(set(sent).xo, [(group, 92.0)]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn settings_edit_and_warnings_require_an_open_project() {
    let service = Service::new(Deps::default());
    for request in [
        Request::SubWarnings,
        Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
            edit: secs_types::settings_edit::SettingEdit::MimoOn { on: true },
        }),
    ] {
        assert!(matches!(
            service.call(request, Arc::new(NoEvents)),
            Envelope::Err(_)
        ));
    }
}

#[test]
fn sample_rate_policy_edit_persists_across_reopen_and_marks_project_dirty() {
    use secs_types::{calibration::SampleRatePolicy, settings_edit::SettingEdit};
    let root = std::env::temp_dir().join(format!("secs-rate-policy-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("policy.secs").to_string_lossy().into_owned();
    let service = Service::new(Deps::default());
    call(
        &service,
        Request::ProjectNew(ProjectNewParams {
            path: path.clone(),
            preset: "2.1".into(),
            sub_count: 1,
            sample: false,
            tutorial: false,
        }),
    );
    for policy in [SampleRatePolicy::Resample, SampleRatePolicy::Reject] {
        let Response::CalibrationSettingsEdit(settings) = call(
            &service,
            Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
                edit: SettingEdit::SampleRatePolicy { policy },
            }),
        ) else {
            panic!("expected edited calibration settings")
        };
        assert_eq!(settings.sample_rate_policy, policy);
        let Response::ProjectInfo(info) = call(&service, Request::ProjectInfo) else {
            panic!("expected project info")
        };
        assert!(info.dirty);
        call(
            &service,
            Request::ProjectSave(ProjectSaveParams { path: None }),
        );
        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(
            saved.contains("sample_rate_policy"),
            policy == SampleRatePolicy::Resample
        );
        let reopened = Service::new(Deps::default());
        call(
            &reopened,
            Request::ProjectOpen(ProjectPathParams { path: path.clone() }),
        );
        let Response::CalibrationSettingsGet(settings) =
            call(&reopened, Request::CalibrationSettingsGet)
        else {
            panic!("expected persisted calibration settings")
        };
        assert_eq!(settings.sample_rate_policy, policy);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn mimo_seat_guard_edits_persist_and_mark_only_mimo_stale() {
    use secs_types::settings_edit::SettingEdit;

    let root = std::env::temp_dir().join(format!("secs-mimo-seat-guard-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("guard.secs").to_string_lossy().into_owned();
    let service = Service::new(Deps::default());
    call(
        &service,
        Request::ProjectNew(ProjectNewParams {
            path: path.clone(),
            preset: "2.1".into(),
            sub_count: 1,
            sample: false,
            tutorial: false,
        }),
    );
    let Response::CalibrationSettingsGet(baseline) =
        call(&service, Request::CalibrationSettingsGet)
    else {
        panic!("expected calibration settings")
    };
    let engine_key = baseline.engine_key();
    let mimo_key = baseline.mimo_key();

    let Response::CalibrationSettingsEdit(settings) = call(
        &service,
        Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
            edit: SettingEdit::MimoSeatGuard { on: true },
        }),
    ) else {
        panic!("expected edited calibration settings")
    };
    assert!(settings.mimo_seat_guard);
    assert_eq!(settings.engine_key(), engine_key);
    assert_ne!(settings.mimo_key(), mimo_key);
    call(
        &service,
        Request::ProjectSave(ProjectSaveParams { path: None }),
    );
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("mimo_seat_guard")
    );

    let reopened = Service::new(Deps::default());
    call(
        &reopened,
        Request::ProjectOpen(ProjectPathParams { path: path.clone() }),
    );
    let Response::CalibrationSettingsGet(settings) =
        call(&reopened, Request::CalibrationSettingsGet)
    else {
        panic!("expected persisted calibration settings")
    };
    assert!(settings.mimo_seat_guard);
    assert_eq!(settings.engine_key(), engine_key);
    assert_ne!(settings.mimo_key(), mimo_key);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn mimo_early_edits_validate_persist_and_mark_only_mimo_stale() {
    use secs_types::settings_edit::SettingEdit;

    let root = std::env::temp_dir().join(format!("secs-mimo-early-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("early.secs").to_string_lossy().into_owned();
    let service = Service::new(Deps::default());
    call(
        &service,
        Request::ProjectNew(ProjectNewParams {
            path: path.clone(),
            preset: "2.1".into(),
            sub_count: 1,
            sample: false,
            tutorial: false,
        }),
    );
    let Response::CalibrationSettingsGet(baseline) =
        call(&service, Request::CalibrationSettingsGet)
    else {
        panic!("expected calibration settings")
    };
    let engine_key = baseline.engine_key();
    let mimo_key = baseline.mimo_key();

    for ms in [4.9, 60.1, f64::NAN] {
        let result = service.call(
            Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
                edit: SettingEdit::MimoEarly { ms },
            }),
            Arc::new(NoEvents),
        );
        assert!(matches!(result, Envelope::Err(error) if error.code == ErrorCode::InvalidRequest));
    }

    let Response::CalibrationSettingsEdit(settings) = call(
        &service,
        Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
            edit: SettingEdit::MimoEarly { ms: 20.0 },
        }),
    ) else {
        panic!("expected edited calibration settings")
    };
    assert_eq!(settings.mimo_early_ms, 20.0);
    assert_eq!(settings.engine_key(), engine_key);
    assert_ne!(settings.mimo_key(), mimo_key);
    call(
        &service,
        Request::ProjectSave(ProjectSaveParams { path: None }),
    );
    assert!(fs::read_to_string(&path).unwrap().contains("mimo_early_ms"));

    let reopened = Service::new(Deps::default());
    call(
        &reopened,
        Request::ProjectOpen(ProjectPathParams { path: path.clone() }),
    );
    let Response::CalibrationSettingsGet(settings) =
        call(&reopened, Request::CalibrationSettingsGet)
    else {
        panic!("expected persisted calibration settings")
    };
    assert_eq!(settings.mimo_early_ms, 20.0);
    assert_eq!(settings.engine_key(), engine_key);
    assert_ne!(settings.mimo_key(), mimo_key);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rc_upper_edits_persist_and_reject_invalid_factors() {
    use secs_types::{calibration::RcHiBasis, settings_edit::SettingEdit};
    let root = std::env::temp_dir().join(format!("secs-rc-upper-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("rc.secs").to_string_lossy().into_owned();
    let service = Service::new(Deps::default());
    call(
        &service,
        Request::ProjectNew(ProjectNewParams {
            path: path.clone(),
            preset: "2.0".into(),
            sub_count: 0,
            sample: false,
            tutorial: false,
        }),
    );
    for basis in [RcHiBasis::Lenient, RcHiBasis::Agreement, RcHiBasis::Strict] {
        let Response::CalibrationSettingsEdit(settings) = call(
            &service,
            Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
                edit: SettingEdit::RcHiBasis { basis },
            }),
        ) else {
            panic!()
        };
        assert_eq!(settings.rc_hi_basis, basis);
        assert_eq!(settings.rc_hi, None);
    }
    for factor in [2, 1, 4] {
        let Response::CalibrationSettingsEdit(settings) = call(
            &service,
            Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
                edit: SettingEdit::RcHiTransition { factor },
            }),
        ) else {
            panic!()
        };
        assert_eq!(settings.rc_hi_transition, factor);
    }
    for factor in [0, 3, 5, 255] {
        let Envelope::Err(error) = service.call(
            Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
                edit: SettingEdit::RcHiTransition { factor },
            }),
            Arc::new(NoEvents),
        ) else {
            panic!()
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.params["field"], "rc_hi_transition");
    }
    call(
        &service,
        Request::ProjectSave(ProjectSaveParams { path: None }),
    );
    let reopened = Service::new(Deps::default());
    call(&reopened, Request::ProjectOpen(ProjectPathParams { path }));
    let Response::CalibrationSettingsGet(settings) =
        call(&reopened, Request::CalibrationSettingsGet)
    else {
        panic!()
    };
    assert_eq!(settings.rc_hi_transition, 4);
    assert_eq!(settings.rc_hi_basis, RcHiBasis::Strict);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_recommendation_switch_turns_on_again_after_a_crossover_edit() {
    let root = std::env::temp_dir().join(format!("secs-edit-include-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let service = Service::new(Deps::default());
    call(
        &service,
        Request::ProjectNew(ProjectNewParams {
            path: root.join("edit.secs").to_string_lossy().into_owned(),
            preset: "2.1".into(),
            sub_count: 1,
            sample: false,
            tutorial: false,
        }),
    );
    let edit = |edit: Value| {
        let request = serde_json::from_value(
            serde_json::json!({"method": "calibration_settings_edit", "params": {"edit": edit}}),
        )
        .unwrap();
        let Response::CalibrationSettingsEdit(settings) = call(&service, request) else {
            panic!()
        };
        settings
    };
    let stored = || {
        let Response::CalibrationSettingsGet(settings) =
            call(&service, Request::CalibrationSettingsGet)
        else {
            panic!()
        };
        settings
    };
    let by_hand = edit(serde_json::json!({"kind": "xo", "group": "프론트", "hz": 95}));
    assert!(!by_hand.xo_rec_include);
    assert!(edit(serde_json::json!({"kind": "xo_rec_include", "on": true})).xo_rec_include);
    assert!(stored().xo_rec_include);
    assert!(!edit(serde_json::json!({"kind": "xo_rec_include", "on": false})).xo_rec_include);

    // A caller that sends crossovers of its own and leaves the switch out keeps
    // them: the next recommendation must not replace them.
    let mut sent = serde_json::to_value(stored()).unwrap();
    sent["xo"] = serde_json::json!({"프론트": 105.0});
    sent["xo_rec"] = serde_json::json!({"프론트": 80.0});
    sent.as_object_mut().unwrap().remove("xo_rec_include");
    let sent: CalibrationSettings = serde_json::from_value(sent).unwrap();
    assert!(sent.xo_rec_include, "an absent switch reads as on");
    call(
        &service,
        Request::CalibrationSettingsSet(CalibrationSettingsParams { settings: sent }),
    );
    assert!(!stored().xo_rec_include);
    fs::remove_dir_all(root).unwrap();
}
