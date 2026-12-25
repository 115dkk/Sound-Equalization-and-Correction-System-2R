#![forbid(unsafe_code)]

mod support;

use secs_oracle::Fixture;
use secs_service::{Deps, NoEvents, Service};
use secs_types::ipc::*;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use support::{Events, case_project, finished_result};

fn call(service: &Service, request: Request) -> Response {
    match service.call(request, Arc::new(NoEvents)) {
        Envelope::Ok(value) => *value,
        other => panic!("{other:?}"),
    }
}
fn root(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("secs-curves-{}-{name}", std::process::id()))
}
fn open(service: &Service, path: &std::path::Path) {
    call(
        service,
        Request::ProjectOpen(ProjectPathParams {
            path: path.to_string_lossy().into_owned(),
        }),
    );
}
fn graph(service: &Service, tab: ResultTab, role: Option<&str>) -> ResultCurvesResult {
    let Response::ResultCurves(result) = call(
        service,
        Request::ResultCurves(ResultCurvesParams {
            tab,
            channel: role.map(str::to_owned),
            group: None,
            xo_hz: None,
            corrected: None,
        }),
    ) else {
        panic!()
    };
    result
}
fn compare(label: &str, got: &[f64], want: &[f64], tolerance: f64) {
    let (abs, rel) = secs_oracle::errors(got, want);
    eprintln!(
        "MEASURE service_curves/{label} n={} max_abs={abs:e} max_rel={rel:e}",
        got.len()
    );
    secs_oracle::assert_close(label, got, want, tolerance, secs_oracle::PLATFORM_RTOL);
}

#[test]
fn measurement_curves_match_oracle_and_selection() {
    for name in ["dolby", "room_dba"] {
        let root = root(&format!("measurement-{name}"));
        let (path, _) = case_project::write(&root, name);
        let service = Service::new(Deps::default());
        open(&service, &path);
        let fx = Fixture::load("service_curves", name);
        let Response::MeasurementCurves(result) =
            call(&service, Request::MeasurementCurves(Default::default()))
        else {
            panic!()
        };
        compare(
            &format!("{name}/measurement_grid"),
            &result.grid,
            &fx.f64s(&fx.outputs()["measurement_grid"]),
            1e-10,
        );
        let expected = fx.outputs()["measurements"].as_array().unwrap();
        assert_eq!(result.curves.len(), expected.len());
        for curve in &result.curves {
            let want = expected
                .iter()
                .find(|v| v["role"] == curve.role && v["position"].as_i64() == Some(curve.position))
                .unwrap();
            let (samples, rate) =
                secs_project::load_ir(&path, &curve.role, curve.position).unwrap();
            let upstream = secs_engine::Design::magnitude_db(
                &samples
                    .iter()
                    .map(|&sample| f64::from(sample))
                    .collect::<Vec<_>>(),
                f64::from(rate),
            );
            compare(
                &format!(
                    "{name}/upstream_measurement/{}/{}",
                    curve.role, curve.position
                ),
                &upstream,
                &fx.f64s(&want["values"]),
                1e-9,
            );
            // U17 preserves upstream's curve shape while sharing one reference:
            // applying its per-curve midrange reference recovers magnitude_db.
            let own_reference = secs_engine::Design::midrange_reference(&curve.values);
            let normalized: Vec<_> = curve
                .values
                .iter()
                .map(|value| value - own_reference)
                .collect();
            compare(
                &format!(
                    "{name}/shared_measurement/{}/{}",
                    curve.role, curve.position
                ),
                &normalized,
                &upstream,
                1e-12,
            );
        }
        let one = &result.curves[0];
        let Response::MeasurementCurves(filtered) = call(
            &service,
            Request::MeasurementCurves(MeasurementCurvesParams {
                positions: Some(vec![one.position]),
                roles: Some(vec![one.role.clone()]),
            }),
        ) else {
            panic!()
        };
        assert_eq!(filtered.curves, vec![one.clone()]);
        assert_eq!(filtered.reference, result.reference);
        let preview = graph(&service, ResultTab::Spl, Some("L"));
        assert_eq!(preview.grid.len(), 1390);
        assert_eq!(preview.curves.len(), 2);
        assert!(!preview.stale);
        assert_eq!(
            graph(&service, ResultTab::Gd, None).axes.value,
            [-10.0, 100.0]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

fn record_ir(
    store: &mut secs_project::MeasurementStore,
    role: &str,
    position: i64,
    samples: Vec<f32>,
) {
    store
        .record(
            secs_project::MeasurementResult {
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
                source_info: None,
            },
            None,
        )
        .unwrap();
}

fn curve_at<'a>(
    result: &'a MeasurementCurvesResult,
    role: &str,
    position: i64,
) -> &'a MeasurementCurve {
    result
        .curves
        .iter()
        .find(|curve| curve.role == role && curve.position == position)
        .unwrap()
}

fn value_on_grid(grid: &[f64], values: &[f64], frequency: f64) -> f64 {
    let index = grid
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| {
            (**left - frequency)
                .abs()
                .total_cmp(&(**right - frequency).abs())
        })
        .unwrap()
        .0;
    values[index]
}

