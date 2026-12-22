//! The low end must not switch the FIR phase strength across the whole band.
use std::f64::consts::TAU;

use secs_compute::Context;
use secs_dsp::response;
use secs_types::{
    calibration::{CalibrationSettings, LowLimit, Mode},
    chain::MainChannel,
};

use crate::{
    C, DesignRequest, Note,
    calibration::{ProjectView, engine_inputs},
    grid::design_freqs,
};

fn total_filter(main: &MainChannel) -> Vec<C> {
    crate::measurement::spectrum(&main.fir)
        .into_iter()
        .zip(response::peq_response(design_freqs(), &main.input_peq))
        .zip(response::peq_response(design_freqs(), &main.top_peq))
        .map(|((fir, peq), top)| fir * peq * top)
        .collect()
}

/// Rotation above 300 Hz that a manual limit may leave through the sub bus.
/// `room` measures up to 17.5 degrees in Mixed and 37.5 in Linear.
const ROTATION_DEG: f64 = 45.0;

/// How far the channels may differ in that rotation, in degrees, and the group
/// delay it may leave, in ms. `room` stays within 3.4 degrees and 0.36 ms while
/// the limit is at or below the 80 Hz crossover. 150 Hz also takes boost from
/// the crossover PEQ of each main, at 86 and 154 Hz (audit #266 TD-286). The
/// input PEQ refits around that, which reaches 300 Hz: up to 16.9 degrees
/// (Linear) and 1.83 ms (Mixed, 2 kHz upper limit). Part of it is the deep cut
/// a manual limit can leave at its own edge, an open problem of the response
/// guard that ADR 0064's supplement describes.
fn guarded_bounds(low_limit: LowLimit) -> (f64, f64) {
    match low_limit {
        LowLimit::Manual { hz } if hz > 80.0 => (20.0, 2.0),
        _ => (8.0, 0.5),
    }
}

