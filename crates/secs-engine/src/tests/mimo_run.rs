//! P17a: recorded-support assembly isolates P16 fitting from run/export parity.
use super::{cases, design};
use crate::{
    C, MimoDesign, Note, Tuning,
    mimo::{
        self, IirSupport,
        run::{self, Support, Supports},
    },
    notes::MimoOracleText,
};
use secs_compute::{CancelToken, Context, MemoryBudget, Progress, ProgressSink};
use secs_dsp::fft;
use secs_oracle::{Fixture, number, oracle_libm};
use secs_types::{
    calibration::{CalibrationSettings, SubEntry},
    chain::{MimoFilter, MimoPaths},
};
use serde_json::Value;
use std::sync::{Arc, Mutex};

fn pairs(v: &Value) -> impl Iterator<Item = (&str, &Value)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| (v[0].as_str().unwrap(), &v[1]))
}
fn ideal(fx: &Fixture) -> MimoDesign {
    let v = &fx.outputs()["ideal"];
    MimoDesign {
        fs_low: number(&v["fs_low"]),
        ranges: pairs(&v["ranges"])
            .map(|(r, v)| {
                (
                    r.into(),
                    (!v.is_null()).then(|| (number(&v[0]), number(&v[1]))),
                )
            })
            .collect(),
        supports: pairs(&v["supports"])
            .map(|(r, v)| {
                (
                    r.into(),
                    pairs(v)
                        .map(|(r, taps)| (r.into(), fx.f64s(taps)))
                        .collect(),
                )
            })
            .collect(),
        level_db: pairs(&v["level_db"])
            .map(|(r, v)| (r.into(), number(v)))
            .collect(),
        notes: v["notes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .filter(|n| !n.starts_with("FIR 서포트") && !n.starts_with("입력당 서포트"))
            .map(|text| {
                let note = if text.starts_with("서포트 대역 ") {
                    crate::MimoNote::SupportRanges {
                        ranges: pairs(&v["ranges"])
                            .map(|(role, range)| crate::notes::RoleNote {
                                role: role.into(),
                                value: (!range.is_null()).then(|| crate::notes::Band {
                                    lo_hz: number(&range[0]),
                                    hi_hz: number(&range[1]),
                                }),
                            })
                            .collect(),
                    }
                } else {
                    // The recorded-support fixture carries only rounded legacy
                    // guard text and no cause; this adapter is test-only, never
                    // service code, and the run compares the legacy text alone.
                    let (role, text) = text.split_once(": ").unwrap();
                    let cause = crate::GuardCause {
                        rejected_db: 0.0,
                        band_position: None,
                        tail_position: None,
                        band: None,
                        tail: None,
                    };
                    if text == "MIMO 끔(악화)" {
                        crate::MimoNote::GuardDisabled {
                            role: role.into(),
                            support: None,
                            cause,
                        }
                    } else {
                        let gain_db = text
                            .strip_prefix("대역 늦은 에너지 악화로 서포트 ")
                            .unwrap()
                            .strip_suffix(" dB")
                            .unwrap()
                            .parse()
                            .unwrap();
                        crate::MimoNote::GuardReduced {
                            role: role.into(),
                            gain_db,
                            cause,
                        }
                    }
                };
                assert_eq!(note.oracle_text(), text);
                Note::Mimo { note }
            })
            .collect(),
    }
}
fn supports(fx: &Fixture, ideal: &MimoDesign) -> Supports {
    if fx.inputs()["fir"].as_bool().unwrap() {
        return run::fir_supports(ideal);
    }
    pairs(&fx.outputs()["supports"])
        .map(|(r, v)| {
            (
                r.into(),
                pairs(v)
                    .map(|(r, s)| {
                        (
                            r.into(),
                            Support::Iir(IirSupport {
                                gain_db: number(&s["gain_db"]),
                                delay_ms: number(&s["delay_ms"]),
                                polarity: s["polarity"].as_i64().unwrap() as i8,
                                peq: serde_json::from_value(s["peq"].clone()).unwrap(),
                                allpass: serde_json::from_value(s["allpass"].clone()).unwrap(),
                            }),
                        )
                    })
                    .collect(),
            )
        })
        .collect()
}
fn paths(fx: &Fixture) -> MimoPaths {
    let mut v = fx.outputs()["paths"].clone();
    for path in v["paths"].as_array_mut().unwrap() {
        if let Some(fir) = path["filter"].get_mut("Fir") {
            fir["taps_48k"] = serde_json::json!(fx.f64s(&fir["taps_48k"]));
        }
    }
    serde_json::from_value(v).unwrap()
}
#[test]
fn fresh_settings_cap_supports_but_direct_requests_remain_unlimited() {
    let fresh = CalibrationSettings::new_project();
    assert!(fresh.dip_limit);
    assert_eq!(
        run::MimoKey::from_settings(&fresh).request().max_supports,
        Some(4)
    );
    let legacy = CalibrationSettings::default();
    assert!(!legacy.dip_limit);
    assert_eq!(
        run::MimoKey::from_settings(&legacy).request().max_supports,
        None
    );
    assert_eq!(mimo::MimoRequest::default().max_supports, None);
}

fn settings(fir: bool) -> CalibrationSettings {
    CalibrationSettings {
        mimo_on: true,
        mimo_fir: fir,
        mimo_max_supports: 0,
        ..CalibrationSettings::default()
    }
}
fn error(got: &[f64], expected: &[f64]) -> f64 {
    super::max_abs_diff(got, expected)
}
fn relative(got: &[f64], expected: &[f64]) -> f64 {
    error(got, expected) / expected.iter().map(|v| v.abs()).fold(1e-30, f64::max)
}
fn measure(label: &str, got: f64, limit: f64, downstream: bool) {
    eprintln!(
        "MEASURE MIMO_RUN {label} error={got:.12e} limit={limit:.12e}{}",
        if downstream && !oracle_libm() {
            " REPORT_OFFLIBM"
        } else {
            ""
        }
    );
    assert!(got.is_finite());
    if !downstream || oracle_libm() {
        assert!(got <= limit, "{label}: {got} > {limit}");
    }
}
fn compare_paths(got: &MimoPaths, expected: &MimoPaths, tolerance: f64, downstream: bool) {
    assert_eq!(got.fsiso, expected.fsiso);
    if downstream && !oracle_libm() {
        eprintln!(
            "MIMO_RUN_OFFLIBM path order got={:?} expected={:?}",
            got.paths
                .iter()
                .map(|p| (&p.input, &p.support))
                .collect::<Vec<_>>(),
            expected
                .paths
                .iter()
                .map(|p| (&p.input, &p.support))
                .collect::<Vec<_>>()
        );
        return;
    }
    assert_eq!(got.paths.len(), expected.paths.len());
    for (g, e) in got.paths.iter().zip(&expected.paths) {
        assert_eq!((&g.input, &g.support), (&e.input, &e.support));
        measure("path low", (g.low_hz - e.low_hz).abs(), 1e-12, downstream);
        measure("path delay", (g.delay_ms - e.delay_ms).abs(), 1e-12, true);
        match (&g.filter, &e.filter) {
            (MimoFilter::Fir { taps_48k: g }, MimoFilter::Fir { taps_48k: e }) => {
                measure("path FIR", relative(g, e), tolerance, downstream)
            }
            (MimoFilter::FirLowRate { taps_low, fs_low }, MimoFilter::Fir { taps_48k }) => {
                let materialized = secs_dsp::fir::lowrate_to_48k(taps_low, *fs_low);
                measure(
                    "path FIR",
                    relative(&materialized, taps_48k),
                    tolerance,
                    downstream,
                )
            }
            (g, e) => assert_eq!(g, e),
        }
    }
}
fn compare_curves(fx: &Fixture, run: &mimo::MimoRun, tolerance: f64) {
    let indices: Vec<_> = fx
        .f64s(&fx.inputs()["indices"])
        .iter()
        .map(|v| *v as usize)
        .collect();
    for (name, got) in [("final", &run.final_resp), ("applied", &run.applied)] {
        let rows: Vec<_> = pairs(&fx.outputs()[name]).collect();
        assert_eq!(rows.len(), got.len());
        for ((r, h), (er, ev)) in got.iter().zip(rows) {
            assert_eq!(r, er);
            let e: Vec<C> = fx
                .c128s(ev)
                .iter()
                .map(|&(re, im)| C::new(re, im))
                .collect();
            let scale = e.iter().map(|v| v.norm()).fold(1e-30, f64::max);
            let diff = indices
                .iter()
                .zip(&e)
                .map(|(&k, e)| (h[k] - e).norm())
                .fold(0., f64::max)
                / scale;
            measure(
                &format!("{} {name} {r}", fx.inputs()["case"]),
                diff,
                tolerance,
                true,
            );
        }
    }
    for ((r, h), (er, ev)) in run.spl_mimo.iter().zip(pairs(&fx.outputs()["spl_mimo"])) {
        assert_eq!(r, er);
        measure(
            &format!("{} SPL {r}", fx.inputs()["case"]),
            error(h, &fx.f64s(ev)),
            tolerance,
            true,
        );
    }
}

#[test]
fn mimo_run_assemble_recorded_supports_matches_oracle() {
    for name in ["room_dba", "room_filters"] {
        let case = cases::load(&crate::tests::Oracle, name);
        let d = design::replay(name);
        for fir in [false, true] {
            let fx = Fixture::load(
                "engine_mimo_run",
                &format!("{name}_{}", mimo::kind_text(fir).to_lowercase()),
            );
            let ideal = ideal(&fx);
            let key = mimo::MimoKey::from_settings(&settings(fir));
            let run = run::assemble(
                &d,
                &case.measurements,
                &case.config,
                &ideal,
                supports(&fx, &ideal),
                key,
                &Context::serial(),
            )
            .unwrap();
            compare_paths(&run.paths, &paths(&fx), 1e-12, false);
            compare_curves(&fx, &run, 1e-9);
            assert_eq!(
                serde_json::json!([
                    run.key.fsiso,
                    run.key.f_low,
                    run.key.exclude,
                    run.key.max_supports,
                    run.key.fir
                ]),
                fx.outputs()["key"]
            );
            let notes: Vec<_> = run
                .notes
                .iter()
                .map(|n| match n {
                    Note::Mimo { note } => note.oracle_text(),
                    _ => panic!("unexpected note"),
                })
                .collect();
            assert_eq!(serde_json::json!(notes), fx.outputs()["notes"]);
            for row in fx.outputs()["budgets"].as_array().unwrap() {
                assert_eq!(
                    mimo::fir_budget_text(&run, row[0].as_u64().unwrap() as usize),
                    row[1].as_str().unwrap()
                );
            }
        }
    }
}

#[test]
fn mimo_scorecard_matches_applied_response_and_reports_late_energy() {
    let name = "room_dba";
    let case = cases::load(&crate::tests::Oracle, name);
    let design = design::replay(name);
    let fixture = Fixture::load("engine_mimo_run", "room_dba_iir");
    let ideal = ideal(&fixture);
    let run = run::assemble(
        &design,
        &case.measurements,
        &case.config,
        &ideal,
        supports(&fixture, &ideal),
        mimo::MimoKey::from_settings(&settings(false)),
        &Context::serial(),
    )
    .unwrap();
    let frequencies = crate::grid::design_freqs();
    let target = design.target.sample(
        &frequencies
            .iter()
            .map(|frequency| frequency.max(1.0))
            .collect::<Vec<_>>(),
    );
    assert_eq!(run.scorecard.len(), design.chain.mains.len());
    for (score, (role, response)) in run.scorecard.iter().zip(&run.applied) {
        assert_eq!(&score.role, role);
        assert_eq!(
            score.after_mimo,
            crate::scorecard::metrics(response, frequencies, &target, (100.0, 400.0)),
            "the scorecard must use the exact response exported to the MIMO mdat"
        );
    }
    assert!(run.scorecard.iter().any(|mimo| {
        let after = design
            .scores
            .iter()
            .find(|score| score.role == mimo.role)
            .unwrap()
            .after;
        mimo.after_mimo != after
    }));

    let calibration_late = crate::late_energy(&design).unwrap();
    let expected_rows = design.spectra.positions.len() * design.chain.mains.len();
    assert_eq!(calibration_late.len(), expected_rows);
    assert_eq!(run.late_energy.len(), expected_rows);
    let main_position = design.spectra.main_position;
    let expected_order: Vec<_> = design
        .spectra
        .positions
        .iter()
        .flat_map(|position| {
            design
                .chain
                .mains
                .iter()
                .map(move |main| (*position, main.role.as_str()))
        })
        .collect();
    assert_eq!(
        calibration_late
            .iter()
            .map(|row| (row.position, row.role.as_str()))
            .collect::<Vec<_>>(),
        expected_order
    );
    assert_eq!(
        run.late_energy
            .iter()
            .map(|row| (row.position, row.role.as_str()))
            .collect::<Vec<_>>(),
        expected_order
    );
    for main in &design.mains {
        let row = calibration_late
            .iter()
            .find(|row| row.position == main_position && row.role == main.role)
            .unwrap();
        assert_eq!(
            row.before_db.to_bits(),
            crate::decay::late_db_20_150(&main.before).to_bits()
        );
        assert_eq!(
            row.after_db.to_bits(),
            crate::decay::late_db_20_150(&main.after).to_bits()
        );
    }
    // Away from the main position the rows read the 2 s export view, as the
    // mdat's before/after items and MIMO do, not the fitting spectra.
    let view = design.replay.export_view(&design).unwrap();
    for row in calibration_late
        .iter()
        .filter(|row| row.position != main_position)
    {
        let before = view.spectra.get(row.position, &row.role).unwrap();
        let after = crate::stage_responses(&design, &row.role, &view.spectra, row.position)
            .unwrap()
            .output;
        assert_eq!(
            row.before_db.to_bits(),
            crate::decay::late_db_20_150(before).to_bits()
        );
        assert_eq!(
            row.after_db.to_bits(),
            crate::decay::late_db_20_150(&after).to_bits()
        );
    }
    // MIMO's response without its supports is the calibration's `after`, so
    // `after_mimo_db - after_db` is the effect of MIMO alone.
    for (role, base) in &run.final_resp {
        let after = calibration_late
            .iter()
            .find(|row| row.position == main_position && &row.role == role)
            .unwrap();
        let base_db = crate::decay::late_db_20_150(base);
        assert!(
            (base_db - after.after_db).abs() < 1e-4,
            "{role}: {base_db} vs {}",
            after.after_db
        );
    }
    let supported: std::collections::BTreeSet<_> = run
        .paths
        .paths
        .iter()
        .map(|path| path.input.as_str())
        .collect();
    for role in supported {
        let after = calibration_late
            .iter()
            .find(|row| row.position == main_position && row.role == role)
            .unwrap();
        let after_mimo = run
            .late_energy
            .iter()
            .find(|row| row.position == main_position && row.role == role)
            .unwrap();
        assert!(
            after_mimo.after_mimo_db < after.after_db,
            "{role}: {} !< {}",
            after_mimo.after_mimo_db,
            after.after_db
        );
    }

    eprintln!(
        "role\tin1_20_after\tin1_20_after_mimo\tgd_20_after\tgd_20_after_mimo\tlate_before\tlate_after\tlate_after_mimo"
    );
    for score in &design.scores {
        let mimo = run
            .scorecard
            .iter()
            .find(|row| row.role == score.role)
            .unwrap();
        let late = calibration_late
            .iter()
            .find(|row| row.position == main_position && row.role == score.role)
            .unwrap();
        let mimo_late = run
            .late_energy
            .iter()
            .find(|row| row.position == main_position && row.role == score.role)
            .unwrap();
        eprintln!(
            "{}\t{:.9}\t{:.9}\t{:.9}\t{:.9}\t{:.9}\t{:.9}\t{:.9}",
            score.role,
            score.after.in1_20,
            mimo.after_mimo.in1_20,
            score.after.gd_20,
            mimo.after_mimo.gd_20,
            late.before_db,
            late.after_db,
            mimo_late.after_mimo_db,
        );
    }
}

#[test]
fn mimo_scorecard_and_late_energy_are_deterministic_across_threads() {
    let name = "room_dba";
    let case = cases::load(&crate::tests::Oracle, name);
    let design = design::replay(name);
    let fixture = Fixture::load("engine_mimo_run", "room_dba_iir");
    let ideal = ideal(&fixture);
    let recorded_supports = supports(&fixture, &ideal);
    let default_threads = std::thread::available_parallelism().map_or(1, usize::from);
    let mut expected = None;
    for threads in [1, default_threads, 7] {
        let context = Context::new(
            threads,
            MemoryBudget::new(u64::MAX),
            Arc::new(secs_compute::NoProgress),
            CancelToken::new(),
        );
        let run = run::assemble(
            &design,
            &case.measurements,
            &case.config,
            &ideal,
            recorded_supports.clone(),
            mimo::MimoKey::from_settings(&settings(false)),
            &context,
        )
        .unwrap();
        let fields = (run.scorecard, run.late_energy);
        if let Some(expected) = &expected {
            assert_eq!(&fields, expected, "threads={threads}");
        } else {
            expected = Some(fields);
        }
    }
}

#[derive(Debug, Default)]
struct Events(Mutex<Vec<Progress>>);
impl ProgressSink for Events {
    fn report(&self, p: &Progress) {
        self.0.lock().unwrap().push(p.clone());
    }
}
#[test]
fn mimo_run_compute_fir_and_iir_end_to_end() {
    for name in ["room_dba", "room_filters"] {
        let case = cases::load(&crate::tests::Oracle, name);
        let d = design::replay(name);
        for fir in [false, true] {
            let fx = Fixture::load(
                "engine_mimo_run",
                &format!("{name}_{}", mimo::kind_text(fir).to_lowercase()),
            );
            let events = Arc::new(Events::default());
            let ctx = Context::new(
                1,
                MemoryBudget::new(512 * 1024 * 1024),
                events.clone(),
                CancelToken::new(),
            );
            // Invalid IIR tuning makes any accidental FIR-mode IIR call fail.
            let tuning = Tuning {
                mimo_max_nfev: if fir {
                    0
                } else {
                    Tuning::default().mimo_max_nfev
                },
                ..Tuning::default()
            };
            let run = mimo::compute(
                &d,
                &case.measurements,
                &case.config,
                &settings(fir),
                &tuning,
                &ctx,
            )
            .unwrap();
            let expected = paths(&fx);
            if fir {
                // P14 uses 3 * max(spread, 1e-9 * max(1, |reference|)).
                // These reference-only run fixtures use that 3e-9 absolute floor
                // for ideal taps; response comparisons allow its propagated error.
                let recorded = ideal(&fx);
                if oracle_libm() {
                    assert_eq!(run.ideal.ranges, recorded.ranges);
                }
                for ((r, s), (er, es)) in run.ideal.supports.iter().zip(&recorded.supports) {
                    assert_eq!(r, er);
                    if oracle_libm() {
                        assert_eq!(s.len(), es.len());
                        for ((r, t), (er, et)) in s.iter().zip(es) {
                            assert_eq!(r, er);
                            measure("computed ideal FIR", error(t, et), 3e-9, true);
                        }
                    }
                }
                compare_paths(&run.paths, &expected, 3e-7, true);
                compare_curves(&fx, &run, 3e-7);
                assert!(run.paths.paths.iter().all(
                    |p| matches!(&p.filter, MimoFilter::FirLowRate { taps_low, fs_low } if taps_low.len() == 100 && *fs_low == 600.0)
                ));
                assert!(
                    run.paths
                        .paths
                        .iter()
                        .all(|p| p.filter.fir_len_48k() == 8000)
                );
            } else {
                let got: Vec<_> = run
                    .paths
                    .paths
                    .iter()
                    .map(|p| (&p.input, &p.support))
                    .collect();
                let want: Vec<_> = expected
                    .paths
                    .iter()
                    .map(|p| (&p.input, &p.support))
                    .collect();
                // IIR post-processing drops paths by fitted values, which match
                // SECS 2 within its spread (P16's gate), not bit for bit, so the
                // set is reported. Asserted: every path is one of its input's
                // ideal supports, in the ideal design's order.
                eprintln!("MEASURE MIMO_RUN {name} IIR paths got={got:?} reference={want:?}");
                let ideal: Vec<_> = run
                    .ideal
                    .supports
                    .iter()
                    .flat_map(|(i, s)| s.iter().map(move |(j, _)| (i, j)))
                    .collect();
                let mut rest = ideal.iter();
                for path in &got {
                    assert!(
                        rest.any(|p| p == path),
                        "{name}: IIR path {path:?} is not an ideal support in order {ideal:?}"
                    );
                }
            }
            assert_eq!(
                run.applied.iter().map(|(r, _)| r).collect::<Vec<_>>(),
                d.chain.mains.iter().map(|m| &m.role).collect::<Vec<_>>()
            );
            assert!(
                run.applied
                    .iter()
                    .flat_map(|(_, v)| v)
                    .all(|v| v.re.is_finite() && v.im.is_finite())
            );
            assert!(
                run.spl_mimo
                    .iter()
                    .flat_map(|(_, v)| v)
                    .all(|v| v.is_finite())
            );
            for ((r, a), (_, b)) in run.applied.iter().zip(&run.final_resp) {
                if !run.paths.paths.iter().any(|p| p.input == *r) {
                    assert_eq!(a, b);
                }
            }
            let events = events.0.lock().unwrap();
            let stages = super::progress::assert_contract(&events);
            assert!(stages.contains(&secs_types::rules::stage::ENGINE_MIMO));
            assert_eq!(
                stages.last(),
                Some(&secs_types::rules::stage::ENGINE_MIMO_RESPONSES)
            );
            assert!(events.iter().all(|p| p.total >= 3));
            if fir {
                assert!(
                    !events
                        .iter()
                        .any(|p| p.stage == secs_types::rules::stage::ENGINE_MIMO_IIR)
                );
            }
        }
    }
}

#[test]
fn mimo_seat_guard_off_keeps_goldens_bit_identical() {
    let name = "room_filters";
    let case = cases::load(&crate::tests::Oracle, name);
    let design = design::replay(name);
    for fir in [false, true] {
        let explicit = settings(fir);
        let mut json = serde_json::to_value(&explicit).unwrap();
        json.as_object_mut().unwrap().remove("mimo_seat_guard");
        let legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert!(!legacy.mimo_seat_guard);
        assert_eq!(legacy.mimo_key(), explicit.mimo_key());

        if fir {
            let fixture = Fixture::load("engine_mimo_run", "room_filters_fir");
            let run = mimo::compute(
                &design,
                &case.measurements,
                &case.config,
                &legacy,
                &Tuning {
                    mimo_max_nfev: 0,
                    ..Tuning::default()
                },
                &Context::serial(),
            )
            .unwrap();
            let recorded = ideal(&fixture);
            if oracle_libm() {
                assert_eq!(run.ideal.ranges, recorded.ranges);
            }
            for ((role, supports), (expected_role, expected_supports)) in
                run.ideal.supports.iter().zip(&recorded.supports)
            {
                assert_eq!(role, expected_role);
                if oracle_libm() {
                    assert_eq!(supports.len(), expected_supports.len());
                    for ((support, taps), (expected_support, expected_taps)) in
                        supports.iter().zip(expected_supports)
                    {
                        assert_eq!(support, expected_support);
                        measure(
                            "guard-off ideal FIR",
                            error(taps, expected_taps),
                            3e-9,
                            true,
                        );
                    }
                } else {
                    eprintln!(
                        "MEASURE MIMO_RUN {name}/{role} guard-off supports foreign-libm report-only"
                    );
                }
            }
            compare_paths(&run.paths, &paths(&fixture), 3e-7, true);
            compare_curves(&fixture, &run, 3e-7);
        }
    }
}

#[test]
fn mimo_run_fir_to_48k_and_response_match_oracle() {
    let fx = Fixture::load("engine_mimo_run", "fir");
    let taps = fx.f64s(&fx.inputs()["taps"]);
    assert_eq!(taps.len(), 100);
    let h = mimo::fir_to_48k(&taps, 600.);
    assert_eq!(h.len(), 8000);
    measure(
        "fir_to_48k",
        relative(&h, &fx.f64s(&fx.outputs()["taps_48k"])),
        1e-12,
        false,
    );
    let f: Vec<_> = (0..=16384).map(|k| k as f64 * 48000. / 32768.).collect();
    let response = run::fir_response(&taps, 600., &f);
    let expected = fx.c128s(&fx.outputs()["response"]);
    let diff = response
        .iter()
        .zip(&expected)
        .map(|(g, &(re, im))| (*g - C::new(re, im)).norm())
        .fold(0., f64::max);
    measure("FIR DTFT", diff, 1e-12, false);
    let mut padded = h.clone();
    padded.resize(32768, 0.0);
    let want = fft::rfft(&padded);
    let scale = want
        .iter()
        .zip(&f)
        .filter(|(_, f)| **f < 250.)
        .map(|(h, _)| h.norm())
        .fold(0., f64::max);
    let diff = response
        .iter()
        .zip(&want)
        .zip(&f)
        .filter(|(_, f)| **f < 250.)
        .map(|((a, b), _)| (*a - *b).norm())
        .fold(0., f64::max)
        / scale;
    measure("FIR DTFT vs exported FFT below 250Hz", diff, 0.01, false);
    assert!(
        response
            .iter()
            .zip(&f)
            .filter(|(_, f)| **f >= 300.)
            .all(|(h, _)| *h == C::new(0., 0.))
    );
}

#[test]
fn mimo_run_helpers_settings_and_cancellation() {
    let fx = Fixture::load("engine_mimo_run", "helpers");
    for n in 0..5 {
        assert_eq!(
            serde_json::json!(mimo::availability(n)),
            fx.outputs()["availability"][n]
        );
    }
    for v in fx.outputs()["caps"].as_array().unwrap() {
        assert_eq!(
            mimo::cap_text(v[0].as_u64().unwrap() as usize),
            v[1].as_str().unwrap()
        );
    }
    for (k, fir) in [false, true].iter().enumerate() {
        assert_eq!(
            mimo::kind_text(*fir),
            fx.outputs()["kinds"][k].as_str().unwrap()
        );
    }
    for v in fx.outputs()["estimates"].as_array().unwrap() {
        assert_eq!(
            mimo::estimate_seconds(
                v[0].as_u64().unwrap() as usize,
                v[1].as_u64().unwrap() as usize,
                v[2].as_u64().unwrap() as usize,
                v[3].as_bool().unwrap()
            ),
            number(&v[4])
        );
    }
    for (raw, want) in [(-3, 0), (0, 0), (4, 4), (99, 12)] {
        let mut s = settings(true);
        s.mimo_max_supports = raw;
        let key = mimo::MimoKey::from_settings(&s);
        assert_eq!(key.max_supports, want);
        assert_eq!(key.request().max_supports, (want != 0).then_some(want));
    }
    let mut s = settings(true);
    s.fsiso = 200.;
    s.mimo_low = Some(1.);
    s.subs_manual = vec![
        (
            "SW2".into(),
            SubEntry {
                mimo_support: false,
                ..SubEntry::default()
            },
        ),
        (
            "SW1".into(),
            SubEntry {
                mimo_support: false,
                ..SubEntry::default()
            },
        ),
    ];
    let key = mimo::MimoKey::from_settings(&s);
    assert_eq!(
        (key.fsiso, key.f_low, key.exclude),
        (150., Some(15.), vec!["SW1".to_string(), "SW2".to_string()])
    );
    let case = cases::load(&crate::tests::Oracle, "room_dba");
    let mut d = design::replay("room_dba");
    let ctx = Context::serial();
    let off = CalibrationSettings::default();
    assert!(
        mimo::compute(
            &d,
            &case.measurements,
            &case.config,
            &off,
            &Tuning::default(),
            &ctx
        )
        .is_err()
    );
    d.spectra.positions.truncate(2);
    assert!(
        mimo::compute(
            &d,
            &case.measurements,
            &case.config,
            &s,
            &Tuning::default(),
            &ctx
        )
        .is_err()
    );
    ctx.cancel().cancel();
    assert!(matches!(
        mimo::compute(
            &d,
            &case.measurements,
            &case.config,
            &s,
            &Tuning::default(),
            &ctx
        ),
        Err(crate::EngineError::Cancelled)
    ));
    assert!(matches!(
        run::assemble(
            &d,
            &case.measurements,
            &case.config,
            &MimoDesign::default(),
            Vec::new(),
            mimo::MimoKey::from_settings(&s),
            &ctx
        ),
        Err(crate::EngineError::Cancelled)
    ));
}

#[test]
fn mimo_run_empty_supports_preserve_final_and_fallback_paths() {
    let case = cases::load(&crate::tests::Oracle, "room_dba");
    let d = design::replay("room_dba");
    let key = mimo::MimoKey::from_settings(&settings(false));
    let ctx = Context::serial();
    let run = run::assemble(
        &d,
        &case.measurements,
        &case.config,
        &MimoDesign::default(),
        Vec::new(),
        key.clone(),
        &ctx,
    )
    .unwrap();
    assert_eq!(run.final_resp, run.applied);
    let sp = Support::Iir(IirSupport {
        gain_db: -20.,
        delay_ms: 3.,
        polarity: -1,
        peq: vec![],
        allpass: vec![],
    });
    let supports = vec![(
        "R".into(),
        vec![("SW2".into(), sp.clone()), ("L".into(), sp)],
    )];
    let run = run::assemble(
        &d,
        &case.measurements,
        &case.config,
        &MimoDesign::default(),
        supports,
        key,
        &ctx,
    )
    .unwrap();
    assert_eq!(
        run.paths
            .paths
            .iter()
            .map(|p| p.support.as_str())
            .collect::<Vec<_>>(),
        vec!["SW2", "L"]
    );
    assert!(run.paths.paths.iter().all(|p| p.low_hz == 50.));
    for ((r, a), (_, b)) in run.applied.iter().zip(&run.final_resp) {
        if r != "R" {
            assert_eq!(a, b);
        }
    }
}

#[test]
fn mimo_compute_shared_preparation_bit_identical() {
    let case = cases::load(&crate::tests::Oracle, "room_dba");
    let d = design::replay("room_dba");
    let ctx = Context::serial();
    for fir in [false, true] {
        let settings = settings(fir);
        let key = mimo::MimoKey::from_settings(&settings);
        let req = key.request();
        let ideal = mimo::design::design_mimo_before(
            &d,
            &case.measurements,
            &case.config,
            &req,
            &ctx,
            None,
        )
        .unwrap()
        .0;
        let mut realization_notes = Vec::new();
        let supports = if fir {
            run::fir_supports(&ideal)
        } else {
            let prepared =
                mimo::prepared::Prepared::before(&d, &case.measurements, &case.config).unwrap();
            let realized = mimo::iir::design_mimo_iir_prepared(
                &d,
                &prepared,
                &ideal,
                &req,
                &case.tuning,
                &ctx,
            )
            .unwrap();
            realization_notes = realized.notes;
            realized
                .supports
                .into_iter()
                .map(|(r, s)| {
                    (
                        r,
                        s.into_iter().map(|(r, s)| (r, Support::Iir(s))).collect(),
                    )
                })
                .collect()
        };
        let mut before = run::assemble(
            &d,
            &case.measurements,
            &case.config,
            &ideal,
            supports,
            key,
            &ctx,
        )
        .unwrap();
        before.notes.extend(realization_notes);
        let after = mimo::compute(
            &d,
            &case.measurements,
            &case.config,
            &settings,
            &case.tuning,
            &ctx,
        )
        .unwrap();
        assert_eq!(before, after, "fir={fir}");
        assert_eq!(run_bits(&before), run_bits(&after), "fir={fir} bits");
    }
}

fn run_bits(run: &mimo::MimoRun) -> Vec<u64> {
    let mut bits = super::mimo::design_bits(&run.ideal);
    let mut values = vec![run.key.fsiso, run.paths.fsiso];
    values.extend(run.key.f_low);
    for path in &run.paths.paths {
        values.extend([path.low_hz, path.delay_ms]);
        match &path.filter {
            MimoFilter::Fir { taps_48k } => values.extend(taps_48k),
            MimoFilter::FirLowRate { taps_low, fs_low } => {
                values.push(*fs_low);
                values.extend(taps_low);
            }
            MimoFilter::Iir {
                gain_db,
                delay_ms,
                peq,
                allpass,
                ..
            } => {
                values.extend([*gain_db, *delay_ms]);
                for &(f, q, g) in peq {
                    values.extend([f, q, g]);
                }
                for &(f, q) in allpass {
                    values.extend([f, q]);
                }
            }
        }
    }
    for (_, response) in run.final_resp.iter().chain(&run.applied) {
        for v in response {
            values.extend([v.re, v.im]);
        }
    }
    for (_, spl) in &run.spl_mimo {
        values.extend(spl);
    }
    bits.extend(values.into_iter().map(f64::to_bits));
    bits
}

#[test]
fn iir_acceleration_request_keeps_cpu_target_and_outputs_bit_identical() {
    use secs_types::compute::{ComputeBackend, ComputePreference, ComputeReason, ComputeStatus};
    #[derive(Debug)]
    struct MustNotFactor;
    impl mimo::RidgeBackend for MustNotFactor {
        fn factor<'a>(
            &'a self,
            _: &'a [f64],
            _: &'a [f64],
            _: &CancelToken,
        ) -> Result<Box<dyn mimo::ShiftedSystem + 'a>, mimo::AccelerationError> {
            panic!("IIR must retain the CPU reference target");
        }
    }
    let case = cases::load(&crate::tests::Oracle, "room");
    let d = design::replay("room");
    let ctx = Context::serial();
    let cpu = mimo::AccelerationSelection {
        status: ComputeStatus {
            preference: ComputePreference::Cpu,
            reason: ComputeReason::UserCpu,
            ..ComputeStatus::default()
        },
        backend: None,
    };
    let expected = mimo::compute_with_acceleration(
        &d,
        &case.measurements,
        &case.config,
        &settings(false),
        &case.tuning,
        &ctx,
        &cpu,
    )
    .unwrap();
    let gpu = mimo::AccelerationSelection {
        status: ComputeStatus {
            preference: ComputePreference::Gpu,
            selected: ComputeBackend::Cuda,
            gpu_available: true,
            reason: ComputeReason::UserGpu,
            ..ComputeStatus::default()
        },
        backend: Some(Arc::new(MustNotFactor)),
    };
    let mut actual = mimo::compute_with_acceleration(
        &d,
        &case.measurements,
        &case.config,
        &settings(false),
        &case.tuning,
        &ctx,
        &gpu,
    )
    .unwrap();
    assert_eq!(actual.compute.requested, ComputePreference::Gpu);
    assert_eq!(actual.compute.backend, ComputeBackend::Cpu);
    assert_eq!(actual.compute.reason, Some(ComputeReason::IirReference));
    assert_eq!(actual.compute.accelerated_systems, 0);
    assert_eq!(actual.compute.cpu_systems, expected.compute.cpu_systems);
    assert!(actual.compute.cpu_systems > 0);
    actual.compute = expected.compute.clone();
    assert_eq!(actual, expected);
    assert_eq!(run_bits(&actual), run_bits(&expected));
}

