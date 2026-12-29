use super::cases;
use crate::notes::MimoOracleText;
pub(super) fn replay(name: &str) -> crate::Design {
    crate::testkit::replay(&crate::tests::Oracle, name)
}

fn replay_with_context(name: &str, context: &Context) -> crate::Design {
    crate::testkit::replay_with_context(&crate::tests::Oracle, name, context)
}
use crate::{
    C,
    design::{self, DesignRequest},
    grid::design_freqs,
};
use secs_compute::Context;
use secs_oracle::{Fixture, PLATFORM_RTOL, errors, number, oracle_libm};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(super) fn metrics(m: &crate::scorecard::Metrics) -> Vec<(&'static str, f64)> {
    vec![
        ("level", m.level),
        ("in1_20", m.in1_20),
        ("in2_20", m.in2_20),
        ("in1_200", m.in1_200),
        ("in2_200", m.in2_200),
        ("in1_2000", m.in1_2000),
        ("in2_2000", m.in2_2000),
        ("turns", m.turns),
        ("gd_20", m.gd_20),
        ("gd_100", m.gd_100),
        ("gd_500", m.gd_500),
        ("gd24_abs", m.gd24_abs),
        ("gd24_abs_hz", m.gd24_abs_hz),
        ("gd24_max", m.gd24_max),
        ("gd24_span", m.gd24_span),
        ("gd_30", m.gd_30),
        ("pre_db", m.pre_db),
    ]
}
fn note_value(note: &crate::notes::Note) -> Value {
    use crate::notes::Note;
    use serde_json::json;
    match note {
        Note::PolarityReversed {
            role,
            confidence,
            compared,
            opposite,
        } => {
            json!({"PolarityReversed": {"role": role, "confidence": confidence, "compared": compared, "opposite": opposite}})
        }
        Note::PolaritySplit { groups, confidence } => {
            json!({"PolaritySplit": {"groups": groups, "confidence": confidence}})
        }
        Note::PairPhase { a, b, bands } => json!({"PairPhase": {
            "a": a,
            "b": b,
            "bands": bands.iter().map(|band| (
                band.lo_hz, band.hi_hz, band.phase_deg, band.loss_db
            )).collect::<Vec<_>>()
        }}),
        Note::LowProtect {
            role,
            rolloff_hz,
            hp_hz,
            limited,
            reduced,
            cuts,
            ..
        } => {
            json!({"LowProtect": {"role":role,"rolloff_hz":rolloff_hz,"hp_hz":hp_hz,"limited":limited,"reduced":reduced,"cuts":cuts}})
        }
        Note::LiftCapped {
            from_ms,
            taps,
            lift_ms,
        } => json!({"LiftCapped": {"from_ms": from_ms, "taps": taps, "lift_ms": lift_ms}}),
        Note::SubFilters { filters } => json!({"SubFilters": filters.iter().map(|entry| (
            &entry.role,
            json!({
                "hp_hz": entry.value.hp_hz,
                "hp_type": entry.value.hp_type.name(),
                "lp_hz": entry.value.lp_hz,
                "lp_type": entry.value.lp_type.name(),
                "peq": entry.value.peq.iter().map(|peq| (peq.hz, peq.q, peq.gain_db)).collect::<Vec<_>>()
            })
        )).collect::<Vec<_>>()}),
        Note::RcLimit {
            hz,
            auto,
            schroeder_hz,
            ..
        } => json!({"RcLimit": {"hz": hz, "auto": auto, "schroeder_hz": schroeder_hz}}),
        Note::RcBands { bands } => json!({"RcBands": {"bands": bands
            .iter().map(|band| (band.lo_hz, band.hi_hz)).collect::<Vec<_>>()}}),
        Note::RcRangeCrossed { lo_hz, hi_hz } => {
            json!({"RcRangeCrossed": {"lo_hz": lo_hz, "hi_hz": hi_hz}})
        }
        Note::LfAlign {
            role,
            strength,
            arrival_ms,
            limited,
        } => {
            json!({"LfAlign": {"role": role, "strength": strength, "arrival_ms": arrival_ms, "limited": limited}})
        }
        Note::ModeDecay {
            role,
            target_t60_s,
            modes,
        } => json!({"ModeDecay": {
            "role": role,
            "target_t60_s": target_t60_s,
            "modes": modes.iter().map(|mode| (mode.hz, mode.t60_s, mode.cut_db)).collect::<Vec<_>>()
        }}),
        Note::HfPhase {
            role,
            rotation_deg,
            limited,
        } => json!({"HfPhase": {"role": role, "rotation_deg": rotation_deg, "limited": limited}}),
        Note::DipLimit { role, dips } => json!({"DipLimit": {
            "role": role,
            "dips": dips.iter().map(|dip| (dip.hz, dip.depth_db, dip.fill_db)).collect::<Vec<_>>()
        }}),
        Note::InputHpRemoved => json!("InputHpRemoved"),
        Note::Latency {
            latency_ms,
            lift_ms,
            main_extra_ms,
        } => {
            json!({"Latency": {"latency_ms": latency_ms, "lift_ms": lift_ms, "main_extra_ms": main_extra_ms}})
        }
        Note::PhaseStrength { values } => json!({"PhaseStrength": values
            .iter().map(|entry| (&entry.role, entry.value)).collect::<Vec<_>>() }),
        Note::PhaseBand { values } => json!({"PhaseBand": values
            .iter().map(|entry| (&entry.role, entry.hz)).collect::<Vec<_>>() }),
        Note::LongModeBoost { cap_db, modes } => json!({"LongModeBoost": {
            "cap_db": cap_db,
            "modes": modes.iter().map(|mode| (mode.hz, mode.t60_s)).collect::<Vec<_>>()
        }}),
        Note::GdCuts { role, cuts } => json!({"GdCuts": {
            "role": role,
            "cuts": cuts.iter().map(|peq| (peq.hz, peq.q, peq.gain_db)).collect::<Vec<_>>()
        }}),
        Note::BaCost { value } => json!({"BaCost": value}),
        Note::BaBusPass {
            first,
            second,
            kept_first,
        } => json!({"BaBusPass": {"first": first, "second": second, "kept_first": kept_first}}),
        Note::BaManual => json!("BaManual"),
        Note::LayoutFallback { value } => json!({"LayoutFallback": value}),
        Note::Layout { value } => json!({"Layout": value}),
        Note::TwoWay {
            roles,
            gain_db,
            xo_hz,
        } => json!({"TwoWay": {"roles": roles, "gain_db": gain_db, "xo_hz": xo_hz}}),
        Note::BusGainAnchored { value } => json!({"BusGainAnchored": value}),
        Note::Mimo { note } => json!({"Mimo": note.oracle_text()}),
    }
}

// Structure, order, booleans and strings are exact; floats retain their
// stage's measured tolerance. Never zip arrays without checking their length.
fn compare_value(name: &str, got: &Value, expected: &Value, gate: bool) {
    match (got, expected) {
        (Value::Number(_), Value::Number(_)) => {
            compare(name, &[number(got)], &[number(expected)], gate)
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                compare_value(&format!("{name}/{i}"), a, b, gate);
            }
        }
        (Value::Object(a), Value::Object(b)) if a.keys().eq(b.keys()) => {
            for (key, a) in a {
                compare_value(&format!("{name}/{key}"), a, &b[key], gate);
            }
        }
        _ if gate => assert_eq!(got, expected, "{name}"),
        _ => eprintln!("MEASURE design {name} report-only got={got} expected={expected}"),
    }
}

