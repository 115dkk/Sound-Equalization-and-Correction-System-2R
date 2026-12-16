//! The low end must not switch the FIR phase strength across the whole band.
use std::f64::consts::TAU;

use secs_compute::Context;
use secs_dsp::response;
use secs_types::{
    calibration::{CalibrationSettings, Mode},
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
        .map(|(fir, peq)| fir * peq)
        .collect()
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
    let run = |rc_lo, low_protect| {
        let settings = CalibrationSettings {
            mode,
            rc_lo,
            rc_hi,
            low_protect,
            ..base.clone()
        };
        let inputs = engine_inputs(&view, &case.measurements, &settings).unwrap();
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
            "{mode:?} {rc_hi:?} lo={rc_lo} protect={low_protect} {:?} {:?}",
            start.elapsed(),
            design
                .mains
                .iter()
                .map(|m| (&m.role, m.phase_strength, m.phase_frac_used))
                .collect::<Vec<_>>()
        );
        design
    };
    let reference = run(20.0, false);
    assert_eq!(reference.mains.len(), 3);
    let f = design_freqs();
    let protect = (rc_hi == Some(20000.0)).then_some((20.0, true));
    for (rc_lo, protected) in [(40.0, false), (80.0, false), (150.0, false)]
        .into_iter()
        .chain(protect)
    {
        let design = run(rc_lo, protected);
        assert_eq!(design.mains.len(), reference.mains.len());
        for (i, main) in design.mains.iter().enumerate() {
            let baseline = &reference.mains[i];
            assert_eq!(main.role, baseline.role);
            let label = format!(
                "{mode:?} hi={rc_hi:?} lo={rc_lo} protect={protected} {}",
                main.role
            );
            assert_eq!(main.phase_strength, baseline.phase_strength, "{label}");
            assert!(design.notes.iter().any(|note| matches!(note,
                Note::PhaseStrength { values } if values.iter().any(|v| v.role == main.role && v.value == main.phase_strength)
            )));
            if protected {
                continue;
            }
            let original = total_filter(&reference.chain.mains[i]);
            let actual = total_filter(&design.chain.mains[i]);
            let ratio: Vec<_> = actual.iter().zip(original).map(|(a, b)| a / b).collect();
            let phase = [300.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0]
                .map(|hz| ratio[f.partition_point(|&x| x < hz)].arg().to_degrees());
            assert!(
                phase.iter().all(|x| x.abs() < 5.0),
                "{label} phase={phase:?}"
            );
            let band = f.partition_point(|&x| x < 300.0)..f.partition_point(|&x| x <= 1000.0);
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            let mut peak_hz = 0.0;
            for k in band {
                // The angle between adjacent bins is the unwrapped phase increment.
                let ms = -1000.0 * (ratio[k] / ratio[k - 1]).arg() / (TAU * (f[k] - f[k - 1]));
                assert!(ms.is_finite(), "{label} GD={ms} ms at {} Hz", f[k]);
                if ms.abs() > min.abs().max(max.abs()) || !min.is_finite() {
                    peak_hz = f[k];
                }
                min = min.min(ms);
                max = max.max(ms);
            }
            eprintln!("{label} phase={phase:.4?} GD=[{min:.5},{max:.5}] ms");
            assert!(
                min > -gd_limit_ms && max < gd_limit_ms,
                "{label} GD=[{min},{max}] ms, peak at {peak_hz} Hz"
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
        config.low_protect = protect;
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
