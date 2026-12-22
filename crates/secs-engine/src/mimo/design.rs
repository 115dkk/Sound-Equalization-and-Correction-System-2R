//! Port of SECS 2 `src/secs/mimo.py` (GPL-3.0), support ranges and guards.
//! Normal equations exploit the Toeplitz blocks without allocating A.

use secs_dsp::{
    fft,
    fir::firwin,
    grid::geomspace,
    iir::{BType, Sos, butter, sosfilt},
    interp, pairwise_sum,
    response::hp2,
    smooth::{Fraction, smooth_power},
};

use crate::{
    C, Design, EngineError, Note, Spectra,
    decay::{self, onset},
    grid::design_freqs,
    measurement::delay_response,
};

const FS_LOW: f64 = 600.0;
/// The guards retain their established 60 ms definition (P177).
pub(super) const GUARD_EARLY: usize = 36;

pub(crate) fn early_samples(mimo_early_ms: f64) -> usize {
    ((mimo_early_ms * FS_LOW / 1000.0).round() as usize).max(3)
}

use super::solve::solve;
#[cfg(any(test, feature = "test-support"))]
use crate::{EngineConfig, MeasurementSet};
#[cfg(test)]
use secs_compute::MapError;
use secs_compute::{Context, MemoryError, StageProgress};

#[derive(Debug, Clone, PartialEq)]
pub struct MimoRequest {
    pub fsiso: f64,
    pub level_db: f64,
    pub f_low: Option<f64>,
    pub max_supports: Option<usize>,
    pub exclude: Vec<String>,
    pub groups: Option<Vec<String>>,
    pub taps_low: usize,
    pub mimo_early_ms: f64,
    pub seat_guard: bool,
}

impl Default for MimoRequest {
    fn default() -> Self {
        Self {
            fsiso: 150.0,
            level_db: -12.0,
            f_low: None,
            max_supports: None,
            exclude: Vec::new(),
            groups: None,
            taps_low: 180,
            mimo_early_ms: 60.0,
            seat_guard: false,
        }
    }
}

pub type SupportRanges = Vec<(String, Option<(f64, f64)>)>;
pub type InputSupports = Vec<(String, Vec<(String, Vec<f64>)>)>;

#[derive(Debug, Clone, PartialEq)]
pub struct MimoDesign {
    pub fs_low: f64,
    pub ranges: SupportRanges,
    pub supports: InputSupports,
    pub level_db: Vec<(String, f64)>,
    pub notes: Vec<Note>,
}

impl Default for MimoDesign {
    fn default() -> Self {
        Self {
            fs_low: FS_LOW,
            ranges: Vec::new(),
            supports: Vec::new(),
            level_db: Vec::new(),
            notes: Vec::new(),
        }
    }
}

pub fn lowpass_fir(fc: f64, taps: usize) -> Result<Vec<f64>, EngineError> {
    Ok(firwin(taps, fc, FS_LOW)?)
}

/// Position-mean one-third-octave support ranges, in main then sub order.
/// Long spectra must already include the sub's fixed and bundle filters.
pub fn support_ranges(
    design: &Design,
    spectra: &Spectra,
    fsiso: f64,
    positions: &[u32],
) -> Result<SupportRanges, EngineError> {
    if positions.is_empty() || !fsiso.is_finite() || fsiso <= 0.0 {
        return Err(EngineError::Input("invalid MIMO range inputs".into()));
    }
    let f = design_freqs();
    let mut out = Vec::new();
    for (role, sub) in design
        .mains
        .iter()
        .map(|m| (m.role.as_str(), None))
        .chain(design.chain.subs.iter().map(|s| (s.role.as_str(), Some(s))))
    {
        let Some(paths): Option<Vec<_>> = positions.iter().map(|&p| spectra.get(p, role)).collect()
        else {
            continue;
        };
        let mut power = vec![0.0; f.len()];
        for h in paths {
            if h.len() != f.len() {
                return Err(EngineError::Input("invalid MIMO spectrum length".into()));
            }
            for (sum, h) in power.iter_mut().zip(h.iter()) {
                let a = h.re.hypot(h.im);
                *sum += a * a;
            }
        }
        for p in &mut power {
            *p /= positions.len() as f64;
        }
        let db: Vec<_> = smooth_power(f, &power, Fraction::Scalar(3.0))?
            .iter()
            .map(|p| 10.0 * (p + 1e-30).log10())
            .collect();
        let (lo_ref, hi_ref) = if sub.is_some() {
            (30.0, 80.0)
        } else {
            (200.0, 1000.0)
        };
        let mut reference = decay::median(
            &f.iter()
                .zip(&db)
                .filter(|(f, _)| (lo_ref..=hi_ref).contains(*f))
                .map(|(_, &v)| v)
                .collect::<Vec<_>>(),
        );
        let mut start = if sub.is_some() {
            50.0
        } else {
            fsiso.min(200.0)
        };
        if let Some(s) = sub.filter(|s| s.hp_hz != 0.0 || s.lp_hz != 0.0) {
            let lo = s.hp_hz.max(15.0);
            let hi = (if s.lp_hz != 0.0 {
                s.lp_hz.min(80.0)
            } else {
                80.0
            })
            .max(lo * 1.5);
            let indices: Vec<_> = f
                .iter()
                .enumerate()
                .filter(|(_, f)| (lo..=hi).contains(f))
                .map(|(k, _)| k)
                .collect();
            let values: Vec<_> = indices.iter().map(|&k| db[k]).collect();
            let k = indices[decay::first_max(&values)];
            reference = db[k];
            start = f[k];
        }
        let low = geomspace(start, 15.0, 200)
            .into_iter()
            .find(|&v| interp(v, f, &db) < reference - 10.0)
            .unwrap_or(15.0)
            .max(if sub.is_some() { 20.0 } else { 50.0 });
        let high = geomspace(start, fsiso, 200)
            .into_iter()
            .find(|&v| interp(v, f, &db) < reference - 10.0)
            .unwrap_or(fsiso);
        out.push((
            role.to_owned(),
            (low < high.min(fsiso) * 0.8).then(|| {
                (
                    (low * 10.0).round_ties_even() / 10.0,
                    (high * 10.0).round_ties_even() / 10.0,
                )
            }),
        ));
    }
    Ok(out)
}

/// Arrival-aligned acoustic path with the fourth-order lower-edge protection.
pub fn support_path(
    mimo: &MimoDesign,
    role: &str,
    spectra: &Spectra,
    position: u32,
    align_delay_ms: &[(String, f64)],
) -> Result<Vec<C>, EngineError> {
    let h = spectra
        .get(position, role)
        .ok_or_else(|| EngineError::Input(format!("missing MIMO path {position}/{role}")))?;
    let delay = align_delay_ms
        .iter()
        .find(|(r, _)| r == role)
        .map_or(0.0, |(_, ms)| *ms);
    let low = mimo
        .ranges
        .iter()
        .find(|(r, _)| r == role)
        .and_then(|(_, r)| *r)
        .map_or(50.0, |r| r.0);
    Ok(h.iter()
        .zip(delay_response(delay))
        .zip(hp2(design_freqs(), low))
        .map(|((&h, d), hp)| h * d * (hp * hp))
        .collect())
}

pub(crate) fn convolve(a: &[f64], b: &[f64]) -> Vec<f64> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    // NumPy's convolve swaps the operands when the second is longer, then
    // accumulates the first operand in increasing index order for each output.
    let (a, b) = if a.len() < b.len() { (b, a) } else { (a, b) };
    (0..a.len() + b.len() - 1)
        .map(|t| {
            let mut sum = 0.0;
            for k in t.saturating_sub(b.len() - 1)..=(t.min(a.len() - 1)) {
                sum += a[k] * b[t - k];
            }
            sum
        })
        .collect()
}

