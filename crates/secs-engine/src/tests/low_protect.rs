use std::sync::Arc;

use secs_compute::Context;
use secs_dsp::{
    fft,
    iir::{BType, butter, sosfilt},
    response,
};
use secs_types::{
    calibration::{CalibrationSettings, LowLimit, Mode, SubEntry},
    chain::BandType,
    target::TargetCurve,
};

use crate::{
    C, DesignRequest, EngineConfig, Measurement, MeasurementSet, Note, Samples, Tuning,
    calibration::{ProjectView, engine_inputs},
    grid::{BINS, N_FFT, SR, SR_F, design_freqs},
    low_protect,
    rc::{self, RcInput},
    setup::Setup,
};

fn ir(hp: f64) -> Measurement {
    let mut samples = vec![0.0; N_FFT];
    samples[0] = 1.0;
    if hp > 0.0 {
        samples = sosfilt(&butter(4, &[hp], BType::Highpass, SR_F).unwrap(), &samples).unwrap();
    }
    Measurement {
        samples: Samples::F64(samples.into()),
        sample_rate: SR,
        t0: 0.0,
    }
}

fn spectrum(hp: f64) -> Arc<[C]> {
    let m = ir(hp);
    // The synthetic measurement is transformed, not an analytic magnitude stub.
    let Samples::F64(samples) = m.samples else {
        unreachable!()
    };
    fft::rfft(&samples).into()
}

fn inputs(
    main_hp: f64,
    sub_hp: Option<f64>,
    settings: &CalibrationSettings,
) -> (MeasurementSet, EngineConfig) {
    sub_inputs(main_hp, sub_hp, None, settings)
}

fn sub_inputs(
    main_hp: f64,
    sub_hp: Option<f64>,
    second: Option<f64>,
    settings: &CalibrationSettings,
) -> (MeasurementSet, EngineConfig) {
    let mut roles = vec![("L".into(), ir(main_hp))];
    let mut groups = vec![("front".into(), vec!["L".into()])];
    if let Some(hp) = sub_hp {
        roles.push(("SW1".into(), ir(hp)));
        let mut subs = vec!["SW1".into()];
        if let Some(hp) = second {
            roles.push(("SW2".into(), ir(hp)));
            subs.push("SW2".into());
        }
        groups.push(("sub".into(), subs));
    }
    let set = MeasurementSet {
        positions: vec![(1, roles)],
    };
    let config = engine_inputs(
        &ProjectView {
            groups: &groups,
            project_xo: &[("front".into(), 80.0)],
            target: &TargetCurve::new(vec![(10.0, 0.0), (20000.0, 0.0)]),
            inverted: &[],
        },
        &set,
        settings,
    )
    .unwrap()
    .config;
    (set, config)
}

fn max_below(h: &[C], hz: f64) -> f64 {
    design_freqs()
        .iter()
        .zip(h)
        .filter(|(f, _)| **f >= 10.0 && **f < hz)
        .map(|(_, &h)| 20.0 * response::magnitude(h).max(1e-30).log10())
        .fold(f64::NEG_INFINITY, f64::max)
}

#[test]
fn low_protect_rolloff_uses_weighted_power_and_filtered_passband() {
    let h = spectrum(30.0);
    let hz = low_protect::rolloff(&[(1, h.clone())], 1, Some((0.0, 0.0))).unwrap();
    // A fourth-order Butterworth has |H|²=1/(1+(fc/f)^8).
    // At -10 dB: f=30/9^(1/8)=22.795070570 Hz. Smoothing and the
    // finite reference band shift this by less than 1 Hz.
    let expected = 30.0 / 9.0_f64.powf(1.0 / 8.0);
    eprintln!("30 Hz BW24: rolloff={hz:.9}, expected={expected:.9}, tolerance=1 Hz");
    assert!((hz - expected).abs() < 1.0);
    assert!(low_protect::rolloff(&[(1, spectrum(0.0))], 1, Some((0.0, 0.0))).is_none());
    let anti: Arc<[C]> = h.iter().map(|v| -*v).collect();
    assert_eq!(
        low_protect::rolloff(&[(1, h.clone()), (2, anti)], 1, Some((0.0, 0.0))),
        Some(hz)
    );
    let flat = spectrum(0.0);
    let weighted = low_protect::rolloff(&[(1, h.clone()), (2, flat.clone())], 1, None);
    let repeated = low_protect::rolloff(
        &[
            (1, h.clone()),
            (2, h.clone()),
            (3, h.clone()),
            (4, h.clone()),
            (5, h),
            (6, flat),
        ],
        99,
        None,
    );
    assert_eq!(weighted, repeated);
    // A high user corner needs the passband maximum, not the 40–80 Hz median.
    let hz = low_protect::rolloff(&[(1, spectrum(100.0))], 1, Some((100.0, 0.0))).unwrap();
    assert!(hz > 65.0 && hz < 85.0, "{hz}");
}

#[test]
fn low_protect_rejects_recovered_room_dips() {
    for hp in [0.0, 36.0] {
        let response: Arc<[C]> = spectrum(hp)
            .iter()
            .zip(design_freqs())
            .map(|(&h, f)| {
                if (38.0..=53.0).contains(f) {
                    h * 0.01
                } else {
                    h
                }
            })
            .collect();
        let knee = low_protect::rolloff(&[(1, response)], 1, None);
        if hp == 0.0 {
            assert_eq!(knee, None);
        } else {
            assert!((knee.unwrap() - 27.0).abs() < 1.0, "{knee:?}");
        }
    }
    // A sub-20 Hz passband peak with a low LP corner must not interpolate
    // backwards below the 20 Hz measurement floor.
    let sub20: Arc<[C]> = design_freqs()
        .iter()
        .map(|&f| C::new(if f < 17.0 { 1.0 } else { 0.01 }, 0.0))
        .collect();
    assert_eq!(
        low_protect::rolloff(&[(1, sub20)], 1, Some((0.0, 10.0))),
        None
    );
}

#[test]
fn low_protect_keeps_rolloff_when_low_frequency_rebounds() {
    // A real rolloff followed by a low-frequency noise/room-gain rebound more
    // than half an octave below the crossing must not be cancelled as a room dip.
    let main_rebound: Arc<[C]> = spectrum(70.0)
        .iter()
        .zip(design_freqs())
        .map(|(&h, &f)| {
            if (20.0..=28.0).contains(&f) {
                C::new(1.0, 0.0)
            } else {
                h
            }
        })
        .collect();
    let main_knee = low_protect::rolloff(&[(1, main_rebound)], 1, None).unwrap();
    let expected_main = 70.0 / 9.0_f64.powf(1.0 / 8.0);
    assert!(
        (main_knee - expected_main).abs() < 1.5,
        "main knee={main_knee}, expected~={expected_main}"
    );

    let sub_rebound: Arc<[C]> = spectrum(55.0)
        .iter()
        .zip(design_freqs())
        .map(|(&h, &f)| {
            if (18.0..=22.0).contains(&f) {
                C::new(0.5, 0.0)
            } else {
                h
            }
        })
        .collect();
    let sub_knee = low_protect::rolloff(&[(1, sub_rebound)], 1, Some((0.0, 0.0))).unwrap();
    assert!(
        (33.0..=42.0).contains(&sub_knee),
        "sub knee={sub_knee} should keep the ~37 Hz rolloff despite 18-22 Hz rebound"
    );
}