fn value_at(result: &MeasurementCurvesResult, curve: &MeasurementCurve, frequency: f64) -> f64 {
    value_on_grid(&result.grid, &curve.values, frequency)
}

#[test]
fn measurement_curves_share_the_configured_reference() {
    let root = root("measurement-shared-reference");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let project = secs_project::Project::from_preset("2.1").unwrap();
    let mut store = secs_project::MeasurementStore::new(&path, project);

    let mut impulse = vec![0.0; 16_384];
    impulse[0] = 1.0;
    let lowpass =
        secs_dsp::iir::butter(2, &[100.0], secs_dsp::iir::BType::Lowpass, 48_000.0).unwrap();
    let sub = secs_dsp::iir::sosfilt(&lowpass, &impulse).unwrap();
    let sub_f32: Vec<_> = sub.iter().map(|&sample| sample as f32).collect();
    let minus_ten = 10.0_f64.powf(-10.0 / 20.0) as f32;

    // Storage order differs from configuration order. L has no position-one
    // measurement, so its lowest position must remain the reference instead of R.
    record_ir(&mut store, "SW1", 1, sub_f32.clone());
    record_ir(
        &mut store,
        "R",
        1,
        impulse
            .iter()
            .map(|&sample| sample as f32 * minus_ten)
            .collect(),
    );
    record_ir(
        &mut store,
        "L",
        2,
        impulse.iter().map(|&sample| sample as f32).collect(),
    );
    store.save().unwrap();

    let service = Service::new(Deps::default());
    open(&service, &path);
    let Response::MeasurementCurves(result) =
        call(&service, Request::MeasurementCurves(Default::default()))
    else {
        panic!()
    };
    assert_eq!(
        result.reference,
        Some(CurveReference {
            role: "L".into(),
            position: 2,
            band: CurveReferenceBand::Mid,
        })
    );
    let sub_curve = curve_at(&result, "SW1", 1);
    let sub_passband = value_at(&result, sub_curve, 40.0);
    assert!((-1.0..0.5).contains(&sub_passband), "{sub_passband}");
    let upstream_sub = secs_engine::Design::magnitude_db(
        &sub_f32
            .iter()
            .map(|&sample| f64::from(sample))
            .collect::<Vec<_>>(),
        48_000.0,
    );
    let upstream_passband = value_on_grid(&result.grid, &upstream_sub, 40.0);
    assert!(upstream_passband > 20.0, "{upstream_passband}");
    let scaled = value_at(&result, curve_at(&result, "R", 1), 1000.0);
    assert!((scaled + 10.0).abs() < 1e-5, "{scaled}");

    let Response::MeasurementCurves(filtered) = call(
        &service,
        Request::MeasurementCurves(MeasurementCurvesParams {
            positions: Some(vec![1]),
            roles: Some(vec!["SW1".into()]),
        }),
    ) else {
        panic!()
    };
    assert_eq!(filtered.reference, result.reference);
    assert_eq!(filtered.curves, vec![sub_curve.clone()]);

    let sub_path = root.join("sub-only.secs");
    let mut sub_project = secs_project::Project::from_preset("2.1").unwrap();
    sub_project
        .config
        .speakers
        .retain(|speaker| speaker.role == "SW1");
    let mut sub_store = secs_project::MeasurementStore::new(&sub_path, sub_project);
    record_ir(&mut sub_store, "SW1", 4, sub_f32);
    sub_store.save().unwrap();
    let sub_service = Service::new(Deps::default());
    open(&sub_service, &sub_path);
    let Response::MeasurementCurves(sub_only) =
        call(&sub_service, Request::MeasurementCurves(Default::default()))
    else {
        panic!()
    };
    assert_eq!(
        sub_only.reference,
        Some(CurveReference {
            role: "SW1".into(),
            position: 4,
            band: CurveReferenceBand::Sub,
        })
    );
    let sub_curve = curve_at(&sub_only, "SW1", 4);
    let band: Vec<_> = sub_only
        .grid
        .iter()
        .zip(&sub_curve.values)
        .filter(|(frequency, _)| (40.0..=120.0).contains(*frequency))
        .map(|(_, value)| *value)
        .collect();
    assert!((secs_dsp::pairwise_sum(&band) / band.len() as f64).abs() < 1e-12);
    std::fs::remove_dir_all(root).unwrap();
}

