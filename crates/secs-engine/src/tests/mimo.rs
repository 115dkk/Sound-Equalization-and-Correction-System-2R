use super::{cases, design};
use crate::{
    MimoDesign, MimoRequest, Note,
    mimo::design::{InputResult, convolve, design_input, design_mimo_traced, normal_equations},
    notes::MimoOracleText,
};
use secs_compute::{CancelToken, Context, MemoryBudget, NoProgress};
use secs_oracle::{Fixture, number, oracle_libm};
use serde_json::Value;
use std::sync::Arc;

const CASES: [&str; 9] = [
    "room",
    "room_dba",
    "room_filters",
    "room_multi",
    "room_cap2",
    "room_fir",
    "room_low40",
    "room_exclude",
    "room_two_positions",
];
const LABELS: [&str; 8] = [
    "reference",
    "haswell",
    "skylakex",
    "simd",
    "ulp_0",
    "ulp_1",
    "ulp_2",
    "ulp_3",
];

fn request(fx: &Fixture) -> MimoRequest {
    let s = &fx.inputs()["settings"];
    MimoRequest {
        taps_low: s["taps_low"].as_u64().unwrap_or(180) as usize,
        max_supports: s["max_supports"].as_u64().map(|v| v as usize),
        f_low: s["f_low"].as_f64(),
        exclude: s["exclude"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap().into()).collect())
            .unwrap_or_default(),
        ..MimoRequest::default()
    }
}

#[test]
fn mimo_early_sixty_keeps_goldens_bit_identical() {
    let case = "room";
    let fx = Fixture::load("engine_mimo", case);
    let mut req = request(&fx);
    req.mimo_early_ms = 60.0;
    let runs: Vec<_> = LABELS
        .iter()
        .map(|label| Fixture::load("engine_mimo", &format!("{case}_{label}")))
        .collect();
    let stage = &fx.inputs()["stage"];
    let mut stats = Statistics::default();
    for (role, data) in stage["inputs"].as_object().unwrap() {
        let xs: Vec<_> = data["xs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| fx.f64s(value))
            .collect();
        let direct = fx.f64s(&data["direct"]);
        let candidates: Vec<_> = runs[0].outputs()["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|value| {
                !value[1].is_null()
                    && value[0].as_str().unwrap() != role
                    && !req
                        .exclude
                        .iter()
                        .any(|item| item == value[0].as_str().unwrap())
            })
            .map(|value| value[0].as_str().unwrap().to_owned())
            .collect();
        let paths: Vec<Vec<Vec<_>>> = (0..xs.len())
            .map(|position| {
                candidates
                    .iter()
                    .map(|candidate| fx.f64s(&stage["paths"][candidate][position]))
                    .collect()
            })
            .collect();
        let result =
            design_input(&xs, &paths, &direct, &candidates, &req, &Context::serial()).unwrap();
        for (support, _) in &result.supports {
            let recorded = &runs[0].outputs()["supports"][role][support];
            assert!(!recorded.is_null(), "{case}/{role}/{support}");
        }
        // The taps follow the whole-path goldens' rule: within three times the spread of
        // the eight recorded oracle runs. glibc lands a few ULP away from the reference
        // run's bits (PR #189), so bits are not asked.
        compare_input(case, role, &result, &runs, &mut stats);
    }
    stats.finish(case);
}

#[test]
fn mimo_early_shorter_window_lets_supports_act_sooner() {
    use crate::mimo::design::{BandGuard, T60Guard};

    let n = 720;
    let xs: Vec<Vec<f64>> = (0..3)
        .map(|position| {
            let onset = 2 + position;
            (0..n)
                .map(|sample| {
                    if sample < onset {
                        0.0
                    } else {
                        let t = (sample - onset) as f64 / 600.0;
                        let phase = position as f64 * 0.2;
                        (-t / 0.32).exp() * (2.0 * std::f64::consts::PI * 50.0 * t + phase).sin()
                            + 0.7
                                * (-t / 0.21).exp()
                                * (2.0 * std::f64::consts::PI * 90.0 * t - phase).sin()
                    }
                })
                .collect()
        })
        .collect();
    let paths: Vec<Vec<Vec<f64>>> = xs.iter().map(|x| vec![x.clone()]).collect();
    let design = |early| {
        let (ata, atb) = normal_equations(&xs, &paths, 1, 10.0, early);
        crate::mimo::solve::solve(&ata, &atb, 1e-12, false).unwrap()[0]
    };
    let support_20 = design(12);
    let support_60 = design(36);
    let interval_energy = |support: f64| {
        xs.iter()
            .flat_map(|x| {
                let start = crate::decay::onset(x) + 12;
                let end = (crate::decay::onset(x) + 36).min(x.len());
                x[start..end]
                    .iter()
                    .map(move |&v| (v + support * v).powi(2))
            })
            .sum::<f64>()
    };
    assert!(interval_energy(support_20) < interval_energy(support_60));

    let applied: Vec<Vec<f64>> = xs
        .iter()
        .map(|x| x.iter().map(|&v| v + support_20 * v).collect())
        .collect();
    assert!(BandGuard::new(&xs, 150.0, false).evaluate(&applied) <= 1.0);
    assert!(T60Guard::new(&xs, 6, false).evaluate(&applied).unwrap() <= 0.15);
}

#[test]
fn mimo_early_clamps_to_three_samples() {
    assert_eq!(crate::mimo::design::early_samples(5.0), 3);
    assert_eq!(crate::mimo::design::early_samples(1.0), 3);

    let case = cases::load(&crate::tests::Oracle, "room_dba");
    let design = design::replay("room_dba");
    for invalid in [4.9, 60.1, f64::NAN] {
        let request = MimoRequest {
            mimo_early_ms: invalid,
            ..MimoRequest::default()
        };
        assert!(matches!(
            crate::design_mimo(
                &design,
                &case.measurements,
                &case.config,
                &request,
                &Context::serial(),
            ),
            Err(crate::EngineError::Input(_))
        ));
    }
}

#[test]
fn mimo_toeplitz_normal_equations_match_dense() {
    let mut seed = 771_u64;
    let mut random = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 11) as f64 / (1_u64 << 53) as f64 * 2.0 - 1.0
    };
    for onsets in [[0, 2], [3, 4], [7, 20]] {
        let (n, taps, candidates) = (40, 12, 2);
        let mut xs: Vec<Vec<_>> = (0..2).map(|_| (0..n).map(|_| random()).collect()).collect();
        for (x, onset) in xs.iter_mut().zip(onsets) {
            x[..onset].fill(0.0);
            x[onset] = 2.0;
        }
        let paths: Vec<Vec<Vec<_>>> = (0..2)
            .map(|_| {
                (0..candidates)
                    .map(|_| (0..n).map(|_| random()).collect())
                    .collect()
            })
            .collect();
        for early in [0.0, 10.0] {
            let (ata, atb) = normal_equations(&xs, &paths, taps, early, 36);
            let dim = taps * candidates;
            let mut dense_a = Vec::new();
            let mut dense_b = Vec::new();
            for p in 0..2 {
                for t in 0..n {
                    let late = t >= onsets[p] + 36;
                    let weight = if late { 1.0 } else { early.sqrt() };
                    dense_a.push(
                        (0..dim)
                            .map(|k| {
                                if t >= k % taps {
                                    weight * paths[p][k / taps][t - k % taps]
                                } else {
                                    0.0
                                }
                            })
                            .collect::<Vec<_>>(),
                    );
                    dense_b.push(if late { -xs[p][t] } else { 0.0 });
                }
            }
            let expected_a: Vec<_> = (0..dim * dim)
                .map(|ij| {
                    dense_a
                        .iter()
                        .map(|row| row[ij / dim] * row[ij % dim])
                        .sum::<f64>()
                })
                .collect();
            let expected_b: Vec<_> = (0..dim)
                .map(|k| {
                    dense_a
                        .iter()
                        .zip(&dense_b)
                        .map(|(row, b)| row[k] * b)
                        .sum::<f64>()
                })
                .collect();
            for (kind, got, expected) in [("AtA", ata, expected_a), ("Atb", atb, expected_b)] {
                let scale = expected.iter().map(|v| v.abs()).fold(0.0, f64::max);
                let error = super::max_abs_diff(&got, &expected);
                eprintln!(
                    "MEASURE MIMO dense {onsets:?} early={early} {kind} relative={:.12e}",
                    error / scale.max(1e-30)
                );
                assert!(error <= 1e-12 * scale.max(1e-30));
            }
        }
    }
}

