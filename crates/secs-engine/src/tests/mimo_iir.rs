//! P16 stage-boundary and statistical gates; no tolerance depends on a run.
use crate::{
    C, Tuning,
    mimo::{design::GuardStep, iir::*},
};
use faer::Mat;
use secs_compute::{CancelToken, Context, MemoryBudget, NoProgress};
use secs_dsp::optimize::NormalEquations;
use secs_oracle::{Fixture, number, oracle_libm};
use serde_json::Value;
use std::{sync::Arc, time::Instant};

fn context(threads: usize) -> Context {
    Context::new(
        threads,
        MemoryBudget::new(512 * 1024 * 1024),
        Arc::new(NoProgress),
        CancelToken::new(),
    )
}

fn fixtures() -> Vec<Fixture> {
    let fixtures = Fixture::all("engine_mimo_iir", "room");
    assert_eq!(fixtures.len(), 6);
    fixtures
}

fn problem(fx: &Fixture) -> Problem {
    let p = &fx.inputs()["problem"];
    let n = p["n"].as_u64().unwrap() as usize;
    let nf = p["nf"].as_u64().unwrap() as usize;
    let roles: Vec<String> = p["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().into())
        .collect();
    let r = roles.len();
    let real = |v: &Value| fx.f64s(v);
    let complex = |v: &Value| {
        fx.c128s(v)
            .into_iter()
            .map(|(re, im)| C::new(re, im))
            .collect::<Vec<_>>()
    };
    Problem {
        f: real(&p["fl"]),
        lp: complex(&p["LP"]),
        n,
        nf,
        xs: real(&p["X"]).chunks(n).map(<[f64]>::to_vec).collect(),
        wl: real(&p["WL"]).chunks(n).map(<[f64]>::to_vec).collect(),
        we: real(&p["WE"]).chunks(n).map(<[f64]>::to_vec).collect(),
        g: complex(&p["G"])
            .chunks(r * (nf / 2 + 1))
            .map(|pos| pos.chunks(nf / 2 + 1).map(<[C]>::to_vec).collect())
            .collect(),
        fir: roles.iter().map(|r| real(&p["fir"][r])).collect(),
        ranges: roles
            .iter()
            .map(|r| (number(&p["ranges"][r][0]), number(&p["ranges"][r][1])))
            .collect(),
        modes: real(&p["modes"]),
        fsiso: number(&p["fsiso"]),
        direct: number(&p["direct"]),
        level_db: number(&p["level_db"]),
        seat_guard: false,
        roles,
    }
}

fn pols(fx: &Fixture) -> Vec<i8> {
    fx.outputs()["reference"]["seeds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["polarity"].as_i64().unwrap() as i8)
        .collect()
}

fn relative(got: &[f64], expected: &[f64], norm: bool) -> f64 {
    assert_eq!(got.len(), expected.len());
    if norm {
        got.iter()
            .zip(expected)
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f64>()
            .sqrt()
            / expected
                .iter()
                .map(|v| v * v)
                .sum::<f64>()
                .sqrt()
                .max(1e-30)
    } else {
        super::max_abs_diff(got, expected)
            / expected
                .iter()
                .map(|v| v.abs())
                .fold(0.0, f64::max)
                .max(1e-30)
    }
}

/// Measured maximum of the analytic normal equations against the recorded
/// central-difference oracle over all fixtures, times 1.5 (ADR 0004).
const ANALYTIC_ORACLE_BOUND: f64 = 1.5 * 2.92e-5;

#[test]
fn mimo_iir_functions_match_dense_oracle() {
    let t = Tuning::default();
    let ctx = context(1);
    for fx in fixtures() {
        let pb = problem(&fx);
        let pols = pols(&fx);
        let j = &fx.outputs()["reference"]["joint"];
        let x = fx.f64s(&j["x0"]);
        let mut objective = Objective::new(&pb, &t, &ctx, &pols);
        let f = objective.residual(&x);
        let flat = |h: Mat<f64>| {
            (0..x.len())
                .flat_map(|i| (0..x.len()).map(move |j| (i, j)))
                .map(|(i, j)| h[(i, j)])
                .collect::<Vec<_>>()
        };
        let (h, g) = objective.normal(&x, &f).unwrap();
        for (name, got, expected, norm) in [
            ("residual", f.clone(), fx.f64s(&j["residual"]), true),
            ("jtj", flat(h), fx.f64s(&j["jtj"]), false),
            ("jtf", g, fx.f64s(&j["jtf"]), false),
        ] {
            let error = relative(&got, &expected, norm);
            eprintln!("MEASURE IIR {} {name} relative={error:.17e}", fx.id);
            assert!(error <= 1e-10, "{} {name}: {error:e}", fx.id);
        }
        objective.set_derivatives(IirDerivatives::Analytic);
        let (h, g) = objective.normal(&x, &f).unwrap();
        for (name, got, expected) in [
            ("jtj", flat(h), fx.f64s(&j["jtj"])),
            ("jtf", g, fx.f64s(&j["jtf"])),
        ] {
            let error = relative(&got, &expected, false);
            eprintln!(
                "MEASURE IIR {} analytic {name} relative={error:.17e}",
                fx.id
            );
            assert!(
                error <= ANALYTIC_ORACLE_BOUND,
                "{} analytic {name}: {error:e}",
                fx.id
            );
        }
        assert_eq!(late_modes(&pb.xs, t.mimo_a_bands, 20.0, pb.fsiso), pb.modes);
    }
}

#[test]
fn iir_derivatives_default_is_central_difference() {
    assert_eq!(
        IirSolveOptions::default().derivatives,
        IirDerivatives::CentralDifference
    );
    assert_eq!(
        IirSolveOptions::default().seed_peq_derivatives,
        crate::PeqDerivatives::TwoPoint
    );
    let t = Tuning::default();
    let ctx = context(1);
    let fx = fixtures()
        .into_iter()
        .find(|fixture| fixture.id == "engine_mimo_iir/room_C")
        .expect("room_C fixture");
    let pb = problem(&fx);
    let pols = pols(&fx);
    let x0 = fx.f64s(&fx.outputs()["reference"]["joint"]["x0"]);
    let expected = solve_joint(&pb, &t, &ctx, &x0, &pols).unwrap();
    let default =
        solve_joint_with_options(&pb, &t, &ctx, &x0, &pols, &IirSolveOptions::default()).unwrap();
    assert_eq!(default.cost.to_bits(), expected.cost.to_bits());
    assert!(
        default
            .x
            .iter()
            .zip(&expected.x)
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
    let analytic = solve_joint_with_options(
        &pb,
        &t,
        &ctx,
        &x0,
        &pols,
        &IirSolveOptions {
            derivatives: IirDerivatives::Analytic,
            ..IirSolveOptions::default()
        },
    )
    .unwrap();
    assert!(analytic.cost.is_finite());
    assert!(
        analytic
            .x
            .iter()
            .zip(&expected.x)
            .any(|(a, b)| a.to_bits() != b.to_bits())
    );
}

#[derive(Default)]
struct Costs {
    calls: usize,
    above: usize,
    failures: Vec<String>,
    runs: usize,
}
impl Costs {
    /// `report_capped`: seeds only. A seed is the joint fit's start point,
    /// not an output, and a fit stopped at `max_nfev` ends at a point on a
    /// chaotic trajectory; when either Rust's or the reference's seed hit the
    /// cap, its cost is reported, not asserted. Converged seeds and the rank
    /// guard below stay asserted (packet P16, amendment on capped seeds).
    fn add(
        &mut self,
        name: &str,
        cost: f64,
        reference: &Value,
        others: Vec<&Value>,
        report_capped: bool,
    ) {
        let c0 = number(&reference["cost"]);
        let mut values = vec![c0];
        values.extend(others.iter().map(|v| number(&v["cost"])));
        self.runs = values.len();
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let cap = c0 + 1.25 * (max - min).max(1e-6 * c0);
        self.calls += 1;
        self.above += usize::from(cost > max);
        let gated = (reference["status"].as_i64().unwrap() != 0 || oracle_libm()) && !report_capped;
        eprintln!(
            "IIR_COST {name} cost={cost:.17e} reference={c0:.17e} spread={:.17e} cap={cap:.17e} margin={:.17e} above_all={} gated={gated}",
            max - min,
            cap - cost,
            cost > max
        );
        if !cost.is_finite() || (gated && cost > cap) {
            self.failures.push(name.into());
        }
    }
    fn finish(self) {
        let bound = super::e2e::binomial_quantile(self.calls, 1.0 / (self.runs + 1) as f64);
        eprintln!(
            "IIR_BINOMIAL above_all={}/{} calls={} runs={}",
            self.above, bound, self.calls, self.runs
        );
        assert!(self.above <= bound);
        assert!(
            self.failures.is_empty(),
            "cost gates failed: {:?}",
            self.failures
        );
    }
}

#[test]
fn mimo_iir_seed_costs_within_spread() {
    let t = Tuning::default();
    let ctx = context(1);
    let mut stats = Costs::default();
    for fx in fixtures() {
        let pb = problem(&fx);
        let o = fx.outputs();
        let runs = o["runs"].as_object().unwrap();
        for (r, &(lo, hi)) in pb.ranges.iter().enumerate() {
            let modes: Vec<_> = pb
                .modes
                .iter()
                .copied()
                .filter(|m| (lo..=hi).contains(m))
                .collect();
            let modes = if modes.is_empty() { &pb.modes } else { &modes };
            let seed = fit_one(
                &pb.fir[r],
                lo,
                hi.min(pb.fsiso),
                modes,
                band_of(lo, hi, pb.fsiso, &t),
                &t,
                IirDerivatives::CentralDifference,
                crate::PeqDerivatives::TwoPoint,
                &ctx,
            )
            .unwrap();
            assert_eq!(
                seed.polarity,
                o["reference"]["seeds"][r]["polarity"].as_i64().unwrap() as i8
            );
            stats.add(
                &format!("{}/{}", fx.id, pb.roles[r]),
                seed.cost,
                &o["reference"]["seeds"][r],
                runs.iter()
                    .filter(|(label, _)| !label.starts_with("ulp_"))
                    .map(|(_, v)| &v["seeds"][r])
                    .chain(o["seed_runs"].as_object().unwrap().values().map(|v| &v[r]))
                    .collect(),
                seed.status == 0 || o["reference"]["seeds"][r]["status"].as_i64().unwrap() == 0,
            );
            eprintln!(
                "IIR_SEED_STATUS {}/{} nfev={} status={} capped={}",
                fx.id,
                pb.roles[r],
                seed.nfev,
                seed.status,
                seed.nfev == 300
            );
        }
    }
    stats.finish();
}

#[test]
fn mimo_iir_joint_costs_within_spread() {
    let t = Tuning::default();
    let ctx = context(1);
    let mut stats = Costs::default();
    for fx in fixtures() {
        let pb = problem(&fx);
        let o = fx.outputs();
        let x0 = fx.f64s(&o["reference"]["joint"]["x0"]);
        let start = Instant::now();
        let result = solve_joint(&pb, &t, &ctx, &x0, &pols(&fx)).unwrap();
        eprintln!(
            "IIR_TIME {} Rust={} Python={} nfev={} status={}",
            fx.id,
            start.elapsed().as_secs_f64(),
            number(&o["reference"]["joint"]["seconds"]),
            result.nfev,
            result.status
        );
        stats.add(
            &fx.id,
            result.cost,
            &o["reference"]["joint"],
            o["runs"]
                .as_object()
                .unwrap()
                .values()
                .map(|v| &v["fixed_joint"])
                .collect(),
            false,
        );
    }
    stats.finish();
}

#[test]
fn mimo_iir_postprocessing_matches_oracle() {
    let t = Tuning::default();
    let ctx = context(1);
    for fx in fixtures() {
        let pb = problem(&fx);
        let o = fx.outputs();
        let x = fx.f64s(&o["reference"]["joint"]["x"]);
        let post = postprocess(&pb, &x, &pols(&fx), &t, &ctx).unwrap();
        let removed: Vec<_> = post.removed.iter().map(|(role, _)| role).collect();
        let reference = &o["post"];
        let cut_error = (post.level_cut - number(&reference["level_cut"])).abs()
            / post.level_cut.abs().max(1.0);
        let expected_violations = fx.f64s(&reference["violations"]);
        let error = if post.violations.len() == expected_violations.len() {
            relative(&post.violations, &expected_violations, false)
        } else {
            f64::INFINITY
        };
        eprintln!(
            "IIR_POST {} cut={cut_error:e} violations={error:e} removed={:?} steps={}",
            fx.id, removed, post.gain_steps
        );
        if oracle_libm() {
            assert!(cut_error <= 1e-9 && error <= 1e-9);
            assert_eq!(serde_json::json!(removed), reference["removed"]);
            assert_eq!(
                post.gain_steps,
                reference["gain_steps"].as_u64().unwrap() as usize
            );
            let expected = reference["final"].as_object().unwrap();
            assert_eq!(post.supports.len(), expected.len());
            for (r, s) in &post.supports {
                let e = &expected[&pb.roles[*r]];
                let actual = vec![s.gain_db, s.delay_ms];
                assert!(
                    relative(
                        &actual,
                        &[number(&e["gain_db"]), number(&e["delay_ms"])],
                        false
                    ) <= 1e-9
                );
                assert_eq!(s.polarity, e["polarity"].as_i64().unwrap() as i8);
                let peq: Vec<_> = s.peq.iter().flat_map(|&(f, q, g)| [f, q, g]).collect();
                let ap: Vec<_> = s.allpass.iter().flat_map(|&(f, q)| [f, q]).collect();
                let flatten = |v: &Value| {
                    v.as_array()
                        .unwrap()
                        .iter()
                        .flat_map(|row| row.as_array().unwrap().iter().map(number))
                        .collect::<Vec<_>>()
                };
                assert!(relative(&peq, &flatten(&e["peq"]), false) <= 1e-9);
                assert!(relative(&ap, &flatten(&e["allpass"]), false) <= 1e-9);
            }
        }
    }
}

#[test]
fn default_iir_guard_reduces_a_broadband_seat_violation() {
    let mut pb = problem(&fixtures()[0]);
    pb.xs = super::mimo::broadband_seats();
    pb.roles.truncate(1);
    pb.level_db = 0.0;
    pb.direct = 10.0;
    pb.g = pb
        .xs
        .iter()
        .zip([0.5, -0.75, -0.75])
        .map(|(x, gain)| {
            let mut ir: Vec<_> = x.iter().map(|s| s * gain).collect();
            ir.resize(pb.nf, 0.0);
            vec![secs_dsp::fft::rfft(&ir)]
        })
        .collect();
    let t = Tuning {
        mimo_k_bands: 0,
        mimo_a_bands: 0,
        ..Default::default()
    };
    let post = postprocess(&pb, &[0.0, 0.0], &[1], &t, &Context::serial()).unwrap();
    assert_eq!(post.gain_steps, 1);
    assert_eq!(post.supports[0].1.gain_db, -3.0);
    let cause = crate::mimo::design::guard_cause(&[post.rejected.unwrap()], &[4, 6, 9]).unwrap();
    assert_eq!(cause.band_position, Some(4));
    let band = cause.band.unwrap();
    assert_eq!((band.lo_hz, band.hi_hz), (20.0, pb.fsiso));
    assert!((band.db - 20.0 * 1.5_f64.log10()).abs() < 1e-10);
    assert!(worst_band_db(&pb, &post.supports) < 0.0);

    // With a second, harmless path, removal alone resolves the violation.
    pb.roles.push("other".into());
    for g in &mut pb.g {
        g.push(vec![C::default(); pb.f.len()]);
    }
    let post = postprocess(&pb, &[0.0; 4], &[1, 1], &t, &Context::serial()).unwrap();
    assert_eq!(post.gain_steps, 0);
    assert_eq!(post.rejected, None);
    assert_eq!(post.removed.len(), 1);
    assert_eq!(post.removed[0].0, pb.roles[0]);
    assert_eq!(post.removed[0].1.band_position, Some(0));

    // Path 0 triggers broadband (+5.11 dB) and is removed; the remaining path
    // fails only narrowband (+1.58 dB) and passes at -6 dB. Each stage keeps
    // its own cause.
    let mut pb_mixed = problem(&fixtures()[0]);
    pb_mixed.xs = super::mimo::broadband_seats();
    pb_mixed.roles.truncate(1);
    pb_mixed.roles.push("other".into());
    pb_mixed.level_db = 0.0;
    pb_mixed.direct = 10.0;
    pb_mixed.g = pb_mixed
        .xs
        .iter()
        .zip([0.6, -0.75, -0.75])
        .map(|(x, g0)| {
            let mut ir0: Vec<_> = x.iter().map(|s| s * g0).collect();
            ir0.resize(pb_mixed.nf, 0.0);
            let mut ir1: Vec<_> = x.iter().map(|s| s * 0.2).collect();
            ir1.resize(pb_mixed.nf, 0.0);
            vec![secs_dsp::fft::rfft(&ir0), secs_dsp::fft::rfft(&ir1)]
        })
        .collect();
    let post = postprocess(&pb_mixed, &[0.0; 4], &[1, 1], &t, &Context::serial()).unwrap();
    assert_eq!(post.gain_steps, 2);
    let narrow = |step: Option<GuardStep>, db: f64, scale_db: f64| {
        let step = step.expect("the last rejected trial");
        let (lo, hi) = step.band_hz.unwrap();
        assert!(hi - lo < 100.0, "not the broadband range: {lo}..{hi}");
        assert_eq!(step.band_position, None);
        assert!((step.band_db - db).abs() < 1e-6, "{}", step.band_db);
        assert!((20.0 * step.scale.log10() - scale_db).abs() < 1e-9);
    };
    // The -3 dB trial is the last rejected one.
    let gain = |a: f64| 20.0 * (1.0 + a).log10();
    let down = 10f64.powf(-3.0 / 20.0);
    narrow(post.rejected, gain(0.2 * down), -3.0);
    assert_eq!(post.removed.len(), 1);
    assert_eq!(post.removed[0].0, pb_mixed.roles[0]);
    assert_eq!(post.removed[0].1.band_position, Some(0));
    assert!((post.removed[0].1.band_db - 20.0 * 1.8_f64.log10()).abs() < 1e-6);

    // When every seat starts at 1.5x (+3.52 dB) and the final -12 dB step
    // still fails only narrowband (+1.03 dB <= +3 dB broadband), clearing the
    // path names that step, not the earlier broadband exceedance.
    let mut pb_narrow = problem(&fixtures()[0]);
    pb_narrow.xs = super::mimo::broadband_seats();
    pb_narrow.roles.truncate(1);
    pb_narrow.level_db = 0.0;
    pb_narrow.direct = 10.0;
    pb_narrow.g = pb_narrow
        .xs
        .iter()
        .map(|x| {
            let mut ir: Vec<_> = x.iter().map(|s| s * 0.5).collect();
            ir.resize(pb_narrow.nf, 0.0);
            vec![secs_dsp::fft::rfft(&ir)]
        })
        .collect();
    let post = postprocess(&pb_narrow, &[0.0, 0.0], &[1], &t, &Context::serial()).unwrap();
    assert!(post.supports.is_empty());
    narrow(post.rejected, gain(0.5 * down.powi(4)), -12.0);

    // When a single path still exceeds +3 dB broadband at seat 0 even at -12 dB
    // (+3.54 dB at seat 0, +0.76 dB aggregate narrowband <= +1 dB), the IIR
    // guard disables all supports and preserves the -12 dB broadband cause.
    let mut pb_exhaust = problem(&fixtures()[0]);
    pb_exhaust.xs = super::mimo::broadband_seats();
    pb_exhaust.roles.truncate(1);
    pb_exhaust.level_db = 0.0;
    pb_exhaust.direct = 10.0;
    pb_exhaust.g = pb_exhaust
        .xs
        .iter()
        .zip([2.0, -0.75, -0.75])
        .map(|(x, gain)| {
            let mut ir: Vec<_> = x.iter().map(|s| s * gain).collect();
            ir.resize(pb_exhaust.nf, 0.0);
            vec![secs_dsp::fft::rfft(&ir)]
        })
        .collect();
    let post = postprocess(&pb_exhaust, &[0.0, 0.0], &[1], &t, &Context::serial()).unwrap();
    assert!(post.supports.is_empty());
    let exhausted = post
        .rejected
        .expect("exhausted broadband disable must retain the -12 dB step");
    let cause = crate::mimo::design::guard_cause(&[exhausted], &[4, 6, 9]).unwrap();
    assert!((cause.rejected_db + 12.0).abs() < 1e-9);
    assert_eq!(cause.band_position, Some(4));
    let band = cause.band.unwrap();
    assert_eq!((band.lo_hz, band.hi_hz), (20.0, pb_exhaust.fsiso));
    assert!(band.db > 3.0);
}

#[test]
fn mimo_seat_guard_applies_to_iir_guards() {
    let t = Tuning::default();
    let mut strictly_worse = false;
    for fx in fixtures() {
        let mut pb = problem(&fx);
        let x = fx.f64s(&fx.outputs()["reference"]["joint"]["x"]);
        let supports: Vec<_> = unpack(&x, &pols(&fx), &t).into_iter().enumerate().collect();
        let aggregate = outcome(&pb, &supports).unwrap();
        pb.seat_guard = true;
        let per_position = outcome(&pb, &supports).unwrap();
        assert!(per_position.0 + 1e-12 >= aggregate.0, "{} band", fx.id);
        assert!(per_position.1 + 1e-12 >= aggregate.1, "{} tail", fx.id);
        strictly_worse |=
            per_position.0 > aggregate.0 + 1e-9 || per_position.1 > aggregate.1 + 1e-9;
    }
    assert!(
        strictly_worse,
        "at least one IIR guard must expose a worse position"
    );
}

#[test]
fn mimo_seat_guard_covers_the_iir_support_band_up_to_its_upper_limit() {
    // audit #266 TD-343, the IIR realization.
    let mut pb = problem(&fixtures()[0]);
    assert_eq!(pb.fsiso, 150.0);
    let (xs, added) = super::mimo::upper_edge_burst();
    pb.xs = xs;
    pb.roles.truncate(1);
    let mut ir = added;
    ir.resize(pb.nf, 0.0);
    let burst = secs_dsp::fft::rfft(&ir);
    let silent = vec![C::default(); burst.len()];
    pb.g = vec![vec![burst], vec![silent.clone()], vec![silent]];
    let t = Tuning {
        mimo_k_bands: 0,
        mimo_a_bands: 0,
        ..Default::default()
    };
    let supports: Vec<_> = unpack(&[0.0, 0.0], &[1], &t)
        .into_iter()
        .enumerate()
        .collect();
    let [default, seat] = [false, true].map(|seat_guard| {
        pb.seat_guard = seat_guard;
        worst_band_db(&pb, &supports)
    });
    assert!(default > 3.0, "{default}");
    assert_eq!(seat, default);
}

#[test]
fn mimo_iir_problem_from_replayed_design_matches_oracle() {
    for case_name in ["room", "room_dba"] {
        let case = super::cases::load(&crate::tests::Oracle, case_name);
        let design = super::design::replay(case_name);
        let view = crate::export_view(&design, &case.measurements, &case.config).unwrap();
        let prepared = crate::measurement::prepare(
            &case.measurements,
            &case.config,
            &crate::setup::Setup::new(&case.config),
        )
        .unwrap();
        for input in ["L", "R", "C"] {
            let fx = Fixture::load("engine_mimo_iir", &format!("{case_name}_{input}"));
            let expected = problem(&fx);
            let supports: Vec<_> = expected
                .roles
                .iter()
                .cloned()
                .zip(expected.fir.iter().cloned())
                .collect();
            let ideal = crate::MimoDesign {
                ranges: expected
                    .roles
                    .iter()
                    .cloned()
                    .zip(expected.ranges.iter().copied().map(Some))
                    .collect(),
                ..crate::MimoDesign::default()
            };
            let got = build_problem(
                &design,
                &view.spectra,
                &design.spectra.positions,
                &prepared.align_delay_ms,
                &ideal,
                input,
                &supports,
                &crate::MimoRequest::default(),
                &Tuning::default(),
                &context(1),
            )
            .unwrap();
            let x = relative(&got.xs.concat(), &expected.xs.concat(), true);
            let flatten = |pb: &Problem| {
                pb.g.iter()
                    .flatten()
                    .flatten()
                    .flat_map(|h| [h.re, h.im])
                    .collect::<Vec<_>>()
            };
            let g = relative(&flatten(&got), &flatten(&expected), true);
            let direct = (got.direct - expected.direct).abs() / expected.direct.abs().max(1e-30);
            eprintln!("IIR_PROBLEM {case_name}/{input} X={x:.17e} G={g:.17e} direct={direct:.17e}");
            // Packet amendment: room's known BA divergence precedes this stage.
            if case_name != "room" && oracle_libm() {
                assert!(x <= 1e-9 && g <= 1e-9 && direct <= 1e-9);
            }
        }
    }
}

fn whole(case_name: &str, threads: usize, seat_guard: bool) -> crate::MimoIir {
    let case = super::cases::load(&crate::tests::Oracle, case_name);
    let d = super::design::replay(case_name);
    let ctx = context(threads);
    let req = crate::MimoRequest {
        seat_guard,
        ..Default::default()
    };
    // P14 owns ideal-FIR parity. P16's whole realization starts at its recorded
    // ideal support boundary, just as its oracle spread does.
    let mut ideal = crate::MimoDesign::default();
    for input in ["L", "R", "C"] {
        let fx = Fixture::load("engine_mimo_iir", &format!("{case_name}_{input}"));
        let pb = problem(&fx);
        for (role, range) in pb.roles.iter().zip(&pb.ranges) {
            if !ideal.ranges.iter().any(|(r, _)| r == role) {
                ideal.ranges.push((role.clone(), Some(*range)));
            }
        }
        ideal
            .supports
            .push((input.into(), pb.roles.into_iter().zip(pb.fir).collect()));
    }
    crate::design_mimo_iir(
        &d,
        &case.measurements,
        &case.config,
        &ideal,
        &req,
        &Tuning::default(),
        &ctx,
    )
    .unwrap()
}

#[test]
fn iir_realization_explains_every_path_it_takes_away() {
    use crate::{MimoNote, Note};
    // audit #266 TD-339: ADR 0036 promises a note with the cause, and with the
    // position under the seat guard, whichever limit rejected the supports.
    let mut taken = 0;
    for seat_guard in [false, true] {
        let got = whole("room", 4, seat_guard);
        for (input, kept) in &got.supports {
            let asked = problem(&Fixture::load("engine_mimo_iir", &format!("room_{input}"))).roles;
            let (mut removed, mut disabled) = (Vec::new(), false);
            for note in &got.notes {
                let Note::Mimo { note } = note else { continue };
                let cause = match note {
                    MimoNote::GuardDisabled {
                        role,
                        support,
                        cause,
                    } if role == input => {
                        match support {
                            Some(support) => removed.push(support.clone()),
                            None => disabled = true,
                        }
                        cause
                    }
                    MimoNote::GuardReduced { role, cause, .. } if role == input => cause,
                    _ => continue,
                };
                assert!(cause.band.is_some() || cause.tail.is_some(), "{cause:?}");
                assert!(!seat_guard || cause.band.is_none() || cause.band_position.is_some());
                assert!(!seat_guard || cause.tail.is_none() || cause.tail_position.is_some());
            }
            let missing: Vec<_> = asked
                .iter()
                .filter(|role| !kept.iter().any(|(kept, _)| kept == *role))
                .collect();
            assert_eq!(disabled, kept.is_empty(), "{input}");
            for role in &missing {
                assert!(disabled || removed.contains(role), "{input} lost {role}");
            }
            taken += missing.len();
        }
    }
    assert!(taken > 0, "`room` must exercise the guard");
}

#[test]
fn mimo_iir_whole_path_within_spread_and_deterministic() {
    for case_name in ["room", "room_dba"] {
        let one = whole(case_name, 1, false);
        let four = whole(case_name, 4, false);
        assert_eq!(one, four);
        for ((_, a), (_, b)) in one.supports.iter().zip(&four.supports) {
            for ((_, a), (_, b)) in a.iter().zip(b) {
                let bits = |s: &crate::IirSupport| {
                    [s.gain_db, s.delay_ms]
                        .into_iter()
                        .chain(s.peq.iter().flat_map(|&(f, q, g)| [f, q, g]))
                        .chain(s.allpass.iter().flat_map(|&(f, q)| [f, q]))
                        .map(f64::to_bits)
                        .collect::<Vec<_>>()
                };
                assert_eq!(bits(a), bits(b));
            }
        }
        let (mut above, mut n, mut median_worse, mut varying) = (0, 0, 0, 0);
        let mut run_count = 0;
        let mut failures = Vec::new();
        for (input, supports) in &one.supports {
            let fx = Fixture::load("engine_mimo_iir", &format!("{case_name}_{input}"));
            let pb = problem(&fx);
            let indexed: Vec<_> = supports
                .iter()
                .map(|(r, s)| {
                    (
                        pb.roles.iter().position(|role| role == r).unwrap(),
                        s.clone(),
                    )
                })
                .collect();
            let (band, tail) = outcome(&pb, &indexed).unwrap();
            let o = fx.outputs();
            let posts: Vec<_> = std::iter::once(&o["post"])
                .chain(o["runs"].as_object().unwrap().values().map(|r| &r["post"]))
                .collect();
            run_count = posts.len();
            for (key, got, q) in [
                (
                    "band_db",
                    band,
                    1e-9 * number(&posts[0]["band_db"]).abs().max(1.0),
                ),
                (
                    "t60_change",
                    tail,
                    1e-9 * number(&posts[0]["t60_change"]).abs().max(1.0),
                ),
                ("kept", -(supports.len() as f64), 1.0),
            ] {
                let mut values: Vec<f64> = posts
                    .iter()
                    .map(|p| {
                        if key == "kept" {
                            -(p["final"].as_object().unwrap().len() as f64)
                        } else {
                            number(&p[key])
                        }
                    })
                    .collect();
                let reference = values[0];
                values.sort_by(f64::total_cmp);
                let min = values[0];
                let max = values[values.len() - 1];
                let cap = 3.0 * (max - min).max(q);
                n += 1;
                above += usize::from(got > max);
                if max > min {
                    varying += 1;
                    median_worse += usize::from(got > crate::decay::median(&values));
                }
                eprintln!(
                    "IIR_WHOLE {case_name}/{input}/{key} Rust={got:.17e} reference={reference:.17e} cap={cap:.17e} margin={:.17e} exceeds_125={}",
                    reference + cap - got,
                    got - reference > 1.25 * (max - min).max(q)
                );
                if case_name != "room"
                    && oracle_libm()
                    && (!got.is_finite() || got - reference > cap)
                {
                    failures.push(format!("{input}/{key}"));
                }
            }
        }
        let bound = super::e2e::binomial_quantile(n, 1.0 / (run_count + 1) as f64);
        let median_bound = super::e2e::binomial_quantile(varying, 0.5);
        eprintln!(
            "IIR_WHOLE_BINOMIAL {case_name} above={above}/{bound} n={n} median={median_worse}/{median_bound} varying={varying}"
        );
        if case_name != "room" && oracle_libm() {
            assert!(above <= bound && median_worse <= median_bound);
        }
        assert!(
            failures.is_empty(),
            "whole-path failures {case_name}: {failures:?}"
        );
    }
}

#[test]
fn mimo_iir_joint_cancels_within_one_second() {
    let fx = fixtures().remove(0);
    let pb = problem(&fx);
    let ctx = context(1);
    let x = fx.f64s(&fx.outputs()["reference"]["joint"]["x0"]);
    let pols = pols(&fx);
    std::thread::scope(|scope| {
        let work = scope.spawn(|| solve_joint(&pb, &Tuning::default(), &ctx, &x, &pols));
        std::thread::sleep(std::time::Duration::from_millis(50));
        let start = Instant::now();
        ctx.cancel().cancel();
        assert!(matches!(
            work.join().unwrap(),
            Err(crate::EngineError::Cancelled)
        ));
        assert!(start.elapsed().as_secs_f64() < 1.0);
    });
}

// Upstream tests/test_mimo_band_limit_1012.py: the v2 knobs, the band edges,
// the parameter bounds, and a seed that stays inside them.
#[test]
fn mimo_iir_band_limits_match_upstream_1012() {
    let t = Tuning::default();
    assert_eq!(
        (
            t.mimo_band_db,
            t.mimo_q_max,
            t.mimo_in_band,
            t.mimo_band_reg
        ),
        (15.0, 10.0, true, 0.05)
    );
    let old = Tuning {
        mimo_band_db: 30.0,
        mimo_q_max: 40.0,
        mimo_in_band: false,
        mimo_band_reg: 0.0,
        ..Tuning::default()
    };
    assert_eq!(band_of(40.0, 120.0, 150.0, &old), (15.0, 300.0));

    let (lo, hi) = band_of(40.0, 200.0, 150.0, &t);
    assert!((lo - 36.0).abs() < 1e-9 && (hi - 165.0).abs() < 1e-9);
    let small = Tuning {
        mimo_k_bands: 3,
        mimo_a_bands: 2,
        ..Tuning::default()
    };
    let (lb, ub) = bounds((lo, hi), &small);
    for k in 0..3 {
        let i = 2 + 3 * k;
        assert!((lb[i].exp() - lo).abs() < 1e-9 && (ub[i].exp() - hi).abs() < 1e-9);
        assert!((ub[i + 1].exp() - 10.0).abs() < 1e-9);
        assert_eq!((lb[i + 2], ub[i + 2]), (-15.0, 15.0));
    }

    // Deep dips and tall peaks: three resonances at the 600 Hz low rate plus a
    // little noise (upstream draws it from NumPy's PCG64; any small noise does).
    let mut x = vec![0.0; 180];
    x[3] = 1.0;
    for (f0, r) in [(28.0, 0.995), (47.0, 0.99), (71.0, 0.985)] {
        let w = 2.0 * std::f64::consts::PI * f0 / 600.0;
        let mut y = vec![0.0; x.len()];
        for n in 0..x.len() {
            let y1 = if n >= 1 { y[n - 1] } else { 0.0 };
            let y2 = if n >= 2 { y[n - 2] } else { 0.0 };
            y[n] = x[n] + 2.0 * r * w.cos() * y1 - r * r * y2;
        }
        x = y;
    }
    let mut state = 1012u64;
    for v in &mut x {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *v += 0.01 * ((state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0);
    }
    let band = band_of(30.0, 150.0, 150.0, &t);
    let seed = fit_one(
        &x,
        30.0,
        150.0,
        &[47.0],
        band,
        &t,
        IirDerivatives::CentralDifference,
        crate::PeqDerivatives::TwoPoint,
        &context(1),
    )
    .unwrap();
    let support = &unpack(&seed.x, &[seed.polarity], &t)[0];
    assert_eq!(support.peq.len(), t.mimo_k_bands);
    for &(f0, q, g) in &support.peq {
        assert!(g.abs() <= 15.0 + 1e-6, "gain {g}");
        assert!(q <= 10.0 + 1e-6, "q {q}");
        assert!(band.0 - 1e-6 <= f0 && f0 <= band.1 + 1e-6, "f0 {f0}");
    }
}

#[test]
fn mimo_iir_joint_seed_fallback_is_reported() {
    let fx = Fixture::load("engine_mimo_iir", "room_dba_L");
    let pb = problem(&fx);
    // Finite effort makes the normal matrices overflow, so both scales fail.
    // Seed fitting and postprocessing do not use this effort penalty.
    let tuning = Tuning {
        mimo_effort: 1e300,
        mimo_max_nfev: 1,
        ..Tuning::default()
    };
    let ctx = context(1);
    let x = fx.f64s(&fx.outputs()["reference"]["joint"]["x0"]);
    let joint = solve_joint(&pb, &tuning, &ctx, &x, &pols(&fx)).unwrap();
    assert_eq!(joint.status, -1, "both normal solves must fail");
    assert_eq!(
        joint.nfev, 0,
        "the result must be the untouched seed fallback"
    );
    let case = super::cases::load(&crate::tests::Oracle, "room_dba");
    let design = super::design::replay("room_dba");
    let ideal = crate::MimoDesign {
        ranges: pb
            .roles
            .iter()
            .cloned()
            .zip(pb.ranges.iter().copied().map(Some))
            .collect(),
        supports: vec![("L".into(), pb.roles.into_iter().zip(pb.fir).collect())],
        ..crate::MimoDesign::default()
    };
    let result = crate::design_mimo_iir(
        &design,
        &case.measurements,
        &case.config,
        &ideal,
        &crate::MimoRequest::default(),
        &tuning,
        &ctx,
    )
    .unwrap();
    assert!(
        result.notes.iter().any(|note| matches!(note,
        crate::Note::Mimo {
            note: crate::MimoNote::IirSeedFallback { support, status: -1 },
        } if support == "L")),
        "joint-fit seed fallback must be recorded: {:?}",
        result.notes
    );
}

#[test]
fn mimo_run_preserves_iir_seed_fallback_note() {
    let case = super::cases::load(&crate::tests::Oracle, "room_dba");
    let design = super::design::replay("room_dba");
    let tuning = Tuning {
        mimo_effort: 1e300,
        mimo_max_nfev: 1,
        ..Tuning::default()
    };
    let settings = secs_types::calibration::CalibrationSettings {
        mimo_on: true,
        mimo_fir: false,
        ..Default::default()
    };
    let run = crate::mimo::compute(
        &design,
        &case.measurements,
        &case.config,
        &settings,
        &tuning,
        &context(1),
    )
    .unwrap();
    assert!(
        run.notes.iter().any(|note| matches!(note,
        crate::Note::Mimo {
            note: crate::MimoNote::IirSeedFallback { support, status: -1 },
        } if support == "L")),
        "the run must retain the IIR seed fallback: {:?}",
        run.notes
    );
}

#[test]
fn mimo_validation_names_the_invalid_field() {
    let case = super::cases::load(&crate::tests::Oracle, "room_dba");
    let design = super::design::replay("room_dba");
    let ctx = context(1);
    for (request, field) in [
        (
            crate::MimoRequest {
                fsiso: 300.0,
                ..Default::default()
            },
            "fsiso",
        ),
        (
            crate::MimoRequest {
                mimo_early_ms: 61.0,
                ..Default::default()
            },
            "mimo_early_ms",
        ),
    ] {
        for error in [
            crate::design_mimo(&design, &case.measurements, &case.config, &request, &ctx)
                .unwrap_err(),
            crate::design_mimo_iir(
                &design,
                &case.measurements,
                &case.config,
                &crate::MimoDesign::default(),
                &request,
                &Tuning::default(),
                &ctx,
            )
            .unwrap_err(),
        ] {
            assert!(
                matches!(&error, crate::EngineError::Input(message) if message.contains(field)),
                "invalid {field} must be named: {error:?}"
            );
        }
    }
    let tuning = Tuning {
        mimo_q_max: 0.5,
        ..Default::default()
    };
    let error = crate::design_mimo_iir(
        &design,
        &case.measurements,
        &case.config,
        &crate::MimoDesign::default(),
        &crate::MimoRequest::default(),
        &tuning,
        &ctx,
    )
    .unwrap_err();
    assert!(matches!(error, crate::EngineError::Input(message) if message.contains("mimo_q_max")));
}