fn pulse(gain_db: f64) -> Vec<f32> {
    let mut samples = vec![0.0; 16_384];
    samples[0] = 10.0_f64.powf(gain_db / 20.0) as f32;
    samples
}

/// A pulse through a low-pass, as a sub behind its own crossover measures.
fn lowpassed(frequency: f64, gain_db: f64) -> Vec<f32> {
    let lowpass =
        secs_dsp::iir::butter(4, &[frequency], secs_dsp::iir::BType::Lowpass, 48_000.0).unwrap();
    let impulse: Vec<_> = pulse(gain_db).into_iter().map(f64::from).collect();
    secs_dsp::iir::sosfilt(&lowpass, &impulse)
        .unwrap()
        .iter()
        .map(|&sample| sample as f32)
        .collect()
}

#[test]
fn a_sub_preview_is_levelled_in_its_own_band() {
    let root = root("sub-preview");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let mut project = secs_project::Project::from_preset("2.1").unwrap();
    project.config.set_sub_count(3);
    let mut store = secs_project::MeasurementStore::new(&path, project);
    record_ir(&mut store, "L", 1, pulse(0.0));
    record_ir(&mut store, "SW1", 1, lowpassed(120.0, 0.0));
    record_ir(&mut store, "SW2", 1, lowpassed(80.0, -20.0));
    record_ir(&mut store, "SW3", 1, lowpassed(250.0, 10.0));
    store.save().unwrap();
    let service = Service::new(Deps::default());
    open(&service, &path);

    // (role, the band its level comes from)
    for (role, lo, hi) in [
        ("L", 200.0, 2000.0),
        ("SW1", 40.0, 120.0),
        ("SW2", 40.0, 120.0),
        ("SW3", 40.0, 120.0),
    ] {
        let result = graph(&service, ResultTab::Spl, Some(role));
        let mean = |kind: &str| {
            let curve = result.curves.iter().find(|c| c.kind == kind).unwrap();
            let band: Vec<_> = result
                .grid
                .iter()
                .zip(&curve.values)
                .filter(|(hz, _)| (lo..=hi).contains(*hz))
                .map(|(_, value)| *value)
                .collect();
            secs_dsp::pairwise_sum(&band) / band.len() as f64
        };
        let (before, target) = (mean("before"), mean("target"));
        assert!(
            (before - target).abs() < 3.0,
            "{role}: {before} dB against the target's {target} dB"
        );
        let [bottom, top] = result.axes.value;
        assert!((bottom..=top).contains(&before), "{role}: {before} dB");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_measurement_axis_widens_to_loud_and_quiet_channels() {
    let root = root("measurement-axis");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    // (R's level against L, the sub's passband level, the axis)
    for (index, (r_db, sub_db, axis)) in [
        (0.0, 0.0, [-35.0, 20.0]),
        (-24.0, 19.0, [-35.0, 20.0]),
        (-43.0, 27.0, [-55.0, 30.0]),
        (-150.0, 80.0, [-90.0, 50.0]),
    ]
    .into_iter()
    .enumerate()
    {
        let path = root.join(format!("room{index}.secs"));
        let project = secs_project::Project::from_preset("2.1").unwrap();
        let mut store = secs_project::MeasurementStore::new(&path, project);
        record_ir(&mut store, "L", 1, pulse(0.0));
        record_ir(&mut store, "R", 1, pulse(r_db));
        record_ir(&mut store, "SW1", 1, lowpassed(120.0, sub_db));
        store.save().unwrap();
        let service = Service::new(Deps::default());
        open(&service, &path);
        let Response::MeasurementCurves(result) =
            call(&service, Request::MeasurementCurves(Default::default()))
        else {
            panic!()
        };
        assert_eq!(result.axes.value, axis, "R {r_db} dB, SW1 {sub_db} dB");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_measurement_listed_twice_is_drawn_once_td411() {
    let root = root("measurement-listed-twice");
    let path = root.join("room.secs");
    std::fs::create_dir_all(&root).unwrap();
    let mut store = secs_project::MeasurementStore::new(
        &path,
        secs_project::Project::from_preset("2.0").unwrap(),
    );
    for role in ["L", "R"] {
        record_ir(&mut store, role, 1, vec![1.0, 0.5, 0.25]);
    }
    let secs_project::PyJson::Array(entries) = &mut store.project_mut().measurements else {
        panic!("measurements are an array")
    };
    entries.push(entries[0].clone());
    store.save().unwrap();
    let service = Service::new(Deps::default());
    open(&service, &path);

    // The second request reads the curves the first one cached.
    for _ in 0..2 {
        let Response::MeasurementCurves(result) =
            call(&service, Request::MeasurementCurves(Default::default()))
        else {
            panic!()
        };
        let drawn = result
            .curves
            .iter()
            .map(|curve| (curve.position, curve.role.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(drawn, [(1, "L"), (1, "R")]);
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// The curves of a project with L and R at position 1, after R at position 2
/// is imported. With `drawn_before` the first position was drawn before the
/// import, and its files are gone by the time the curves are asked for again.
fn curves_after_an_import(drawn_before: bool) -> MeasurementCurvesResult {
    let root = root(&format!("measurement-added-{drawn_before}"));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let mut store = secs_project::MeasurementStore::new(
        &path,
        secs_project::Project::from_preset("2.0").unwrap(),
    );
    record_ir(&mut store, "L", 1, vec![1.0, 0.5, 0.25]);
    record_ir(&mut store, "R", 1, vec![0.5, -0.25, 0.125]);
    store.save().unwrap();
    let service = Service::new(Deps::default());
    open(&service, &path);
    if drawn_before {
        call(&service, Request::MeasurementCurves(Default::default()));
    }

    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../oracle/goldens/mdat/build_3_real_48000_bytes.bin")
        .to_string_lossy()
        .into_owned();
    let Response::MdatScan(scan) = call(
        &service,
        Request::MdatScan(MdatScanParams {
            path: source.clone(),
        }),
    ) else {
        panic!()
    };
    let measurement = scan.measurements.first().unwrap();
    let events = Arc::new(Events::default());
    let Envelope::Ok(response) = service.call(
        Request::MdatImport(MdatImportParams {
            path: source,
            assignments: vec![MdatAssignment {
                measurement: measurement.title.clone(),
                role: "R".into(),
                index: Some(measurement.index),
                position: Some(2),
            }],
            position: 2,
        }),
        events.clone(),
    ) else {
        panic!()
    };
    let Response::MdatImport(started) = *response else {
        panic!()
    };
    finished_result(events.wait(started.job, Duration::from_secs(30)));
    if drawn_before {
        for record in store.records() {
            for wav in record.ir.values() {
                std::fs::remove_file(root.join(wav)).unwrap();
            }
        }
    }

    let Response::MeasurementCurves(result) =
        call(&service, Request::MeasurementCurves(Default::default()))
    else {
        panic!()
    };
    std::fs::remove_dir_all(root).unwrap();
    result
}

#[test]
fn a_new_measurement_is_drawn_without_reading_the_drawn_ones_again_td156() {
    let result = curves_after_an_import(true);
    let drawn = result
        .curves
        .iter()
        .map(|curve| (curve.position, curve.role.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(drawn, [(1, "L"), (1, "R"), (2, "R")]);
    assert_eq!(result, curves_after_an_import(false));
}

#[test]
fn measurement_curves_use_the_corrected_ir() {
    let root = root("measurement-calibration");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let raw = {
        let mut values = vec![0.0_f32; 4096];
        values[0] = 1.0;
        values
    };
    let calibration_points = vec![
        secs_audio::CalibrationPoint {
            frequency: 20.0,
            gain_db: 0.0,
            phase_degrees: None,
        },
        secs_audio::CalibrationPoint {
            frequency: 1000.0,
            gain_db: 12.0,
            phase_degrees: None,
        },
        secs_audio::CalibrationPoint {
            frequency: 20_000.0,
            gain_db: 0.0,
            phase_degrees: None,
        },
    ];
    let source = secs_mdat::SourceInfo {
        cal: vec![(
            "meterCal".into(),
            secs_mdat::CalInfo {
                inverse_c_selected: false,
                source_name: "shaped.cal".into(),
                source_path: "shaped.cal".into(),
                freq: Some(
                    calibration_points
                        .iter()
                        .map(|point| point.frequency as f32)
                        .collect(),
                ),
                gain: Some(
                    calibration_points
                        .iter()
                        .map(|point| point.gain_db as f32)
                        .collect(),
                ),
                phase: None,
                boxed: vec![],
            },
        )],
        ..Default::default()
    };
    let mut store = secs_project::MeasurementStore::new(
        &path,
        secs_project::Project::from_preset("2.0").unwrap(),
    );
    store
        .record(
            secs_project::MeasurementResult {
                role: "L".into(),
                pos: 1,
                ir: raw.clone(),
                sample_rate: 48_000,
                t0_s: 0.0,
                spl_db: None,
                spl_offset_db: None,
                snr_db: None,
                uuid: None,
                source: None,
                source_info: Some(source),
            },
            None,
        )
        .unwrap();
    store.save().unwrap();

    let curve = secs_audio::MicCalibration::from_points(calibration_points).unwrap();
    let corrected = secs_audio::ResponseCorrection::new(Some(curve), vec![], false)
        .apply(&raw, 48_000)
        .unwrap();
    let expected = secs_engine::Design::magnitude_db(
        &corrected
            .iter()
            .map(|sample| f64::from(*sample))
            .collect::<Vec<_>>(),
        48_000.0,
    );

    let service = Service::new(Deps::default());
    open(&service, &path);
    let Response::MeasurementCurves(result) =
        call(&service, Request::MeasurementCurves(Default::default()))
    else {
        panic!()
    };
    assert_eq!(result.curves.len(), 1);
    assert_eq!(result.curves[0].role, "L");
    assert_eq!(result.curves[0].values, expected);
    assert!(
        result.curves[0]
            .values
            .iter()
            .zip(secs_engine::Design::magnitude_db(
                &raw.iter()
                    .map(|sample| f64::from(*sample))
                    .collect::<Vec<_>>(),
                48_000.0,
            ))
            .any(|(corrected, raw)| (corrected - raw).abs() > 1.0)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn result_curves_use_stored_then_run_extra_rc_bands() {
    use secs_types::calibration::RcBand;

    let root = root("rc-bands");
    let (path, mut run_settings) = case_project::write(&root, "room");
    let service = Service::new(Deps::default());
    open(&service, &path);

    let Response::CalibrationSettingsGet(mut stored) =
        call(&service, Request::CalibrationSettingsGet)
    else {
        panic!()
    };
    stored.rc_bands = vec![RcBand {
        lo_hz: 15_000.0,
        hi_hz: 20_000.0,
    }];
    call(
        &service,
        Request::CalibrationSettingsSet(CalibrationSettingsParams { settings: stored }),
    );
    assert_eq!(
        graph(&service, ResultTab::Spl, None).rc_bands_hz,
        [(15_000.0, 20_000.0)]
    );
    assert!(graph(&service, ResultTab::Xo, None).rc_bands_hz.is_empty());

    // A request carries its own settings past the edit checks: the run keeps
    // only the bands the engine uses (ADR 0024).
    run_settings.rc_bands = vec![
        RcBand {
            lo_hz: 10_000.0,
            hi_hz: 12_000.0,
        },
        RcBand {
            lo_hz: 5.0,
            hi_hz: 30.0,
        },
        RcBand {
            lo_hz: 1_000.0,
            hi_hz: 2_000.0,
        },
        RcBand {
            lo_hz: 3_000.0,
            hi_hz: 2_500.0,
        },
    ];
    let events = Arc::new(Events::default());
    let Envelope::Ok(response) = service.call(
        Request::Calibrate(CalibrateParams {
            settings: Some(run_settings),
            ..Default::default()
        }),
        events.clone(),
    ) else {
        panic!()
    };
    let Response::Calibrate(started) = *response else {
        panic!()
    };
    finished_result(events.wait(started.job, Duration::from_secs(300)));
    for tab in [ResultTab::Spl, ResultTab::Gd] {
        assert_eq!(
            graph(&service, tab, None).rc_bands_hz,
            [(1_000.0, 2_000.0), (10_000.0, 12_000.0)]
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn result_lines_summary_and_lines_come_from_one_lock_td213() {
    let root = root("result-lines-one-lock");
    let (path, _) = case_project::write(&root, "room_dba");
    let armed = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let service_slot = Arc::new(Mutex::new(Weak::<Service>::new()));
    let fallback = Deps::default().acceleration;
    let deps = Deps {
        acceleration: Arc::new({
            let armed = armed.clone();
            let calls = calls.clone();
            let service_slot = service_slot.clone();
            move |preference| {
                if armed.load(Ordering::SeqCst) && calls.fetch_add(1, Ordering::SeqCst) == 1 {
                    let service = service_slot.lock().unwrap().upgrade().unwrap();
                    let response = service.call(
                        Request::PositionClear(PositionClearParams { position: 1 }),
                        Arc::new(NoEvents),
                    );
                    assert!(matches!(response, Envelope::Ok(_)), "{response:?}");
                }
                fallback(preference)
            }
        }),
        ..Deps::default()
    };
    let service = Arc::new(Service::new(deps));
    *service_slot.lock().unwrap() = Arc::downgrade(&service);
    open(&service, &path);
    calibrate(&service, false);

    calls.store(0, Ordering::SeqCst);
    armed.store(true, Ordering::SeqCst);
    let Response::ResultLines(lines) = call(&service, Request::ResultLines) else {
        panic!()
    };
    armed.store(false, Ordering::SeqCst);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!lines.stale);

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn result_curves_lines_take_values_and_staleness() {
    let name = "room_dba";
    let root = root("results");
    let (path, _) = case_project::write(&root, name);
    let service = Service::new(Deps::default());
    open(&service, &path);
    let events = Arc::new(Events::default());
    let Envelope::Ok(response) =
        service.call(Request::Calibrate(Default::default()), events.clone())
    else {
        panic!()
    };
    let Response::Calibrate(started) = *response else {
        panic!()
    };
    finished_result(events.wait(started.job, Duration::from_secs(300)));
    let fx = Fixture::load("service_curves", name);
    let out = fx.outputs();
    for tab in [ResultTab::Spl, ResultTab::Gd, ResultTab::Xo, ResultTab::Ba] {
        let result = graph(&service, tab, Some("L"));
        assert!(!result.stale);
        assert!(!result.curves.is_empty());
        assert!(
            result
                .curves
                .iter()
                .all(|c| c.values.len() == result.grid.len())
        );
        assert!(result.axes.value[0] < result.axes.value[1]);
    }
    let spl = graph(&service, ResultTab::Spl, Some("L"));
    let expected = out["spl"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["role"] == "L")
        .unwrap();
    compare(
        "room_dba/spl/before",
        &spl.curves[0].values,
        &fx.f64s(&expected["before"]),
        1e-8,
    );
    // Production fitting has its own ADR 0004 end-to-end statistical gate.
    // The fixed-design display transformation is checked separately below.
    assert!(spl.curves[1].values.iter().all(|v| v.is_finite()));
    let Response::ResultLines(lines) = call(&service, Request::ResultLines) else {
        panic!()
    };
    let ba = lines.ba.as_ref().unwrap();
    assert_eq!(ba.rows.len(), 4);
    for row in &ba.rows {
        let value = out["ba"]["values"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["role"] == row.role)
            .unwrap();
        let cache: serde_json::Value = serde_json::from_slice(
            &std::fs::read(path.with_extension("irs").join("secs_run_cache.json")).unwrap(),
        )
        .unwrap();
        let chain: secs_types::chain::SignalChain =
            serde_json::from_value(cache["results"]["calibration_chain"].clone()).unwrap();
        let source = chain.subs.iter().find(|sub| sub.role == row.role).unwrap();
        assert_eq!(row.gain_db, source.gain_db);
        assert_eq!(row.delay_ms, source.delay_ms);
        assert_eq!(row.polarity as i64, value["polarity"].as_i64().unwrap());
        assert_eq!(row.mode, value["mode"].as_str().unwrap());
    }
    let Response::SubTakeValues(settings) = call(&service, Request::SubTakeValues) else {
        panic!()
    };
    for row in &ba.rows {
        let entry = &settings
            .subs_manual
            .iter()
            .find(|(r, _)| r == &row.role)
            .unwrap()
            .1;
        assert_eq!(entry.gain_db, row.gain_db);
        assert_eq!(entry.delay_ms, row.delay_ms);
        assert_eq!(entry.allpass, row.allpass);
    }
    call(
        &service,
        Request::PositionClear(PositionClearParams { position: 1 }),
    );
    let stale = graph(&service, ResultTab::Spl, Some("L"));
    assert!(stale.stale);
    assert_eq!(stale.curves, spl.curves);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn curve_requests_validate_and_require_project() {
    let service = Service::new(Deps::default());
    for request in [
        Request::ResultLines,
        Request::SubTakeValues,
        Request::MeasurementCurves(Default::default()),
    ] {
        assert!(matches!(
            service.call(request, Arc::new(NoEvents)),
            Envelope::Err(IpcError {
                code: ErrorCode::ProjectNotOpen,
                ..
            })
        ));
    }
    assert_eq!(
        secs_engine::Design::magnitude_db(&[], 48000.0),
        vec![0.0; 280]
    );
}

fn calibrate(service: &Service, subs_only: bool) {
    let events = Arc::new(Events::default());
    let Envelope::Ok(response) = service.call(
        Request::Calibrate(CalibrateParams {
            subs_only,
            ..Default::default()
        }),
        events.clone(),
    ) else {
        panic!("calibration must start")
    };
    let Response::Calibrate(started) = *response else {
        panic!()
    };
    finished_result(events.wait(started.job, Duration::from_secs(300)));
}

fn ba_lines(service: &Service) -> SubResultLines {
    let Response::ResultLines(lines) = call(service, Request::ResultLines) else {
        panic!()
    };
    lines.ba.expect("room_dba has subs")
}

#[test]
fn subs_only_run_returns_ba_lines_without_full_calibration() {
    let root = root("subs-only-lines");
    let (path, _) = case_project::write(&root, "room_dba");
    let service = Service::new(Deps::default());
    open(&service, &path);

    calibrate(&service, true);
    let Response::ResultLines(lines) = call(&service, Request::ResultLines) else {
        panic!()
    };
    assert!(lines.channels.is_empty());
    let ba = lines
        .ba
        .expect("subs-only calibration must provide BA lines");
    assert!(ba.subs_only);
    assert!(!ba.rows.is_empty());

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn subs_only_run_feeds_the_ba_tab_until_the_next_full_run() {
    // Upstream [서브만 계산]: the BA tab draws `sub_run or run`, the other
    // tabs keep the full result, and a full run drops the subs-only one
    // (`step_calibration.py:1868-1876`, `:2320`).
    let root = root("subs-only");
    let (path, _) = case_project::write(&root, "room_dba");
    let service = Service::new(Deps::default());
    open(&service, &path);

    calibrate(&service, false);
    let spl_full = graph(&service, ResultTab::Spl, Some("L"));
    assert!(!graph(&service, ResultTab::Ba, None).subs_only);
    assert!(!ba_lines(&service).subs_only);

    calibrate(&service, true);
    let ba = graph(&service, ResultTab::Ba, None);
    assert!(ba.subs_only && !ba.stale && !ba.curves.is_empty());
    let first = ba_lines(&service);
    assert!(first.subs_only && !first.rows.is_empty());
    // The other tabs still show the full run.
    let spl = graph(&service, ResultTab::Spl, Some("L"));
    assert!(!spl.subs_only);
    assert_eq!(spl.curves, spl_full.curves);

    // The same inputs give the same subs-only design.
    calibrate(&service, true);
    assert_eq!(ba_lines(&service).rows, first.rows);

    calibrate(&service, false);
    assert!(!graph(&service, ResultTab::Ba, None).subs_only);
    assert!(!ba_lines(&service).subs_only);
    std::fs::remove_dir_all(root).ok();
}

/// One measurement titled L, as REW saves it twice: the same row and time
/// origin, other samples.
fn mdat_with_second_arrival(delay: usize) -> Vec<u8> {
    let mut samples = vec![0.0; 4096];
    samples[100] = 1.0;
    samples[100 + delay] = 0.5;
    secs_mdat::build(
        &[secs_mdat::MeasurementInput {
            title: "L".into(),
            notes: String::new(),
            sample_rate_hz: 48_000,
            samples,
            start_time_s: -0.002,
            spl_offset_db: None,
            source_info: None,
            computed: false,
        }],
        secs_mdat::TEMPLATE,
        None,
        0,
        &mut || 1,
        &secs_compute::Context::serial(),
    )
    .unwrap()
}

#[test]
fn a_reimported_mdat_row_is_drawn_from_its_new_samples() {
    let root = root("measurement-reimport");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let source = root.join("rew.mdat");
    std::fs::write(
        &path,
        secs_project::Project::from_preset("2.1")
            .unwrap()
            .save_text(),
    )
    .unwrap();
    let service = Service::new(Deps::default());
    open(&service, &path);
    let import = |bytes: &[u8]| {
        std::fs::write(&source, bytes).unwrap();
        let path = source.to_string_lossy().into_owned();
        let Response::MdatScan(scan) = call(
            &service,
            Request::MdatScan(MdatScanParams { path: path.clone() }),
        ) else {
            panic!()
        };
        let events = Arc::new(Events::default());
        let Envelope::Ok(response) = service.call(
            Request::MdatImport(MdatImportParams {
                path,
                assignments: scan.suggestions,
                position: 1,
            }),
            events.clone(),
        ) else {
            panic!("the import must start")
        };
        let Response::MdatImport(started) = *response else {
            panic!()
        };
        finished_result(events.wait(started.job, Duration::from_secs(60)));
        let Response::MeasurementCurves(result) =
            call(&service, Request::MeasurementCurves(Default::default()))
        else {
            panic!()
        };
        let uuid = secs_project::MeasurementStore::open(root.join("room.secs"))
            .unwrap()
            .entry_for(1)
            .unwrap()
            .uuid["L"]
            .clone();
        (curve_at(&result, "L", 1).values.clone(), uuid)
    };

    let first = import(&mdat_with_second_arrival(48));
    // The same measurement again changes neither the graph nor the identity
    // that decides whether a correction is out of date (D37).
    assert_eq!(import(&mdat_with_second_arrival(48)), first);
    let second = import(&mdat_with_second_arrival(96));
    assert_eq!(
        (second.0 != first.0, second.1 != first.1),
        (true, true),
        "the graph is drawn anew, and results of the first measurement go stale"
    );
    std::fs::remove_dir_all(root).unwrap();
}