#[test]
fn mimo_preparation_budget_refuses_before_spectra() {
    let case = cases::load(&crate::tests::Oracle, "room_dba");
    let d = design::replay("room_dba");
    let (peak, held) = mimo::prepared::Prepared::bytes(&case.measurements, &case.config);
    assert!(held > 0 && peak > 2 * held);
    let ctx = Context::new(
        2,
        MemoryBudget::new(peak - 1),
        Arc::new(secs_compute::NoProgress),
        CancelToken::new(),
    );
    let built = crate::measurement::SPECTRA_BUILT.with(std::cell::Cell::get);
    let result = mimo::compute(
        &d,
        &case.measurements,
        &case.config,
        &settings(true),
        &case.tuning,
        &ctx,
    );
    assert!(
        matches!(&result, Err(crate::EngineError::Memory { requested, total })
            if requested > total),
        "{result:?}"
    );
    assert_eq!(
        crate::measurement::SPECTRA_BUILT.with(std::cell::Cell::get),
        built,
        "MIMO built spectra before refusing its preparation"
    );
    assert_eq!(ctx.budget().available(), ctx.budget().total());
}

#[test]
fn mimo_leaves_out_a_position_missing_one_channel() {
    let case = cases::load(&crate::tests::Oracle, "room_dba");
    let mut design = design::replay("room_dba");
    let ctx = Context::serial();
    let run = |d: &crate::Design, set: &crate::MeasurementSet, fir| {
        mimo::compute(d, set, &case.config, &settings(fir), &case.tuning, &ctx).unwrap()
    };
    for fir in [true, false] {
        let reference = run(&design, &case.measurements, fir);
        design.spectra.positions.push(99);
        for missing in ["L", "SW1"] {
            let mut set = case.measurements.clone();
            let mut roles = set.positions[0].1.clone();
            roles.retain(|(r, _)| r != missing);
            set.positions.push((99, roles));
            let result = run(&design, &set, fir);
            assert!(result.late_energy.iter().all(|row| row.position != 99));
            assert!(reference.paths == result.paths);
        }
        design.spectra.positions.pop();
    }
}

