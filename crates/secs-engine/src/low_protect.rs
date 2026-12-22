//! Measured rolloff and realized-response protection (ADRs 0022 and 0064).

use std::{collections::BTreeSet, sync::Arc};

use secs_dsp::{
    interp,
    response::{magnitude, peq_response},
    smooth::{Fraction, smooth_power},
};

use crate::{C, Note, decay, grid::design_freqs, input::Peq, levels};

/// Position-weighted power, not the coherent sum across microphone positions.
/// User filter corners select the same passband-maximum rule as MIMO; MIMO's
/// existing range finder and its arithmetic remain untouched.
pub(crate) fn rolloff(
    by_pos: &[(u32, Arc<[C]>)],
    main_position: u32,
    sub_filters: Option<(f64, f64)>,
) -> Option<f64> {
    let f = design_freqs();
    let positions: Vec<_> = by_pos.iter().map(|(p, _)| *p).collect();
    let weights = levels::weights(&positions, main_position);
    let mut power = vec![0.0; f.len()];
    let mut total = 0.0;
    for ((_, h), w) in by_pos.iter().zip(weights) {
        total += w;
        for (p, &h) in power.iter_mut().zip(h.iter()) {
            let a = magnitude(h);
            *p += w * a * a;
        }
    }
    if total == 0.0 {
        return None;
    }
    for p in &mut power {
        *p /= total;
    }
    let db: Vec<_> = smooth_power(f, &power, Fraction::Scalar(3.0))
        .expect("design grid")
        .iter()
        .map(|p| 10.0 * (p + 1e-30).log10())
        .collect();
    let (lo, hi) = if sub_filters.is_some() {
        (40.0, 80.0)
    } else {
        (200.0, 1000.0)
    };
    let mut reference = decay::median(
        &f.iter()
            .zip(&db)
            .filter(|(f, _)| (lo..=hi).contains(*f))
            .map(|(_, &v)| v)
            .collect::<Vec<_>>(),
    );
    let mut start = lo;
    if let Some((hp, lp)) = sub_filters.filter(|&(hp, lp)| hp != 0.0 || lp != 0.0) {
        let lo = hp.max(15.0);
        let hi = (if lp != 0.0 { lp.min(80.0) } else { 80.0 }).max(lo * 1.5);
        let indices: Vec<_> = f
            .iter()
            .enumerate()
            .filter(|(_, f)| (lo..=hi).contains(f))
            .map(|(i, _)| i)
            .collect();
        if indices.is_empty() {
            return None;
        }
        let values: Vec<_> = indices.iter().map(|&i| db[i]).collect();
        let k = indices[decay::first_max(&values)];
        reference = db[k];
        start = f[k];
    }
    if start <= 20.0 {
        return None;
    }
    let threshold = reference - 10.0;
    // A recovered room dip within half an octave below a -10 dB crossing is not
    // the low-frequency knee. Once the response stays below threshold past
    // that span, noise or room gain near 20-30 Hz cannot cancel the rolloff.
    const MAX_DIP_RECOVERY_RATIO: f64 = std::f64::consts::SQRT_2; // 0.5 octave
    let mut crossing: Option<f64> = None;
    let mut locked = false;
    let mut upper = start;
    let mut upper_db = interp(start, f, &db);
    for lower in f
        .iter()
        .copied()
        .rev()
        .filter(|&v| v >= 20.0 && v < start)
        .chain(std::iter::once(20.0))
    {
        let lower_db = interp(lower, f, &db);
        if let Some(hz) = crossing {
            if !locked && lower < hz / MAX_DIP_RECOVERY_RATIO {
                locked = true;
            }
            if !locked && lower_db >= threshold + 3.0 {
                crossing = None;
            }
        } else if lower_db <= threshold {
            crossing = Some(if upper_db > threshold {
                lower + (upper - lower) * (threshold - lower_db) / (upper_db - lower_db)
            } else {
                upper
            });
        }
        upper = lower;
        upper_db = lower_db;
    }
    crossing
}