#[test]
fn low_protect_realized_guard_reduces_boosts_and_cuts_fixed_leakage() {
    let unity = vec![C::new(1.0, 0.0); BINS];
    let mut peq = vec![(30.0, 1.0, 6.0)];
    let before = max_below(&response::peq_response(design_freqs(), &peq), 25.0);
    assert!(before > 5.0);
    let outcome = low_protect::limit(&mut peq, &unity, 25.0, Default::default());
    assert_eq!(
        outcome,
        low_protect::LimitOutcome {
            reduced: [0].into(),
            cuts: 0
        }
    );
    let maximum = max_below(&response::peq_response(design_freqs(), &peq), 25.0);
    eprintln!("leaking boost: before={before:.9}, after={maximum:.9}, {outcome:?}");
    assert!(maximum <= 0.5 && maximum > 0.499999, "{maximum}");
    assert!(peq[0].2 > 0.0 && peq[0].2 < 6.0);

    let original = vec![(30.0, 1.0, 6.0), (200.0, 1.0, 2.0), (18.0, 1.0, -1.0)];
    // Fixed low-frequency leakage cannot be removed by lowering fitted boosts.
    // Unlike constant gain, this response has unity DC and can be cut by PEQ.
    let fixed = response::peq_response(design_freqs(), &[(22.0, 1.4, 6.0)]);
    let combined = |peq: &[_]| {
        response::peq_response(design_freqs(), peq)
            .iter()
            .zip(&fixed)
            .map(|(a, b)| a * b)
            .collect::<Vec<_>>()
    };
    let before = max_below(&combined(&original), 25.0);
    let mut guarded = original.clone();
    let outcome = low_protect::limit(&mut guarded, &fixed, 25.0, Default::default());
    let maximum = max_below(&combined(&guarded), 25.0);
    let limited = low_protect::limited(&guarded, &fixed, 25.0);
    eprintln!(
        "fixed leakage: before={before:.9}, after={maximum:.9}, limited={limited}, {outcome:?}"
    );
    assert!(outcome.cuts > 0 && outcome.cuts <= 4);
    assert!(guarded[original.len()..].iter().all(|band| band.0 >= 10.0));
    assert!(limited);
    assert!(maximum <= 0.5);
    assert_eq!(guarded[2], original[2]);
    assert_ne!(guarded, original);
}

#[test]
fn low_protect_keeps_boosts_that_do_not_leak() {
    let mut peq = vec![(22.0, 1.7, 5.2), (60.0, 10.0, 6.0)];
    let original = peq.clone();
    let rolloff = 21.0;
    let leakage = max_below(&response::peq_response(design_freqs(), &peq[1..]), rolloff);
    assert!(leakage < 0.05, "{leakage}");
    let outcome = low_protect::limit(
        &mut peq,
        &vec![C::new(1.0, 0.0); BINS],
        rolloff,
        Default::default(),
    );
    let maximum = max_below(&response::peq_response(design_freqs(), &peq), rolloff);
    eprintln!(
        "targeted reduction: before={original:?}, after={peq:?}, 60 Hz leakage={leakage:.9}, max={maximum:.9}, {outcome:?}"
    );
    assert_eq!(
        outcome,
        low_protect::LimitOutcome {
            reduced: [0].into(),
            cuts: 0
        }
    );
    assert!(peq[0].2 < original[0].2);
    assert_eq!(peq[1].0.to_bits(), original[1].0.to_bits());
    assert_eq!(peq[1].1.to_bits(), original[1].1.to_bits());
    assert_eq!(peq[1].2.to_bits(), original[1].2.to_bits());
    assert!(maximum <= 0.5);
}

#[test]
fn low_protect_dc_does_not_stop_leaking_boost_reduction() {
    let mut fixed = vec![C::new(1.0, 0.0); BINS];
    fixed[0] = C::new(10.0, 0.0);
    let mut peq = vec![(30.0, 1.0, 6.0)];
    let outcome = low_protect::limit(&mut peq, &fixed, 25.0, Default::default());
    assert_eq!(outcome.reduced.len(), 1);
    assert_eq!(outcome.cuts, 0);
    assert!(low_protect::limited(&peq, &fixed, 25.0));
    assert!(peq[0].2 > 0.0 && peq[0].2 < 6.0);
    // The FIR owns DC correction; a PEQ check must not stop on unchangeable DC.
    assert_eq!(fixed[0], C::new(10.0, 0.0));
}

#[test]
fn low_protect_rc_realized_response_in_peq_and_fir_modes() {
    for mode in [Mode::Zero, Mode::Mixed, Mode::Linear, Mode::Ultra] {
        let settings = CalibrationSettings {
            low_limit: LowLimit::Auto,
            mode,
            rc_hi: Some(500.0),
            ..Default::default()
        };
        let (_, mut config) = inputs(40.0, None, &settings);
        config.peq_bands = Some(2);
        let setup = Setup::new(&config);
        let tuning = Tuning {
            gd_cuts: false,
            ..Default::default()
        };
        let comb = [(1, spectrum(40.0))];
        let input = RcInput {
            bus_rolloff_hz: None,
            role: "L",
            comb: &comb,
            main_position: 1,
            level_db: 0.0,
            setup: &setup,
            config: &config,
            tuning: &tuning,
            positions: &[1],
        };
        let out = rc::channel(
            &input,
            &mut crate::fit::fit_peq,
            &secs_compute::Context::serial(),
        )
        .unwrap();
        let (hz, limited) = out
            .out
            .notes
            .iter()
            .find_map(|n| match n {
                Note::LowProtect {
                    rolloff_hz: Some(hz),
                    hp_hz,
                    limited,
                    ..
                } => {
                    assert_eq!(*hp_hz, None);
                    Some((*hz, *limited))
                }
                _ => None,
            })
            .unwrap();
        eprintln!(
            "main 40 Hz mode={mode:?}, rolloff={hz:.9}, max={:.9}, limited={limited}",
            max_below(&out.response, hz)
        );
        assert!((hz - 40.0 / 9.0_f64.powf(1.0 / 8.0)).abs() < 1.0);
        assert!(
            out.out
                .design_db
                .iter()
                .zip(design_freqs())
                .filter(|(_, f)| **f < hz)
                .all(|(db, _)| *db <= 0.0)
        );
        assert!(limited);
        assert!(20.0 * out.out.fir.iter().sum::<f64>().abs().max(1e-30).log10() <= 0.5 + 1e-10);
        assert!(max_below(&out.response, hz) <= 0.5 + 1e-10);
        assert!(
            out.out
                .peq
                .iter()
                .filter(|(f, _, _)| *f < hz)
                .all(|(_, _, g)| *g <= 0.0)
        );
    }
}

