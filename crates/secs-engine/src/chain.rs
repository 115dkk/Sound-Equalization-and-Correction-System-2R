//! The response simulator over the signal-chain value: replays any stage of
//! the designed DSP on measured spectra.
//!
//! Upstream: `CorrectionEngine.stage_responses`, `input_response`,
//! `calibration._sub_out`, `xo_preview`, `sub_combine`, `stage_items`.

use crate::C;
use crate::input::Allpass;
use crate::measurement::ramp_phase;
use secs_dsp::response::allpass2;

/// One sub's BA row: upstream's `(gain dB, delay ms, polarity, all-passes)`.
#[derive(Debug, Clone, PartialEq)]
pub struct BaRow {
    /// Gain in dB.
    pub gain_db: f64,
    /// Delay in ms, internal axis.
    pub delay_ms: f64,
    /// Polarity, `1` or `-1`.
    pub polarity: i8,
    /// All-passes, in order.
    pub allpass: Vec<Allpass>,
}

/// One sub's output term, `_term`: `h · 10^(g/20) · polarity · delay · Π all-pass`
/// on the frequencies `f` (`h` and `f` have the same length: the design grid
/// or a subset of it). Each factor is a complex multiplication in NumPy's
/// order and formula (a real factor is the complex `(x, 0)`).
pub fn term(h: &[C], f: &[f64], row: &BaRow) -> Vec<C> {
    PreparedBaTerm::new(f, row).apply(h)
}

/// Candidate-dependent factors shared by all measurement positions. Keep the
/// factors separate: pre-multiplying them would change the floating-point order.
pub(crate) struct PreparedBaTerm {
    gain: C,
    polarity: C,
    delay: Vec<C>,
    allpass: Vec<Vec<C>>,
}

impl PreparedBaTerm {
    pub(crate) fn new(f: &[f64], row: &BaRow) -> Self {
        Self {
            gain: C::new(10f64.powf(row.gain_db / 20.0), 0.0),
            polarity: C::new(f64::from(row.polarity), 0.0),
            delay: f
                .iter()
                .map(|&f| C::from_polar(1.0, ramp_phase(f, row.delay_ms) * 0.001))
                .collect(),
            allpass: row
                .allpass
                .iter()
                .map(|&(f0, q)| allpass2(f, f0, q))
                .collect(),
        }
    }

    fn apply(&self, h: &[C]) -> Vec<C> {
        let mut out: Vec<_> = h
            .iter()
            .zip(&self.delay)
            .map(|(&h, &delay)| h * self.gain * self.polarity * delay)
            .collect();
        for factor in &self.allpass {
            for (v, &a) in out.iter_mut().zip(factor) {
                *v *= a;
            }
        }
        out
    }
}

pub(crate) fn sub_sum_prepared(hs: &[Vec<C>], terms: &[PreparedBaTerm], bins: usize) -> Vec<C> {
    let mut sum = vec![C::new(0.0, 0.0); bins];
    for (h, term) in hs.iter().zip(terms) {
        for (s, t) in sum.iter_mut().zip(term.apply(h)) {
            *s += t;
        }
    }
    sum
}

/// `_sub_sum` at one position: the sum of the subs' terms in sub order,
/// starting, as upstream, from the integer 0 (so a zero first term is +0).
pub fn sub_sum(terms: &[(&[C], &BaRow)], f: &[f64]) -> Vec<C> {
    let mut sum = vec![C::new(0.0, 0.0); f.len()];
    for (h, row) in terms {
        for (s, t) in sum.iter_mut().zip(term(h, f, row)) {
            *s += t;
        }
    }
    sum
}

/// The first channel `main` plays through that a position lacks: the main
/// itself and, when it has a crossover (`subs` is then every sub of the bus),
/// each sub. A main has a response, and enters a calculation, only where
/// nothing is missing.
pub(crate) fn missing_channel<'a>(
    main: &'a str,
    subs: impl IntoIterator<Item = &'a str>,
    measured: impl Fn(&str) -> bool,
) -> Option<&'a str> {
    std::iter::once(main)
        .chain(subs)
        .find(|role| !measured(role))
}

/// The first channel of the finished design that keeps `position` from having
/// a response for every main ([`stage_responses`]).
pub(crate) fn design_gap(
    design: &crate::design::Design,
    measured: impl Fn(&str) -> bool,
) -> Option<&str> {
    design.mains.iter().find_map(|main| {
        let bus = design
            .subs
            .as_ref()
            .filter(|_| main.xo_hz.is_some_and(|xo| xo != 0.0));
        missing_channel(
            &main.role,
            bus.into_iter()
                .flat_map(|sub| sub.rows.iter().map(|(role, _)| role.as_str())),
            &measured,
        )
    })
}