fn check_room(mode: Mode, rc_hi: Option<f64>, gd_limit_ms: f64) {
    let case = super::cases::load(&super::Oracle, "room");
    let base: CalibrationSettings = serde_json::from_value(case.settings).unwrap();
    let view = ProjectView {
        groups: &case.config.groups,
        project_xo: &case.config.xo,
        target: &case.config.target,
        inverted: &[],
    };
    let run = |low_limit: LowLimit, guard: bool| {
        let settings = CalibrationSettings {
            mode,
            low_limit,
            rc_hi,
            ..base.clone()
        };
        let mut inputs = engine_inputs(&view, &case.measurements, &settings).unwrap();
        if !guard {
            // The RC edge alone, as before ADR 0064: the subs stay as designed.
            inputs.config.low_guard = crate::input::LowGuard::Off;
        }
        let ctx = Context::serial();
        let start = std::time::Instant::now();
        let design = crate::design(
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
        .unwrap();
        eprintln!(
            "{mode:?} {rc_hi:?} {low_limit:?} guard={guard} {:?} {:?}",
            start.elapsed(),
            design
                .mains
                .iter()
                .map(|m| (&m.role, m.phase_strength, m.phase_frac_used))
                .collect::<Vec<_>>()
        );
        design
    };
    let reference = run(LowLimit::Off, true);
    assert_eq!(reference.mains.len(), 3);
    let f = design_freqs();
    let auto = (rc_hi == Some(20000.0)).then_some(LowLimit::Auto);
    for low_limit in [40.0, 80.0, 150.0]
        .map(|hz| LowLimit::Manual { hz })
        .into_iter()
        .chain(auto)
    {
        let protected = low_limit == LowLimit::Auto;
        // D64 holds the strength with the guard on. The 5 degree bound is for
        // the RC edge alone: a manual limit also refits the sub bus (D66), so
        // the summed response the FIR phase follows is a different one.
        let guarded = run(low_limit, true);
        let design = if protected {
            None
        } else {
            Some(run(low_limit, false))
        };
        assert_eq!(guarded.mains.len(), reference.mains.len());
        let points = [300.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
        let rotation = |filter: &crate::Design, i: usize| {
            let original = total_filter(&reference.chain.mains[i]);
            let actual = total_filter(&filter.chain.mains[i]);
            let ratio: Vec<_> = actual.iter().zip(original).map(|(a, b)| a / b).collect();
            let phase = points.map(|hz| ratio[f.partition_point(|&x| x < hz)].arg().to_degrees());
            let band = f.partition_point(|&x| x < 300.0)..f.partition_point(|&x| x <= 1000.0);
            let mut gd = (f64::INFINITY, f64::NEG_INFINITY);
            for k in band {
                // The angle between adjacent bins is the unwrapped phase increment.
                let ms = -1000.0 * (ratio[k] / ratio[k - 1]).arg() / (TAU * (f[k] - f[k - 1]));
                assert!(ms.is_finite(), "GD={ms} ms at {} Hz", f[k]);
                gd = (gd.0.min(ms), gd.1.max(ms));
            }
            (phase, gd)
        };
        let (spread_deg, guarded_gd_ms) = guarded_bounds(low_limit);
        let mut guarded_phase = Vec::new();
        for (i, baseline) in reference.mains.iter().enumerate() {
            let label = format!("{mode:?} hi={rc_hi:?} {low_limit:?} {}", baseline.role);
            for filter in std::iter::once(&guarded).chain(&design) {
                let main = &filter.mains[i];
                assert_eq!(main.role, baseline.role);
                assert_eq!(main.phase_strength, baseline.phase_strength, "{label}");
                assert!(filter.notes.iter().any(|note| matches!(note,
                    Note::PhaseStrength { values } if values.iter().any(|v| v.role == main.role && v.value == main.phase_strength)
                )));
            }
            let Some(design) = &design else { continue };
            let (phase, (min, max)) = rotation(design, i);
            eprintln!("{label} edge phase={phase:.4?} GD=[{min:.5},{max:.5}] ms");
            assert!(
                phase.iter().all(|x| x.abs() < 5.0),
                "{label} phase={phase:?}"
            );
            assert!(
                min > -gd_limit_ms && max < gd_limit_ms,
                "{label} GD=[{min},{max}] ms"
            );
            let (phase, (min, max)) = rotation(&guarded, i);
            eprintln!("{label} guarded phase={phase:.4?} GD=[{min:.5},{max:.5}] ms");
            assert!(
                phase.iter().all(|x| x.abs() < ROTATION_DEG),
                "{label} guarded phase={phase:?}"
            );
            assert!(
                min > -guarded_gd_ms && max < guarded_gd_ms,
                "{label} guarded GD=[{min},{max}] ms"
            );
            guarded_phase.push(phase);
        }
        // The rotation left by the refitted subs is mostly common to the channels.
        for (k, hz) in points.iter().enumerate() {
            let values = guarded_phase.iter().map(|phase| phase[k]);
            let spread = values.clone().fold(f64::NEG_INFINITY, f64::max)
                - values.fold(f64::INFINITY, f64::min);
            assert!(
                guarded_phase.is_empty() || spread < spread_deg,
                "{mode:?} hi={rc_hi:?} {low_limit:?} spread={spread} at {hz} Hz"
            );
        }
    }
}

#[test]
fn low_limit_keeps_lower_actual_strength() {
    use super::lf_align::{config, correct};
    use crate::setup::Setup;
    // A broad dip through the low edge and a narrow all-pass below it.
    let h: std::sync::Arc<[C]> = response::peq_response(design_freqs(), &[(120.0, 0.5, -10.0)])
        .into_iter()
        .zip(response::allpass2(design_freqs(), 45.0, 4.0))
        .map(|(p, a)| p * a)
        .collect();
    let mut cfg = config(&h, Mode::Mixed);
    cfg.peq_bands = Some(0);
    let reference = correct(h.clone(), &cfg, &Setup::new(&cfg));
    cfg.rc_range.0 = 150.0;
    let actual = correct(h, &cfg, &Setup::new(&cfg));
    assert_eq!(reference.phase_strength, 0.9);
    assert_eq!(actual.phase_strength, 0.7);
}

#[test]
fn low_limit_shares_one_reference_fit_across_phase_candidates() {
    use super::lf_align::{config, synthetic};
    use crate::{Tuning, rc, setup::Setup};

    let comb = [(1, synthetic(80.0, 1.0))];
    let ctx = Context::serial();
    for (mode, lo, protect, expected) in [
        (Mode::Linear, 20.0, false, 0),
        (Mode::Zero, 80.0, true, 0),
        (Mode::Linear, 20.0, true, 1),
        (Mode::Linear, 80.0, false, 1),
    ] {
        let mut config = config(&comb[0].1, mode);
        config.rc_range.0 = lo;
        config.low_guard = if protect {
            crate::input::LowGuard::Measured
        } else {
            crate::input::LowGuard::Off
        };
        let mut references = 0;
        rc::channel_progress(
            &rc::RcInput {
                role: "L",
                comb: &comb,
                main_position: 1,
                level_db: 0.0,
                setup: &Setup::new(&config),
                config: &config,
                tuning: &Tuning {
                    gd_cuts: false,
                    ..Default::default()
                },
                positions: &[1],
                bus_rolloff_hz: Some(60.0),
            },
            &mut |_| vec![],
            &mut |req| {
                assert_eq!(req.lo, 20.0);
                references += 1;
                vec![]
            },
            &ctx,
            &rc::ChannelWork::new(&config),
            None,
        )
        .unwrap();
        assert_eq!(references, expected, "{mode:?} lo={lo} protect={protect}");
    }
}

#[test]
fn low_limit_keeps_mixed_full_band_phase() {
    check_room(Mode::Mixed, Some(20000.0), 0.3);
}

#[test]
#[ignore = "extended matrix of full room designs with production PEQ fits"]
fn low_limit_keeps_linear_and_auto_phase() {
    check_room(Mode::Linear, Some(20000.0), 0.3);
    check_room(Mode::Mixed, None, 0.3);
}

#[test]
#[ignore = "extended matrix of full room designs with production PEQ fits"]
fn low_limit_keeps_mixed_2khz_phase() {
    // The strength is 0.7 at every low limit here, before and after the cap.
    // What remains is the input PEQ refitted over a narrower band: C moves by
    // 0.35 ms near 461 Hz at rc_lo = 150. The bound pins that, not the cap.
    check_room(Mode::Mixed, Some(2000.0), 0.5);
}