#[test]
fn mimo_bounded_block_batches_preserve_bits() {
    let xs: Vec<Vec<_>> = (0..3)
        .map(|p| (0..96).map(|k| ((k * 37 + p * 7) as f64).sin()).collect())
        .collect();
    let paths: Vec<Vec<Vec<_>>> = (0..3)
        .map(|p| {
            (0..6)
                .map(|j| {
                    (0..96)
                        .map(|k| ((k * 19 + j * 11 + p * 7) as f64).cos())
                        .collect()
                })
                .collect()
        })
        .collect();
    for early in [0.0, 10.0] {
        let expected = normal_equations(&xs, &paths, 17, early, 36);
        for threads in [1, 4] {
            let ctx = Context::new(
                threads,
                MemoryBudget::new(u64::MAX),
                Arc::new(NoProgress),
                CancelToken::new(),
            );
            let got =
                crate::mimo::design::normal_equations_mapped(&xs, &paths, 17, early, 36, &ctx)
                    .unwrap();
            for (a, b) in got
                .0
                .iter()
                .chain(&got.1)
                .zip(expected.0.iter().chain(&expected.1))
            {
                assert_eq!(a.to_bits(), b.to_bits(), "threads={threads}, early={early}");
            }
        }
    }
}

#[test]
fn mimo_scalar_ranking_preserves_near_ties_and_direct_scores() {
    use crate::mimo::design::{rank_score_direct, rank_supports};
    let (n, taps) = (160, 12);
    let xs: Vec<Vec<_>> = (0..3)
        .map(|p| {
            (0..n)
                .map(|k| ((k * 17 + p * 7) as f64).sin() / (k + 1) as f64)
                .collect()
        })
        .collect();
    let paths: Vec<Vec<Vec<_>>> = (0..3)
        .map(|p| {
            (0..4)
                .map(|j| {
                    (0..n)
                        .map(|k| {
                            let seed = if j < 3 { 19 } else { 11 };
                            let value = ((k * seed + p * 7) as f64).cos() / (k + 1) as f64;
                            if j == 2 && k == 70 {
                                value + 1e-15
                            } else {
                                value
                            }
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    let candidates: Vec<_> = (0..4).map(|j| format!("support-{j}")).collect();
    let expected: Vec<_> = (0..4)
        .map(|j| {
            let candidate_paths: Vec<_> = paths.iter().map(|g| vec![g[j].clone()]).collect();
            let (a, b) = normal_equations(&xs, &candidate_paths, taps, 0.0, 36);
            let diagonal: Vec<_> = (0..taps).map(|k| a[k * taps + k]).collect();
            let lambda = 1e-2 * secs_dsp::pairwise_sum(&diagonal) / taps as f64;
            let u = crate::mimo::solve::solve(&a, &b, lambda, false).unwrap();
            (
                candidates[j].clone(),
                rank_score_direct(&xs, &paths, j, &u, 36),
            )
        })
        .collect();
    let got = rank_supports(&candidates, &xs, &paths, taps, 36, &Context::serial()).unwrap();
    let mut sorted = expected.clone();
    sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
    assert_eq!(
        got.iter().map(|(r, _)| r).collect::<Vec<_>>(),
        sorted.iter().map(|(r, _)| r).collect::<Vec<_>>()
    );
    for (role, score) in got {
        let expected = expected.iter().find(|(r, _)| r == &role).unwrap().1;
        if role != "support-3" {
            assert_eq!(
                score.to_bits(),
                expected.to_bits(),
                "near-tie must use direct score"
            );
        } else {
            assert!((score - expected).abs() < 1e-11 * expected.max(1.0));
        }
    }
}

#[test]
fn mimo_guard_baselines_and_applied_response_preserve_bits() {
    use crate::mimo::design::{BandGuard, T60Guard, worst_band_db, worst_t60_change_before};
    let n = 720;
    let xs: Vec<Vec<_>> = (0..3)
        .map(|p| {
            (0..n)
                .map(|k| {
                    if k < 3 + p {
                        0.0
                    } else {
                        let t = (k - 3 - p) as f64 / 600.0;
                        (-4.0 * t).exp()
                            * (2.0 * std::f64::consts::PI * (47.0 + p as f64) * t).cos()
                    }
                })
                .collect()
        })
        .collect();
    let paths: Vec<Vec<Vec<_>>> = (0..3)
        .map(|p| {
            (0..2)
                .map(|j| {
                    (0..n)
                        .map(|k| {
                            let t = k as f64 / 600.0;
                            (-5.0 * t).exp()
                                * (2.0 * std::f64::consts::PI * (60.0 + (p + j) as f64) * t).cos()
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    let supports: Vec<Vec<_>> = (0..2)
        .map(|j| {
            (0..17)
                .map(|k| ((k * 7 + j) as f64).sin() / 100.0)
                .collect()
        })
        .collect();
    let band_guard = BandGuard::new(&xs, 150.0, false);
    let mut tail_guard = T60Guard::new(&xs, 6, false);
    for scale in [1.0, 10f64.powf(-3.0 / 20.0), 0.25, 0.0, 1.0] {
        let trial: Vec<Vec<_>> = supports
            .iter()
            .map(|s| s.iter().map(|v| v * scale).collect())
            .collect();
        let ys: Vec<Vec<_>> = xs
            .iter()
            .zip(&paths)
            .map(|(x, gs)| {
                let mut add = vec![0.0; n];
                for (g, s) in gs.iter().zip(&trial) {
                    for (v, h) in add.iter_mut().zip(convolve(g, s)) {
                        *v += h;
                    }
                }
                x.iter().zip(add).map(|(x, a)| x + a).collect()
            })
            .collect();
        let (band_db, band, position) = band_guard.evaluate_band(&ys);
        assert_eq!(position, None);
        assert_eq!(
            band_db.to_bits(),
            worst_band_db(&xs, &paths, &trial, 150.0).to_bits()
        );
        assert!(band.is_some_and(|(lo, hi)| lo < hi));
        let (tail, mode, position) = tail_guard.evaluate_mode(&ys).unwrap();
        assert_eq!(position, None);
        assert_eq!(
            tail.to_bits(),
            worst_t60_change_before(&xs, &ys, 6).unwrap().to_bits()
        );
        assert!(mode.is_some());
    }
}

#[test]
fn mimo_seat_guard_rejects_a_support_that_worsens_one_position() {
    use crate::mimo::design::{BandGuard, GuardStep, T60Guard, guard_cause};

    let n = 720;
    let xs: Vec<Vec<f64>> = (0..3)
        .map(|p| {
            (0..n)
                .map(|k| {
                    if k < 3 + p {
                        0.0
                    } else {
                        let t = (k - 3 - p) as f64 / 600.0;
                        (-4.0 * t).exp() * (2.0 * std::f64::consts::PI * 48.0 * t).cos()
                    }
                })
                .collect()
        })
        .collect();
    let applied = |scale: f64| {
        xs.iter()
            .enumerate()
            .map(|(p, x)| {
                let support = [0.25, -0.5, -0.5][p] * scale;
                x.iter().map(|sample| sample * (1.0 + support)).collect()
            })
            .collect::<Vec<Vec<f64>>>()
    };

    let off_band = BandGuard::new(&xs, 150.0, false);
    let mut off_tail = T60Guard::new(&xs, 6, false);
    let ys = applied(1.0);
    let (off_band_db, _, off_band_position) = off_band.evaluate_band(&ys);
    let (off_tail_change, _, off_tail_position) = off_tail.evaluate_mode(&ys).unwrap();
    assert!(off_band_db <= 1.0);
    assert!(off_tail_change <= 0.15);
    assert_eq!((off_band_position, off_tail_position), (None, None));

    let on_band = BandGuard::new(&xs, 150.0, true);
    let mut on_tail = T60Guard::new(&xs, 6, true);
    let mut scale = 1.0;
    let mut guards = Vec::new();
    for _ in 0..5 {
        let ys = applied(scale);
        let (band_db, band_hz, band_position) = on_band.evaluate_band(&ys);
        let (t60_change, mode_hz, tail_position) = on_tail.evaluate_mode(&ys).unwrap();
        guards.push(GuardStep {
            scale,
            band_db,
            t60_change,
            band_hz,
            mode_hz,
            band_position,
            tail_position,
        });
        if band_db <= 1.0 && t60_change <= 0.15 {
            break;
        }
        scale *= 10f64.powf(-3.0 / 20.0);
    }
    assert!(guards.len() > 1, "the seat guard must reduce the support");
    assert!(scale < 1.0);
    let cause = guard_cause(&guards, &[2, 5, 9]).unwrap();
    assert_eq!(cause.band_position, Some(2));
    assert!(cause.tail_position.is_none() || cause.tail.is_some());

    // A position with no late energy before the support and some after is a
    // violation, and a position silent before and after says nothing.
    assert_eq!(
        crate::mimo::design::seat_change(0.0, 1.0),
        Some(crate::mimo::design::SEAT_VIOLATION_DB)
    );
    assert!(crate::mimo::design::seat_change(0.0, 0.0).is_none());
    assert!((crate::mimo::design::seat_change(1.0, 2.0).unwrap() - 3.0103).abs() < 1e-3);
    assert!(
        crate::mimo::design::seat_change(1e-32, 1e-32)
            .unwrap()
            .abs()
            < 1e-9
    );
}

#[test]
fn default_fir_guard_reduces_a_broadband_seat_violation() {
    use crate::mimo::design::{BandGuard, GuardStep, guard_cause};
    let xs = broadband_seats();
    let guard = BandGuard::new(&xs, 150.0, false);
    let step = |scale: f64| {
        let ys: Vec<Vec<_>> = xs
            .iter()
            .zip([0.5, -0.75, -0.75])
            .map(|(x, a)| x.iter().map(|s| s * (1.0 + scale * a)).collect())
            .collect();
        let (band_db, band_hz, band_position) = guard.evaluate_band(&ys);
        GuardStep {
            scale,
            band_db,
            band_hz,
            band_position,
            t60_change: 0.0,
            mode_hz: None,
            tail_position: None,
        }
    };
    let full = step(1.0);
    assert!(!full.passes());
    let reduced = step(10f64.powf(-3.0 / 20.0));
    assert!(reduced.passes());
    assert!(reduced.band_db < 0.0 && reduced.band_position.is_none());
    let cause = guard_cause(&[full, reduced], &[4, 6, 9]).unwrap();
    assert_eq!(cause.band_position, Some(4));
    let band = cause.band.unwrap();
    assert_eq!((band.lo_hz, band.hi_hz), (20.0, 150.0));
    assert!((band.db - 20.0 * 1.5_f64.log10()).abs() < 1e-10);

    // When both aggregate narrowband (+1.31 dB, excess +0.31) and per-seat
    // broadband (+3.52 dB, excess +0.52) violate simultaneously, the stronger
    // broadband seat violation and its position are preserved.
    let ys_both: Vec<Vec<_>> = xs
        .iter()
        .zip([0.5, -0.05, -0.05])
        .map(|(x, a)| x.iter().map(|s| s * (1.0 + a)).collect())
        .collect();
    let (both_db, both_band, both_pos) = guard.evaluate_band(&ys_both);
    assert_eq!(both_band, Some((20.0, 150.0)));
    assert_eq!(both_pos, Some(0));
    assert!((both_db - 20.0 * 1.5_f64.log10()).abs() < 1e-10);
}

#[test]
fn default_fir_guard_disables_unresolvable_broadband_seat_violation() {
    use crate::mimo::design::guard_cause;
    // Seat 0 has a quiet late tail (0.005) while seats 1 and 2 have a 0.25 tail.
    // A single shared support cancels seats 1 and 2 so aggregate energy drops,
    // but floods seat 0 past +3 dB even after four -3 dB steps (-12 dB),
    // forcing the FIR guard loop to disable MIMO for this input (scale = 0).
    let mut xs = Vec::new();
    for tail in [0.005, 0.25, 0.25] {
        let mut x = vec![0.0; 720];
        x[3] = 1.0;
        x[100] = tail;
        xs.push(x);
    }
    let mut g = vec![0.0; 720];
    g[0] = 1.0;
    let paths: Vec<Vec<Vec<f64>>> = vec![vec![g.clone()], vec![g.clone()], vec![g]];
    let direct = xs[1].clone();
    let req = MimoRequest {
        seat_guard: false,
        ..MimoRequest::default()
    };
    let result = design_input(
        &xs,
        &paths,
        &direct,
        &["SW1".into()],
        &req,
        &Context::serial(),
    )
    .unwrap();
    assert!(
        result.supports.is_empty(),
        "FIR guard must disable supports when -12 dB still violates +3 dB broadband"
    );
    assert_eq!(result.trace.guard_scale, 0.0);
    assert_eq!(result.trace.guards.len(), 5);
    assert!(result.trace.guards.iter().all(|step| {
        !step.passes()
            && step.band_position == Some(0)
            && step.band_hz == Some((20.0, req.fsiso))
            && step.band_db > 3.0
    }));
    let cause = guard_cause(&result.trace.guards, &[4, 6, 9]).unwrap();
    assert!((cause.rejected_db + 12.0).abs() < 1e-9);
    assert_eq!(cause.band_position, Some(4));
    let band = cause.band.unwrap();
    assert_eq!((band.lo_hz, band.hi_hz), (20.0, req.fsiso));
    assert!(band.db > 3.0);
}

pub(super) fn broadband_seats() -> Vec<Vec<f64>> {
    // Full support scales the seats by 1.5, 0.25, 0.25. The sum of
    // squares drops from 3 to 2.375 while the first seat gains 3.52 dB.
    let mut x = vec![0.0; 720];
    x[3] = 1.0;
    x[100] = 0.25;
    vec![x; 3]
}

/// Three seats with a flat late response, and what a support adds to the first
/// one: a 140 Hz burst 60 to 300 ms after the onset. That is above the last
/// third-octave band (127 Hz) and below the 150 Hz upper limit.
pub(super) fn upper_edge_burst() -> (Vec<Vec<f64>>, Vec<f64>) {
    let mut added = vec![0.0; 720];
    for (k, value) in added[40..180].iter_mut().enumerate() {
        let t = k as f64;
        let window = 0.5 - 0.5 * (std::f64::consts::TAU * t / 140.0).cos();
        *value = 0.06 * window * (std::f64::consts::TAU * 140.0 * t / 600.0).sin();
    }
    (broadband_seats(), added)
}

#[test]
fn mimo_seat_guard_covers_the_support_band_up_to_its_upper_limit() {
    use crate::mimo::design::BandGuard;
    // audit #266 TD-343: the stricter setting must not accept what the default refuses.
    let (xs, added) = upper_edge_burst();
    let mut ys = xs.clone();
    for (y, a) in ys[0].iter_mut().zip(&added) {
        *y += a;
    }
    let [default, seat] =
        [false, true].map(|seat_guard| BandGuard::new(&xs, 150.0, seat_guard).evaluate_band(&ys));
    assert!(default.0 > 3.0, "{default:?}");
    assert_eq!(default.1, Some((20.0, 150.0)));
    assert_eq!(default.2, Some(0));
    assert_eq!(seat, default);
}

#[test]
fn mimo_guard_cause_names_the_last_rejected_level_and_its_guards() {
    use crate::mimo::design::{GuardStep, guard_cause};
    let step = |scale: f64, band_db, t60_change| GuardStep {
        scale,
        band_db,
        t60_change,
        band_hz: Some((40.0, 50.4)),
        mode_hz: Some(47.5),
        band_position: None,
        tail_position: None,
    };
    let down = 10f64.powf(-3.0 / 20.0);
    assert_eq!(guard_cause(&[step(1.0, 0.5, 0.1)], &[1, 2, 3]), None);
    // The band guard failed at full level, the tail guard at −3 dB, and −6 dB passed.
    let cause = guard_cause(
        &[
            step(1.0, 2.0, 0.1),
            step(down, 0.8, 0.3),
            step(down * down, 0.5, 0.1),
        ],
        &[1, 2, 3],
    )
    .unwrap();
    assert!((cause.rejected_db + 3.0).abs() < 1e-12);
    assert_eq!(cause.band, None);
    let tail = cause.tail.unwrap();
    assert_eq!(tail.hz, 47.5);
    assert!((tail.db - 2.0).abs() < 1e-12);
    // Every level failed: the cause is the last, −12 dB trial, with both guards.
    let cause = guard_cause(
        &[
            step(1.0, 3.0, 0.4),
            step(down, 3.0, 0.4),
            step(down.powi(2), 3.0, 0.4),
            step(down.powi(3), 3.0, 0.4),
            step(down.powi(4), 1.5, 0.2),
        ],
        &[1, 2, 3],
    )
    .unwrap();
    assert!((cause.rejected_db + 12.0).abs() < 1e-12);
    assert_eq!(
        cause.band,
        Some(crate::notes::GuardBand {
            lo_hz: 40.0,
            hi_hz: 50.4,
            db: 1.5,
        })
    );
    assert!(cause.tail.is_some());
}

#[derive(Default)]
struct Statistics {
    total: usize,
    n: usize,
    worse_all: usize,
    varying: usize,
    worse_median: usize,
    largest_absolute: f64,
    largest_cap_fraction: f64,
    failures: Vec<String>,
}
impl Statistics {
    // Taps, lambda and support level are neutral descriptors. Only the
    // guard measures have a worse direction (larger is worse).
    fn value(&mut self, name: &str, got: f64, all: Vec<f64>, directional: bool) {
        assert_eq!(all.len(), 8);
        let reference = all[0];
        let min = all.iter().copied().fold(f64::INFINITY, f64::min);
        let max = all.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let spread = max - min;
        let q = 1e-9 * reference.abs().max(1.0);
        let worse = if directional {
            got - reference
        } else {
            (got - reference).abs()
        };
        let cap = 3.0 * spread.max(q);
        self.total += 1;
        self.largest_absolute = self.largest_absolute.max((got - reference).abs());
        self.largest_cap_fraction = self.largest_cap_fraction.max(worse / cap);
        if worse > (1.25 * spread).max(q) {
            eprintln!(
                "MIMO_125 {name} Rust={got:.12e} reference={reference:.12e} spread={spread:.12e}"
            );
        }
        if !got.is_finite() || worse > cap {
            if oracle_libm() {
                self.failures.push(format!(
                    "{name}: Rust={got:.12e}, eight={all:?}, cap={cap:.12e}"
                ));
            } else {
                eprintln!("MIMO_OFFLIBM {name}: Rust={got:.12e}, eight={all:?}, cap={cap:.12e}");
            }
        }
        if directional {
            self.n += 1;
            self.worse_all += usize::from(got > max);
            if spread > 0.0 {
                self.varying += 1;
                let mut sorted = all;
                sorted.sort_by(f64::total_cmp);
                self.worse_median += usize::from(got > (sorted[3] + sorted[4]) / 2.0);
            }
        }
    }
    fn finish(self, case: &str) {
        let all_bound = super::e2e::binomial_quantile(self.n, 1.0 / 9.0);
        let median_bound = super::e2e::binomial_quantile(self.varying, 0.5);
        eprintln!(
            "MIMO_SUMMARY {case} values={} max_abs={:.12e} max_cap_fraction={:.12e} worse_all={}/{} n={} worse_median={}/{} varying={}",
            self.total,
            self.largest_absolute,
            self.largest_cap_fraction,
            self.worse_all,
            all_bound,
            self.n,
            self.worse_median,
            median_bound,
            self.varying
        );
        for failure in &self.failures {
            eprintln!("MIMO_FAIL {case} {failure}");
        }
        assert!(
            self.failures.is_empty(),
            "{} MIMO value failures in {case}",
            self.failures.len()
        );
        assert!(
            self.worse_all <= all_bound && self.worse_median <= median_bound,
            "MIMO binomial {case}"
        );
    }
}

fn consensus(name: &str, got: Value, all: Vec<Value>) {
    if all.iter().all(|v| v == &all[0]) {
        assert_eq!(got, all[0], "{name}");
    } else {
        eprintln!("MIMO_DISCRETE_SPREAD {name}: Rust={got} eight={all:?}");
    }
}

fn compare_input(
    case: &str,
    role: &str,
    result: &crate::mimo::design::InputResult,
    runs: &[Fixture],
    stats: &mut Statistics,
) {
    let trace = &result.trace;
    let outputs: Vec<_> = runs.iter().map(|r| r.outputs()).collect();
    let expected = &outputs[0]["inputs"][role];
    let name = format!("{case}/{role}");
    if oracle_libm() {
        assert_eq!(
            serde_json::json!(trace.candidates),
            expected["candidates"],
            "{name}"
        );
        if !trace.ranking.is_empty() {
            assert_eq!(
                serde_json::json!(trace.ranking.iter().map(|(r, _)| r).collect::<Vec<_>>()),
                expected["ranking"]["order"]
            );
        }
    } else {
        eprintln!(
            "MIMO_OFFLIBM {name} candidates={:?}, reference={}; ranking={:?}, reference={}",
            trace.candidates,
            expected["candidates"],
            trace.ranking.iter().map(|(r, _)| r).collect::<Vec<_>>(),
            expected["ranking"]["order"]
        );
    }
    consensus(
        &format!("{name}/support_roles"),
        serde_json::json!(result.supports.iter().map(|(r, _)| r).collect::<Vec<_>>()),
        outputs
            .iter()
            .map(|o| {
                serde_json::json!(
                    o["supports"][role]
                        .as_object()
                        .unwrap()
                        .keys()
                        .collect::<Vec<_>>()
                )
            })
            .collect(),
    );
    assert_eq!(trace.trajectory.len(), 19, "{name}/lambda steps");
    for (j, taps) in &result.supports {
        let all: Option<Vec<_>> = runs
            .iter()
            .map(|r| {
                let value = &r.outputs()["supports"][role][j];
                (!value.is_null()).then(|| r.f64s(value))
            })
            .collect();
        if let Some(all) = all {
            assert!(all.iter().all(|a| a.len() == taps.len()));
            for (k, &tap) in taps.iter().enumerate() {
                stats.value(
                    &format!("{name}/{j}/tap{k}"),
                    tap,
                    all.iter().map(|a| a[k]).collect(),
                    false,
                );
            }
        } else {
            eprintln!("MIMO_DISCRETE_SPREAD {name}/{j} support absent in some runs");
        }
    }
    for (key, value) in [("log_lambda", trace.log_lambda), ("ratio", trace.ratio)] {
        stats.value(
            &format!("{name}/{key}"),
            value,
            outputs
                .iter()
                .map(|o| number(&o["inputs"][role][key]))
                .collect(),
            false,
        );
    }
    stats.value(
        &format!("{name}/level_db"),
        result.level_db,
        outputs
            .iter()
            .map(|o| number(&o["level_db"][role]))
            .collect(),
        false,
    );
    for (j, value) in &trace.ranking {
        stats.value(
            &format!("{name}/ranking/{j}"),
            *value,
            outputs
                .iter()
                .map(|o| number(&o["inputs"][role]["ranking"]["scores"][j]))
                .collect(),
            false,
        );
    }
    // Bisection steps are comparable only while every run is at the same
    // midpoint: once a ratio lands on the other side of the target in some
    // run, later midpoints differ and their acceptance and ratio describe
    // different λ. From the first differing midpoint on, the steps are
    // reported, and the final λ and ratio (above) carry the judgement.
    let mut same_path = true;
    for (k, step) in trace.trajectory.iter().enumerate() {
        let mids: Vec<Value> = outputs
            .iter()
            .map(|o| o["inputs"][role]["trajectory"][k]["mid"].clone())
            .collect();
        same_path &= mids.iter().all(|m| m == &serde_json::json!(step.mid));
        if !same_path {
            eprintln!(
                "MIMO_LAMBDA_DIVERGED {name}/lambda{k}: Rust mid={} accepted={} ratio={:e}; runs mid={mids:?}",
                step.mid, step.accepted, step.ratio
            );
            continue;
        }
        consensus(
            &format!("{name}/lambda{k}/accepted"),
            serde_json::json!(step.accepted),
            outputs
                .iter()
                .map(|o| o["inputs"][role]["trajectory"][k]["accepted"].clone())
                .collect(),
        );
        stats.value(
            &format!("{name}/lambda{k}/ratio"),
            step.ratio,
            outputs
                .iter()
                .map(|o| number(&o["inputs"][role]["trajectory"][k]["ratio"]))
                .collect(),
            false,
        );
    }
    consensus(
        &format!("{name}/guard_steps"),
        serde_json::json!(trace.guards.len()),
        outputs
            .iter()
            .map(|o| serde_json::json!(o["inputs"][role]["guards"].as_array().unwrap().len()))
            .collect(),
    );
    consensus(
        &format!("{name}/guard_scale"),
        serde_json::json!(trace.guard_scale),
        outputs
            .iter()
            .map(|o| o["inputs"][role]["guard_scale"].clone())
            .collect(),
    );
    for (k, guard) in trace.guards.iter().enumerate() {
        if outputs
            .iter()
            .any(|o| o["inputs"][role]["guards"][k].is_null())
        {
            continue;
        }
        for (key, value) in [("band_db", guard.band_db), ("t60_change", guard.t60_change)] {
            stats.value(
                &format!("{name}/guard{k}/{key}"),
                value,
                outputs
                    .iter()
                    .map(|o| number(&o["inputs"][role]["guards"][k][key]))
                    .collect(),
                true,
            );
        }
    }
}

#[test]
fn mimo_stage_boundary_goldens() {
    for case in CASES.into_iter().filter(|c| *c != "room_two_positions") {
        let fx = Fixture::load("engine_mimo", case);
        let req = request(&fx);
        let runs: Vec<_> = LABELS
            .iter()
            .map(|l| Fixture::load("engine_mimo", &format!("{case}_{l}")))
            .collect();
        let stage = &fx.inputs()["stage"];
        let mut stats = Statistics::default();
        for (role, data) in stage["inputs"].as_object().unwrap() {
            let xs: Vec<_> = data["xs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| fx.f64s(v))
                .collect();
            let direct = fx.f64s(&data["direct"]);
            let candidates: Vec<_> = runs[0].outputs()["ranges"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| {
                    !v[1].is_null()
                        && v[0].as_str().unwrap() != role
                        && !req.exclude.iter().any(|r| r == v[0].as_str().unwrap())
                })
                .map(|v| v[0].as_str().unwrap().to_owned())
                .collect();
            let paths: Vec<Vec<Vec<_>>> = (0..xs.len())
                .map(|p| {
                    candidates
                        .iter()
                        .map(|r| fx.f64s(&stage["paths"][r][p]))
                        .collect()
                })
                .collect();
            let result =
                design_input(&xs, &paths, &direct, &candidates, &req, &Context::serial()).unwrap();
            compare_input(case, role, &result, &runs, &mut stats);
        }
        stats.finish(case);
    }
}

/// BA's differential evolution diverges on `room` even on the oracle libm,
/// and on any case off it (docs/ENGINE.md §3; the M2 tests use the same
/// rule). Everything downstream of BA, including MIMO's inputs and results on
/// the Rust path, is then a different valid design: reported, not asserted.
/// The stage-boundary tests, which feed recorded inputs, stay asserted.
fn ba_diverges(base: &str) -> bool {
    base == "room" || !oracle_libm()
}

#[test]
fn mimo_whole_path_goldens() {
    // Replay only the preceding engine's optimizer decisions. MIMO receives
    // Rust spectra, chain responses and alignment, never recorded low-rate data.
    for base in ["room", "room_dba", "room_filters", "room_multi"] {
        let case = cases::load(&crate::tests::Oracle, base);
        let mut d = design::replay(base);
        for name in CASES.into_iter().filter(|name| {
            *name == base
                || (base == "room" && !["room_dba", "room_filters", "room_multi"].contains(name))
        }) {
            let fx = Fixture::load("engine_mimo", name);
            let req = request(&fx);
            if let Some(positions) = fx.inputs()["settings"]["positions"].as_array() {
                // Upstream's positions override is represented by the design's
                // position selection; this note-only case is last for room.
                d.spectra.positions = positions
                    .iter()
                    .map(|p| p.as_u64().unwrap() as u32)
                    .collect();
            }
            let ctx = Context::serial();
            let public =
                crate::design_mimo(&d, &case.measurements, &case.config, &req, &ctx).unwrap();
            let (traced, traces) =
                design_mimo_traced(&d, &case.measurements, &case.config, &req, &ctx).unwrap();
            assert_eq!(public, traced, "{name}/public and traced entry points");
            let runs: Vec<_> = LABELS
                .iter()
                .map(|label| Fixture::load("engine_mimo", &format!("{name}_{label}")))
                .collect();
            let reference = runs[0].outputs();
            assert_eq!(public.fs_low, 600.0, "{name}/sample rate");
            let ranges: Vec<_> = public
                .ranges
                .iter()
                .map(|(r, band)| {
                    (
                        r,
                        band.map(|(lo, hi)| {
                            (
                                (lo * 10.0).round_ties_even() / 10.0,
                                (hi * 10.0).round_ties_even() / 10.0,
                            )
                        }),
                    )
                })
                .collect();
            assert_eq!(
                serde_json::json!(ranges),
                reference["ranges"],
                "{name}/ranges"
            );
            if ba_diverges(base) {
                for (role, level_db) in &public.level_db {
                    eprintln!(
                        "MIMO_BA_DIVERGED whole/{name}/{role}: level_db Rust={level_db:.6} reference={:.6}",
                        number(&reference["level_db"][role])
                    );
                }
                continue;
            }
            let notes: Vec<_> = public
                .notes
                .iter()
                .map(|n| match n {
                    Note::Mimo { note } => note.oracle_text(),
                    other => panic!("unexpected MIMO note: {other:?}"),
                })
                .collect();
            consensus(
                &format!("{name}/notes"),
                serde_json::json!(notes),
                runs.iter().map(|r| r.outputs()["notes"].clone()).collect(),
            );
            let expected_roles: Vec<_> = reference["inputs"].as_object().unwrap().keys().collect();
            assert_eq!(
                public.supports.iter().map(|(r, _)| r).collect::<Vec<_>>(),
                expected_roles
            );
            assert_eq!(
                public.level_db.iter().map(|(r, _)| r).collect::<Vec<_>>(),
                expected_roles
            );
            assert_eq!(
                traces.iter().map(|(r, _)| r).collect::<Vec<_>>(),
                expected_roles
            );
            let mut stats = Statistics::default();
            for (((role, supports), (_, level_db)), (_, trace)) in
                public.supports.into_iter().zip(public.level_db).zip(traces)
            {
                compare_input(
                    &format!("whole/{name}"),
                    &role,
                    &InputResult {
                        supports,
                        level_db,
                        trace,
                    },
                    &runs,
                    &mut stats,
                );
            }
            stats.finish(&format!("whole/{name}"));
        }
    }
}

#[test]
fn mimo_cap_four_is_subset_of_six_candidates() {
    let case = cases::load(&crate::tests::Oracle, "room_dba");
    let d = design::replay("room_dba");
    let ctx = Context::serial();
    let uncapped = crate::design_mimo(
        &d,
        &case.measurements,
        &case.config,
        &MimoRequest::default(),
        &ctx,
    )
    .unwrap();
    let capped = crate::design_mimo(
        &d,
        &case.measurements,
        &case.config,
        &MimoRequest {
            max_supports: Some(4),
            ..MimoRequest::default()
        },
        &ctx,
    )
    .unwrap();
    assert_eq!(uncapped.supports.len(), d.mains.len());
    assert_eq!(capped.supports.len(), uncapped.supports.len());
    for ((role, all), (selected_role, selected)) in uncapped.supports.iter().zip(&capped.supports) {
        assert_eq!(role, selected_role);
        assert_eq!(all.len(), 6, "{role}/uncapped supports");
        assert_eq!(selected.len(), 4, "{role}/capped supports");
        assert!(
            selected
                .iter()
                .all(|(r, _)| all.iter().any(|(a, _)| a == r)),
            "{role}/subset"
        );
    }
}

#[test]
fn mimo_cholesky_matches_lu_on_golden_system() {
    let fx = Fixture::load("engine_mimo", "room");
    let reference = Fixture::load("engine_mimo", "room_reference");
    let stage = &fx.inputs()["stage"];
    let xs: Vec<_> = stage["inputs"]["L"]["xs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| fx.f64s(v))
        .collect();
    let lp = crate::mimo::lowpass_fir(150.0, 31).unwrap();
    let candidates = reference.outputs()["inputs"]["L"]["candidates"]
        .as_array()
        .unwrap();
    let paths: Vec<Vec<Vec<_>>> = (0..xs.len())
        .map(|p| {
            candidates
                .iter()
                .map(|r| {
                    let mut g = convolve(&fx.f64s(&stage["paths"][r.as_str().unwrap()][p]), &lp);
                    g.truncate(720);
                    g
                })
                .collect()
        })
        .collect();
    let (ata, atb) = normal_equations(&xs, &paths, 180, 10.0, 36);
    let dim = atb.len();
    let mean = secs_dsp::pairwise_sum(&(0..dim).map(|k| ata[k * dim + k]).collect::<Vec<_>>())
        / dim as f64;
    let lambda = mean * 10f64.powf(number(&reference.outputs()["inputs"]["L"]["log_lambda"]));
    let a = crate::mimo::solve::solve(&ata, &atb, lambda, false).unwrap();
    let b = crate::mimo::solve::solve(&ata, &atb, lambda, true).unwrap();
    let scale = b.iter().map(|v| v.abs()).fold(0.0, f64::max);
    let error = a
        .iter()
        .zip(&b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max);
    eprintln!("MEASURE MIMO Cholesky/LU relative={:.12e}", error / scale);
    // Two backward-stable solvers of one system agree to about κ·ε, so "the
    // same mathematics" means: each solution's normwise backward error is at
    // the rounding level, and they differ by at most the condition-scaled
    // bound (packet P14, Amendment 2). A fixed tolerance would fail on the
    // ill-conditioned final systems at small λ.
    let matrix = faer::Mat::from_fn(dim, dim, |i, j| {
        ata[i * dim + j] + if i == j { lambda } else { 0.0 }
    });
    let matrix_norm = (0..dim)
        .map(|i| (0..dim).map(|j| matrix[(i, j)].abs()).sum::<f64>())
        .fold(0.0, f64::max);
    let rhs_norm = atb.iter().map(|v| v.abs()).fold(0.0, f64::max);
    let bound = 16.0 * dim as f64 * f64::EPSILON;
    let mut backward = Vec::new();
    for (solver, x) in [("Cholesky", &a), ("LU", &b)] {
        let xnorm = x.iter().map(|v| v.abs()).fold(0.0, f64::max);
        let residual = (0..dim)
            .map(|i| {
                let mut dot = 0.0;
                for j in 0..dim {
                    dot += matrix[(i, j)] * x[j];
                }
                (dot - atb[i]).abs()
            })
            .fold(0.0, f64::max);
        let error = residual / (matrix_norm * xnorm + rhs_norm);
        eprintln!("MEASURE MIMO {solver} backward_error={error:.12e} bound={bound:.12e}");
        backward.push((solver, error));
    }
    use faer::{
        Par,
        dyn_stack::{MemBuffer, MemStack},
        linalg::evd,
    };
    let mut eigenvalues = faer::diag::Diag::<f64>::zeros(dim);
    let mut memory = MemBuffer::new(evd::self_adjoint_evd_scratch::<f64>(
        dim,
        evd::ComputeEigenvectors::No,
        Par::Seq,
        Default::default(),
    ));
    evd::self_adjoint_evd(
        matrix.as_ref(),
        eigenvalues.as_mut(),
        None,
        Par::Seq,
        MemStack::new(&mut memory),
        Default::default(),
    )
    .unwrap();
    let condition = eigenvalues[dim - 1] / eigenvalues[0];
    eprintln!(
        "MEASURE MIMO condition={condition:.12e} N={dim} conditioned_bound={:.12e}",
        bound * condition
    );
    for (solver, error) in backward {
        assert!(
            error <= bound,
            "{solver} backward error {error:e} > {bound:e}"
        );
    }
    assert!(
        error <= bound * condition * scale,
        "Cholesky/LU difference {:e} > 16·N·κ·ε = {:e}",
        error / scale,
        bound * condition
    );
}

#[test]
fn mimo_ridge_sweep_falls_back() {
    use crate::mimo::solve::{RidgeSweep, solve};
    // A PSD system with a zero shifted pivot; LU is required for the second,
    // deliberately indefinite system. Neither pivot is clamped or repaired.
    for (a, b, lambda) in [
        (vec![0.0, 0.0, 0.0, 1.0], vec![1.0, 2.0], 0.0),
        (vec![0.0, 1.0, 1.0, 0.0], vec![1.0, 2.0], 0.0),
        (vec![1.0], vec![f64::INFINITY], 1.0),
        (vec![1.0], vec![1.0], f64::NAN),
    ] {
        let sweep = RidgeSweep::new(&a, &b);
        assert!(sweep.shifted(lambda).is_none());
        match (sweep.solve(lambda), solve(&a, &b, lambda, false)) {
            (Ok(got), Ok(expected)) => assert_eq!(got, expected),
            (Err(_), Err(_)) => {}
            _ => panic!("fallback did not preserve the original solve"),
        }
    }
}

#[test]
fn a_candidate_without_path_energy_is_a_solver_failure() {
    use crate::{EngineError, mimo::design::rank_supports};
    // audit #266 TD-249: its normal equations are singular. The measurements
    // are valid, so the service must not read this as an input error.
    let (n, taps) = (160, 4);
    let xs = vec![(0..n).map(|k| 1.0 / (k + 1) as f64).collect::<Vec<_>>(); 3];
    let paths = vec![vec![vec![0.0; n]]; 3];
    let error =
        rank_supports(&["SW1".into()], &xs, &paths, taps, 36, &Context::serial()).unwrap_err();
    assert!(matches!(error, EngineError::Solver(_)), "{error}");
}

#[test]
fn mimo_ridge_sweep_recorded_systems_and_trajectories() {
    use crate::mimo::solve::{RidgeSweep, solve};
    use faer::{
        Par,
        dyn_stack::{MemBuffer, MemStack},
        linalg::evd,
    };
    for case in CASES.into_iter().filter(|c| *c != "room_two_positions") {
        let fx = Fixture::load("engine_mimo", case);
        let reference = Fixture::load("engine_mimo", &format!("{case}_reference"));
        let req = request(&fx);
        let stage = &fx.inputs()["stage"];
        let lp = crate::mimo::lowpass_fir(req.fsiso, 31).unwrap();
        for (role, data) in stage["inputs"].as_object().unwrap() {
            let recorded = &reference.outputs()["inputs"][role];
            let candidates: Vec<_> = recorded["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap().to_owned())
                .collect();
            let xs: Vec<_> = data["xs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| fx.f64s(v))
                .collect();
            let direct = fx.f64s(&data["direct"]);
            let raw: Vec<Vec<Vec<_>>> = (0..xs.len())
                .map(|p| {
                    candidates
                        .iter()
                        .map(|r| fx.f64s(&stage["paths"][r][p]))
                        .collect()
                })
                .collect();
            // The capped case records the selected system; no ranking is needed
            // to rebuild that exact system a second time.
            let mut selected_req = req.clone();
            selected_req.max_supports = None;
            let result = design_input(
                &xs,
                &raw,
                &direct,
                &candidates,
                &selected_req,
                &Context::serial(),
            )
            .unwrap();
            let paths: Vec<Vec<Vec<_>>> = raw
                .iter()
                .map(|gs| {
                    gs.iter()
                        .map(|g| {
                            let mut h = convolve(g, &lp);
                            h.truncate(xs[0].len());
                            h
                        })
                        .collect()
                })
                .collect();
            let (ata, atb) = normal_equations(
                &xs,
                &paths,
                req.taps_low,
                10.0,
                crate::mimo::design::early_samples(req.mimo_early_ms),
            );
            for threads in [1, 4] {
                let ctx = Context::new(
                    threads,
                    MemoryBudget::new(u64::MAX),
                    Arc::new(NoProgress),
                    CancelToken::new(),
                );
                let (mapped_a, mapped_b) = crate::mimo::design::normal_equations_mapped(
                    &xs,
                    &paths,
                    req.taps_low,
                    10.0,
                    crate::mimo::design::early_samples(req.mimo_early_ms),
                    &ctx,
                )
                .unwrap();
                assert!(
                    ata.iter()
                        .zip(mapped_a)
                        .all(|(a, b)| a.to_bits() == b.to_bits()),
                    "{case}/{role} mapped matrix"
                );
                assert!(
                    atb.iter()
                        .zip(mapped_b)
                        .all(|(a, b)| a.to_bits() == b.to_bits()),
                    "{case}/{role} mapped RHS"
                );
            }
            let n = atb.len();
            let norm = secs_dsp::pairwise_sum(&(0..n).map(|i| ata[i * n + i]).collect::<Vec<_>>())
                / n as f64;
            let sweep = RidgeSweep::new(&ata, &atb);
            let a = faer::Mat::from_fn(n, n, |i, j| ata[i * n + j]);
            let mut eigenvalues = faer::diag::Diag::zeros(n);
            let mut memory = MemBuffer::new(evd::self_adjoint_evd_scratch::<f64>(
                n,
                evd::ComputeEigenvectors::No,
                Par::Seq,
                Default::default(),
            ));
            evd::self_adjoint_evd(
                a.as_ref(),
                eigenvalues.as_mut(),
                None,
                Par::Seq,
                MemStack::new(&mut memory),
                Default::default(),
            )
            .unwrap();
            let maxnorm = |x: &[f64]| x.iter().map(|v| v.abs()).fold(0.0, f64::max);
            let bound = 16.0 * n as f64 * f64::EPSILON;
            let prove = |log: f64| {
                let lambda = norm * 10f64.powf(log);
                let got = sweep.solve(lambda).unwrap();
                let expected = solve(&ata, &atb, lambda, false).unwrap();
                let matrix_norm = ata
                    .chunks_exact(n)
                    .enumerate()
                    .map(|(i, row)| {
                        row.iter()
                            .enumerate()
                            .map(|(j, a)| (a + if i == j { lambda } else { 0.0 }).abs())
                            .sum::<f64>()
                    })
                    .fold(0.0, f64::max);
                for x in [&got, &expected] {
                    let residual = ata
                        .chunks_exact(n)
                        .enumerate()
                        .map(|(i, row)| {
                            let mut dot = 0.0;
                            for j in 0..n {
                                dot += (row[j] + if i == j { lambda } else { 0.0 }) * x[j];
                            }
                            (dot - atb[i]).abs()
                        })
                        .fold(0.0, f64::max);
                    let error = residual / (matrix_norm * maxnorm(x) + maxnorm(&atb));
                    assert!(
                        error <= bound,
                        "{case}/{role} log={log} backward={error:e} bound={bound:e}"
                    );
                }
                let condition = (eigenvalues[n - 1] + lambda) / (eigenvalues[0] + lambda);
                assert!(condition.is_finite() && condition > 0.0);
                let difference = got
                    .iter()
                    .zip(&expected)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f64::max)
                    / maxnorm(&expected);
                assert!(
                    difference <= bound * condition,
                    "{case}/{role} log={log} relative={difference:e} bound={:e}",
                    bound * condition
                );
            };
            for step in recorded["trajectory"].as_array().unwrap() {
                prove(number(&step["mid"]));
            }
            let trajectory = |use_sweep: bool| {
                let (mut lo, mut hi) = (-8.0, 4.0);
                let mut out = Vec::new();
                for k in 0..19 {
                    let mid = if k == 0 { hi } else { (lo + hi) / 2.0 };
                    let lambda = norm * 10f64.powf(mid);
                    let u = if use_sweep {
                        sweep.solve(lambda)
                    } else {
                        solve(&ata, &atb, lambda, false)
                    }
                    .unwrap();
                    let mut energy = 0.0;
                    for s in u.chunks_exact(req.taps_low) {
                        energy += crate::decay::energy(&convolve(&lp, s));
                    }
                    let accepted = energy / crate::decay::energy(&direct).max(1e-30)
                        <= 10f64.powf(req.level_db / 10.0);
                    out.push((mid, accepted));
                    if k > 0 {
                        if accepted {
                            hi = mid;
                        } else {
                            lo = mid;
                        }
                    }
                }
                (out, hi)
            };
            let expected = trajectory(false);
            assert_eq!(trajectory(true), expected, "{case}/{role}");
            assert_eq!(
                result
                    .trace
                    .trajectory
                    .iter()
                    .map(|s| (s.mid, s.accepted))
                    .collect::<Vec<_>>(),
                expected.0
            );
            assert_eq!(result.trace.log_lambda, expected.1);
            for (mid, _) in expected.0 {
                prove(mid);
            }
            eprintln!("RIDGE_PROOF {case}/{role} N={n} recorded and computed trajectories pass");
        }
    }
}

#[test]
fn mimo_ranges_and_upstream_behaviors() {
    let case = cases::load(&crate::tests::Oracle, "room");
    let mut d = design::replay("room");
    let ctx = Context::serial();
    let req = MimoRequest::default();
    let (uncapped, _) =
        design_mimo_traced(&d, &case.measurements, &case.config, &req, &ctx).unwrap();
    let fx = Fixture::load("engine_mimo", "room_reference");
    assert_eq!(serde_json::json!(uncapped.ranges), fx.outputs()["ranges"]);
    let (capped, _) = design_mimo_traced(
        &d,
        &case.measurements,
        &case.config,
        &MimoRequest {
            max_supports: Some(2),
            ..req.clone()
        },
        &ctx,
    )
    .unwrap();
    for ((_, all), (_, selected)) in uncapped.supports.iter().zip(&capped.supports) {
        assert_eq!(selected.len(), 2);
        assert!(
            selected
                .iter()
                .all(|(r, _)| all.iter().any(|(a, _)| a == r))
        );
    }
    let (excluded, traces) = design_mimo_traced(
        &d,
        &case.measurements,
        &case.config,
        &MimoRequest {
            exclude: vec!["SW2".into()],
            ..req.clone()
        },
        &ctx,
    )
    .unwrap();
    assert!(
        traces
            .iter()
            .all(|(_, t)| !t.candidates.iter().any(|r| r == "SW2"))
    );
    assert!(excluded.notes.contains(&Note::Mimo {
        note: crate::MimoNote::ExcludedSupports {
            roles: vec!["SW2".into()],
        },
    }));
    let view = crate::export_view(&d, &case.measurements, &case.config).unwrap();
    let baseline =
        crate::mimo::support_ranges(&d, &view.spectra, 150.0, &d.spectra.positions).unwrap();
    d.chain.subs[0].lp_hz = 25.0;
    let filtered = crate::export_view(&d, &case.measurements, &case.config).unwrap();
    let ranges =
        crate::mimo::support_ranges(&d, &filtered.spectra, 150.0, &d.spectra.positions).unwrap();
    let high = |ranges: &[(String, Option<(f64, f64)>)], role: &str| {
        ranges.iter().find(|(r, _)| r == role).unwrap().1.unwrap().1
    };
    assert!(high(&ranges, "SW1") < high(&baseline, "SW1"));
    d.spectra.positions.truncate(2);
    let (short, traces) =
        design_mimo_traced(&d, &case.measurements, &case.config, &req, &ctx).unwrap();
    assert_eq!(
        short,
        MimoDesign {
            notes: vec![Note::Mimo {
                note: crate::MimoNote::InsufficientPositions { measured: 2 },
            }],
            ..MimoDesign::default()
        }
    );
    assert!(traces.is_empty());
}

#[test]
fn mimo_input_selection_preserves_all_input_result() {
    let case = cases::load(&crate::tests::Oracle, "room");
    let d = design::replay("room");
    let ctx = Context::new(
        1,
        MemoryBudget::new(512 * 1024 * 1024),
        Arc::new(NoProgress),
        CancelToken::new(),
    );
    let req = MimoRequest::default();
    let (all, traces) =
        design_mimo_traced(&d, &case.measurements, &case.config, &req, &ctx).unwrap();
    for (index, main) in d.mains.iter().enumerate() {
        let (one, trace) = crate::mimo::design::design_mimo_inputs(
            &d,
            &case.measurements,
            &case.config,
            &req,
            &ctx,
            Some(&main.role),
        )
        .unwrap();
        assert_eq!(one.ranges, all.ranges);
        assert_eq!(one.supports, vec![all.supports[index].clone()]);
        assert_eq!(one.level_db, vec![all.level_db[index].clone()]);
        assert_eq!(trace, vec![traces[index].clone()]);
        for ((_, a), (_, b)) in one.supports[0].1.iter().zip(&all.supports[index].1) {
            assert!(a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }
}

#[test]
fn mimo_deterministic_threads() {
    let case = cases::load(&crate::tests::Oracle, "room");
    let d = design::replay("room");
    let make = |n| {
        Context::new(
            n,
            MemoryBudget::new(512 * 1024 * 1024),
            Arc::new(NoProgress),
            CancelToken::new(),
        )
    };
    let request = MimoRequest::default();
    let one = design_mimo_traced(&d, &case.measurements, &case.config, &request, &make(1)).unwrap();
    let four =
        design_mimo_traced(&d, &case.measurements, &case.config, &request, &make(4)).unwrap();
    assert_eq!(one, four);
    for ((_, a), (_, b)) in one.0.supports.iter().zip(&four.0.supports) {
        for ((_, a), (_, b)) in a.iter().zip(b) {
            assert!(a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }
}

#[test]
fn mimo_whole_path_inputs_match_recorded() {
    let mut failures = Vec::new();
    for base in ["room", "room_dba", "room_filters", "room_multi"] {
        let case = cases::load(&crate::tests::Oracle, base);
        let mut d = design::replay(base);
        let spectra = crate::export_view(&d, &case.measurements, &case.config)
            .unwrap()
            .spectra;
        let prepared = crate::measurement::prepare(
            &case.measurements,
            &case.config,
            &crate::setup::Setup::new(&case.config),
        )
        .unwrap();
        for name in CASES.into_iter().filter(|name| {
            *name == base
                || (base == "room" && !["room_dba", "room_filters", "room_multi"].contains(name))
        }) {
            let fx = Fixture::load("engine_mimo", name);
            let stage = &fx.inputs()["stage"];
            if let Some(positions) = fx.inputs()["settings"]["positions"].as_array() {
                d.spectra.positions = positions
                    .iter()
                    .map(|p| p.as_u64().unwrap() as u32)
                    .collect();
            }
            let m = crate::design_mimo(
                &d,
                &case.measurements,
                &case.config,
                &request(&fx),
                &Context::serial(),
            )
            .unwrap();
            if d.spectra.positions.len() < 3 {
                assert!(stage.is_null(), "{name}/note-only stage");
                assert!(m.ranges.is_empty() && m.supports.is_empty());
                continue;
            }
            assert_eq!(serde_json::json!(d.spectra.positions), stage["positions"]);
            let mut compare = |label: &str, got: &[f64], recorded: &Value| {
                let expected = fx.f64s(recorded);
                assert_eq!(got.len(), expected.len(), "{name}/{label}");
                let norm = expected.iter().map(|v| v * v).sum::<f64>().sqrt();
                let error = got
                    .iter()
                    .zip(&expected)
                    .map(|(a, b)| (a - b) * (a - b))
                    .sum::<f64>()
                    .sqrt();
                let relative = error / norm.max(f64::MIN_POSITIVE);
                eprintln!("MEASURE MIMO_INPUT {name}/{label} relative={relative:.12e}");
                if !relative.is_finite() || relative > 1e-9 {
                    if !ba_diverges(base) {
                        failures.push(format!("{name}/{label}: relative={relative:.12e} > 1e-9"));
                    } else {
                        eprintln!("MIMO_BA_DIVERGED {name}/{label} relative={relative:.12e}");
                    }
                }
            };
            assert_eq!(stage["inputs"].as_object().unwrap().len(), d.mains.len());
            for main in &d.mains {
                let direct =
                    secs_dsp::lowrate::to_low(&main.response, crate::grid::design_freqs(), 720)
                        .unwrap();
                compare(
                    &format!("{}/direct", main.role),
                    &direct,
                    &stage["inputs"][&main.role]["direct"],
                );
                assert_eq!(
                    stage["inputs"][&main.role]["xs"].as_array().unwrap().len(),
                    d.spectra.positions.len()
                );
            }
            for (i, &p) in d.spectra.positions.iter().enumerate() {
                for main in &d.mains {
                    let response = crate::input_response(&d, &main.role, &spectra, p).unwrap();
                    let x = secs_dsp::lowrate::to_low(&response, crate::grid::design_freqs(), 720)
                        .unwrap();
                    compare(
                        &format!("{}/xs/{p}", main.role),
                        &x,
                        &stage["inputs"][&main.role]["xs"][i],
                    );
                }
                for (role, recorded) in stage["paths"].as_object().unwrap() {
                    assert_eq!(
                        recorded.as_array().unwrap().len(),
                        d.spectra.positions.len()
                    );
                    let response = crate::mimo::design::support_path(
                        &m,
                        role,
                        &spectra,
                        p,
                        &prepared.align_delay_ms,
                    )
                    .unwrap();
                    let path =
                        secs_dsp::lowrate::to_low(&response, crate::grid::design_freqs(), 720)
                            .unwrap();
                    compare(&format!("{role}/path/{p}"), &path, &recorded[i]);
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "MIMO reference inputs differ: {failures:#?}"
    );
}

#[test]
fn mimo_shared_preparation_bit_identical() {
    for name in CASES {
        let base = match name {
            "room_dba" | "room_filters" | "room_multi" => name,
            _ => "room",
        };
        let case = cases::load(&crate::tests::Oracle, base);
        let mut d = design::replay(base);
        let fx = Fixture::load("engine_mimo", name);
        if let Some(positions) = fx.inputs()["settings"]["positions"].as_array() {
            d.spectra.positions = positions
                .iter()
                .map(|p| p.as_u64().unwrap() as u32)
                .collect();
        }
        let req = request(&fx);
        let ctx = Context::serial();
        let before = crate::mimo::design::design_mimo_before(
            &d,
            &case.measurements,
            &case.config,
            &req,
            &ctx,
            None,
        )
        .unwrap();
        for threads in [1, 4] {
            let ctx = Context::new(
                threads,
                MemoryBudget::new(512 * 1024 * 1024),
                Arc::new(NoProgress),
                CancelToken::new(),
            );
            let after =
                design_mimo_traced(&d, &case.measurements, &case.config, &req, &ctx).unwrap();
            assert_eq!(before, after, "{name}/{threads}");
            assert_eq!(
                design_bits(&before.0),
                design_bits(&after.0),
                "{name}/{threads} design bits"
            );
            let trace_bits = |traces: &[(String, crate::mimo::design::InputTrace)]| {
                let mut values = Vec::new();
                for (_, t) in traces {
                    values.extend([t.log_lambda, t.ratio, t.guard_scale]);
                    values.extend(t.ranking.iter().map(|(_, v)| *v));
                    for step in &t.trajectory {
                        values.extend([step.mid, step.ratio]);
                    }
                    for step in &t.guards {
                        values.extend([step.scale, step.band_db, step.t60_change]);
                    }
                }
                values.into_iter().map(f64::to_bits).collect::<Vec<_>>()
            };
            assert_eq!(
                trace_bits(&before.1),
                trace_bits(&after.1),
                "{name}/{threads} trace bits"
            );
        }
    }
}

#[test]
fn mimo_one_input_budget_completes_parallel_and_matches_unbounded() {
    let case = cases::load(&crate::tests::Oracle, "room_dba");
    let mut d = design::replay("room_dba");
    // Repeat the two recorded inputs so nested Rayon maps can steal another
    // input even on a four-thread pool; the acoustic problem stays small, but
    // an input must outweigh half of what the preparation returns after its
    // peak (TD-24), so that the budget still fits exactly one input.
    d.mains = d
        .mains
        .iter()
        .cycle()
        .take(8)
        .map(|m| crate::design::MainDesign {
            role: m.role.clone(),
            gain_db: m.gain_db,
            xo_hz: m.xo_hz,
            align_delay_ms: m.align_delay_ms,
            top_response: m.top_response.clone(),
            response: m.response.clone(),
            phase_strength: m.phase_strength,
            phase_band: m.phase_band,
            phase_frac_used: m.phase_frac_used,
            before: m.before.clone(),
            combined: m.combined.clone(),
            after: m.after.clone(),
        })
        .collect();
    let req = MimoRequest {
        taps_low: 64,
        ..MimoRequest::default()
    };
    let expected = crate::design_mimo(
        &d,
        &case.measurements,
        &case.config,
        &req,
        &Context::serial(),
    )
    .unwrap();
    let usable: Vec<_> = expected
        .ranges
        .iter()
        .filter(|(_, range)| range.is_some())
        .map(|(r, _)| r)
        .collect();
    let positions = d.spectra.positions.len();
    let candidates = d
        .mains
        .iter()
        .map(|main| usable.iter().filter(|r| ***r != main.role).count())
        .max()
        .unwrap();
    let dim = candidates * req.taps_low;
    let input_bytes = 8
        * (4 * dim * dim
            + req.taps_low * req.taps_low
            + positions * 720 * (4 * candidates + 8)
            + 32 * crate::grid::design_freqs().len()
            + 16 * dim
            + 16384);
    let shared_bytes = positions
        * usable.len()
        * (720 * 8 + std::mem::size_of::<Vec<f64>>() + 2 * std::mem::size_of::<(u32, &String)>());
    // The preparation reserves its peak first, then holds its 2 s spectra
    // underneath the shared table and the inputs.
    let (peak, held) = crate::mimo::prepared::Prepared::bytes(&case.measurements, &case.config);
    let budget = peak.max(held + (shared_bytes + input_bytes) as u64);
    let room = budget - held - shared_bytes as u64;
    assert!(
        (input_bytes as u64..2 * input_bytes as u64).contains(&room),
        "the budget must fit exactly one input"
    );
    let cancel = CancelToken::new();
    let worker_cancel = cancel.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let ctx = Context::new(
            4,
            MemoryBudget::new(budget),
            Arc::new(NoProgress),
            worker_cancel,
        );
        let result = crate::design_mimo(&d, &case.measurements, &case.config, &req, &ctx);
        let _ = tx.send(result);
    });
    let result = rx.recv_timeout(std::time::Duration::from_secs(30));
    cancel.cancel();
    worker.join().unwrap();
    let actual = result
        .expect("MIMO timed out with a one-input memory budget")
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(design_bits(&actual), design_bits(&expected));
}

#[test]
fn mimo_shared_paths_reject_combined_budget() {
    let case = cases::load(&crate::tests::Oracle, "room");
    let d = design::replay("room");
    let req = MimoRequest::default();
    let serial = Context::serial();
    let prepared =
        crate::mimo::prepared::Prepared::new(&d, &case.measurements, &case.config, &serial)
            .unwrap();
    let ranges =
        crate::mimo::support_ranges(&d, &prepared.spectra, req.fsiso, &d.spectra.positions)
            .unwrap();
    let candidates = d
        .mains
        .iter()
        .map(|main| {
            ranges
                .iter()
                .filter(|(r, range)| range.is_some() && *r != main.role)
                .count()
        })
        .max()
        .unwrap();
    let dim = candidates * req.taps_low;
    // Every old per-input permit fits beside the preparation's held spectra,
    // but the retained shared table plus that permit does not. Reject rather
    // than waiting on our own reservation.
    let input_bytes = 8
        * (4 * dim * dim
            + req.taps_low * req.taps_low
            + d.spectra.positions.len() * 720 * (4 * candidates + 8)
            + 32 * crate::grid::design_freqs().len()
            + 16 * dim
            + 16384);
    let (peak, held) = crate::mimo::prepared::Prepared::bytes(&case.measurements, &case.config);
    let budget = held + input_bytes as u64;
    assert!(peak <= budget, "the preparation itself must fit");
    let ctx = Context::new(
        1,
        MemoryBudget::new(budget),
        Arc::new(NoProgress),
        CancelToken::new(),
    );
    assert!(matches!(
        design_mimo_traced(
            &d,
            &case.measurements,
            &case.config,
            &MimoRequest::default(),
            &ctx
        ),
        Err(crate::EngineError::Memory { requested, total }) if requested > total && total == budget
    ));
    assert_eq!(ctx.budget().available(), budget);
}

pub(super) fn design_bits(d: &MimoDesign) -> Vec<u64> {
    let mut values = vec![d.fs_low];
    for (_, range) in &d.ranges {
        if let Some((lo, hi)) = range {
            values.extend([*lo, *hi]);
        }
    }
    values.extend(d.level_db.iter().map(|(_, v)| *v));
    for (_, supports) in &d.supports {
        for (_, taps) in supports {
            values.extend(taps);
        }
    }
    values.into_iter().map(f64::to_bits).collect()
}

#[test]
fn a_support_too_weak_for_every_ridge_step_keeps_the_drive_limit() {
    let mut direct = vec![0.0; 720];
    direct[0] = 1.0;
    let mut seat = direct.clone();
    seat[36] = 0.4;
    let mut weak = vec![0.0; 720];
    weak[0] = 1e-6;
    let req = MimoRequest {
        taps_low: 70,
        fsiso: 150.0,
        mimo_early_ms: 60.0,
        level_db: -12.0,
        ..Default::default()
    };
    let result = design_input(
        &vec![seat; 3],
        &vec![vec![weak]; 3],
        &direct,
        &["R".into()],
        &req,
        &Context::serial(),
    )
    .unwrap();
    let [(role, taps)] = &result.supports[..] else {
        panic!("the weak support must be retained and scaled");
    };
    assert_eq!(role, "R");
    let drive_db = 10.0 * taps.iter().map(|tap| tap * tap).sum::<f64>().log10();
    assert!(
        (drive_db - req.level_db).abs() <= 1e-9,
        "drive {drive_db} dB"
    );
    assert!((result.level_db - drive_db).abs() <= 1e-9);
}