#[test]
fn low_protect_sub_export_bus_bundle_and_user_highpass() {
    for (user_hp, bundle) in [(false, false), (true, false), (false, true)] {
        let mut settings = CalibrationSettings {
            mode: Mode::Zero,
            low_limit: LowLimit::Auto,
            xo_peq_on: false,
            ..Default::default()
        };
        if user_hp || bundle {
            settings.subs_manual.push((
                "SW1".into(),
                SubEntry {
                    hp_hz: if user_hp { 30.0 } else { 0.0 },
                    hp_type: "LR24".into(),
                    mode: if bundle { "bundle" } else { "auto" }.into(),
                    bundle: "A".into(),
                    ..Default::default()
                },
            ));
        }
        if bundle {
            settings.bundle_layouts.push((
                "A".into(),
                secs_types::calibration::BundleLayoutEntry {
                    kind: "multi".into(),
                    rear_trim_ms: 0.0,
                },
            ));
        }
        let (set, config) = inputs(0.0, Some(if user_hp { 0.0 } else { 30.0 }), &settings);
        let tuning = Tuning {
            gd_cuts: false,
            ..Default::default()
        };
        // The leakage regression is injected at every fit. This verifies that
        // bus and bundle fit callers enforce the actual returned response.
        let fits = |stage: crate::FitStage<'_>| -> Box<crate::fit::Fitter<'_>> {
            let ba = matches!(stage, crate::FitStage::Ba);
            Box::new(move |request| {
                if ba {
                    assert!(request.lo > 20.0);
                }
                vec![(30.0, 1.0, 6.0)]
            })
        };
        let design = crate::design(
            &DesignRequest {
                measurements: &set,
                config: &config,
                tuning: &tuning,
                subs_only: false,
                adapter_notes: &[],
            },
            &Context::serial(),
            &fits,
        )
        .unwrap();
        let sub = &design.chain.subs[0];
        let hz = design
            .notes
            .iter()
            .find_map(|n| match n {
                Note::LowProtect {
                    role,
                    rolloff_hz: Some(hz),
                    hp_hz: Some(hp),
                    ..
                } if role == "SW1" => {
                    assert_eq!(*hp, sub.hp_hz);
                    Some(*hz)
                }
                _ => None,
            })
            .unwrap();
        eprintln!(
            "sub user_hp={user_hp} bundle={bundle}: rolloff={hz:.9}, hp={:.9}",
            sub.hp_hz
        );
        if user_hp {
            assert_eq!(sub.hp_hz, 30.0);
        } else {
            assert_eq!(sub.hp_hz, hz / 2.0_f64.sqrt());
        }
        assert_eq!(sub.hp_type, BandType::Lr24);
        // BW2 squared is the existing LR24 export representation.
        let hp = response::band_filter(&[sub.hp_hz], sub.hp_hz, "HP", sub.hp_type.name()).unwrap();
        assert!((20.0 * response::magnitude(hp[0]).log10() + 6.020599913).abs() < 1e-8);
        // The bus sees the bundle PEQ and the automatic HP exactly once.
        let used = design.spectra.used.get(1, "SW1").unwrap();
        let bus_rolloff = low_protect::rolloff(&[(1, used.clone())], 1, Some((0.0, 0.0))).unwrap();
        if !user_hp {
            let raw = design.spectra.raw.get(1, "SW1").unwrap();
            let peq_response = response::peq_response(design_freqs(), &sub.peq);
            let hp = response::lr4(design_freqs(), sub.hp_hz, "HP");
            for (((&raw, &used), p), h) in raw.iter().zip(used.iter()).zip(peq_response).zip(hp) {
                assert!((raw * p * h - used).norm() < 1e-10);
            }
        }
        check_scores(&design);
        if bundle {
            assert!(!sub.peq.is_empty());
        }
        for main in &design.mains {
            if let Some((rolloff, limited)) = design.notes.iter().find_map(|note| match note {
                Note::LowProtect {
                    role,
                    rolloff_hz: Some(hz),
                    limited,
                    ..
                } if role == &main.role => Some((*hz, *limited)),
                _ => None,
            }) {
                assert!(limited);
                assert!(max_below(&main.response, rolloff) <= 0.5 + 1e-9);
            }
        }
        let baseline = if user_hp {
            let raw: Arc<[C]> = response::lr4(design_freqs(), 30.0, "HP").into();
            low_protect::rolloff(&[(1, raw)], 1, Some((0.0, 0.0))).unwrap()
        } else {
            low_protect::rolloff(&[(1, spectrum(30.0))], 1, Some((0.0, 0.0))).unwrap()
        };
        if let Some(bus) = &design.subs.as_ref().unwrap().bus_response {
            assert!(max_below(bus, bus_rolloff) <= 0.5 + 1e-9);
        }
        assert!(
            max_below(&response::peq_response(design_freqs(), &sub.peq), baseline) <= 0.5 + 1e-9
        );
    }
}

#[test]
fn fixed_guard_bounds_bundle_and_bus_without_highpass() {
    let settings = CalibrationSettings {
        mode: Mode::Linear,
        low_limit: LowLimit::Manual { hz: 40.0 },
        xo_peq_on: false,
        subs_manual: vec![(
            "SW1".into(),
            SubEntry {
                mode: "bundle".into(),
                bundle: "A".into(),
                ..Default::default()
            },
        )],
        bundle_layouts: vec![(
            "A".into(),
            secs_types::calibration::BundleLayoutEntry {
                kind: "multi".into(),
                rear_trim_ms: 0.0,
            },
        )],
        ..Default::default()
    };
    let (set, config) = inputs(0.0, Some(30.0), &settings);
    let design = crate::design(
        &DesignRequest {
            measurements: &set,
            config: &config,
            tuning: &Tuning::default(),
            subs_only: false,
            adapter_notes: &[],
        },
        &Context::serial(),
        &|stage| {
            let ba = matches!(stage, crate::FitStage::Ba);
            Box::new(move |request| {
                if ba {
                    assert_eq!(request.lo, 40.0);
                }
                vec![(45.0, 1.0, 6.0)]
            })
        },
    )
    .unwrap();
    let sub = &design.chain.subs[0];
    assert_eq!(sub.hp_hz, 0.0);
    for peq in [&sub.peq, &design.chain.sub_bus_peq] {
        assert!(!peq.is_empty());
        assert!(max_below(&response::peq_response(design_freqs(), peq), 40.0) <= 0.5);
    }
    assert!(design.notes.iter().any(|note| matches!(note, Note::LowProtect {role,rolloff_hz:Some(40.0),hp_hz:None,limited:true,..} if role=="SW1")));
}

#[test]
fn a_manual_limit_keeps_a_boost_below_it_that_does_not_leak() {
    // audit #266 TD-286: the target steps up at a manual limit, so the fitter
    // puts boosts just below it against cuts beside them. The pair does not
    // leak; without its boosts it is a hole.
    let pair = [(98.0, 4.0, 6.0), (95.0, 4.0, -7.0)];
    assert!(max_below(&response::peq_response(design_freqs(), &pair), 100.0) <= 0.5);
    let comb = [(1, spectrum(0.0))];
    for (mode, low_limit, kept) in [
        (Mode::Zero, LowLimit::Manual { hz: 100.0 }, true),
        (Mode::Mixed, LowLimit::Manual { hz: 100.0 }, true),
        (Mode::Zero, LowLimit::Auto, false),
        (Mode::Mixed, LowLimit::Auto, false),
    ] {
        let settings = CalibrationSettings {
            mode,
            low_limit,
            rc_hi: Some(500.0),
            ..Default::default()
        };
        let (_, config) = inputs(0.0, None, &settings);
        let out = rc::correction(
            &RcInput {
                bus_rolloff_hz: Some(100.0),
                role: "L",
                comb: &comb,
                main_position: 1,
                level_db: 0.0,
                setup: &Setup::new(&config),
                config: &config,
                tuning: &Tuning::default(),
                positions: &[1],
            },
            config.phase_frac,
            &mut |request| {
                // The PEQ-only mode fits its upper half apart.
                if request.lo < 400.0 {
                    pair.to_vec()
                } else {
                    vec![]
                }
            },
        );
        assert_eq!(out.peq[0].2 == 6.0, kept, "{mode:?} {low_limit:?}");
        assert_eq!(out.peq[1], pair[1], "{mode:?} {low_limit:?}");
    }
}