fn compare(name: &str, got: &[f64], expected: &[f64], gate: bool) {
    let err = errors(got, expected);
    eprintln!("MEASURE design {name} {err:?}");
    if gate {
        let tolerance = if name.ends_with("/pre_db") && expected.iter().any(|v| *v < -250.0) {
            (1.5 * 1.4484069100264113e-5_f64).max(PLATFORM_RTOL)
        } else {
            PLATFORM_RTOL
        };
        secs_oracle::assert_close(name, got, expected, 0.0, tolerance);
    }
}
fn complex(fx: &Fixture, name: &str, h: &[C], expected: &Value, gate: bool) {
    let idx: Vec<_> = design_freqs()
        .iter()
        .enumerate()
        .filter(|(i, f)| ((15.0..=600.0).contains(*f) && i % 8 == 0) || i % 257 == 0)
        .map(|(i, _)| i)
        .collect();
    let got: Vec<_> = idx.iter().flat_map(|&i| [h[i].re, h[i].im]).collect();
    let expected: Vec<_> = fx
        .c128s(expected)
        .into_iter()
        .flat_map(|(r, i)| [r, i])
        .collect();
    compare(name, &got, &expected, gate);
}
#[test]
fn replay_case_linear_matches_checked_engine_replay() {
    let case = cases::load(&crate::tests::Oracle, "dolby_linear");
    let replay = crate::testkit::Replay::for_case(&crate::tests::Oracle, "dolby_linear");
    let expected = design::design(
        &DesignRequest {
            measurements: &case.measurements,
            config: &case.config,
            tuning: &case.tuning,
            subs_only: false,
            adapter_notes: &[],
        },
        &Context::serial(),
        &*replay.factory(),
    )
    .unwrap();
    replay.finish();
    let actual = crate::testkit::replay_case(&crate::tests::Oracle, "dolby_linear").design;
    assert_eq!(actual.chain, expected.chain);
    assert_eq!(actual.notes, expected.notes);
    assert_eq!(actual.adapter_notes, expected.adapter_notes);
    assert_eq!(actual.mains.len(), expected.mains.len());
    for (actual, expected) in actual.mains.iter().zip(&expected.mains) {
        assert_eq!(actual.role, expected.role);
        for (actual, expected) in [
            (&actual.before, &expected.before),
            (&actual.combined, &expected.combined),
            (&actual.after, &expected.after),
        ] {
            assert_eq!(actual.len(), expected.len());
            assert!(actual.iter().zip(expected.iter()).all(|(a, b)| (
                a.re.to_bits(),
                a.im.to_bits()
            ) == (
                b.re.to_bits(),
                b.im.to_bits()
            )));
        }
    }
    assert_eq!(actual.scores.len(), expected.scores.len());
    for (actual, expected) in actual.scores.iter().zip(&expected.scores) {
        assert_eq!(actual.role, expected.role);
        for (actual, expected) in [
            (metrics(&actual.before), metrics(&expected.before)),
            (metrics(&actual.after), metrics(&expected.after)),
        ] {
            assert!(
                actual
                    .iter()
                    .zip(expected)
                    .all(|((_, a), (_, b))| a.to_bits() == b.to_bits())
            );
        }
    }
}