#[derive(Debug)]
pub struct StageResponses {
    pub top_xo: Vec<C>,
    pub sub_xo: Option<Vec<C>>,
    pub combined: Vec<C>,
    pub output: Vec<C>,
}

/// Replays upstream's internal axis without changing the design's spectra.
/// Supplied spectra already contain fixed and generated bundle sub filters,
/// as do upstream's `long_spectra` results.
pub fn stage_responses(
    design: &crate::design::Design,
    role: &str,
    spectra: &crate::measurement::Spectra,
    position: u32,
) -> Option<StageResponses> {
    use crate::{
        grid::{BINS, design_freqs},
        measurement::delay_response,
    };
    use secs_dsp::response::lr4;
    let main = design.mains.iter().find(|m| m.role == role)?;
    let h = spectra.get(position, role)?;
    if h.len() != BINS {
        return None;
    }
    let gain = C::new(10f64.powf(main.gain_db / 20.0), 0.0);
    let mut top: Vec<_> = h
        .iter()
        .zip(delay_response(main.align_delay_ms))
        .map(|(h, d)| h * d * gain)
        .collect();
    if let Some(p) = &main.top_response {
        for (h, p) in top.iter_mut().zip(p.iter()) {
            *h *= p;
        }
    }
    let sub_xo = if let (Some(xo), Some(sub)) = (main.xo_hz.filter(|x| *x != 0.0), &design.subs) {
        let terms: Option<Vec<_>> = sub
            .rows
            .iter()
            .map(|(r, row)| {
                let h = spectra.get(position, r)?;
                (h.len() == BINS).then_some((h.as_ref(), row))
            })
            .collect();
        let mut sum = sub_sum(&terms?, design_freqs());
        if let Some(p) = &sub.bus_response {
            for (h, p) in sum.iter_mut().zip(p.iter()) {
                *h *= p;
            }
        }
        for (h, p) in top.iter_mut().zip(lr4(design_freqs(), xo, "HP")) {
            *h *= p;
        }
        for (h, p) in sum.iter_mut().zip(lr4(design_freqs(), xo, "LP")) {
            *h *= p;
        }
        Some(sum)
    } else {
        None
    };
    let combined: Vec<_> = match &sub_xo {
        Some(sub) => top.iter().zip(sub).map(|(m, s)| m + s).collect(),
        None => top.clone(),
    };
    let output = combined
        .iter()
        .zip(main.response.iter())
        .map(|(h, f)| h * f)
        .collect();
    Some(StageResponses {
        top_xo: top,
        sub_xo,
        combined,
        output,
    })
}

pub(crate) fn stage_top(
    design: &crate::design::Design,
    role: &str,
    spectra: &crate::measurement::Spectra,
    position: u32,
    indices: &[usize],
) -> Option<Vec<C>> {
    use crate::{
        grid::{BINS, design_freqs},
        measurement::delay_response,
    };
    use secs_dsp::response::lr4;
    let main = design.mains.iter().find(|main| main.role == role)?;
    let measured = spectra.get(position, role)?;
    if measured.len() != BINS {
        return None;
    }
    let delay = delay_response(main.align_delay_ms);
    let gain = C::new(10f64.powf(main.gain_db / 20.0), 0.0);
    let mut top: Vec<_> = indices
        .iter()
        .map(|&index| measured[index] * delay[index] * gain)
        .collect();
    if let Some(response) = &main.top_response {
        for (value, &index) in top.iter_mut().zip(indices) {
            if let Some(response) = response.get(index) {
                *value *= response;
            }
        }
    }
    if let (Some(xo), Some(sub)) = (main.xo_hz.filter(|xo| *xo != 0.0), &design.subs) {
        let valid_subs = sub.rows.iter().all(|(role, _)| {
            spectra
                .get(position, role)
                .is_some_and(|response| response.len() == BINS)
        });
        if !valid_subs {
            return None;
        }
        let highpass = lr4(design_freqs(), xo, "HP");
        for (value, &index) in top.iter_mut().zip(indices) {
            *value *= highpass[index];
        }
    }
    Some(top)
}

pub fn input_response(
    design: &crate::design::Design,
    role: &str,
    spectra: &crate::measurement::Spectra,
    position: u32,
) -> Option<Vec<C>> {
    stage_responses(design, role, spectra, position).map(|s| s.output)
}

/// `h[idx]`: the bins of a design-grid spectrum at `idx`.
pub fn gather<T: Copy>(h: &[T], idx: &[usize]) -> Vec<T> {
    idx.iter().map(|&i| h[i]).collect()
}