/// One block pair `(j, jj)` of the weighted normal equations, summed over
/// positions in order, and the right-hand side of `j` when `j == jj`.
/// The first row/column are direct time sums; the diagonal recurrence handles
/// the truncated last sample and the weight step after the protected interval.
fn block_pair(
    xs: &[Vec<f64>],
    paths: &[Vec<Vec<f64>>],
    (j, jj): (usize, usize),
    taps: usize,
    early_weight: f64,
    early_samples: usize,
) -> (Vec<f64>, Vec<f64>) {
    let mut total = vec![0.0; taps * taps];
    let mut rhs = vec![0.0; if j == jj { taps } else { 0 }];
    for (x, gs) in xs.iter().zip(paths) {
        let n = x.len();
        let e = (onset(x) + early_samples).min(n);
        let c = |t: usize| if t < e { early_weight } else { 1.0 };
        let (g, h) = (&gs[j], &gs[jj]);
        for (k, b) in rhs.iter_mut().enumerate() {
            for t in e.max(k)..n {
                *b -= x[t] * g[t - k];
            }
        }
        let mut block = vec![0.0; taps * taps];
        for k in 0..taps {
            for t in k..n {
                block[k * taps] += c(t) * g[t - k] * h[t];
            }
        }
        for l in 1..taps {
            for t in l..n {
                block[l] += c(t) * g[t] * h[t - l];
            }
        }
        for k in 0..taps - 1 {
            for l in 0..taps - 1 {
                let mut v = block[k * taps + l] - c(n - 1) * g[n - 1 - k] * h[n - 1 - l];
                if e < n && e > k.max(l) {
                    v += (1.0 - early_weight) * g[e - 1 - k] * h[e - 1 - l];
                }
                block[(k + 1) * taps + l + 1] = v;
            }
        }
        for (sum, v) in total.iter_mut().zip(block) {
            *sum += v;
        }
    }
    (total, rhs)
}

/// A block pair's index and its `(block, rhs)`.
type PairBlock = ((usize, usize), (Vec<f64>, Vec<f64>));

fn block_pairs(candidates: usize) -> Vec<(usize, usize)> {
    (0..candidates)
        .flat_map(|j| (j..candidates).map(move |jj| (j, jj)))
        .collect()
}

/// Place the upper-triangle blocks; AᵀA is symmetric, and the opposite
/// triangle reuses the same value instead of a second accumulation.
fn place(blocks: Vec<PairBlock>, ata: &mut [f64], atb: &mut [f64], taps: usize) {
    let dim = atb.len();
    for ((j, jj), (block, rhs)) in blocks {
        if j == jj {
            atb[j * taps..(j + 1) * taps].copy_from_slice(&rhs);
        }
        for k in 0..taps {
            for l in 0..taps {
                if j != jj || k <= l {
                    let (row, col) = (j * taps + k, jj * taps + l);
                    ata[row * dim + col] = block[k * taps + l];
                    ata[col * dim + row] = block[k * taps + l];
                }
            }
        }
    }
}

/// Weighted normal equations, position-major paths, row-major output.
/// `early_weight=10` is the design system, `0` is candidate ranking.
pub(crate) fn normal_equations(
    xs: &[Vec<f64>],
    paths: &[Vec<Vec<f64>>],
    taps: usize,
    early_weight: f64,
    early_samples: usize,
) -> (Vec<f64>, Vec<f64>) {
    let candidates = paths[0].len();
    let dim = candidates * taps;
    let (mut ata, mut atb) = (vec![0.0; dim * dim], vec![0.0; dim]);
    for pair in block_pairs(candidates) {
        let block = block_pair(xs, paths, pair, taps, early_weight, early_samples);
        place(vec![(pair, block)], &mut ata, &mut atb, taps);
    }
    (ata, atb)
}