#[test]
fn polarity_check_runs_once_on_the_final_pass() {
    let mut case = cases::load(&crate::tests::Oracle, "room");
    case.config.rc_range.1 = None;
    case.config.rc_hi_basis = secs_types::calibration::RcHiBasis::Agreement;
    for (_, roles) in &mut case.measurements.positions {
        if let Some((_, measurement)) = roles.iter_mut().find(|(role, _)| role == "C") {
            measurement.samples = match &measurement.samples {
                crate::Samples::F32(values) => crate::Samples::F32(
                    values
                        .iter()
                        .map(|value| -*value)
                        .collect::<Vec<_>>()
                        .into(),
                ),
                crate::Samples::F64(values) => crate::Samples::F64(
                    values
                        .iter()
                        .map(|value| -*value)
                        .collect::<Vec<_>>()
                        .into(),
                ),
            };
        }
    }
    let context = Context::serial();
    let fitters = design::production_fitters(&context);
    let result = design::design(
        &DesignRequest {
            measurements: &case.measurements,
            config: &case.config,
            tuning: &case.tuning,
            subs_only: false,
            adapter_notes: &[],
        },
        &context,
        &*fitters,
    )
    .unwrap();
    let polarity = result
        .notes
        .iter()
        .filter(|note| {
            matches!(
                note,
                crate::Note::PolarityReversed { .. } | crate::Note::PolaritySplit { .. }
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(polarity.len(), 1, "{polarity:?}");
}

#[test]
fn golden_rooms_have_no_polarity_notes() {
    for name in ["dolby", "room", "room_dba"] {
        let design = replay(name);
        assert!(
            design.notes.iter().all(|note| !matches!(
                note,
                crate::Note::PolarityReversed { .. } | crate::Note::PolaritySplit { .. }
            )),
            "{name}: {:?}",
            design.notes
        );
    }
}

#[test]
fn pair_phase_runs_once_on_the_final_pass_and_reports_dolby() {
    let assert_pairs_are_unique = |label: &str, result: &crate::Design| {
        let mut pairs = BTreeMap::new();
        for note in &result.notes {
            let crate::Note::PairPhase { a, b, bands } = note else {
                continue;
            };
            assert!(pairs.insert((a, b), bands).is_none(), "{label}: {a}/{b}");
            assert!(
                bands
                    .iter()
                    .all(|band| band.loss_db <= crate::pair_phase::LOSS_DB)
            );
            eprintln!("PAIR_PHASE {label} {a}/{b} {bands:?}");
        }
    };

    for name in ["dolby", "room", "room_dba"] {
        let result = replay(name);
        for main in &result.mains {
            assert!(
                main.after
                    .iter()
                    .zip(main.combined.iter().zip(main.response.iter()))
                    .all(|(after, (combined, response))| {
                        let expected = combined * response;
                        (after.re.to_bits(), after.im.to_bits())
                            == (expected.re.to_bits(), expected.im.to_bits())
                    }),
                "{name}/{}",
                main.role
            );
        }
        assert_pairs_are_unique(name, &result);
        // The wiring itself: dolby's rear surround and top front left cancel
        // in the 70-112 Hz bands, the two rooms have no cancelling pair.
        let pairs: Vec<_> = result
            .notes
            .iter()
            .filter_map(|note| match note {
                crate::Note::PairPhase { a, b, bands } => Some((a.as_str(), b.as_str(), bands)),
                _ => None,
            })
            .collect();
        if name == "dolby" {
            let (_, _, bands) = pairs
                .iter()
                .find(|(a, b, _)| *a == "Rs" && *b == "Tfl")
                .expect("dolby reports Rs/Tfl");
            assert!(
                bands
                    .iter()
                    .any(|band| band.lo_hz >= 70.0 && band.hi_hz <= 113.0 && band.loss_db <= -12.0),
                "{bands:?}"
            );
        } else {
            assert!(pairs.is_empty(), "{name}: {pairs:?}");
        }
    }

    // The check runs exactly once: not in the agreement probe pass, and not
    // for a subs-only calculation. The observer sees the "pair_phase" stage.
    let runs = std::sync::atomic::AtomicUsize::new(0);
    let count = |name: &str, _: std::time::Duration| {
        if name == "pair_phase" {
            runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    };
    let mut case = cases::load(&crate::tests::Oracle, "room");
    case.config.rc_range.1 = None;
    case.config.rc_hi_basis = secs_types::calibration::RcHiBasis::Agreement;
    let context = Context::serial();
    let fitters = design::production_fitters(&context);
    let result = design::design_observed(
        &DesignRequest {
            measurements: &case.measurements,
            config: &case.config,
            tuning: &case.tuning,
            subs_only: false,
            adapter_notes: &[],
        },
        &context,
        &*fitters,
        &count,
    )
    .unwrap();
    assert_pairs_are_unique("room/agreement", &result);
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
    design::design_observed(
        &DesignRequest {
            measurements: &case.measurements,
            config: &case.config,
            tuning: &case.tuning,
            subs_only: true,
            adapter_notes: &[],
        },
        &context,
        &*fitters,
        &count,
    )
    .unwrap();
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn design_reserves_preparation_and_one_channel_before_allocating() {
    use secs_compute::{CancelToken, MemoryBudget, NoProgress};
    let name = "room_dba";
    let case = cases::load(&crate::tests::Oracle, name);
    let setup = crate::setup::Setup::new(&case.config);
    let bytes = design::DesignBytes::new(&case.measurements, &case.config, &setup, false);
    let needed = crate::measurement::preparation_bytes(&case.measurements, &setup)
        + bytes.retained
        + bytes.channel;
    let budget = |bytes| {
        Context::new(
            3,
            MemoryBudget::new(bytes),
            Arc::new(NoProgress),
            CancelToken::new(),
        )
    };
    // Room for one RC channel at a time on three threads: the same design,
    // and every reserved byte returned.
    let ctx = budget(needed);
    let bounded = replay_with_context(name, &ctx);
    let serial = replay(name);
    assert_eq!(bounded.chain, serial.chain);
    assert_eq!(bounded.notes, serial.notes);
    assert_eq!(bounded.mains.len(), serial.mains.len());
    for (a, b) in bounded.mains.iter().zip(&serial.mains) {
        assert!(
            a.after
                .iter()
                .zip(b.after.iter())
                .all(|(x, y)| (x.re.to_bits(), x.im.to_bits()) == (y.re.to_bits(), y.im.to_bits()))
        );
    }
    for (a, b) in bounded.scores.iter().zip(&serial.scores) {
        assert!(
            a.gd_after
                .iter()
                .zip(&b.gd_after)
                .all(|(x, y)| x.to_bits() == y.to_bits())
        );
    }
    assert_eq!(ctx.budget().available(), needed);
    // One byte less is refused before `measurement::prepare` allocates.
    let ctx = budget(needed - 1);
    let built = crate::measurement::SPECTRA_BUILT.with(std::cell::Cell::get);
    let fitters = design::production_fitters(&ctx);
    let result = design::design(
        &DesignRequest {
            measurements: &case.measurements,
            config: &case.config,
            tuning: &case.tuning,
            subs_only: false,
            adapter_notes: &[],
        },
        &ctx,
        &*fitters,
    );
    assert!(
        matches!(&result, Err(crate::EngineError::Memory { requested, total })
            if requested > total),
        "{:?}",
        result.err()
    );
    assert_eq!(
        crate::measurement::SPECTRA_BUILT.with(std::cell::Cell::get),
        built,
        "design built spectra before refusing its budget"
    );
    assert_eq!(ctx.budget().available(), needed - 1);
}

#[test]
fn design_reserves_automatic_sub_protection_spectra_without_layouts() {
    use secs_compute::{CancelToken, MemoryBudget, NoProgress};
    let case = cases::load(&crate::tests::Oracle, "room");
    let mut off_cfg = case.config.clone();
    off_cfg.low_guard = crate::input::LowGuard::Off;
    let off_setup = crate::setup::Setup::new(&off_cfg);
    assert!(off_setup.layouts.is_empty());
    assert!(!off_cfg.subs.is_empty());

    let mut on_cfg = off_cfg.clone();
    on_cfg.low_guard = crate::input::LowGuard::Measured;
    let on_setup = crate::setup::Setup::new(&on_cfg);

    let off = design::DesignBytes::new(&case.measurements, &off_cfg, &off_setup, false);
    let on = design::DesignBytes::new(&case.measurements, &on_cfg, &on_setup, false);
    let expected_extra = crate::measurement::cells(&case.measurements, Some(&on_cfg.subs))
        * crate::measurement::SPECTRUM_BYTES;
    assert!(expected_extra > 0);
    assert_eq!(on.retained - off.retained, expected_extra);

    let budget = |bytes| {
        Context::new(
            1,
            MemoryBudget::new(bytes),
            Arc::new(NoProgress),
            CancelToken::new(),
        )
    };
    let needed_on = crate::measurement::preparation_bytes(&case.measurements, &on_setup)
        + on.retained
        + on.channel;
    let needed_off = crate::measurement::preparation_bytes(&case.measurements, &off_setup)
        + off.retained
        + off.channel;
    assert!(needed_on > needed_off);

    // Budget that only fits unguarded designs must refuse measured protection before allocating.
    let tight = budget(needed_off);
    let built = crate::measurement::SPECTRA_BUILT.with(std::cell::Cell::get);
    let result = design::design(
        &DesignRequest {
            measurements: &case.measurements,
            config: &on_cfg,
            tuning: &case.tuning,
            subs_only: false,
            adapter_notes: &[],
        },
        &tight,
        &|_| Box::new(|_| vec![]),
    );
    assert!(matches!(
        result,
        Err(crate::EngineError::Memory { requested, total }) if requested > total
    ));
    assert_eq!(
        crate::measurement::SPECTRA_BUILT.with(std::cell::Cell::get),
        built
    );
    assert_eq!(tight.budget().available(), needed_off);

    // Exact budget for measured protection succeeds and returns every reserved byte.
    let exact = budget(needed_on);
    let ok = design::design(
        &DesignRequest {
            measurements: &case.measurements,
            config: &on_cfg,
            tuning: &case.tuning,
            subs_only: false,
            adapter_notes: &[],
        },
        &exact,
        &|_| Box::new(|_| vec![]),
    );
    assert!(ok.is_ok(), "{:?}", ok.err());
    assert_eq!(exact.budget().available(), needed_on);
}

#[test]
fn design_parallel_progress_counts_completed_rc_tasks() {
    use secs_compute::{CancelToken, MemoryBudget, Progress, ProgressSink};
    #[derive(Debug, Default)]
    struct Sink(Mutex<Vec<Progress>>);
    impl ProgressSink for Sink {
        fn report(&self, progress: &Progress) {
            self.0.lock().unwrap().push(progress.clone());
        }
    }
    let sink = Arc::new(Sink::default());
    let context = Context::new(
        3,
        MemoryBudget::new(u64::MAX),
        sink.clone(),
        CancelToken::new(),
    );
    let parallel = replay_with_context("room_dba", &context);
    let serial = replay("room_dba");
    assert_eq!(parallel.chain, serial.chain);
    assert_eq!(parallel.notes, serial.notes);
    assert_eq!(parallel.scores.len(), serial.scores.len());
    for (parallel, serial) in parallel.scores.iter().zip(&serial.scores) {
        assert_eq!(parallel.role, serial.role);
        for (a, b) in metrics(&parallel.before)
            .into_iter()
            .zip(metrics(&serial.before))
        {
            assert_eq!(a.0, b.0);
            assert_eq!(a.1.to_bits(), b.1.to_bits());
        }
        for (a, b) in metrics(&parallel.after)
            .into_iter()
            .zip(metrics(&serial.after))
        {
            assert_eq!(a.0, b.0);
            assert_eq!(a.1.to_bits(), b.1.to_bits());
        }
        for (a, b) in [
            (&parallel.spl_before, &serial.spl_before),
            (&parallel.spl_after, &serial.spl_after),
            (&parallel.gd_before, &serial.gd_before),
            (&parallel.gd_after, &serial.gd_after),
        ] {
            assert_eq!(a.len(), b.len());
            assert!(a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }
    let reports = sink.0.lock().unwrap();
    assert_eq!(
        super::progress::assert_contract(&reports),
        [
            secs_types::rules::stage::ENGINE_BA,
            secs_types::rules::stage::ENGINE_TOP,
            secs_types::rules::stage::ENGINE_DESIGN
        ]
    );
    let design = reports
        .iter()
        .filter(|p| p.stage == secs_types::rules::stage::ENGINE_DESIGN)
        .collect::<Vec<_>>();
    let expected =
        parallel.chain.mains.len() as u64 * crate::rc::ChannelWork::new(parallel.config()).steps();
    assert_eq!(design.last().unwrap().done, expected);
    assert!(design.iter().all(|p| p.total == expected));
}

#[test]
fn design_empty_subs_and_subs_only_keep_axes_and_shared_spectra() {
    let mut c = cases::load(&crate::tests::Oracle, "room_manual");
    let notes = vec!["adapter note".to_owned()];
    c.config.subs.clear();
    c.config.sub_manual.clear();
    c.config.bundle_layouts.clear();
    let context = Context::serial();
    let run = design::design(
        &DesignRequest {
            measurements: &c.measurements,
            config: &c.config,
            tuning: &c.tuning,
            subs_only: true,
            adapter_notes: &notes,
        },
        &context,
        &*design::production_fitters(&context),
    )
    .unwrap();
    assert!(run.mains.is_empty() && run.chain.mains.is_empty() && run.scores.is_empty());
    assert!(run.subs.is_none() && run.chain.subs.is_empty());
    assert_eq!(run.chain.main_extra_ms, 0.0);
    assert_eq!(run.adapter_notes, notes);
    for &p in &run.spectra.positions {
        for role in run.spectra.raw.roles_at(p) {
            assert!(Arc::ptr_eq(
                run.spectra.raw.get(p, role).unwrap(),
                run.spectra.used.get(p, role).unwrap()
            ));
        }
    }
}

#[test]
fn design_rejects_taps_beyond_the_design_fft() {
    // TD-50: RC truncates the N_FFT-point FIR to `taps`; more taps than that
    // used to panic on a slice (2·N_FFT) or taper garbage (N_FFT + 1).
    let mut c = cases::load(&crate::tests::Oracle, "room");
    c.config.subs.clear();
    c.config.sub_manual.clear();
    c.config.bundle_layouts.clear();
    let n_fft = crate::grid::N_FFT;
    for taps in [2 * n_fft, n_fft + 1] {
        c.config.taps = taps;
        let context = Context::serial();
        let result = design::design(
            &DesignRequest {
                measurements: &c.measurements,
                config: &c.config,
                tuning: &c.tuning,
                subs_only: false,
                adapter_notes: &[],
            },
            &context,
            &*design::production_fitters(&context),
        );
        assert!(
            matches!(&result, Err(crate::EngineError::Input(message))
                if *message == format!("FIR taps {taps} outside 0..={n_fft} (0 is PEQ only)")),
            "{:?}",
            result.err()
        );
    }
    for taps in [0, 1, 2048, n_fft] {
        c.config.taps = taps;
        assert!(design::check_taps(&c.config).is_ok(), "{taps} taps");
    }
}

#[test]
fn design_cancellation_returns_within_one_second() {
    use secs_compute::{CancelToken, MemoryBudget, NoProgress};
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    };
    let case = cases::load(&crate::tests::Oracle, "dolby");
    let mut failures = Vec::new();
    let request = DesignRequest {
        measurements: &case.measurements,
        config: &case.config,
        tuning: &case.tuning,
        subs_only: false,
        adapter_notes: &[],
    };
    let two = |token: CancelToken| {
        Context::new(2, MemoryBudget::new(u64::MAX), Arc::new(NoProgress), token)
    };
    // Cancel inside the fit that starts as the n-th PEQ fit of the run. The
    // fit count does not depend on machine speed or load (wall-clock marks
    // did: a loaded runner measured a slow reference run and a later run had
    // finished before its last mark), and cancelling 20 ms into a fit
    // exercises the in-flight path.
    fn counting<'c>(
        ctx: &'c Context,
        calls: &'c AtomicUsize,
        signal: Option<(usize, mpsc::Sender<()>)>,
    ) -> Box<design::FitterFactory<'c>> {
        let production = design::production_fitters(ctx);
        let signal = Arc::new(std::sync::Mutex::new(signal));
        Box::new(move |stage| {
            let mut fitter = production(stage);
            let signal = Arc::clone(&signal);
            Box::new(move |request| {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                if let Some((target, tx)) = signal.lock().unwrap().as_ref()
                    && n == *target
                {
                    let _ = tx.send(());
                }
                fitter(request)
            })
        })
    }
    let calls = AtomicUsize::new(0);
    let total = {
        let context = two(CancelToken::new());
        let factory = counting(&context, &calls, None);
        let start = Instant::now();
        design::design(&request, &context, &*factory).expect("uncancelled design");
        eprintln!("MEASURE design uncancelled={:?}", start.elapsed());
        calls.swap(0, Ordering::SeqCst)
    };
    eprintln!("MEASURE design fit calls={total}");
    assert!(total > 10, "too few fits to place cancellations: {total}");
    for fraction in [0.03, 0.15, 0.35, 0.6, 0.85] {
        let target = ((total as f64 * fraction).ceil() as usize).max(1);
        calls.store(0, Ordering::SeqCst);
        let token = CancelToken::new();
        let context = two(token.clone());
        let (tx, rx) = mpsc::channel();
        let factory = counting(&context, &calls, Some((target, tx)));
        thread::scope(|scope| {
            let canceller = scope.spawn(move || {
                rx.recv_timeout(Duration::from_secs(600)).ok()?;
                thread::sleep(Duration::from_millis(20));
                let at = Instant::now();
                token.cancel();
                Some(at)
            });
            let result = design::design(&request, &context, &*factory);
            let returned = Instant::now();
            let cancelled_at = canceller.join().unwrap();
            let cancelled = matches!(result, Err(crate::EngineError::Cancelled));
            let latency = cancelled_at.map(|at| returned.saturating_duration_since(at));
            eprintln!(
                "MEASURE design cancellation fit={target}/{total} latency={latency:?} cancelled={cancelled}"
            );
            if !cancelled || latency.is_none_or(|l| l >= Duration::from_secs(1)) {
                failures.push(format!(
                    "fit {target}/{total}: cancelled={cancelled}, latency={latency:?}"
                ));
            }
        });
    }
    assert!(failures.is_empty(), "cancellation gate: {failures:?}");
}

#[test]
fn design_matches_recorded_stages() {
    for name in cases::names(&crate::tests::Oracle) {
        let started = std::time::Instant::now();
        let result = replay(&name);
        let fx = Fixture::load("engine_design", &name);
        let o = fx.outputs();
        let gate = name != "room" && oracle_libm();
        if !gate {
            eprintln!(
                "MEASURE design {name} REPORT_ONLY: BA rows/cost/bus gain/delay/polarity, layout winner, post-BA spectra and scores, RC masks/notes, phase ladder/fraction/FIR/response and selected input PEQ; foreign-libm before percentages (threshold), phase/GD/pre-energy metrics and GD curves (IR/peak argmax): downstream DE comparisons, threshold or argmax can flip on last bits. Pre-BA spectra/levels/target, configured XO/filter values, top PEQ and output-axis identities remain gated."
            );
        }
        assert_eq!(result.rc_auto, o["rc_auto"].as_bool().unwrap());
        compare(
            &format!("{name}/pre_ba"),
            &[result.ref_level, result.rc_hi],
            &[number(&o["ref_level"]), number(&o["rc_hi"])],
            true,
        );
        assert_eq!(
            serde_json::to_value(result.mains.iter().map(|m| &m.role).collect::<Vec<_>>()).unwrap(),
            o["roles"]
        );
        compare(
            &format!("{name}/chain"),
            &[
                result.chain.lift_ms,
                result.chain.latency_ms,
                result.chain.main_extra_ms,
            ],
            &[
                number(&o["lift_ms"]),
                number(&o["latency_ms"]),
                number(&o["main_extra_ms"]),
            ],
            gate,
        );
        compare(
            &format!("{name}/target_display"),
            &result.target_display,
            &fx.f64s(&o["target_display"]),
            true,
        );
        compare_value(
            &format!("{name}/schroeder_hz"),
            &serde_json::json!(result.schroeder_hz),
            &o["schroeder_hz"],
            true,
        );
        let target: Vec<_> = design_freqs()
            .iter()
            .enumerate()
            .filter(|(i, f)| ((15.0..=600.0).contains(*f) && i % 8 == 0) || i % 257 == 0)
            .map(|(i, _)| result.target_db[i])
            .collect();
        compare(
            &format!("{name}/target"),
            &target,
            &fx.f64s(&o["target"]),
            true,
        );
        assert_eq!(result.adapter_notes, Vec::<String>::new());
        compare_value(
            &format!("{name}/notes"),
            &Value::Array(
                result
                    .notes
                    .iter()
                    .filter(|note| !matches!(note, crate::notes::Note::PairPhase { .. }))
                    .map(note_value)
                    .collect(),
            ),
            &o["typed_notes"],
            gate,
        );
        // Pre-BA diagnostics do not depend on any optimizer decisions.
        for (i, note) in result.notes.iter().enumerate() {
            if matches!(
                note,
                crate::notes::Note::LiftCapped { .. }
                    | crate::notes::Note::SubFilters { .. }
                    | crate::notes::Note::RcLimit { .. }
            ) {
                compare_value(
                    &format!("{name}/notes/{i}"),
                    &note_value(note),
                    &o["typed_notes"][i],
                    true,
                );
            }
        }
        assert_eq!(result.chain.sample_rate, 48000);
        if gate {
            assert_eq!(
                serde_json::json!(result.chain.sub_bus_peq),
                o["sub_bus_peq"]
            );
        }
        let kinds: Vec<_> = result
            .notes
            .iter()
            .filter(|note| !matches!(note, crate::notes::Note::PairPhase { .. }))
            .map(|n| match n {
                crate::notes::Note::PolarityReversed { .. } => "PolarityReversed",
                crate::notes::Note::PolaritySplit { .. } => "PolaritySplit",
                crate::notes::Note::PairPhase { .. } => "PairPhase",
                crate::notes::Note::LowProtect { .. } => "LowProtect",
                crate::notes::Note::LiftCapped { .. } => "LiftCapped",
                crate::notes::Note::SubFilters { .. } => "SubFilters",
                crate::notes::Note::RcLimit { .. } => "RcLimit",
                crate::notes::Note::RcBands { .. } => "RcBands",
                crate::notes::Note::RcRangeCrossed { .. } => "RcRangeCrossed",
                crate::notes::Note::LfAlign { .. } => "LfAlign",
                crate::notes::Note::ModeDecay { .. } => "ModeDecay",
                crate::notes::Note::HfPhase { .. } => "HfPhase",
                crate::notes::Note::DipLimit { .. } => "DipLimit",
                crate::notes::Note::InputHpRemoved => "InputHpRemoved",
                crate::notes::Note::Latency { .. } => "Latency",
                crate::notes::Note::PhaseStrength { .. } => "PhaseStrength",
                crate::notes::Note::PhaseBand { .. } => "PhaseBand",
                crate::notes::Note::LongModeBoost { .. } => "LongModeBoost",
                crate::notes::Note::GdCuts { .. } => "GdCuts",
                crate::notes::Note::BaCost { .. } => "BaCost",
                crate::notes::Note::BaBusPass { .. } => "BaBusPass",
                crate::notes::Note::BaManual => "BaManual",
                crate::notes::Note::LayoutFallback { .. } => "LayoutFallback",
                crate::notes::Note::Layout { .. } => "Layout",
                crate::notes::Note::TwoWay { .. } => "TwoWay",
                crate::notes::Note::BusGainAnchored { .. } => "BusGainAnchored",
                crate::notes::Note::Mimo { .. } => "Mimo",
            })
            .collect();
        if gate {
            assert_eq!(serde_json::to_value(kinds).unwrap(), o["note_kinds"]);
        }
        let sub = result.subs.as_ref().unwrap();
        compare("bus_gain", &[sub.bus_gain], &[number(&o["bus_gain"])], gate);
        assert_eq!(sub.rows.len(), o["sub_rows"].as_array().unwrap().len());
        for ((role, row), expected) in sub.rows.iter().zip(o["sub_rows"].as_array().unwrap()) {
            assert!(result.chain.subs.iter().any(|s| &s.role == role));
            if gate {
                assert_eq!(i64::from(row.polarity), expected[2].as_i64().unwrap());
            }
            compare_value(
                "sub/internal_row",
                &serde_json::json!([row.gain_db, row.delay_ms, row.polarity, row.allpass]),
                expected,
                gate,
            );
        }
        let layouts = sub.layout_info.iter().map(|(name, info)| {
            serde_json::json!([name, {
                "kind": match info.kind { crate::input::LayoutKind::Dba => "dba", crate::input::LayoutKind::Multi => "multi" },
                "members": info.members, "gains": info.gains.iter().cloned().collect::<BTreeMap<_, _>>(),
                "front": info.front, "rear": info.rear, "rear_ms": info.rear_ms,
                "auto_ms": info.auto_ms, "trim_ms": info.trim_ms, "min_ms": info.min_ms, "peq": info.peq
            }])
        }).collect::<Vec<_>>();
        compare_value(
            "layout_info",
            &serde_json::json!(layouts),
            &o["layout_info"],
            gate,
        );
        assert_eq!(sub.plan.is_some(), !o["plan"].is_null());
        if let Some(plan) = &sub.plan {
            for (key, v) in [
                ("fixed", serde_json::json!(plan.fixed)),
                ("auto", serde_json::json!(plan.auto)),
                ("gain_anchored", serde_json::json!(plan.gain_anchored)),
                (
                    "bundles",
                    serde_json::json!(plan.bundles.iter().cloned().collect::<BTreeMap<_, _>>()),
                ),
            ] {
                assert_eq!(v, o["plan"][key], "{name}/plan/{key}");
            }
        }
        if gate {
            assert_eq!(
                i64::from(sub.bus_polarity),
                o["bus_polarity"].as_i64().unwrap()
            );
        }
        compare(
            "bus_delay",
            &[sub.bus_delay_ms],
            &[number(&o["bus_delay_ms"])],
            gate,
        );
        compare(
            "sub_level",
            &[sub.sub_level_db.unwrap()],
            &[number(&o["sub_level_db"])],
            gate,
        );
        complex(&fx, "sub_sum", &sub.sum_at_reference, &o["sub_sum"], gate);
        assert_eq!(result.chain.subs.len(), o["subs"].as_array().unwrap().len());
        for (s, expected) in result.chain.subs.iter().zip(o["subs"].as_array().unwrap()) {
            assert_eq!(s.hp_type.name(), expected["hp_type"].as_str().unwrap());
            assert_eq!(s.lp_type.name(), expected["lp_type"].as_str().unwrap());
            assert_eq!(s.hp_hz, number(&expected["hp_hz"]));
            assert_eq!(s.lp_hz, number(&expected["lp_hz"]));
            if gate {
                assert_eq!(serde_json::json!(s.peq), expected["peq"]);
            }
            compare_value(
                "sub/allpass",
                &serde_json::json!(s.allpass),
                &expected["allpass"],
                gate,
            );
            assert_eq!(s.role, expected["role"].as_str().unwrap());
            if gate {
                assert_eq!(s.mode, expected["mode"].as_str().unwrap());
                assert_eq!(
                    i64::from(s.polarity),
                    expected["polarity"].as_i64().unwrap()
                );
                assert_eq!(s.hp_type.name(), expected["hp_type"].as_str().unwrap());
                assert_eq!(s.lp_type.name(), expected["lp_type"].as_str().unwrap());
                assert_eq!(s.peq.len(), expected["peq"].as_array().unwrap().len());
                assert_eq!(
                    s.allpass.len(),
                    expected["allpass"].as_array().unwrap().len()
                );
            }
            compare(
                "sub scalars",
                &[s.gain_db, s.delay_ms, s.hp_hz, s.lp_hz],
                &[
                    number(&expected["gain_db"]),
                    number(&expected["delay_ms"]),
                    number(&expected["hp_hz"]),
                    number(&expected["lp_hz"]),
                ],
                gate,
            );
        }
        for main in &result.mains {
            let role = Fixture::load("engine_design", &format!("{name}_{}", main.role));
            let out = role.outputs();
            for (key, h) in [
                ("before", &main.before),
                ("combined", &main.combined),
                ("after", &main.after),
                ("F", &main.response),
            ] {
                complex(
                    &role,
                    &format!("{name}/{}/{key}", main.role),
                    h,
                    &out[key],
                    gate || key == "before",
                );
            }
            assert_eq!(main.top_response.is_some(), !out["top_P"].is_null());
            if let Some(p) = &main.top_response {
                complex(&role, "top_P", p, &out["top_P"], true);
            }
            let channel = result
                .chain
                .mains
                .iter()
                .find(|c| c.role == main.role)
                .unwrap();
            assert_eq!(channel.xo_hz, out["channel"]["xo_hz"].as_f64());
            assert_eq!(
                serde_json::json!(channel.top_peq),
                out["channel"]["top_peq"]
            );
            assert_eq!(main.xo_hz, channel.xo_hz);
            assert_eq!(main.align_delay_ms, channel.align_delay_ms);
            compare(
                "main/align_delay",
                &[main.align_delay_ms],
                &[number(&o["align_delay_ms"][&main.role])],
                true,
            );
            assert_eq!(main.gain_db, channel.gain_db);
            assert_eq!(
                channel.delay_ms,
                channel.align_delay_ms + result.chain.main_extra_ms
            );
            compare(
                "main/gain",
                &[channel.gain_db],
                &[number(&out["channel"]["gain_db"])],
                true,
            );
            compare(
                "main/delay",
                &[channel.delay_ms],
                &[number(&out["channel"]["delay_ms"])],
                gate,
            );
            compare(
                "main/phase_strength",
                &[main.phase_strength],
                &[number(&out["phase_strength"])],
                gate,
            );
            compare_value(
                "main/phase_band",
                &serde_json::json!(main.phase_band),
                &out["phase_band"],
                gate,
            );
            if gate {
                assert_eq!(serde_json::json!(channel.input_peq), out["channel"]["peq"]);
                assert_eq!(main.phase_frac_used, out["phase_frac_used"].as_f64());
                assert_eq!(
                    channel.fir.len(),
                    out["channel"]["fir"]["length"].as_u64().unwrap() as usize
                );
                assert_eq!(
                    channel.input_peq.len(),
                    out["channel"]["peq"].as_array().unwrap().len()
                );
            }
            let peak = out["channel"]["fir_peak"].as_u64().unwrap() as usize;
            if gate {
                let actual_peak = channel.fir.iter().enumerate().fold(0, |best, (i, value)| {
                    if value.abs() > channel.fir[best].abs() {
                        i
                    } else {
                        best
                    }
                });
                assert_eq!(actual_peak, peak, "{name}/{}/FIR peak", main.role);
            }
            let samples: Vec<_> = channel
                .fir
                .iter()
                .enumerate()
                .filter(|(i, _)| i.abs_diff(peak) <= 512 || i % 64 == 0)
                .map(|(_, v)| *v)
                .collect();
            compare(
                "fir",
                &samples,
                &role.f64s(&out["channel"]["fir_samples"]),
                gate,
            );
            let scores = result.scores.iter().find(|s| s.role == main.role).unwrap();
            for (when, m) in [("before", &scores.before), ("after", &scores.after)] {
                for (key, v) in metrics(m) {
                    compare(
                        &format!("{name}/{}/{when}/{key}", main.role),
                        &[v],
                        &[number(&out["metrics"][when][key])],
                        gate || (when == "before" && (oracle_libm() || key == "level")),
                    );
                }
            }
            for (key, v) in [
                ("spl_before", &scores.spl_before),
                ("spl_after", &scores.spl_after),
                ("gd_before", &scores.gd_before),
                ("gd_after", &scores.gd_after),
            ] {
                compare(
                    key,
                    v,
                    &role.f64s(&out["curves"][key]),
                    gate || key == "spl_before" || (key == "gd_before" && oracle_libm()),
                );
            }
        }
        eprintln!(
            "MEASURE design {name} elapsed={:?} gate={gate}",
            started.elapsed()
        );
    }
}
#[test]
fn simulator_matches_recorded_stages() {
    for name in ["dolby", "room_dba"] {
        let d = replay(name);
        let case = cases::load(&crate::tests::Oracle, name);
        let setup = crate::setup::Setup::new(&case.config);
        let prep = crate::measurement::prepare(&case.measurements, &case.config, &setup).unwrap();
        let filters = d
            .chain
            .subs
            .iter()
            .filter(|s| s.hp_hz > 0.0 || s.lp_hz > 0.0 || !s.peq.is_empty())
            .map(|s| {
                (
                    s.role.clone(),
                    crate::setup::SubFilter {
                        hp_hz: s.hp_hz,
                        hp_type: s.hp_type,
                        lp_hz: s.lp_hz,
                        lp_type: s.lp_type,
                        peq: s.peq.clone(),
                    },
                )
            })
            .collect::<Vec<_>>();
        let h =
            crate::measurement::long_spectra(&case.measurements, &prep, &filters, 500.0).unwrap();
        for call in Fixture::load("engine_design", &format!("{name}_stages")).calls() {
            let role = call.inputs()["role"].as_str().unwrap();
            let p = call.inputs()["position"].as_u64().unwrap() as u32;
            let s = crate::chain::stage_responses(&d, role, &h, p).unwrap();
            for (key, v) in [
                ("top_xo", &s.top_xo),
                ("combined", &s.combined),
                ("final", &s.output),
            ] {
                complex(&call, key, v, &call.outputs()[key], oracle_libm());
            }
            assert_eq!(s.sub_xo.is_some(), call.outputs().get("sub_xo").is_some());
            if let Some(sub) = s.sub_xo {
                complex(
                    &call,
                    "sub_xo",
                    &sub,
                    &call.outputs()["sub_xo"],
                    oracle_libm(),
                );
            }
            assert_eq!(
                crate::chain::input_response(&d, role, &h, p).unwrap(),
                s.output
            );
        }
        assert!(crate::chain::stage_responses(&d, "missing", &h, 1).is_none());
    }
}

#[test]
fn design_memory_refusal_preserves_requested_and_total_bytes() {
    use secs_compute::{CancelToken, MemoryBudget, NoProgress};
    let case = cases::load(&crate::tests::Oracle, "room_dba");
    let ctx = Context::new(
        1,
        MemoryBudget::new(1024),
        Arc::new(NoProgress),
        CancelToken::new(),
    );
    let error = crate::design(
        &DesignRequest {
            measurements: &case.measurements,
            config: &case.config,
            tuning: &case.tuning,
            subs_only: false,
            adapter_notes: &[],
        },
        &ctx,
        &*design::production_fitters(&ctx),
    )
    .unwrap_err();
    assert!(
        matches!(error, crate::EngineError::Memory { requested, total: 1024 } if requested > 1024),
        "a 1024-byte budget must return structured requested and total bytes: {error:?}"
    );
}

#[test]
fn design_missing_reference_sub_returns_structured_error() {
    let mut case = cases::load(&crate::tests::Oracle, "room_manual");
    let role = case.config.subs[0].clone();
    let position = case.config.main_position;
    case.measurements
        .positions
        .iter_mut()
        .find(|(p, _)| *p == position)
        .unwrap()
        .1
        .retain(|(r, _)| r != &role);
    let ctx = Context::serial();
    let error = crate::design(
        &DesignRequest {
            measurements: &case.measurements,
            config: &case.config,
            tuning: &case.tuning,
            subs_only: false,
            adapter_notes: &[],
        },
        &ctx,
        &*design::production_fitters(&ctx),
    )
    .unwrap_err();
    assert!(matches!(error, crate::EngineError::MissingSubMeasurement {
        position: actual, role: missing,
    } if actual == position && missing == role));
}

#[test]
fn design_rejects_invalid_settings_before_allocation() {
    use secs_compute::{CancelToken, MemoryBudget, NoProgress};
    let case = cases::load(&crate::tests::Oracle, "room_manual");
    let mut bad = Vec::new();
    for volume in [-1.0, f64::NAN, f64::INFINITY] {
        let mut config = case.config.clone();
        config.room_volume_m3 = Some(volume);
        bad.push(("room_volume_m3 ".to_owned(), config));
    }
    let mut config = case.config.clone();
    config.max_boost_db = f64::NAN;
    bad.push(("max_boost_db ".into(), config));
    let mut config = case.config.clone();
    config.lift_ms = 201.0;
    bad.push(("lift_ms ".into(), config));
    let mut config = case.config.clone();
    config.rc_range = (500.0, Some(100.0));
    bad.push(("rc_range ".into(), config));
    let mut config = case.config.clone();
    config.peq_bands = Some(usize::MAX);
    bad.push(("peq_bands ".into(), config));
    let mut config = case.config.clone();
    let (role, sub) = config.sub_manual.first_mut().expect("manual sub fixture");
    sub.hp_hz = 100.0;
    sub.lp_hz = 50.0;
    let field = format!("sub_manual.{role}.hp_hz ");
    bad.push((field, config));
    let mut config = case.config.clone();
    config.rc_hi_transition = 3;
    config.rc_range.1 = Some(300.0);
    bad.push(("rc_hi_transition ".into(), config));
    let mut failures = Vec::new();
    for (prefix, config) in bad {
        let context = Context::new(
            1,
            MemoryBudget::new(1024),
            Arc::new(NoProgress),
            CancelToken::new(),
        );
        let result = design::design(
            &DesignRequest {
                measurements: &case.measurements,
                config: &config,
                tuning: &case.tuning,
                subs_only: false,
                adapter_notes: &[],
            },
            &context,
            &*design::production_fitters(&context),
        );
        // The filter order has a variant of its own, with the same message.
        let refused = matches!(
            &result,
            Err(error @ (crate::EngineError::Input(_) | crate::EngineError::SubFilterOrder { .. }))
                if error.to_string().starts_with(&format!("invalid input: {prefix}"))
        );
        if !refused {
            failures.push(format!("{prefix}: {:?}", result.err()));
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
    for lift_ms in [0.0, 8.0, 28.0, 198.0] {
        let mut config = case.config.clone();
        config.lift_ms = lift_ms;
        assert!(design::check_config(&config).is_ok(), "{lift_ms}");
    }
    let mut config = case.config.clone();
    config.rc_range.0 = 10.0;
    assert!(design::check_config(&config).is_ok());
    for peq_bands in [None, Some(0), Some(16), Some(64)] {
        config.peq_bands = peq_bands;
        assert!(design::check_config(&config).is_ok(), "{peq_bands:?}");
    }
    for volume in [None, Some(0.0), Some(120.0)] {
        config.room_volume_m3 = volume;
        assert!(design::check_config(&config).is_ok(), "{volume:?}");
    }
}

#[test]
fn room_volume_predicate_ignores_zero_and_nonfinite() {
    let mut config = cases::load(&crate::tests::Oracle, "room").config;
    for volume in [
        None,
        Some(0.0),
        Some(-1.0),
        Some(f64::NAN),
        Some(f64::INFINITY),
    ] {
        config.room_volume_m3 = volume;
        assert_eq!(crate::levels::room_volume(&config), None, "{volume:?}");
    }
    config.room_volume_m3 = Some(120.0);
    assert_eq!(crate::levels::room_volume(&config), Some(120.0));
}

/// A main with a crossover is corrected as if a position without every sub had
/// not measured it. Averaging the bare main there raised the bass by several dB.
#[test]
fn rc_skips_positions_without_every_sub() {
    let case = cases::load(&crate::tests::Oracle, "room");
    let ctx = Context::serial();
    let run = |measurements: &crate::MeasurementSet, config: &crate::EngineConfig| {
        crate::design(
            &DesignRequest {
                measurements,
                config,
                tuning: &case.tuning,
                subs_only: false,
                adapter_notes: &[],
            },
            &ctx,
            &*design::production_fitters(&ctx),
        )
        .unwrap()
    };
    let others = || case.measurements.positions.iter().map(|(p, _)| *p).skip(1);
    assert_eq!(case.measurements.positions[0].0, case.config.main_position);
    // One position of several, then every one but the reference.
    for incomplete in [vec![others().next().unwrap()], others().collect()] {
        let without = |gone: &dyn Fn(&str) -> bool| {
            let mut set = case.measurements.clone();
            for (position, roles) in &mut set.positions {
                roles.retain(|(role, _)| !incomplete.contains(position) || !gone(role));
            }
            set
        };
        let partial = run(&without(&|role| role == "SW2"), &case.config);
        let is_main = |role: &str| case.config.mains.iter().any(|main| main == role);
        let expected = run(
            &without(&|role| role == "SW2" || is_main(role)),
            &case.config,
        );
        assert_eq!(partial.ref_level.to_bits(), expected.ref_level.to_bits());
        assert_eq!(
            serde_json::to_value(partial.signal_chain()).unwrap(),
            serde_json::to_value(expected.signal_chain()).unwrap(),
            "{incomplete:?}"
        );
    }
    // Without a crossover the main plays alone, so no sub is missing.
    let mut config = case.config.clone();
    config.xo.clear();
    let mut set = case.measurements.clone();
    set.positions[1].1.retain(|(role, _)| role != "SW2");
    let (partial, full) = (run(&set, &config), run(&case.measurements, &config));
    for (partial, full) in partial.mains.iter().zip(&full.mains) {
        assert_eq!(partial.gain_db.to_bits(), full.gain_db.to_bits());
        assert!(partial.response == full.response, "{}", partial.role);
    }
}

#[test]
fn inactive_sub_filters_do_not_block_design() {
    let mut config = cases::load(&crate::tests::Oracle, "room_manual").config;
    let (role, sub) = &mut config.sub_manual[0];
    (sub.hp_hz, sub.lp_hz) = (90.0, 80.0);
    let role = &role.clone();
    let result = design::check_config(&config);
    assert!(
        matches!(&result, Err(crate::EngineError::SubFilterOrder { role: r, .. }) if *r == *role)
    );
    config.subs.retain(|r| r != role);
    design::check_config(&config).unwrap();
}

#[test]
fn active_manual_sub_values_must_be_finite() {
    let mut config = cases::load(&crate::tests::Oracle, "room_manual").config;
    config.sub_manual[0].1.delay_ms = f64::NAN;
    assert!(matches!(
        design::check_config(&config),
        Err(crate::EngineError::Input(_))
    ));
}

#[test]
fn calibrate_rejects_bad_manual_filters_before_design() {
    use secs_compute::{CancelToken, MemoryBudget, NoProgress};
    use secs_types::calibration::{CalibrationSettings, SubEntry};

    let case = cases::load(&crate::tests::Oracle, "room_manual");
    let role = &case.config.subs[0];
    let view = crate::ProjectView {
        groups: &case.config.groups,
        project_xo: &case.config.xo,
        target: &case.config.target,
        inverted: &[],
    };
    let ctx = Context::new(
        1,
        MemoryBudget::new(1024),
        Arc::new(NoProgress),
        CancelToken::new(),
    );
    for (field, hz, q, db) in [
        ("peq", 60.0, 0.0, 3.0),
        ("peq", 9.9, 1.0, 3.0),
        ("peq", 501.0, 1.0, 3.0),
        ("peq", 60.0, 20.01, 3.0),
        ("peq", 60.0, 1.0, -30.1),
        ("peq", 60.0, 1.0, 12.1),
        ("peq", 60.0, 1.0, f64::INFINITY),
        ("allpass", 0.0, 1.0, 0.0),
        ("allpass", 80.0, 0.09, 0.0),
        ("allpass", 80.0, f64::NAN, 0.0),
    ] {
        let mut sub = SubEntry {
            mode: "fixed".into(),
            ..Default::default()
        };
        if field == "peq" {
            sub.peq.push((hz, q, db));
        } else {
            sub.allpass.push((hz, q));
        }
        let settings = CalibrationSettings {
            subs_manual: vec![(role.clone(), sub)],
            ..Default::default()
        };
        let error = crate::calibrate(
            &crate::CalibrationRequest {
                view: &view,
                irs: &case.measurements,
                settings: &settings,
                subs_only: true,
            },
            &ctx,
        )
        .unwrap_err();
        assert!(
            matches!(&error, crate::EngineError::Input(message)
                if message.starts_with(&format!("sub_manual.{role}.{field}"))),
            "{field}: {hz} {q} {db}: {error}"
        );
    }
    let mut config = case.config;
    let sub = &mut config.sub_manual[0].1;
    sub.allpass = vec![(10.0, 0.1), (500.0, 20.0)];
    sub.peq = vec![(10.0, 20.0, -30.0), (500.0, 0.1, 12.0)];
    design::check_config(&config).unwrap();
}

#[test]
fn calibrate_refuses_nonfinite_filtered_response_from_finite_input() {
    let mut case = cases::load(&crate::tests::Oracle, "room_manual");
    let role = &case.config.subs[0];
    let sub = case.measurements.positions[0]
        .1
        .iter_mut()
        .find(|(r, _)| r == role)
        .unwrap();
    // The samples and the filter are valid in isolation. Together the 12 dB
    // peak near 60 Hz overflows the filtered spectrum.
    sub.1.samples = crate::Samples::F64(vec![f64::MAX / 2.0].into());
    let settings = secs_types::calibration::CalibrationSettings {
        subs_manual: vec![(
            role.clone(),
            secs_types::calibration::SubEntry {
                peq: vec![(60.0, 1.0, 12.0)],
                ..Default::default()
            },
        )],
        ..Default::default()
    };
    let error = crate::calibrate(
        &crate::CalibrationRequest {
            view: &crate::ProjectView {
                groups: &case.config.groups,
                project_xo: &case.config.xo,
                target: &case.config.target,
                inverted: &[],
            },
            irs: &case.measurements,
            settings: &settings,
            subs_only: true,
        },
        &Context::serial(),
    )
    .unwrap_err();
    assert!(
        matches!(&error, crate::EngineError::Input(message)
            if message.contains(role) && message.contains("non-finite response")),
        "{error}"
    );
}

#[test]
fn bundle_layout_rear_trim_must_be_finite() {
    let mut config = cases::load(&crate::tests::Oracle, "room_dba").config;
    for trim in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        config.bundle_layouts[0].1.rear_trim_ms = trim;
        assert!(
            matches!(
                design::check_config(&config),
                Err(crate::EngineError::Input(ref message))
                    if message.contains("bundle_layouts.") && message.contains("rear_trim_ms")
            ),
            "{trim}"
        );
    }
}