pub(crate) fn clamp_centres(peq: &mut [Peq], rolloff: f64) {
    for (hz, _, gain) in peq {
        if *hz < rolloff {
            *gain = gain.min(0.0);
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct LimitOutcome {
    pub reduced: BTreeSet<usize>,
    pub cuts: usize,
}

fn db(h: C) -> f64 {
    let magnitude = magnitude(h);
    if magnitude.is_finite() {
        20.0 * magnitude.max(1e-30).log10()
    } else {
        f64::INFINITY
    }
}

fn worst(
    peq: &[Peq],
    fixed: &[C],
    rolloff: f64,
    floor: f64,
    eligible: Option<&[bool]>,
) -> Option<(usize, f64)> {
    let n = design_freqs().partition_point(|&f| f < rolloff);
    let mut worst = None;
    for (i, (p, &h)) in peq_response(&design_freqs()[..n], peq)
        .into_iter()
        .zip(fixed)
        .enumerate()
    {
        if design_freqs()[i] < floor || eligible.is_some_and(|mask| !mask[i]) {
            continue;
        }
        let excess = db(p * h) - 0.5;
        if excess > 0.0 && worst.is_none_or(|(_, previous)| excess > previous) {
            worst = Some((i, excess));
        }
    }
    worst
}

pub(crate) fn limited(peq: &[Peq], fixed: &[C], rolloff: f64) -> bool {
    worst(peq, fixed, rolloff, 10.0, None).is_none()
}

/// A PEQ whose own response keeps the bound, and what that took.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PeqGuard {
    pub rolloff_hz: f64,
    pub limited: bool,
    pub outcome: LimitOutcome,
}

impl PeqGuard {
    /// [`limit`] for a PEQ with no other filter beside it.
    pub(crate) fn apply(peq: &mut Vec<Peq>, rolloff_hz: f64) -> Self {
        let unity = vec![C::new(1.0, 0.0); design_freqs().len()];
        let outcome = limit(peq, &unity, rolloff_hz, LimitOutcome::default());
        Self {
            rolloff_hz,
            limited: limited(peq, &unity, rolloff_hz),
            outcome,
        }
    }

    /// Report the crossover PEQ of `role` beside its room correction. The two
    /// share one note when they share the bound, which a manual limit always
    /// does. The automatic limit finds the crossover PEQ's bound on the main
    /// alone, so a change there is named separately.
    pub(crate) fn report(&self, role: &str, notes: &mut Vec<Note>) {
        let (reduced, cuts) = (self.outcome.reduced.len(), self.outcome.cuts);
        for note in &mut *notes {
            if let Note::LowProtect {
                role: noted,
                rolloff_hz,
                limited,
                reduced: noted_reduced,
                cuts: noted_cuts,
                ..
            } = note
                && noted == role
                && *rolloff_hz == Some(self.rolloff_hz)
            {
                *limited &= self.limited;
                *noted_reduced += reduced;
                *noted_cuts += cuts;
                return;
            }
        }
        if reduced + cuts > 0 {
            notes.push(Note::LowProtect {
                role: role.to_owned(),
                rolloff_hz: Some(self.rolloff_hz),
                hp_hz: None,
                hp_from: None,
                xo_peq: true,
                limited: self.limited,
                reduced,
                cuts,
            });
        }
    }
}

/// Reduce only the boost contributing most at the worst protected bin, then
/// add cuts for fixed-response leakage. Never restore the unprotected fit.
/// `fixed` is the FIR (and unmodified cuts), or unity for a PEQ-only set.
pub(crate) fn limit(
    peq: &mut Vec<Peq>,
    fixed: &[C],
    rolloff: f64,
    mut outcome: LimitOutcome,
) -> LimitOutcome {
    // The state belongs to this PEQ list; discard it when a refit replaces it.
    // Protective cuts are appended, so their indices remain the trailing range.
    let cut_start = peq.len() - outcome.cuts;
    let n = design_freqs().partition_point(|&f| f < rolloff);
    let mut excluded = vec![false; n];
    for _ in 0..4 * peq.len() + 8 {
        let mut eligible = vec![false; n];
        for band in peq.iter().filter(|band| band.2 > 0.0) {
            for (allow, h) in eligible
                .iter_mut()
                .zip(peq_response(&design_freqs()[..n], &[*band]))
            {
                *allow |= db(h) > 0.05;
            }
        }
        for (allow, &skip) in eligible.iter_mut().zip(&excluded) {
            *allow &= !skip;
        }
        let Some((i, _)) = worst(peq, fixed, rolloff, 10.0, Some(&eligible)) else {
            break;
        };
        let f = [design_freqs()[i]];
        let mut candidate = None;
        for (band, &(_, _, gain)) in peq.iter().enumerate() {
            if gain > 0.0 {
                let contribution = db(peq_response(&f, &peq[band..=band])[0]);
                if contribution > 0.05
                    && candidate.is_none_or(|(_, previous)| contribution > previous)
                {
                    candidate = Some((band, contribution));
                }
            }
        }
        let Some((band, _)) = candidate else {
            break;
        };
        let (mut lo, mut hi) = (0.0, peq[band].2);
        peq[band].2 = 0.0;
        if db(peq_response(&f, peq)[0] * fixed[i]) > 0.5 {
            // This boost alone cannot fix the bin. Preserve its useful fill;
            // leave this bin to the protective-cut stage instead.
            peq[band].2 = hi;
            excluded[i] = true;
            continue;
        }
        for _ in 0..40 {
            let mid = (lo + hi) / 2.0;
            peq[band].2 = mid;
            if db(peq_response(&f, peq)[0] * fixed[i]) <= 0.5 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        peq[band].2 = lo;
        outcome.reduced.insert(band);
    }
    for _ in outcome.cuts..4 {
        let Some((i, excess)) = worst(peq, fixed, rolloff, 10.0, None) else {
            return outcome;
        };
        // DC/subsonic gain is corrected in the FIR, not with peaking cuts.
        if !excess.is_finite() {
            return outcome;
        }
        peq.push((design_freqs()[i], 1.4, -(excess + 0.1)));
        outcome.cuts += 1;
    }
    for _ in 0..8 {
        let Some((i, excess)) = worst(peq, fixed, rolloff, 10.0, None) else {
            break;
        };
        if !excess.is_finite() {
            break;
        }
        let f = [design_freqs()[i]];
        let strongest = peq[cut_start..]
            .iter()
            .enumerate()
            .map(|(index, &cut)| (cut_start + index, -db(peq_response(&f, &[cut])[0])))
            .filter(|(_, attenuation)| attenuation.is_finite() && *attenuation >= 1.0)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let Some((index, attenuation)) = strongest else {
            break;
        };
        let relative = attenuation / -peq[index].2;
        // Limit each step to 12 dB rather than magnifying a weak tail without bound.
        peq[index].2 -= (excess / relative).min(12.0);
    }
    outcome
}