#[test]
fn a_manual_limit_cuts_no_hole_at_its_edge() {
    // audit #266 TD-286: `room` has a dip just above these limits. The guard
    // may only take boost away, so a main falls below 0 dB hardly further than
    // with the correction range alone, where the crossover PEQ is unbounded.
    // Before, L fell by 25.9 dB at 147 Hz and R by 43.7 dB at 175 Hz (Mixed),
    // and C by 51.5 dB at 24 Hz (Zero). They fall by up to 3.5 and 8.3 dB now;
    // the bounds leave room for another platform's math.
    let case = super::cases::load(&crate::tests::Oracle, "room");
    let base: CalibrationSettings = serde_json::from_value(case.settings.clone()).unwrap();
    let view = ProjectView {
        groups: &case.config.groups,
        project_xo: &case.config.xo,
        target: &case.config.target,
        inverted: &[],
    };
    let mut failures = Vec::new();
    for (mode, hz, bound) in [
        (Mode::Mixed, 150.0, 6.0),
        (Mode::Mixed, 60.0, 6.0),
        (Mode::Zero, 25.0, 12.0),
    ] {
        let settings = CalibrationSettings {
            mode,
            low_limit: LowLimit::Manual { hz },
            rc_hi: Some(2000.0),
            ..base.clone()
        };
        let run = |guard: bool| {
            let mut inputs = engine_inputs(&view, &case.measurements, &settings).unwrap();
            if !guard {
                inputs.config.low_guard = crate::input::LowGuard::Off;
            }
            let ctx = Context::serial();
            crate::design(
                &DesignRequest {
                    measurements: &inputs.measurements,
                    config: &inputs.config,
                    tuning: &case.tuning,
                    subs_only: false,
                    adapter_notes: &[],
                },
                &ctx,
                &*crate::design::production_fitters(&ctx),
            )
            .unwrap()
        };
        let (edge, guarded) = (run(false), run(true));
        for (edge, guarded) in edge.mains.iter().zip(&guarded.mains) {
            assert!(max_below(&guarded.response, hz) <= 0.5 + 1e-10);
            let db = |h: C| 20.0 * response::magnitude(h).max(1e-30).log10();
            let (at, deeper) = design_freqs()
                .iter()
                .zip(edge.response.iter().zip(guarded.response.iter()))
                .filter(|(f, _)| (20.0..=4.0 * hz).contains(*f))
                .map(|(&f, (&edge, &guarded))| (f, db(edge).min(0.0) - db(guarded)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            let line = format!(
                "{mode:?} {hz} Hz {}: {deeper:.2} dB deeper at {at:.1} Hz",
                guarded.role
            );
            eprintln!("{line}");
            if deeper > bound {
                failures.push(line);
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn low_limit_bounds_the_crossover_peq_of_the_mains() {
    // audit #266 TD-286. L is a BW4 high-pass at 100 Hz: -10 dB at
    // 100 / 9^(1/8) Hz. The sub is flat, so the main RC, which corrects the
    // sum of the two, has no roll-off of its own under the automatic limit.
    let knee = 100.0 / 9.0_f64.powf(1.0 / 8.0);
    let (leak, cut) = ((90.0, 0.7, 6.0), (50.0, 4.0, -8.0));
    let run = |low_limit| {
        let settings = CalibrationSettings {
            mode: Mode::Zero,
            low_limit,
            ..Default::default()
        };
        let (set, config) = inputs(100.0, Some(0.0), &settings);
        assert!(config.xo_peq_on);
        crate::design(
            &DesignRequest {
                measurements: &set,
                config: &config,
                tuning: &Tuning {
                    gd_cuts: false,
                    ..Default::default()
                },
                subs_only: false,
                adapter_notes: &[],
            },
            &Context::serial(),
            &|stage| {
                let top = matches!(stage, crate::FitStage::Top(_));
                Box::new(move |request| {
                    if top {
                        assert_eq!(request.lo, 40.0, "half the 80 Hz crossover");
                        vec![leak, cut]
                    } else {
                        vec![]
                    }
                })
            },
        )
        .unwrap()
    };
    let max = |design: &crate::Design, hz| {
        max_below(
            &response::peq_response(design_freqs(), &design.chain.mains[0].top_peq),
            hz,
        )
    };
    let notes = |design: &crate::Design| {
        design
            .notes
            .iter()
            .filter_map(|note| match note {
                Note::LowProtect {
                    role,
                    rolloff_hz: Some(hz),
                    xo_peq,
                    limited: true,
                    reduced,
                    cuts,
                    ..
                } if role == "L" => Some((*hz, *xo_peq, reduced + cuts)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let off = run(LowLimit::Off);
    assert_eq!(off.chain.mains[0].top_peq, [leak, cut]);
    assert!(notes(&off).is_empty());

    // One bound for the whole channel, so the RC's note counts both. The cut
    // below the limit shapes the crossover and stays.
    let manual = run(LowLimit::Manual { hz: 100.0 });
    assert!(max(&manual, 100.0) <= 0.5, "{}", max(&manual, 100.0));
    assert!(manual.chain.mains[0].top_peq.contains(&cut));
    assert_eq!(notes(&manual), [(100.0, false, 1)]);

    let auto = run(LowLimit::Auto);
    let [(hz, true, 1)] = notes(&auto)[..] else {
        panic!("{:?}", notes(&auto));
    };
    assert!((hz - knee).abs() < 2.0, "{hz}");
    assert!(max(&auto, hz) <= 0.5);
}

fn check_scores(design: &crate::Design) {
    let main = &design.mains[0];
    let output = crate::chain::input_response(design, &main.role, &design.spectra.used, 1).unwrap();
    assert!(
        output
            .iter()
            .zip(main.after.iter())
            .all(|(x, y)| (x - y).norm() < 1e-9)
    );
    let scores = crate::scorecard::metrics(
        &main.after,
        design_freqs(),
        &vec![0.0; BINS],
        (100.0, 400.0),
    );
    assert_eq!(design.scores[0].after, scores);
}

#[test]
fn low_protect_symmetric_subs_match_lfe_and_scores_and_isolate_infra() {
    use secs_graph::{ExportGraph, LfeChoice, Op};
    for lp in [0.0, 40.0] {
        let settings = CalibrationSettings {
            low_limit: LowLimit::Auto,
            mode: Mode::Zero,
            xo_peq_on: false,
            subs_manual: vec![(
                "SW2".into(),
                SubEntry {
                    lp_hz: lp,
                    lp_type: "LR24".into(),
                    ..Default::default()
                },
            )],
            ..Default::default()
        };
        let (set, config) = sub_inputs(0.0, Some(30.0), Some(0.0), &settings);
        let design = crate::design(
            &DesignRequest {
                measurements: &set,
                config: &config,
                tuning: &Tuning::default(),
                subs_only: false,
                adapter_notes: &[],
            },
            &Context::serial(),
            &|_| Box::new(|_| vec![]),
        )
        .unwrap();
        let first = &design.chain.subs[0];
        let second = &design.chain.subs[1];
        assert!(first.hp_hz > 0.0);
        assert_eq!(second.lp_hz, lp);
        assert_eq!(second.hp_hz, if lp == 0.0 { first.hp_hz } else { 0.0 });
        check_scores(&design);
        if lp == 0.0 {
            let graph = ExportGraph::build(&design.chain, None, LfeChoice::DOLBY).unwrap();
            assert!(graph.plan().inputs.iter().any(|r| r == "LFE"));
            assert_eq!(graph.plan().subs.len(), 2);
            for (role, feed) in &graph.plan().subs {
                assert_eq!(feed.ops.iter().filter(|op| matches!(op,Op::Hp {frequency,kind:BandType::Lr24,fixed:true} if *frequency==first.hp_hz)).count(),1);
                assert!(design.notes.iter().any(|n| matches!(
                    n,
                    Note::LowProtect {
                        role: r,
                        rolloff_hz,
                        hp_hz: Some(hp),
                        hp_from,
                        ..
                    } if r == role
                        && *hp == first.hp_hz
                        && if role == "SW1" {
                            rolloff_hz.is_some() && hp_from.is_none()
                        } else {
                            rolloff_hz.is_none() && hp_from.as_deref() == Some("SW1")
                        }
                )));
            }
            let export = crate::export_view(&design, &set, &config).unwrap();
            let output = crate::chain::input_response(&design, "L", &export.spectra, 1).unwrap();
            let error = output
                .iter()
                .zip(design.mains[0].after.iter())
                .map(|(x, y)| (x - y).norm())
                .fold(0.0, f64::max);
            assert!(error < 1e-8, "{error}");
        }
    }
}

#[test]
fn low_protect_preserves_two_way_matching_with_infra_highpass() {
    let settings = CalibrationSettings {
        low_limit: LowLimit::Auto,
        mode: Mode::Zero,
        xo_peq_on: false,
        subs_manual: vec![
            (
                "SW1".into(),
                SubEntry {
                    hp_hz: 40.0,
                    ..Default::default()
                },
            ),
            (
                "SW2".into(),
                SubEntry {
                    lp_hz: 40.0,
                    ..Default::default()
                },
            ),
        ],
        ..Default::default()
    };
    let (set, config) = sub_inputs(0.0, Some(0.0), Some(36.0), &settings);
    let design = crate::design(
        &DesignRequest {
            measurements: &set,
            config: &config,
            tuning: &Tuning::default(),
            subs_only: false,
            adapter_notes: &[],
        },
        &Context::serial(),
        &|_| Box::new(|_| vec![]),
    )
    .unwrap();
    assert_eq!(design.chain.subs[0].hp_hz, 40.0);
    let infra = &design.chain.subs[1];
    assert!(infra.hp_hz > 0.0 && infra.hp_hz < infra.lp_hz);
    assert!(
        design
            .notes
            .iter()
            .any(|n| matches!(n, Note::TwoWay { roles,.. } if roles == &["SW2"]))
    );
    check_scores(&design);

    // When the computed automatic HP corner would meet or exceed the sub's LP,
    // automatic HPF injection is skipped instead of creating hp_hz >= lp_hz.
    let tight = CalibrationSettings {
        low_limit: LowLimit::Auto,
        mode: Mode::Zero,
        xo_peq_on: false,
        subs_manual: vec![(
            "SW2".into(),
            SubEntry {
                lp_hz: 18.0,
                lp_type: "LR24".into(),
                ..Default::default()
            },
        )],
        ..Default::default()
    };
    let (set, config) = sub_inputs(0.0, Some(0.0), Some(36.0), &tight);
    let design = crate::design(
        &DesignRequest {
            measurements: &set,
            config: &config,
            tuning: &Tuning::default(),
            subs_only: false,
            adapter_notes: &[],
        },
        &Context::serial(),
        &|_| Box::new(|_| vec![]),
    )
    .unwrap();
    let infra = &design.chain.subs[1];
    assert_eq!(infra.lp_hz, 18.0);
    assert_eq!(infra.hp_hz, 0.0);
}

#[test]
fn low_protect_shares_sub_hp_only_within_alignment_group() {
    let settings = CalibrationSettings {
        low_limit: LowLimit::Auto,
        mode: Mode::Zero,
        xo_peq_on: false,
        subs_manual: vec![
            (
                "SW1".into(),
                SubEntry {
                    mode: "bundle".into(),
                    bundle: "A".into(),
                    ..Default::default()
                },
            ),
            (
                "SW2".into(),
                SubEntry {
                    mode: "bundle".into(),
                    bundle: "A".into(),
                    ..Default::default()
                },
            ),
            (
                "SW3".into(),
                SubEntry {
                    mode: "bundle".into(),
                    bundle: "B".into(),
                    ..Default::default()
                },
            ),
            (
                "SW4".into(),
                SubEntry {
                    mode: "fixed".into(),
                    ..Default::default()
                },
            ),
        ],
        ..Default::default()
    };
    let set = MeasurementSet {
        positions: vec![(
            1,
            vec![
                ("L".into(), ir(0.0)),
                ("SW1".into(), ir(30.0)),
                ("SW2".into(), ir(0.0)),
                ("SW3".into(), ir(0.0)),
                ("SW4".into(), ir(0.0)),
            ],
        )],
    };
    let groups = vec![
        ("front".into(), vec!["L".into()]),
        (
            "sub".into(),
            vec!["SW1".into(), "SW2".into(), "SW3".into(), "SW4".into()],
        ),
    ];
    let config = engine_inputs(
        &ProjectView {
            groups: &groups,
            project_xo: &[("front".into(), 80.0)],
            target: &TargetCurve::new(vec![(10.0, 0.0), (20000.0, 0.0)]),
            inverted: &[],
        },
        &set,
        &settings,
    )
    .unwrap()
    .config;
    let design = crate::design(
        &DesignRequest {
            measurements: &set,
            config: &config,
            tuning: &Tuning::default(),
            subs_only: false,
            adapter_notes: &[],
        },
        &Context::serial(),
        &|_| Box::new(|_| vec![]),
    )
    .unwrap();
    let hp_of = |role: &str| {
        design
            .chain
            .subs
            .iter()
            .find(|s| s.role == role)
            .unwrap()
            .hp_hz
    };
    assert!(hp_of("SW1") > 0.0);
    assert_eq!(hp_of("SW2"), hp_of("SW1"));
    assert_eq!(hp_of("SW3"), 0.0, "Bundle B must not inherit from Bundle A");
    assert_eq!(hp_of("SW4"), 0.0, "Fixed sub must stay individual");
    assert!(design.notes.iter().any(|n| matches!(
        n,
        Note::LowProtect {
            role,
            rolloff_hz: None,
            hp_hz: Some(hp),
            hp_from: Some(from),
            ..
        } if role == "SW2" && *hp == hp_of("SW1") && from == "SW1"
    )));

    // Within an auto group where both subs roll off at different frequencies,
    // the lower-corner sub keeps its own rolloff_hz while attributing the
    // higher shared HPF to the donor.
    let auto_settings = CalibrationSettings {
        low_limit: LowLimit::Auto,
        mode: Mode::Zero,
        xo_peq_on: false,
        ..Default::default()
    };
    let (set, config) = sub_inputs(0.0, Some(30.0), Some(42.0), &auto_settings);
    let design = crate::design(
        &DesignRequest {
            measurements: &set,
            config: &config,
            tuning: &Tuning::default(),
            subs_only: false,
            adapter_notes: &[],
        },
        &Context::serial(),
        &|_| Box::new(|_| vec![]),
    )
    .unwrap();
    let sw1 = &design.chain.subs[0];
    let sw2 = &design.chain.subs[1];
    assert_eq!(sw1.hp_hz, sw2.hp_hz);
    assert!(design.notes.iter().any(|n| matches!(
        n,
        Note::LowProtect {
            role,
            rolloff_hz: Some(r1),
            hp_hz: Some(hp),
            hp_from: Some(from),
            ..
        } if role == "SW1" && *hp == sw2.hp_hz && from == "SW2" && *r1 < sw2.hp_hz * 2.0_f64.sqrt()
    )));
    assert!(design.notes.iter().any(|n| matches!(
        n,
        Note::LowProtect {
            role,
            rolloff_hz: Some(_),
            hp_hz: Some(hp),
            hp_from: None,
            ..
        } if role == "SW2" && *hp == sw2.hp_hz
    )));
}

#[test]
fn low_protect_flat_channels_leave_the_design_unchanged() {
    let settings = CalibrationSettings {
        mode: Mode::Zero,
        ..Default::default()
    };
    let (set, config) = inputs(0.0, Some(0.0), &settings);
    let tuning = Tuning {
        gd_cuts: false,
        ..Default::default()
    };
    let fits = |_: crate::FitStage<'_>| -> Box<crate::fit::Fitter<'_>> { Box::new(|_| vec![]) };
    let run = |config: &EngineConfig| {
        crate::design(
            &DesignRequest {
                measurements: &set,
                config,
                tuning: &tuning,
                subs_only: false,
                adapter_notes: &[],
            },
            &Context::serial(),
            &fits,
        )
        .unwrap()
    };
    let off = run(&config);
    let mut on_config = config;
    on_config.low_guard = crate::input::LowGuard::Measured;
    let on = run(&on_config);
    assert_eq!(off.chain, on.chain);
    assert_eq!(off.notes, on.notes);
}

#[test]
fn low_protect_mains_use_the_bus_rolloff() {
    let settings = CalibrationSettings {
        mode: Mode::Zero,
        low_limit: LowLimit::Auto,
        ..Default::default()
    };
    let (_, mut config) = inputs(0.0, Some(30.0), &settings);
    config.peq_bands = Some(2);
    assert_eq!(config.xo[0].1, 80.0);
    let comb = [(1, spectrum(0.0))];
    assert!(low_protect::rolloff(&comb, 1, None).is_none());
    let bus = low_protect::rolloff(&[(1, spectrum(30.0))], 1, Some((0.0, 0.0))).unwrap();
    let setup = Setup::new(&config);
    let tuning = Tuning {
        gd_cuts: false,
        ..Default::default()
    };
    let input = RcInput {
        role: "L",
        comb: &comb,
        main_position: 1,
        level_db: 0.0,
        setup: &setup,
        config: &config,
        tuning: &tuning,
        positions: &[1],
        bus_rolloff_hz: Some(bus),
    };
    let mut fitter = |_: &crate::fit::FitRequest<'_>| vec![(30.0, 1.0, 6.0)];
    let unprotected = rc::channel(
        &RcInput {
            bus_rolloff_hz: None,
            ..input
        },
        &mut fitter,
        &secs_compute::Context::serial(),
    )
    .unwrap();
    let protected = rc::channel(&input, &mut fitter, &secs_compute::Context::serial()).unwrap();
    let before = max_below(&unprotected.response, bus);
    let after = max_below(&protected.response, bus);
    eprintln!(
        "main without own rolloff: bus={bus:.9}, without bus bound={before:.9}, with bus bound={after:.9}"
    );
    assert!(before > 0.5);
    assert!(after <= 0.5);
    assert!(
        protected
            .out
            .design_db
            .iter()
            .zip(design_freqs())
            .filter(|(_, f)| **f < bus)
            .all(|(db, _)| *db <= 0.0)
    );
    assert!(
        protected
            .out
            .notes
            .iter()
            .any(|n| matches!(n, Note::LowProtect {
        role, rolloff_hz: Some(hz), limited: true, reduced, cuts, ..
    } if role == "L" && *hz == bus && *reduced + *cuts > 0))
    );
}

fn bass_db(h: &[C]) -> Vec<f64> {
    let power: Vec<_> = h.iter().map(|&h| response::magnitude(h).powi(2)).collect();
    let smoothed = secs_dsp::smooth::smooth_power(
        design_freqs(),
        &power,
        secs_dsp::smooth::Fraction::Scalar(6.0),
    )
    .unwrap();
    [50.0, 60.0, 80.0]
        .into_iter()
        .map(|hz| 10.0 * (secs_dsp::interp(hz, design_freqs(), &smoothed) + 1e-30).log10())
        .collect()
}

#[test]
fn low_protect_room_bass_survives() {
    let case = super::cases::load(&crate::tests::Oracle, "room");
    let base: CalibrationSettings = serde_json::from_value(case.settings.clone()).unwrap();
    let view = ProjectView {
        groups: &case.config.groups,
        project_xo: &case.config.xo,
        target: &case.config.target,
        inverted: &[],
    };
    let mut failures = Vec::new();
    for rc_lo in [20.0, 40.0] {
        let run = |low_guard| {
            let settings = CalibrationSettings {
                mode: Mode::Linear,
                low_limit: match low_guard {
                    LowGuard::Off => LowLimit::Off,
                    LowGuard::Measured => LowLimit::Auto,
                    LowGuard::Fixed(hz) => LowLimit::Manual { hz },
                },
                ..base.clone()
            };
            let mut inputs = engine_inputs(&view, &case.measurements, &settings).unwrap();
            // The historical 40 Hz off/auto comparison predates the unified setting.
            if !matches!(low_guard, LowGuard::Fixed(_)) {
                inputs.config.rc_range.0 = rc_lo;
            }
            let ctx = Context::serial();
            crate::design(
                &DesignRequest {
                    measurements: &inputs.measurements,
                    config: &inputs.config,
                    tuning: &case.tuning,
                    subs_only: false,
                    adapter_notes: &[],
                },
                &ctx,
                &*crate::design::production_fitters(&ctx),
            )
            .unwrap()
        };
        use crate::input::LowGuard;
        let off = run(LowGuard::Off);
        let on = run(LowGuard::Measured);
        for (tag, design) in [("off", &off), ("on", &on)] {
            for main in &design.chain.mains {
                let fir = crate::measurement::spectrum(&main.fir);
                let peq = response::peq_response(design_freqs(), &main.input_peq);
                let rolloff = on
                    .notes
                    .iter()
                    .find_map(|note| match note {
                        Note::LowProtect {
                            role,
                            rolloff_hz: Some(hz),
                            ..
                        } if role == &main.role => Some(*hz),
                        _ => None,
                    })
                    .expect("protected main must report its rolloff");
                let response_db = |h: C| 20.0 * response::magnitude(h).max(1e-30).log10();
                let (worst_hz, fight) = design_freqs()
                    .iter()
                    .enumerate()
                    .filter(|(_, hz)| **hz >= rolloff && **hz <= 100.0)
                    .map(|(i, &hz)| {
                        let fight = response_db(fir[i]).abs() + response_db(peq[i]).abs()
                            - response_db(fir[i] * peq[i]).abs();
                        (hz, fight)
                    })
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .unwrap();
                eprintln!(
                    "room rc_lo={rc_lo} {} {tag} fight={fight:.9} dB at {worst_hz:.9} Hz",
                    main.role
                );
                if tag == "on" && fight > 6.0 {
                    failures.push(format!(
                        "rc_lo={rc_lo} {} PEQ/FIR fight={fight:.9} dB at {worst_hz:.9} Hz",
                        main.role
                    ));
                }
                let db = |h: &[C]| {
                    let values: Vec<_> = h
                        .iter()
                        .map(|&h| 20.0 * response::magnitude(h).max(1e-30).log10())
                        .collect();
                    [20.0, 25.0, 30.0, 40.0, 50.0, 60.0, 80.0]
                        .map(|hz| secs_dsp::interp(hz, design_freqs(), &values))
                };
                eprintln!(
                    "room rc_lo={rc_lo} {} {tag} @20/25/30/40/50/60/80 FIR={:.6?} PEQ={:.6?} bands={:?}",
                    main.role,
                    db(&fir),
                    db(&peq),
                    main.input_peq
                );
            }
        }
        // The automatic guard may move the bass by 1.5 dB either way. A manual
        // limit refits the sub bus, which fills the 60 Hz dip: `room` gains
        // 1.27 to 1.37 dB on x86-64 and 1.51 to 1.54 dB on aarch64, so a
        // gain may reach 2 dB while a loss stays at 1.5 dB.
        let check_bass = |role: &str, before: &[C], after: &[C], gain: f64| {
            let off = bass_db(before);
            let on = bass_db(after);
            let diff: Vec<_> = on.iter().zip(&off).map(|(on, off)| on - off).collect();
            eprintln!(
                "room rc_lo={rc_lo} {role} @50/60/80 Hz: off={off:.6?}, on={on:.6?}, delta={diff:.6?}"
            );
            diff.iter().all(|d| (-1.5..=gain).contains(d))
        };
        if rc_lo == 40.0 {
            let fixed = run(LowGuard::Fixed(rc_lo));
            assert!(fixed.chain.subs.iter().all(|sub| sub.hp_hz == 0.0));
            let bus = response::peq_response(design_freqs(), &fixed.chain.sub_bus_peq);
            assert!(max_below(&bus, rc_lo) <= 0.5);
            for (before, after) in off.mains.iter().zip(&fixed.mains) {
                assert!(fixed.notes.iter().any(|note| matches!(note, Note::LowProtect {role, rolloff_hz: Some(40.0), hp_hz: None, limited:true, ..} if role == &after.role)));
                assert!(max_below(&after.response, rc_lo) <= 0.5);
                if !check_bass(&after.role, &before.after, &after.after, 2.0) {
                    failures.push(format!(
                        "fixed {} bass lost more than 1.5 dB or gained more than 2 dB",
                        after.role
                    ));
                }
            }
            if !check_bass(
                "fixed sub sum",
                &off.subs.as_ref().unwrap().sum_at_reference,
                &fixed.subs.as_ref().unwrap().sum_at_reference,
                1.5,
            ) {
                failures.push("fixed sub sum bass changed by more than 1.5 dB".to_string());
            }
        }
        let bus_role = case.config.subs.join(" + ");
        let (bus_hz, reduced, cuts) = on
            .notes
            .iter()
            .find_map(|n| match n {
                Note::LowProtect {
                    role,
                    rolloff_hz: Some(hz),
                    limited,
                    reduced,
                    cuts,
                    hp_hz: None,
                    ..
                } if role == &bus_role => {
                    assert!(limited);
                    Some((*hz, *reduced, *cuts))
                }
                _ => None,
            })
            .expect("changed bus must report the guard");
        assert!(reduced + cuts > 0);
        let bus_max = max_below(
            &response::peq_response(design_freqs(), &on.chain.sub_bus_peq),
            bus_hz,
        );
        eprintln!(
            "room rc_lo={rc_lo} bus rolloff={bus_hz:.9}, max={bus_max:.9}, reduced={reduced}, cuts={cuts}"
        );
        assert!(bus_max <= 0.5);
        for (before, after) in off.mains.iter().zip(&on.mains) {
            let (hz, limited) = on.notes.iter().find_map(|n| match n {
                Note::LowProtect { role, rolloff_hz: Some(hz), limited, reduced, cuts, .. } if role == &after.role => {
                    eprintln!("room rc_lo={rc_lo} {role} rolloff={hz:.9}, max={:.9}, reduced={reduced}, cuts={cuts}, limited={limited}", max_below(&after.response, *hz));
                    Some((*hz, *limited))
                }
                _ => None,
            }).expect("protected main must report its rolloff");
            assert!(hz >= bus_hz);
            let fir = &on
                .chain
                .mains
                .iter()
                .find(|main| main.role == after.role)
                .unwrap()
                .fir;
            let dc_db = 20.0 * fir.iter().sum::<f64>().abs().max(1e-30).log10();
            eprintln!("room rc_lo={rc_lo} {} FIR DC={dc_db:.9} dB", after.role);
            assert!(dc_db <= 0.5 + 1e-10, "{} DC={dc_db}", after.role);
            if !limited || max_below(&after.response, hz) > 0.5 + 1e-10 {
                let worst = after
                    .response
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| design_freqs()[*i] >= 10.0 && design_freqs()[*i] < hz)
                    .max_by(|(_, a), (_, b)| {
                        response::magnitude(**a).total_cmp(&response::magnitude(**b))
                    })
                    .unwrap();
                failures.push(format!(
                    "rc_lo={rc_lo} {} bound: {:.9} dB at {:.9} Hz",
                    after.role,
                    max_below(&after.response, hz),
                    design_freqs()[worst.0]
                ));
            }
            if !check_bass(&after.role, &before.after, &after.after, 1.5) {
                failures.push(format!(
                    "rc_lo={rc_lo} {} bass changed by more than 1.5 dB",
                    after.role
                ));
            }
        }
        if !check_bass(
            "sub sum",
            &off.subs.as_ref().unwrap().sum_at_reference,
            &on.subs.as_ref().unwrap().sum_at_reference,
            1.5,
        ) {
            failures.push(format!(
                "rc_lo={rc_lo} sub sum bass changed by more than 1.5 dB"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{}",
        failures.join(
            "
"
        )
    );
}

#[test]
fn low_protect_main_fit_floor_uses_the_protection_rolloff() {
    for mode in [Mode::Zero, Mode::Linear] {
        for low_protect in [false, true] {
            let settings = CalibrationSettings {
                mode,
                low_limit: if low_protect {
                    LowLimit::Auto
                } else {
                    LowLimit::Off
                },
                rc_hi: Some(500.0),
                ..Default::default()
            };
            let (_, mut config) = inputs(40.0, Some(30.0), &settings);
            config.peq_bands = Some(2);
            let setup = Setup::new(&config);
            let tuning = Tuning {
                gd_cuts: false,
                ..Default::default()
            };
            let mut floors = Vec::new();
            rc::channel(
                &RcInput {
                    role: "L",
                    comb: &[(1, spectrum(40.0))],
                    main_position: 1,
                    level_db: 0.0,
                    setup: &setup,
                    config: &config,
                    tuning: &tuning,
                    positions: &[1],
                    bus_rolloff_hz: Some(60.0),
                },
                &mut |request| {
                    floors.push(request.lo);
                    vec![]
                },
                &secs_compute::Context::serial(),
            )
            .unwrap();
            let expected = if low_protect {
                60.0
            } else if mode == Mode::Zero {
                15.0
            } else {
                20.0
            };
            eprintln!("main fit floors mode={mode:?} protect={low_protect}: {floors:?}");
            assert_eq!(floors[0], expected);
            if mode == Mode::Zero {
                assert_eq!(floors[1], 400.0);
            } else {
                assert!(floors.len() >= 2);
                assert!(floors.iter().all(|&lo| lo == expected));
            }
        }
    }
}

#[test]
fn low_protect_preserves_fills_when_fixed_leakage_needs_a_cut() {
    let original = (30.0, 1.0, 6.0);
    let fixed = response::peq_response(design_freqs(), &[(12.0, 1.0, 1.0)]);
    let mut peq = vec![original];
    let outcome = low_protect::limit(&mut peq, &fixed, 13.0, Default::default());
    let contribution =
        20.0 * response::magnitude(response::peq_response(&[12.0], &[original])[0]).log10();
    eprintln!(
        "fixed 12 Hz +1 dB: 30 Hz band contribution={contribution:.9}, {outcome:?}, peq={peq:?}"
    );
    assert_eq!(peq[0], original);
    assert!(outcome.reduced.is_empty());
    assert!(outcome.cuts > 0);
    assert!(low_protect::limited(&peq, &fixed, 13.0));

    let mut peq = vec![original];
    let fixed = response::peq_response(design_freqs(), &[(6.0, 1.0, 12.0)]);
    let outcome = low_protect::limit(&mut peq, &fixed, 10.0, Default::default());
    assert_eq!(peq, [original]);
    assert_eq!(outcome, Default::default());
}

#[test]
fn low_protect_deepens_the_cut_covering_each_separated_peak() {
    let fixed = response::peq_response(design_freqs(), &[(12.0, 6.0, 12.0), (80.0, 6.0, 10.0)]);
    let mut peq = vec![
        (12.0, 1.4, -2.0),
        (20.0, 1.4, -2.0),
        (45.0, 1.4, -2.0),
        (80.0, 1.4, -2.0),
    ];
    let state = low_protect::LimitOutcome {
        reduced: Default::default(),
        cuts: 4,
    };
    let outcome = low_protect::limit(&mut peq, &fixed, 90.0, state);
    eprintln!(
        "separated peaks: {peq:?}, {outcome:?}, limited={}",
        low_protect::limited(&peq, &fixed, 90.0)
    );
    assert_eq!(outcome.cuts, 4);
    assert_eq!(peq.len(), 4);
    assert!(peq[0].2 < -2.0 && peq[3].2 < -2.0);
    assert_eq!(peq[1].2, -2.0);
    assert_eq!(peq[2].2, -2.0);
    assert!(low_protect::limited(&peq, &fixed, 90.0));
    let original = peq.clone();
    let outcome = low_protect::limit(&mut peq, &fixed, 90.0, outcome);
    assert_eq!(peq, original);
    assert_eq!(outcome.cuts, 4);

    let mut uncovered = vec![(1000.0, 1.4, -2.0); 4];
    let original = uncovered.clone();
    low_protect::limit(&mut uncovered, &fixed, 90.0, outcome);
    assert_eq!(uncovered, original);
}

#[test]
fn low_protect_counts_unique_output_bands_across_passes() {
    let mut peq = vec![(30.0, 1.0, 6.0)];
    let mut state = low_protect::LimitOutcome::default();
    let mut previous = peq[0].2;
    for gain in [0.0, 0.1, 0.2] {
        let fixed = vec![C::new(10_f64.powf(gain / 20.0), 0.0); BINS];
        state = low_protect::limit(&mut peq, &fixed, 25.0, state);
        assert!(peq[0].2 < previous);
        previous = peq[0].2;
        assert_eq!(state.reduced, [0].into());
        assert_eq!(state.cuts, 0);
    }
    let settings = CalibrationSettings {
        low_limit: LowLimit::Auto,
        mode: Mode::Linear,
        rc_hi: Some(500.0),
        ..Default::default()
    };
    let (_, mut config) = inputs(30.0, None, &settings);
    config.peq_bands = Some(2);
    config.phase_frac = 6.0;
    let setup = Setup::new(&config);
    let tuning = Tuning {
        gd_cuts: false,
        ..Default::default()
    };
    let comb = [(1, spectrum(30.0))];
    let mut calls = 0;
    let out = rc::channel(
        &RcInput {
            bus_rolloff_hz: None,
            role: "L",
            comb: &comb,
            main_position: 1,
            level_db: 0.0,
            setup: &setup,
            config: &config,
            tuning: &tuning,
            positions: &[1],
        },
        &mut |_| {
            calls += 1;
            if calls == 1 {
                vec![(30.0, 1.0, 6.0), (40.0, 1.0, 6.0)]
            } else {
                vec![(30.0, 1.0, 6.0)]
            }
        },
        &secs_compute::Context::serial(),
    )
    .unwrap();
    assert_eq!(calls, 2);
    let (reduced, cuts) = out
        .out
        .notes
        .iter()
        .find_map(|n| match n {
            Note::LowProtect { reduced, cuts, .. } => Some((*reduced, *cuts)),
            _ => None,
        })
        .unwrap();
    eprintln!(
        "refit output count: reduced={reduced}, cuts={cuts}, peq={:?}",
        out.out.peq
    );
    assert_eq!(reduced, 1);
    assert_eq!(cuts, out.out.peq.len() - 1);
    assert!(cuts <= 4);
}

#[test]
fn low_protect_dc_correction_uses_dc_and_handles_short_firs() {
    let dc = 10_f64.powf(-6.0 / 20.0);
    let peak = 10_f64.powf(1.0 / 20.0);
    let mut h = vec![0.0; 8192];
    h[0] = (dc + peak) / 2.0;
    h[4096] = (dc - peak) / 2.0;
    let spectrum = crate::measurement::spectrum(&h);
    let bin = design_freqs()
        .iter()
        .position(|&f| f == SR_F / 8192.0)
        .unwrap();
    let db = |h| 20.0 * response::magnitude(h).log10();
    eprintln!(
        "no DC correction: DC={:.9} dB, {:.9} Hz={:.9} dB",
        db(spectrum[0]),
        design_freqs()[bin],
        db(spectrum[bin])
    );
    assert!((db(spectrum[0]) + 6.0).abs() < 1e-10);
    assert!((db(spectrum[bin]) - 1.0).abs() < 1e-10);
    let original = h.clone();
    assert!(!rc::correct_dc(&mut h));
    assert_eq!(h, original);
    for mut h in [vec![2.0], vec![1.0, 1.0]] {
        let original = h.clone();
        assert!(!rc::correct_dc(&mut h));
        assert_eq!(h, original);
        assert!(h.iter().all(|v| v.is_finite()));
    }
}

#[test]
fn low_protect_small_dc_correction_preserves_main_rolloff_band() {
    let settings = CalibrationSettings {
        mode: Mode::Linear,
        low_limit: LowLimit::Off,
        rc_hi: Some(500.0),
        ..Default::default()
    };
    let (_, mut config) = inputs(30.0, None, &settings);
    config.peq_bands = Some(2);
    config.taps = 1024;
    let setup = Setup::new(&config);
    let tuning = Tuning {
        gd_cuts: false,
        ..Default::default()
    };
    let comb = [(1, spectrum(30.0))];
    let rolloff = low_protect::rolloff(&comb, 1, None).unwrap();
    let out = rc::channel(
        &RcInput {
            bus_rolloff_hz: None,
            role: "L",
            comb: &comb,
            main_position: 1,
            level_db: 0.0,
            setup: &setup,
            config: &config,
            tuning: &tuning,
            positions: &[1],
        },
        &mut crate::fit::fit_peq,
        &secs_compute::Context::serial(),
    )
    .unwrap();
    let mut h = out.out.fir;
    let dc_db = 20.0 * h.iter().sum::<f64>().log10();
    eprintln!(
        "standalone main original DC={dc_db:.9} dB, taps={}",
        h.len()
    );
    assert!(dc_db > 0.5 && dc_db <= 1.0, "{dc_db}");
    let before = crate::measurement::spectrum(&h);
    assert!(rc::correct_dc(&mut h));
    let after = crate::measurement::spectrum(&h);
    let hi = 2.0 * SR_F / h.len() as f64;
    assert!(rolloff < hi);
    let (hz, change) = design_freqs()
        .iter()
        .enumerate()
        .filter(|(_, f)| **f >= rolloff && **f <= hi)
        .map(|(i, &f)| {
            (
                f,
                (20.0 * (response::magnitude(after[i]) / response::magnitude(before[i])).log10())
                    .abs(),
            )
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    eprintln!(
        "Hann alone: DC={dc_db:.9} dB, band=[{rolloff:.9},{hi:.9}] Hz, max change={change:.9} dB at {hz:.9} Hz"
    );
    assert!(change <= 0.5, "{change}");
    assert!((h.iter().sum::<f64>() - 1.0).abs() < 1e-12);
}