/// [`normal_equations`] with the block pairs as a map over `ctx`. Each block
/// keeps the position order of its sums, and placement adds nothing, so the
/// result has the same bits for any thread count.
#[cfg(test)]
pub(crate) fn normal_equations_mapped(
    xs: &[Vec<f64>],
    paths: &[Vec<Vec<f64>>],
    taps: usize,
    early_weight: f64,
    early_samples: usize,
    ctx: &Context,
) -> Result<(Vec<f64>, Vec<f64>), EngineError> {
    normal_equations_progress(
        xs,
        paths,
        taps,
        early_weight,
        early_samples,
        &block_pairs(paths[0].len()),
        ctx,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn normal_equations_progress(
    xs: &[Vec<f64>],
    paths: &[Vec<Vec<f64>>],
    taps: usize,
    early_weight: f64,
    early_samples: usize,
    pairs: &[(usize, usize)],
    ctx: &Context,
    progress: Option<&StageProgress<'_>>,
) -> Result<(Vec<f64>, Vec<f64>), EngineError> {
    check(ctx)?;
    let candidates = paths[0].len();
    let dim = candidates * taps;
    let (mut ata, mut atb) = (vec![0.0; dim * dim], vec![0.0; dim]);
    // Retain at most eight completed blocks alongside AᵀA. Each block keeps
    // its original position/time sums; placement only copies disjoint entries.
    for pairs in pairs.chunks(8) {
        let blocks = ctx
            .map(pairs.to_vec(), |pair| {
                (
                    pair,
                    block_pair(xs, paths, pair, taps, early_weight, early_samples),
                )
            })
            .map_err(|_| EngineError::Cancelled)?;
        place(blocks, &mut ata, &mut atb, taps);
        if let Some(progress) = progress {
            progress.advance(pairs.len() as u64);
        }
    }
    Ok((ata, atb))
}

// Retain the direct form as an independent guard oracle and diagnostic entry.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn worst_band_db(
    xs: &[Vec<f64>],
    paths: &[Vec<Vec<f64>>],
    supports: &[Vec<f64>],
    fsiso: f64,
) -> f64 {
    let n = xs[0].len();
    let nf = 2 * n;
    let bins = secs_dsp::grid::freqs(nf, FS_LOW).expect("MIMO grid");
    let mut bands = third_octave_bands(fsiso);
    let refs: Vec<_> = xs.iter().map(Vec::as_slice).collect();
    bands.extend(
        decay::late_peaks(&refs, 6)
            .iter()
            .map(|&f| (f - 1.5, f + 1.5)),
    );
    let mut before = vec![0.0; bands.len()];
    let mut after = before.clone();
    for (x, gs) in xs.iter().zip(paths) {
        let mut add = vec![0.0; n];
        for (g, s) in gs.iter().zip(supports) {
            for (a, v) in add.iter_mut().zip(convolve(g, s)) {
                *a += v;
            }
        }
        let e = (onset(x) + GUARD_EARLY).min(n);
        for (acc, addition) in [(&mut before, false), (&mut after, true)] {
            let mut y = vec![0.0; nf];
            for t in e..n {
                y[t] = x[t] + if addition { add[t] } else { 0.0 };
            }
            let spectrum: Vec<_> = fft::rfft(&y)
                .iter()
                .map(|h| {
                    let a = h.re.hypot(h.im);
                    a * a
                })
                .collect();
            for (total, &(lo, hi)) in acc.iter_mut().zip(&bands) {
                let begin = bins.partition_point(|&f| f < lo);
                let end = bins.partition_point(|&f| f < hi);
                *total += pairwise_sum(&spectrum[begin..end]);
            }
        }
    }
    before
        .iter()
        .zip(after)
        .filter(|(a, _)| **a > 0.0)
        .map(|(a, b)| 10.0 * ((b + 1e-30) / a).log10())
        .reduce(f64::max)
        .unwrap_or(-99.0)
}

/// The guards' third-octave bands from 20 Hz while the upper edge stays below
/// `fsiso`, as `(lo, hi)` in Hz (TD-75: the CPU guard, its direct-form oracle
/// and the IIR guard share them).
pub(crate) fn third_octave_bands(fsiso: f64) -> Vec<(f64, f64)> {
    let stop = (fsiso / 20.0).log2() + 1e-9;
    let edges: Vec<_> = (0..)
        .map(|k| k as f64 / 3.0)
        .take_while(|&v| v < stop)
        .map(|v| 20.0 * 2f64.powf(v))
        .collect();
    edges.windows(2).map(|v| (v[0], v[1])).collect()
}

pub(crate) const BROADBAND_SEAT_LIMIT_DB: f64 = 3.0;

/// Use the same late-window FFT as the summed bands. Only a violation
/// replaces a passing narrowband result, keeping ordinary traces intact.
#[derive(Debug)]
pub(super) struct Broadband {
    bins: std::ops::Range<usize>,
    pub(super) before: Vec<f64>,
}

impl Broadband {
    pub(super) fn new(f: &[f64], fsiso: f64) -> Self {
        let end = f.partition_point(|&hz| hz < fsiso);
        let start = f.partition_point(|&hz| hz < 20.0).min(end);
        Self {
            bins: start..end,
            before: Vec::new(),
        }
    }

    pub(super) fn energy(&self, spectrum: &[f64]) -> f64 {
        pairwise_sum(&spectrum[self.bins.clone()])
    }

    pub(super) fn violation(&self, after: &[f64]) -> Option<(usize, f64)> {
        let mut worst = BROADBAND_SEAT_LIMIT_DB;
        let mut position = None;
        for (p, (&a, &b)) in self.before.iter().zip(after).enumerate() {
            if let Some(db) = seat_change(a, b)
                && db > worst
            {
                worst = db;
                position = Some(p);
            }
        }
        position.map(|p| (p, worst))
    }
}

#[derive(Debug)]
pub(crate) struct BandGuard {
    n: usize,
    broadband: Broadband,
    fsiso: f64,
    starts: Vec<usize>,
    hz: Vec<(f64, f64)>,
    bands: Vec<(usize, usize)>,
    before: Vec<f64>,
    before_by_position: Option<Vec<Vec<f64>>>,
}

impl BandGuard {
    pub(crate) fn new(xs: &[Vec<f64>], fsiso: f64, seat_guard: bool) -> Self {
        let n = xs[0].len();
        let bins = secs_dsp::grid::freqs(2 * n, FS_LOW).expect("MIMO grid");
        let refs: Vec<_> = xs.iter().map(Vec::as_slice).collect();
        let hz: Vec<_> = third_octave_bands(fsiso)
            .into_iter()
            .chain(
                decay::late_peaks(&refs, 6)
                    .into_iter()
                    .map(|f| (f - 1.5, f + 1.5)),
            )
            .collect();
        let bands = hz
            .iter()
            .map(|&(lo, hi)| {
                (
                    bins.partition_point(|&f| f < lo),
                    bins.partition_point(|&f| f < hi),
                )
            })
            .collect();
        let mut guard = Self {
            n,
            broadband: Broadband::new(&bins, fsiso),
            fsiso,
            starts: xs.iter().map(|x| (onset(x) + GUARD_EARLY).min(n)).collect(),
            hz,
            bands,
            before: Vec::new(),
            before_by_position: None,
        };
        if seat_guard {
            let (before, broad) = guard.position_energies(xs, true);
            guard.before_by_position = Some(before);
            guard.broadband.before = broad;
        } else {
            (guard.before, guard.broadband.before) = guard.energies(xs, true);
        }
        guard
    }

    fn spectrum(&self, response: &[f64], start: usize, baseline: bool) -> Vec<f64> {
        let mut window = vec![0.0; 2 * self.n];
        for t in start..self.n {
            // Preserve the original baseline's x + 0.0, including -0.0.
            window[t] = if baseline {
                response[t] + 0.0
            } else {
                response[t]
            };
        }
        fft::rfft(&window)
            .iter()
            .map(|h| {
                let a = h.re.hypot(h.im);
                a * a
            })
            .collect()
    }

    fn energies(&self, responses: &[Vec<f64>], baseline: bool) -> (Vec<f64>, Vec<f64>) {
        let mut broad = Vec::with_capacity(responses.len());
        let mut totals = vec![0.0; self.bands.len()];
        for (response, &start) in responses.iter().zip(&self.starts) {
            let spectrum = self.spectrum(response, start, baseline);
            broad.push(self.broadband.energy(&spectrum));
            for (total, &(begin, end)) in totals.iter_mut().zip(&self.bands) {
                *total += pairwise_sum(&spectrum[begin..end]);
            }
        }
        (totals, broad)
    }

    fn position_energies(
        &self,
        responses: &[Vec<f64>],
        baseline: bool,
    ) -> (Vec<Vec<f64>>, Vec<f64>) {
        responses
            .iter()
            .zip(&self.starts)
            .map(|(response, &start)| {
                let spectrum = self.spectrum(response, start, baseline);
                let bands = self
                    .bands
                    .iter()
                    .map(|&(begin, end)| pairwise_sum(&spectrum[begin..end]))
                    .collect();
                (bands, self.broadband.energy(&spectrum))
            })
            .unzip()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn evaluate(&self, ys: &[Vec<f64>]) -> f64 {
        self.evaluate_band(ys).0
    }

    /// The worst late-energy change, its band in Hz, and measured-position index.
    pub(crate) fn evaluate_band(
        &self,
        ys: &[Vec<f64>],
    ) -> (f64, Option<(f64, f64)>, Option<usize>) {
        let (worst, band, position, broad) = if let Some(before) = &self.before_by_position {
            let (after, broad) = self.position_energies(ys, false);
            let mut worst = -99.0;
            let mut band = None;
            let mut position = None;
            for (p, (before, after)) in before.iter().zip(after).enumerate() {
                for (k, (&a, b)) in before.iter().zip(after).enumerate() {
                    let Some(change) = seat_change(a, b) else {
                        continue;
                    };
                    if change > worst {
                        worst = change;
                        band = Some(self.hz[k]);
                        position = Some(p);
                    }
                }
            }
            (worst, band, position, broad)
        } else {
            let (after, broad) = self.energies(ys, false);
            let changes: Vec<_> = self
                .before
                .iter()
                .zip(after)
                .map(|(a, b)| (*a > 0.0).then(|| 10.0 * ((b + 1e-30) / a).log10()))
                .collect();
            let worst = changes
                .iter()
                .flatten()
                .copied()
                .reduce(f64::max)
                .unwrap_or(-99.0);
            let band = changes
                .iter()
                .position(|change| *change == Some(worst))
                .map(|k| self.hz[k]);
            (worst, band, None, broad)
        };
        // Either way the bands end below `fsiso`, so the broadband limit alone
        // sees the top of the support range (audit #266 TD-343).
        if let Some((p, db)) = self.broadband.violation(&broad)
            && (worst <= 1.0 || (db - BROADBAND_SEAT_LIMIT_DB) > (worst - 1.0))
        {
            return (db, Some((20.0, self.fsiso)), Some(p));
        }
        (worst, band, position)
    }
}

/// Absolute modal-tail change, in the upstream 0.15 seconds-per-dB scale.
/// Despite its name this guard does not compare fitted T60 slopes.
#[cfg(any(test, feature = "test-support"))]
pub fn worst_t60_change(
    xs: &[Vec<f64>],
    ys: &[Vec<f64>],
    count: usize,
) -> Result<f64, EngineError> {
    T60Guard::new(xs, count, false).evaluate(ys)
}

#[derive(Debug)]
struct TailBaseline {
    frequency: f64,
    positions: usize,
    sos: Sos,
    energy: f64,
    energy_by_position: Option<Vec<f64>>,
}

/// Fixed original modal peaks and mode-specific tails, shared across guard
/// trials. Each trial still discovers its own new peaks before taking the
/// union, so reducing the support cannot hide a newly exposed mode.
#[derive(Debug)]
pub(crate) struct T60Guard<'a> {
    xs: &'a [Vec<f64>],
    count: usize,
    original_modes: Vec<f64>,
    starts: Vec<usize>,
    baselines: Vec<TailBaseline>,
    seat_guard: bool,
}

impl<'a> T60Guard<'a> {
    pub(crate) fn new(xs: &'a [Vec<f64>], count: usize, seat_guard: bool) -> Self {
        Self {
            xs,
            count,
            original_modes: decay::late_peaks(
                &xs.iter().map(Vec::as_slice).collect::<Vec<_>>(),
                count,
            ),
            starts: xs.iter().map(|x| onset(x) + 180).collect(),
            baselines: Vec::new(),
            seat_guard,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn evaluate(&mut self, ys: &[Vec<f64>]) -> Result<f64, EngineError> {
        Ok(self.evaluate_mode(ys)?.0)
    }

    /// The worst tail change, its mode in Hz, and measured-position index.
    pub(crate) fn evaluate_mode(
        &mut self,
        ys: &[Vec<f64>],
    ) -> Result<(f64, Option<f64>, Option<usize>), EngineError> {
        let mut modes: Vec<_> = self
            .original_modes
            .iter()
            .copied()
            .chain(decay::late_peaks(
                &ys.iter().map(Vec::as_slice).collect::<Vec<_>>(),
                self.count,
            ))
            .map(|f| (f * 10.0).round_ties_even() / 10.0)
            .collect();
        modes.sort_by(f64::total_cmp);
        modes.dedup();
        let positions = self.xs.len().min(ys.len());
        let mut tails = Vec::new();
        for fm in modes {
            let index = self
                .baselines
                .iter()
                .position(|entry| entry.frequency == fm && entry.positions == positions);
            let index = if let Some(index) = index {
                index
            } else {
                let sos = butter(2, &[(fm - 1.5).max(1.0), fm + 1.5], BType::Bandpass, FS_LOW)?;
                let mut energy = 0.0;
                let mut energy_by_position = self.seat_guard.then(Vec::new);
                for (x, &t) in self.xs.iter().zip(&self.starts).take(positions) {
                    let xf = sosfilt(&sos, x)?;
                    let value = decay::energy(&xf[t.min(xf.len())..]);
                    energy += value;
                    if let Some(values) = &mut energy_by_position {
                        values.push(value);
                    }
                }
                self.baselines.push(TailBaseline {
                    frequency: fm,
                    positions,
                    sos,
                    energy,
                    energy_by_position,
                });
                self.baselines.len() - 1
            };
            let baseline = &self.baselines[index];
            if let Some(before) = &baseline.energy_by_position {
                let mut change = -99.0;
                let mut position = None;
                for (p, ((y, &t), &a)) in ys
                    .iter()
                    .zip(&self.starts)
                    .take(positions)
                    .zip(before)
                    .enumerate()
                {
                    let yf = sosfilt(&baseline.sos, y)?;
                    let b = decay::energy(&yf[t.min(yf.len())..]);
                    let Some(candidate) = seat_change(a, b) else {
                        continue;
                    };
                    if candidate > change {
                        change = candidate;
                        position = Some(p);
                    }
                }
                tails.push((fm, baseline.energy, change, position));
            } else {
                let mut after = 0.0;
                for (y, &t) in ys.iter().zip(&self.starts).take(positions) {
                    let yf = sosfilt(&baseline.sos, y)?;
                    after += decay::energy(&yf[t.min(yf.len())..]);
                }
                let change = if baseline.energy > 0.0 {
                    10.0 * ((after + 1e-30) / baseline.energy).log10()
                } else {
                    -99.0
                };
                tails.push((fm, baseline.energy, change, None));
            }
        }
        let top = tails
            .iter()
            .map(|&(_, energy, _, _)| energy)
            .fold(0.0, f64::max);
        let mut worst: f64 = -99.0;
        let mut mode = None;
        let mut position = None;
        for (fm, energy, change, candidate_position) in tails {
            if energy > 0.0 && energy >= top * 10f64.powf(-20.0 / 10.0) && change > worst {
                worst = change;
                mode = Some(fm);
                position = candidate_position;
            }
        }
        Ok((worst * 0.15, mode, position))
    }
}

#[cfg(test)]
pub(crate) fn worst_t60_change_before(
    xs: &[Vec<f64>],
    ys: &[Vec<f64>],
    count: usize,
) -> Result<f64, EngineError> {
    let refs =
        |v: &[Vec<f64>]| decay::late_peaks(&v.iter().map(Vec::as_slice).collect::<Vec<_>>(), count);
    let mut modes: Vec<_> = refs(xs)
        .into_iter()
        .chain(refs(ys))
        .map(|f| (f * 10.0).round_ties_even() / 10.0)
        .collect();
    modes.sort_by(f64::total_cmp);
    modes.dedup();
    let mut tails = Vec::new();
    for fm in modes {
        let sos = butter(2, &[(fm - 1.5).max(1.0), fm + 1.5], BType::Bandpass, FS_LOW)?;
        let (mut a, mut b) = (0.0, 0.0);
        for (x, y) in xs.iter().zip(ys) {
            let t = onset(x) + 180;
            let xf = sosfilt(&sos, x)?;
            let yf = sosfilt(&sos, y)?;
            a += decay::energy(&xf[t.min(xf.len())..]);
            b += decay::energy(&yf[t.min(yf.len())..]);
        }
        tails.push((a, b));
    }
    let top = tails.iter().map(|&(a, _)| a).fold(0.0, f64::max);
    let mut worst: f64 = -99.0;
    for (a, b) in tails {
        if a > 0.0 && a >= top * 10f64.powf(-20.0 / 10.0) {
            worst = worst.max(10.0 * ((b + 1e-30) / a).log10());
        }
    }
    Ok(worst * 0.15)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LambdaStep {
    pub mid: f64,
    pub ratio: f64,
    pub accepted: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GuardStep {
    pub scale: f64,
    pub band_db: f64,
    pub t60_change: f64,
    /// Where `band_db` and `t60_change` were found (`BandGuard::evaluate_band`,
    /// `T60Guard::evaluate_mode`).
    pub band_hz: Option<(f64, f64)>,
    pub mode_hz: Option<f64>,
    pub band_position: Option<usize>,
    pub tail_position: Option<usize>,
}

impl GuardStep {
    pub(crate) fn passes(&self) -> bool {
        self.band_db <= 1.0 && self.t60_change <= 0.15
    }
}

/// One position's energy change in dB for the seat guard (ADR 0036). Energy
/// that appears where the baseline had none is a violation, not a skipped
/// position; only a position with no energy before and after says nothing.
pub(crate) fn seat_change(before: f64, after: f64) -> Option<f64> {
    if before > 0.0 {
        // The same floor on both sides: an unchanged tiny energy is 0 dB.
        Some(10.0 * ((after + 1e-30) / (before + 1e-30)).log10())
    } else if after > 0.0 {
        Some(SEAT_VIOLATION_DB)
    } else {
        None
    }
}

/// The change reported when a position gains energy it had none of.
pub(crate) const SEAT_VIOLATION_DB: f64 = 99.0;

/// The last rejected guard step as a note's cause; `None` when every step
/// passed (no reduction).
pub(crate) fn guard_cause(
    guards: &[GuardStep],
    positions: &[u32],
) -> Option<crate::notes::GuardCause> {
    let step = guards.iter().rev().find(|step| !step.passes())?;
    let at = |index: Option<usize>| index.and_then(|index| positions.get(index).copied());
    Some(crate::notes::GuardCause {
        rejected_db: 20.0 * step.scale.max(1e-9).log10(),
        band_position: (step.band_db > 1.0)
            .then(|| at(step.band_position))
            .flatten(),
        tail_position: (step.t60_change > 0.15)
            .then(|| at(step.tail_position))
            .flatten(),
        band: (step.band_db > 1.0)
            .then_some(step.band_hz)
            .flatten()
            .map(|(lo_hz, hi_hz)| crate::notes::GuardBand {
                lo_hz,
                hi_hz,
                db: step.band_db,
            }),
        tail: (step.t60_change > 0.15)
            .then_some(step.mode_hz)
            .flatten()
            .map(|hz| crate::notes::GuardTail {
                hz,
                db: step.t60_change / 0.15,
            }),
    })
}

fn mimo_note(note: crate::MimoNote) -> Note {
    Note::Mimo { note }
}

fn support_ranges_note(ranges: &[(String, Option<(f64, f64)>)]) -> Note {
    mimo_note(crate::MimoNote::SupportRanges {
        ranges: ranges
            .iter()
            .map(|(role, range)| crate::notes::RoleNote {
                role: role.clone(),
                value: range.map(|(lo_hz, hi_hz)| crate::notes::Band { lo_hz, hi_hz }),
            })
            .collect(),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InputTrace {
    pub candidates: Vec<String>,
    pub ranking: Vec<(String, f64)>,
    pub trajectory: Vec<LambdaStep>,
    pub log_lambda: f64,
    pub ratio: f64,
    pub guards: Vec<GuardStep>,
    pub guard_scale: f64,
}
#[derive(Debug)]
pub(crate) struct InputResult {
    pub supports: Vec<(String, Vec<f64>)>,
    pub level_db: f64,
    pub trace: InputTrace,
}

fn check(ctx: &Context) -> Result<(), EngineError> {
    ctx.cancel().check().map_err(|_| EngineError::Cancelled)
}

pub(crate) fn rank_supports(
    candidates: &[String],
    xs: &[Vec<f64>],
    paths: &[Vec<Vec<f64>>],
    taps: usize,
    early_samples: usize,
    ctx: &Context,
) -> Result<Vec<(String, f64)>, EngineError> {
    let late_input: Vec<_> = xs
        .iter()
        .flat_map(|x| {
            let e = onset(x) + early_samples;
            x.iter()
                .enumerate()
                .map(move |(t, &x)| if t >= e { x } else { 0.0 })
        })
        .collect();
    let input_energy = decay::energy(&late_input);
    let work = xs.iter().map(Vec::len).sum::<usize>() + 3 * taps;
    let mut scored = Vec::new();
    for (j, role) in candidates.iter().enumerate() {
        check(ctx)?;
        let candidate_paths: Vec<_> = paths.iter().map(|g| vec![g[j].clone()]).collect();
        let (ata, atb) = normal_equations(xs, &candidate_paths, taps, 0.0, early_samples);
        let diagonal: Vec<_> = (0..taps).map(|k| ata[k * taps + k]).collect();
        let lambda = 1e-2 * pairwise_sum(&diagonal) / taps as f64;
        let u = solve(&ata, &atb, lambda, false)?;
        let path_energy = candidate_paths.iter().map(|gs| decay::energy(&gs[0])).sum();
        let (score, uncertainty) =
            rank_score(input_energy, path_energy, &ata, &atb, &u, lambda, work);
        // Cancellation and nonfinite arithmetic must not make a poor path
        // look perfect. Keep the original residual evaluation in that case.
        let direct = !score.is_finite() || !uncertainty.is_finite() || score <= 8.0 * uncertainty;
        scored.push((
            role.clone(),
            if direct {
                rank_score_direct(xs, paths, j, &u, early_samples)
            } else {
                score
            },
            if direct { 0.0 } else { uncertainty },
            u,
        ));
    }
    // A tiny scalar roundoff must not change the discrete support ordering.
    // Recompute both members of every overlapping score interval, before
    // the stable sort, in the original time-domain accumulation order.
    let mut direct = vec![false; scored.len()];
    for i in 0..scored.len() {
        for j in i + 1..scored.len() {
            if (scored[i].1 - scored[j].1).abs() <= scored[i].2 + scored[j].2 {
                direct[i] = true;
                direct[j] = true;
            }
        }
    }
    let mut scores = Vec::with_capacity(scored.len());
    for (j, ((role, score, _, u), direct)) in scored.into_iter().zip(direct).enumerate() {
        check(ctx)?;
        scores.push((
            role,
            if direct {
                rank_score_direct(xs, paths, j, &u, early_samples)
            } else {
                score
            },
        ));
    }
    scores.sort_by(|a, b| a.1.total_cmp(&b.1));
    Ok(scores)
}

fn rank_score(
    input_energy: f64,
    path_energy: f64,
    ata: &[f64],
    atb: &[f64],
    u: &[f64],
    lambda: f64,
    work: usize,
) -> (f64, f64) {
    let products: Vec<_> = u.iter().zip(atb).map(|(u, b)| u * b).collect();
    let ub = pairwise_sum(&products);
    let regularization = lambda * decay::energy(u);
    let u_l1 = u.iter().map(|v| v.abs()).sum::<f64>();
    // Full path energy also bounds cancellation in the Gram's sliding
    // recurrence when the retained late-window block itself is tiny.
    let mut magnitude = input_energy
        + 2.0 * products.iter().map(|v| v.abs()).sum::<f64>()
        + regularization.abs()
        + path_energy * u_l1 * u_l1;
    let mut row_products = vec![0.0; u.len()];
    let mut corrections = Vec::with_capacity(u.len());
    for (i, row) in ata.chunks_exact(u.len()).enumerate() {
        for ((v, a), u) in row_products.iter_mut().zip(row).zip(u) {
            *v = a * u;
        }
        let residual = (pairwise_sum(&row_products) + lambda * u[i]) - atb[i];
        corrections.push(u[i] * residual);
        magnitude += u[i].abs() * row_products.iter().map(|v| v.abs()).sum::<f64>();
    }
    // b = -Aᵀx, M = AᵀA. For a finite-precision solve the exact identity is
    // ||Au+x||² = xᵀx - uᵀb - λuᵀu + uᵀ((M+λI)u-b).
    // The O(taps²) residual correction is cheaper than the old O(P*N*taps)
    // convolutions and does not assume the solver residual is exactly zero.
    let score = ((input_energy - ub) - regularization) + pairwise_sum(&corrections);
    // This deliberately conservative reevaluation trigger scales with Gram
    // recurrences and dot products. It is not a certified error bound or a
    // relaxation of any result-validation tolerance.
    let uncertainty = 64.0 * f64::EPSILON * work.max(1) as f64 * magnitude;
    (score, uncertainty)
}

pub(crate) fn rank_score_direct(
    xs: &[Vec<f64>],
    paths: &[Vec<Vec<f64>>],
    candidate: usize,
    u: &[f64],
    early_samples: usize,
) -> f64 {
    let mut residual = Vec::new();
    for (x, gs) in xs.iter().zip(paths) {
        let y = convolve(&gs[candidate], u);
        let e = onset(x) + early_samples;
        residual.extend(
            x.iter()
                .enumerate()
                .map(|(t, &x)| if t >= e { y[t] + x } else { 0.0 }),
        );
    }
    decay::energy(&residual)
}

const INPUT_COMPLETION_STEPS: usize = 1;

/// Candidate membership, selection size and ordered normal-equation blocks are
/// retained from admission through execution. Ranking only assigns roles to the
/// selected slots; it does not change the block work list.
struct InputWork {
    candidates: Vec<String>,
    selected: usize,
    pairs: Vec<(usize, usize)>,
}

impl InputWork {
    fn new(candidates: Vec<String>, req: &MimoRequest) -> Self {
        let selected = req
            .max_supports
            .filter(|cap| *cap > 0)
            .map_or(candidates.len(), |cap| cap.min(candidates.len()));
        Self {
            candidates,
            selected,
            pairs: block_pairs(selected),
        }
    }

    fn steps(&self, positions: &[u32]) -> usize {
        positions.len()
            + self.pairs.len()
            + super::acceleration::SWEEP_EVALUATIONS
            + INPUT_COMPLETION_STEPS
    }
}

/// The low-rate stage boundary used by the oracle: paths have lower-edge
/// protection and arrival alignment, but not the common low-pass FIR yet.
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn design_input(
    xs: &[Vec<f64>],
    raw_paths: &[Vec<Vec<f64>>],
    direct: &[f64],
    candidates: &[String],
    req: &MimoRequest,
    ctx: &Context,
) -> Result<InputResult, EngineError> {
    design_input_observed(xs, raw_paths, direct, candidates, req, ctx, &|_, _| {})
}

#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn design_input_observed(
    xs: &[Vec<f64>],
    raw_paths: &[Vec<Vec<f64>>],
    direct: &[f64],
    candidates: &[String],
    req: &MimoRequest,
    ctx: &Context,
    observe: &dyn Fn(&str, std::time::Duration),
) -> Result<InputResult, EngineError> {
    design_input_accelerated(
        xs,
        raw_paths,
        direct,
        &InputWork::new(candidates.to_vec(), req),
        req,
        ctx,
        observe,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn design_input_accelerated(
    xs: &[Vec<f64>],
    raw_paths: &[Vec<Vec<f64>>],
    direct: &[f64],
    work: &InputWork,
    req: &MimoRequest,
    ctx: &Context,
    observe: &dyn Fn(&str, std::time::Duration),
    acceleration: Option<&super::acceleration::RunAcceleration<'_>>,
    progress: Option<&StageProgress<'_>>,
) -> Result<InputResult, EngineError> {
    let candidates = &work.candidates;
    let started = std::time::Instant::now();
    let taps = req.taps_low;
    let lp = lowpass_fir(req.fsiso, 31)?;
    let n = xs[0].len();
    let all_paths: Vec<Vec<Vec<f64>>> = raw_paths
        .iter()
        .map(|gs| {
            gs.iter()
                .map(|g| {
                    let mut h = convolve(g, &lp);
                    h.truncate(n);
                    h
                })
                .collect()
        })
        .collect();
    observe("path_building", started.elapsed());
    let started = std::time::Instant::now();
    let ranking = if candidates.len() > work.selected {
        rank_supports(
            candidates,
            xs,
            &all_paths,
            taps,
            early_samples(req.mimo_early_ms),
            ctx,
        )?
    } else {
        Vec::new()
    };
    observe("ranking", started.elapsed());
    let selected: Vec<_> = if ranking.is_empty() {
        candidates.to_vec()
    } else {
        ranking
            .iter()
            .take(work.selected)
            .map(|(r, _)| r.clone())
            .collect()
    };
    let indices: Vec<_> = selected
        .iter()
        .map(|r| candidates.iter().position(|v| v == r).unwrap())
        .collect();
    let select = |paths: &[Vec<Vec<f64>>]| {
        paths
            .iter()
            .map(|gs| indices.iter().map(|&j| gs[j].clone()).collect())
            .collect::<Vec<_>>()
    };
    design_selected(
        xs,
        &select(raw_paths),
        direct,
        &select(&all_paths),
        &selected,
        &ranking,
        &work.pairs,
        req,
        ctx,
        observe,
        acceleration,
        progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn design_selected(
    xs: &[Vec<f64>],
    raw_paths: &[Vec<Vec<f64>>],
    direct: &[f64],
    paths: &[Vec<Vec<f64>>],
    candidates: &[String],
    ranking: &[(String, f64)],
    pairs: &[(usize, usize)],
    req: &MimoRequest,
    ctx: &Context,
    observe: &dyn Fn(&str, std::time::Duration),
    acceleration: Option<&super::acceleration::RunAcceleration<'_>>,
    progress: Option<&StageProgress<'_>>,
) -> Result<InputResult, EngineError> {
    let taps = req.taps_low;
    let lp = lowpass_fir(req.fsiso, 31)?;
    let n = xs[0].len();
    let started = std::time::Instant::now();
    let (ata, atb) = normal_equations_progress(
        xs,
        paths,
        taps,
        10.0,
        early_samples(req.mimo_early_ms),
        pairs,
        ctx,
        progress,
    )?;
    observe("normal_equations", started.elapsed());
    let started = std::time::Instant::now();
    let dim = atb.len();
    if dim == 0 {
        return Err(EngineError::Input("no MIMO support candidates".into()));
    }
    let diagonal: Vec<_> = (0..dim).map(|k| ata[k * dim + k]).collect();
    let normalization = pairwise_sum(&diagonal) / dim as f64;
    let target = 10f64.powf(req.level_db / 10.0);
    let direct_energy = decay::energy(direct).max(1e-30);
    let result = super::acceleration::run_sweep_progress(
        super::acceleration::RidgeProblem {
            ata: &ata,
            atb: &atb,
            lp: &lp,
            taps,
            normalization,
            target,
            direct_energy,
        },
        ctx.cancel(),
        acceleration,
        progress,
    )?;
    let (u, ratio, hi, trajectory) = (result.u, result.ratio, result.log_lambda, result.trajectory);
    observe("sweep", started.elapsed());
    let started = std::time::Instant::now();
    let supports: Vec<_> = (0..candidates.len())
        .map(|k| convolve(&lp, &u[k * taps..(k + 1) * taps]))
        .collect();
    let mut scale = 1.0;
    let mut guards = Vec::new();
    let band_guard = BandGuard::new(xs, req.fsiso, req.seat_guard);
    let mut tail_guard = T60Guard::new(xs, 6, req.seat_guard);
    for step in 0..5 {
        check(ctx)?;
        let trial: Vec<Vec<_>> = supports
            .iter()
            .map(|s| s.iter().map(|v| v * scale).collect())
            .collect();
        let ys: Vec<_> = xs
            .iter()
            .zip(raw_paths)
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
        let (band_db, band_hz, band_position) = band_guard.evaluate_band(&ys);
        let (t60_change, mode_hz, tail_position) = tail_guard.evaluate_mode(&ys)?;
        let guard = GuardStep {
            scale,
            band_db,
            t60_change,
            band_hz,
            mode_hz,
            band_position,
            tail_position,
        };
        let passes = guard.passes();
        guards.push(guard);
        if passes {
            break;
        }
        scale = if step == 4 {
            0.0
        } else {
            scale * 10f64.powf(-3.0 / 20.0)
        };
    }
    observe("guard_steps", started.elapsed());
    Ok(InputResult {
        supports: if scale > 0.0 {
            candidates
                .iter()
                .cloned()
                .zip(
                    supports
                        .into_iter()
                        .map(|s| s.into_iter().map(|v| v * scale).collect()),
                )
                .collect()
        } else {
            Vec::new()
        },
        level_db: 10.0 * (ratio * scale * scale).max(1e-30).log10(),
        trace: InputTrace {
            candidates: candidates.to_vec(),
            ranking: ranking.to_vec(),
            trajectory,
            log_lambda: hi,
            ratio,
            guards,
            guard_scale: scale,
        },
    })
}

#[cfg(any(test, feature = "test-support"))]
pub fn design_mimo(
    design: &Design,
    measurements: &MeasurementSet,
    config: &EngineConfig,
    req: &MimoRequest,
    ctx: &Context,
) -> Result<MimoDesign, EngineError> {
    design_mimo_traced(design, measurements, config, req, ctx).map(|(out, _)| out)
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn design_mimo_traced(
    design: &Design,
    measurements: &MeasurementSet,
    config: &EngineConfig,
    req: &MimoRequest,
    ctx: &Context,
) -> Result<(MimoDesign, Vec<(String, InputTrace)>), EngineError> {
    design_mimo_inputs(design, measurements, config, req, ctx, None)
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn design_mimo_inputs(
    design: &Design,
    measurements: &MeasurementSet,
    config: &EngineConfig,
    req: &MimoRequest,
    ctx: &Context,
    input: Option<&str>,
) -> Result<(MimoDesign, Vec<(String, InputTrace)>), EngineError> {
    design_mimo_inputs_observed(design, measurements, config, req, ctx, input, &|_, _| {})
}

#[allow(clippy::too_many_arguments)]
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn design_mimo_inputs_observed(
    design: &Design,
    measurements: &MeasurementSet,
    config: &EngineConfig,
    req: &MimoRequest,
    ctx: &Context,
    input: Option<&str>,
    observe: &(dyn Fn(&str, std::time::Duration) + Sync),
) -> Result<(MimoDesign, Vec<(String, InputTrace)>), EngineError> {
    check(ctx)?;
    let mut out = MimoDesign::default();
    let positions = &design.spectra.positions;
    if positions.len() < 3 {
        out.notes
            .push(mimo_note(crate::MimoNote::InsufficientPositions {
                measured: positions.len(),
            }));
        return Ok((out, Vec::new()));
    }
    validate_request(req)?;
    let started = std::time::Instant::now();
    let prepared = super::prepared::Prepared::new(design, measurements, config, ctx)?;
    observe("preparation", started.elapsed());
    design_mimo_prepared(design, &prepared, req, ctx, input, observe)
}

#[allow(clippy::too_many_arguments)]
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn design_mimo_prepared(
    design: &Design,
    prepared: &super::prepared::Prepared<'_>,
    req: &MimoRequest,
    ctx: &Context,
    input: Option<&str>,
    observe: &(dyn Fn(&str, std::time::Duration) + Sync),
) -> Result<(MimoDesign, Vec<(String, InputTrace)>), EngineError> {
    design_mimo_prepared_accelerated(design, prepared, req, ctx, input, observe, None)
}

struct Prelude {
    out: MimoDesign,
    usable: Vec<String>,
}

fn prepare_prelude(
    design: &Design,
    spectra: &Spectra,
    req: &MimoRequest,
    positions: &[u32],
) -> Result<Prelude, EngineError> {
    let mut out = MimoDesign {
        ranges: support_ranges(design, spectra, req.fsiso, positions)?,
        ..MimoDesign::default()
    };
    if let Some(low) = req.f_low.filter(|value| *value != 0.0) {
        for (_, range) in &mut out.ranges {
            *range =
                range.and_then(|(lo, hi)| (lo.max(low) < hi * 0.8).then_some((lo.max(low), hi)));
        }
    }
    let usable = out
        .ranges
        .iter()
        .filter(|(role, range)| {
            range.is_some()
                && !req.exclude.contains(role)
                && req.groups.as_ref().is_none_or(|groups| {
                    design
                        .groups
                        .iter()
                        .any(|(group, roles)| groups.contains(group) && roles.contains(role))
                })
        })
        .map(|(role, _)| role.clone())
        .collect();
    if !req.exclude.is_empty() {
        let mut excluded = req.exclude.clone();
        excluded.sort();
        out.notes.push(mimo_note(crate::MimoNote::ExcludedSupports {
            roles: excluded,
        }));
    }
    out.notes.push(support_ranges_note(&out.ranges));
    Ok(Prelude { out, usable })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn design_mimo_prepared_accelerated(
    design: &Design,
    prepared: &super::prepared::Prepared<'_>,
    req: &MimoRequest,
    ctx: &Context,
    input: Option<&str>,
    observe: &(dyn Fn(&str, std::time::Duration) + Sync),
    acceleration: Option<&super::acceleration::RunAcceleration<'_>>,
) -> Result<(MimoDesign, Vec<(String, InputTrace)>), EngineError> {
    check(ctx)?;
    let mut out = MimoDesign::default();
    let positions = &design.spectra.positions;
    if positions.len() < 3 {
        out.notes
            .push(mimo_note(crate::MimoNote::InsufficientPositions {
                measured: positions.len(),
            }));
        return Ok((out, Vec::new()));
    }
    validate_request(req)?;
    let spectra = &prepared.spectra;
    let started = std::time::Instant::now();
    let Prelude { mut out, usable } = prepare_prelude(design, spectra, req, positions)?;
    observe("ranges", started.elapsed());
    let started = std::time::Instant::now();
    let mains: Vec<_> = design
        .mains
        .iter()
        .filter(|m| input.is_none_or(|r| r == m.role))
        .map(|main| {
            let candidates = usable
                .iter()
                .filter(|role| **role != main.role)
                .cloned()
                .collect();
            (main, InputWork::new(candidates, req))
        })
        .collect();
    let roles: Vec<_> = usable
        .iter()
        .filter(|r| mains.iter().any(|(m, _)| m.role != **r))
        .collect();
    let pairs: Vec<_> = positions
        .iter()
        .flat_map(|&p| roles.iter().map(move |r| (p, *r)))
        .collect();
    let shared_bytes = (pairs.len()
        * (720 * 8 + std::mem::size_of::<Vec<f64>>() + 2 * std::mem::size_of::<(u32, &String)>()))
        as u64;
    let scratch_bytes = (32 * design_freqs().len() * 8) as u64;
    let largest_input = mains
        .iter()
        .map(|(_, work)| input_bytes(positions.len(), work.candidates.len(), req.taps_low) as u64)
        .max()
        .unwrap_or(0);
    // A retained reservation must not leave a worker waiting for bytes that
    // this same invocation cannot release until the worker has finished. The
    // preparation's spectra stay reserved underneath (TD-24).
    let retained = prepared.reserved.saturating_add(shared_bytes);
    let needed = retained.saturating_add(largest_input.max(scratch_bytes));
    if needed > ctx.budget().total() {
        return Err(EngineError::Memory {
            requested: needed,
            total: ctx.budget().total(),
        });
    }
    let _shared_permit = ctx
        .budget()
        .acquire(shared_bytes, ctx.cancel())
        .map_err(memory_error)?;
    let paths_progress = (!pairs.is_empty()).then(|| {
        ctx.stage(
            secs_types::rules::stage::ENGINE_MIMO_PATHS,
            pairs.len() as u64,
        )
    });
    let low_paths = crate::memory::try_map(
        ctx,
        pairs.clone(),
        retained,
        |_| scratch_bytes,
        |(p, r)| {
            let h = support_path(&out, r, spectra, p, &prepared.align_delay_ms)?;
            let low = secs_dsp::lowrate::to_low(&h, design_freqs(), 720)?;
            if let Some(progress) = &paths_progress {
                progress.advance(1);
            }
            Ok::<_, EngineError>(low)
        },
    )?;
    observe("shared_paths", started.elapsed());
    let started = std::time::Instant::now();
    let total = mains
        .iter()
        .map(|(_, work)| work.steps(positions))
        .sum::<usize>();
    let progress =
        (total > 0).then(|| ctx.stage(secs_types::rules::stage::ENGINE_MIMO, total as u64));
    let results = crate::memory::try_map(
        ctx,
        mains,
        retained,
        |(_, work)| input_bytes(positions.len(), work.candidates.len(), req.taps_low) as u64,
        |(main, work)| {
            let candidates = &work.candidates;
            let started = std::time::Instant::now();
            let mut xs = Vec::new();
            let mut paths = Vec::new();
            for &p in positions {
                check(ctx)?;
                let response =
                    crate::input_response(design, &main.role, spectra, p).ok_or_else(|| {
                        EngineError::Input(format!("missing MIMO input {p}/{}", main.role))
                    })?;
                xs.push(secs_dsp::lowrate::to_low(&response, design_freqs(), 720)?);
                paths.push(
                    candidates
                        .iter()
                        .map(|r| {
                            let index = pairs
                                .iter()
                                .position(|(pos, role)| *pos == p && *role == r)
                                .unwrap();
                            low_paths[index].clone()
                        })
                        .collect(),
                );
                if let Some(progress) = &progress {
                    progress.advance(1);
                }
            }
            let direct = secs_dsp::lowrate::to_low(&main.response, design_freqs(), 720)?;
            observe("input_preparation", started.elapsed());
            let result = design_input_accelerated(
                &xs,
                &paths,
                &direct,
                &work,
                req,
                ctx,
                observe,
                acceleration,
                progress.as_ref(),
            )?;
            if let Some(progress) = &progress {
                progress.advance(INPUT_COMPLETION_STEPS as u64);
            }
            Ok((main.role.clone(), result))
        },
    )?;
    observe("inputs_wall", started.elapsed());
    let mut traces = Vec::new();
    for (role, result) in results {
        let scale = result.trace.guard_scale;
        if let Some(cause) = guard_cause(&result.trace.guards, positions) {
            out.notes.push(mimo_note(if scale > 0.0 {
                crate::notes::MimoNote::GuardReduced {
                    role: role.clone(),
                    gain_db: 20.0 * scale.max(1e-9).log10(),
                    cause,
                }
            } else {
                crate::notes::MimoNote::GuardDisabled {
                    role: role.clone(),
                    support: None,
                    cause,
                }
            }));
        }
        out.supports.push((role.clone(), result.supports));
        out.level_db.push((role.clone(), result.level_db));
        traces.push((role, result.trace));
    }
    Ok((out, traces))
}

fn validate_request(req: &MimoRequest) -> Result<(), EngineError> {
    super::validate_field(
        "fsiso",
        (0.0..300.0).contains(&req.fsiso) && req.fsiso != 0.0,
    )?;
    super::validate_field("level_db", req.level_db.is_finite())?;
    super::validate_field("taps_low", (1..=720).contains(&req.taps_low))?;
    super::validate_field("f_low", req.f_low.is_none_or(f64::is_finite))?;
    super::validate_field("mimo_early_ms", (5.0..=60.0).contains(&req.mimo_early_ms))?;
    Ok(())
}

fn memory_error(error: MemoryError) -> EngineError {
    match error {
        MemoryError::Cancelled => EngineError::Cancelled,
        MemoryError::TooLarge { requested, total } => EngineError::Memory { requested, total },
    }
}

fn input_bytes(positions: usize, candidates: usize, taps: usize) -> usize {
    let dim = candidates * taps;
    8 * (4 * dim * dim
        + taps * taps
        + positions * 720 * (4 * candidates + 8)
        + 32 * design_freqs().len()
        + 16 * dim
        + 16384)
}

// Pre-P18c per-input preparation, retained only as an independent bitwise oracle.
#[cfg(test)]
pub(crate) fn design_mimo_before(
    design: &Design,
    measurements: &MeasurementSet,
    config: &EngineConfig,
    req: &MimoRequest,
    ctx: &Context,
    input: Option<&str>,
) -> Result<(MimoDesign, Vec<(String, InputTrace)>), EngineError> {
    check(ctx)?;
    let mut out = MimoDesign::default();
    let positions = &design.spectra.positions;
    if positions.len() < 3 {
        out.notes
            .push(mimo_note(crate::MimoNote::InsufficientPositions {
                measured: positions.len(),
            }));
        return Ok((out, Vec::new()));
    }
    validate_request(req)?;
    let prepared =
        crate::measurement::prepare(measurements, config, &crate::setup::Setup::new(config))?;
    let spectra =
        crate::export_view::export_view_prepared(design, measurements, &prepared, ctx)?.spectra;
    let Prelude { mut out, usable } = prepare_prelude(design, &spectra, req, positions)?;
    let results = ctx
        .try_map(
            design
                .mains
                .iter()
                .filter(|m| input.is_none_or(|r| r == m.role))
                .collect(),
            |main| {
                let candidates: Vec<_> = usable
                    .iter()
                    .filter(|r| **r != main.role)
                    .cloned()
                    .collect();
                let dim = candidates.len() * req.taps_low;
                // Normal equations, Householder reduction, possible fallback factor,
                // and scratch (also covers the mapped blocks during construction),
                // plus path/guard/design-grid buffers. Reserve before allocating.
                let bytes = 8
                    * (4 * dim * dim
                        + req.taps_low * req.taps_low
                        + positions.len() * 720 * (4 * candidates.len() + 8)
                        + 32 * design_freqs().len()
                        + 16 * dim
                        + 16384);
                let _permit =
                    ctx.budget()
                        .acquire(bytes as u64, ctx.cancel())
                        .map_err(|e| match e {
                            MemoryError::Cancelled => EngineError::Cancelled,
                            MemoryError::TooLarge { requested, total } => {
                                EngineError::Memory { requested, total }
                            }
                        })?;
                let mut xs = Vec::new();
                let mut paths = Vec::new();
                for &p in positions {
                    check(ctx)?;
                    let response = crate::input_response(design, &main.role, &spectra, p)
                        .ok_or_else(|| {
                            EngineError::Input(format!("missing MIMO input {p}/{}", main.role))
                        })?;
                    xs.push(secs_dsp::lowrate::to_low(&response, design_freqs(), 720)?);
                    let gs: Result<Vec<_>, EngineError> = candidates
                        .iter()
                        .map(|r| {
                            let h = support_path(&out, r, &spectra, p, &prepared.align_delay_ms)?;
                            Ok(secs_dsp::lowrate::to_low(&h, design_freqs(), 720)?)
                        })
                        .collect();
                    paths.push(gs?);
                }
                let direct = secs_dsp::lowrate::to_low(&main.response, design_freqs(), 720)?;
                let result = design_input(&xs, &paths, &direct, &candidates, req, ctx)?;
                Ok((main.role.clone(), result))
            },
        )
        .map_err(|e| match e {
            MapError::Cancelled => EngineError::Cancelled,
            MapError::Item { error, .. } => error,
        })?;
    let mut traces = Vec::new();
    for (role, result) in results {
        let scale = result.trace.guard_scale;
        if let Some(cause) = guard_cause(&result.trace.guards, positions) {
            out.notes.push(mimo_note(if scale > 0.0 {
                crate::notes::MimoNote::GuardReduced {
                    role: role.clone(),
                    gain_db: 20.0 * scale.max(1e-9).log10(),
                    cause,
                }
            } else {
                crate::notes::MimoNote::GuardDisabled {
                    role: role.clone(),
                    support: None,
                    cause,
                }
            }));
        }
        out.supports.push((role.clone(), result.supports));
        out.level_db.push((role.clone(), result.level_db));
        traces.push((role, result.trace));
    }
    Ok((out, traces))
}

#[cfg(test)]
mod work_tests {
    use super::*;

    #[test]
    fn support_caps_keep_the_counted_normal_equation_pairs() {
        for (cap, selected) in [
            (None, 3),
            (Some(0), 3),
            (Some(1), 1),
            (Some(2), 2),
            (Some(4), 3),
        ] {
            let req = MimoRequest {
                max_supports: cap,
                ..MimoRequest::default()
            };
            let candidates = vec!["L".into(), "SW1".into(), "SW2".into()];
            let work = InputWork::new(candidates.clone(), &req);
            assert_eq!(work.candidates, candidates);
            assert_eq!(work.selected, selected);
            assert_eq!(work.pairs, block_pairs(selected));
            assert_eq!(work.steps(&[1, 2, 3]), 3 + work.pairs.len() + 19 + 1);
        }
    }
}