#[test]
fn mimo_names_the_gap_when_too_few_positions_remain() {
    let mut case = cases::load(&crate::tests::Oracle, "room_dba");
    let mut design = design::replay("room_dba");
    design.spectra.positions.truncate(3);
    case.measurements.positions[1].1.retain(|(r, _)| r != "L");
    let error = mimo::compute(
        &design,
        &case.measurements,
        &case.config,
        &settings(true),
        &case.tuning,
        &Context::serial(),
    )
    .unwrap_err();
    let position = case.measurements.positions[1].0;
    assert!(
        matches!(&error, crate::EngineError::IncompletePositions { usable: 2, required: 3, position: p, role } if *p == position && role == "L"),
        "{error:?}"
    );
}

#[test]
fn iir_runs_without_the_requested_gpu() {
    use secs_types::compute::{ComputePreference, ComputeReason, ComputeStatus};
    let case = cases::load(&crate::tests::Oracle, "room");
    let design = design::replay("room");
    let gpu = mimo::AccelerationSelection {
        status: ComputeStatus {
            preference: ComputePreference::Gpu,
            reason: ComputeReason::NoDevice,
            ..Default::default()
        },
        backend: None,
    };
    let ctx = Context::serial();
    let run = |fir| {
        mimo::compute_with_acceleration(
            &design,
            &case.measurements,
            &case.config,
            &settings(fir),
            &case.tuning,
            &ctx,
            &gpu,
        )
    };
    assert!(run(true).is_err());
    let actual = run(false).unwrap();
    assert_eq!(actual.compute.reason, Some(ComputeReason::IirReference));
    let expected = mimo::compute(
        &design,
        &case.measurements,
        &case.config,
        &settings(false),
        &case.tuning,
        &ctx,
    )
    .unwrap();
    assert_eq!(run_bits(&actual), run_bits(&expected));
}

#[test]
fn an_input_without_candidates_keeps_its_base() {
    let mut case = cases::load(&crate::tests::Oracle, "room");
    case.config.subs.clear();
    case.config.mains.truncate(2);
    case.config.xo.clear();
    let ctx = Context::serial();
    let d = crate::design(
        &crate::DesignRequest {
            measurements: &case.measurements,
            config: &case.config,
            tuning: &case.tuning,
            subs_only: false,
            adapter_notes: &[],
        },
        &ctx,
        &*crate::design::production_fitters(&ctx),
    )
    .unwrap();
    for fir in [true, false] {
        let events = Arc::new(Events::default());
        let ctx = Context::new(
            1,
            MemoryBudget::new(512 * 1024 * 1024),
            events.clone(),
            CancelToken::new(),
        );
        let mut params = settings(fir);
        params.fsiso = 50.0;
        let run = mimo::compute(
            &d,
            &case.measurements,
            &case.config,
            &params,
            &case.tuning,
            &ctx,
        )
        .unwrap();
        assert!(run.paths.paths.is_empty());
        assert!(!run.applied.is_empty() && run.applied == run.final_resp);
        super::progress::assert_contract(&events.0.lock().unwrap());
    }
}

/// R has no usable bass, so it cannot help L; L still helps R.
#[test]
fn a_main_without_a_helper_does_not_stop_the_other_one() {
    let mut case = cases::load(&crate::tests::Oracle, "room");
    case.config.subs.clear();
    case.config.mains.truncate(2);
    case.config.xo.clear();
    for (_, roles) in &mut case.measurements.positions {
        let (_, r) = roles.iter_mut().find(|(role, _)| role == "R").unwrap();
        // One difference is 6 dB per octave. A second one would leave the cut
        // end of the recorded response as a click, and that has bass again.
        let x: Vec<_> = (0..r.samples.len()).map(|n| r.samples.at(n)).collect();
        r.samples = crate::Samples::F64(
            (0..x.len())
                .map(|n| x[n] - n.checked_sub(1).map_or(0.0, |n| x[n]))
                .collect(),
        );
    }
    let ctx = Context::serial();
    let request = crate::DesignRequest {
        measurements: &case.measurements,
        config: &case.config,
        tuning: &case.tuning,
        subs_only: false,
        adapter_notes: &[],
    };
    let d = crate::design(&request, &ctx, &*crate::design::production_fitters(&ctx)).unwrap();
    for fir in [true, false] {
        let run = mimo::compute(
            &d,
            &case.measurements,
            &case.config,
            &settings(fir),
            &case.tuning,
            &ctx,
        )
        .unwrap();
        assert_eq!(run.ideal.supports[0], ("L".to_owned(), vec![]));
        assert_eq!(run.ideal.supports[1].1[0].0, "L");
        assert!(
            run.paths
                .paths
                .iter()
                .all(|path| path.input == "R" && path.support == "L")
        );
        assert_eq!(run.applied[0], run.final_resp[0]);
    }
}

#[test]
fn iir_notes_state_only_the_reductions_in_the_result() {
    let case = cases::load(&crate::tests::Oracle, "room_filters");
    let design = design::replay("room_filters");
    let ctx = Context::serial();
    let run = mimo::compute(
        &design,
        &case.measurements,
        &case.config,
        &settings(false),
        &case.tuning,
        &ctx,
    )
    .unwrap();
    let reductions = |notes: &[Note]| {
        notes
            .iter()
            .filter_map(|n| match n {
                Note::Mimo {
                    note: crate::MimoNote::GuardReduced { role, gain_db, .. },
                } => Some((role.clone(), *gain_db)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let ideal = reductions(&run.ideal.notes);
    assert!(!ideal.is_empty(), "fixture needs an ideal reduction");
    let prepared =
        mimo::prepared::Prepared::new(&design, &case.measurements, &case.config, &ctx).unwrap();
    let realized = mimo::iir::design_mimo_iir_prepared_with_options(
        &design,
        &prepared,
        &run.ideal,
        &mimo::MimoKey::from_settings(&settings(false)).request(),
        &case.tuning,
        &Default::default(),
        &ctx,
    )
    .unwrap();
    assert_eq!(reductions(&run.notes), reductions(&realized.notes));
}
