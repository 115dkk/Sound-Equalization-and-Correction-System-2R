//! Measurement preparation on the upstream internal time axis.
//! Upstream: `onset_index`, `windowed`, `_prepare`, `long_spectra`, `_delay`.

use crate::grid::{BINS, N_FFT, SR, SR_F, design_freqs};
use crate::input::RoleMap;
use crate::setup::{Setup, SubFilter};
use crate::{C, EngineConfig, EngineError, MeasurementSet, Samples};
use secs_dsp::{fft, response};
use std::{f64::consts::PI, sync::Arc};

#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(not(test), allow(dead_code))]
pub const WINDOW_MS: f64 = 500.0;

/// Bytes of one design-grid spectrum (`BINS` complex values).
pub(crate) const SPECTRUM_BYTES: u64 = (BINS * std::mem::size_of::<C>()) as u64;

#[cfg(test)]
thread_local! {
    /// `build_spectra` calls on this thread; tests check that a refused
    /// budget returns before any spectra are built.
    pub(crate) static SPECTRA_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// IR cells of `roles` (all roles when `None`) across every position.
pub(crate) fn cells(set: &MeasurementSet, roles: Option<&[String]>) -> u64 {
    set.positions
        .iter()
        .flat_map(|(_, measured)| measured)
        .filter(|(role, _)| roles.is_none_or(|roles| roles.contains(role)))
        .count() as u64
}

/// Bytes of one `build_spectra` result: one spectrum per IR cell.
pub(crate) fn spectra_bytes(set: &MeasurementSet) -> u64 {
    cells(set, None).saturating_mul(SPECTRUM_BYTES)
}

/// Transient bytes of one `build_spectra` call beyond its result: per cell
/// the window `w`, the zero-padded `padded` and the FFT's thread-local input
/// and scratch (at most `N_FFT` f64 each), the FFT output and its `Arc` copy
/// (one spectrum each), plus one `sub_filter_response` per filtered role.
pub(crate) fn build_scratch_bytes(filters: usize) -> u64 {
    (4 * N_FFT * std::mem::size_of::<f64>()) as u64
        + (2 + filters as u64).saturating_mul(SPECTRUM_BYTES)
}

/// What `prepare` allocates: `h` (`h0` shares its handles) and the scratch.
pub(crate) fn preparation_bytes(set: &MeasurementSet, setup: &Setup) -> u64 {
    spectra_bytes(set).saturating_add(build_scratch_bytes(setup.sub_filters.len()))
}

/// The longest stretch below the onset threshold that still belongs to the
/// arrival holding the peak: 50 ms.
const ONSET_GAP: usize = SR as usize / 20;

/// The first sample at a tenth of the absolute peak or more, among the
/// samples that reach the peak without a stretch longer than `ONSET_GAP`
/// below that threshold.
///
/// Upstream takes the first such sample of the whole response. A log sweep
/// puts the response of each harmonic ahead of the linear one (548 ms for the
/// second harmonic of a 256k sweep from 20 Hz to 20 kHz at 48 kHz), and a
/// driver with a tenth of its output in harmonics, common for a subwoofer,
/// then had its arrival read off that earlier response (DEVIATIONS D61).
/// A response without such a gap gives upstream's index.
pub fn onset_index(ir: &Samples) -> usize {
    if ir.is_empty() {
        return 0;
    }
    let mut peak = 0;
    for i in 1..ir.len() {
        if ir.at(i).abs() > ir.at(peak).abs() {
            peak = i;
        }
    }
    let threshold = 0.1 * ir.at(peak).abs();
    let mut onset = peak;
    for i in (0..peak).rev() {
        if ir.at(i).abs() >= threshold {
            onset = i;
        } else if onset - i > ONSET_GAP {
            break;
        }
    }
    onset
}

fn window(ir: &Samples, start: usize, length: usize, taper: f64) -> (Vec<f64>, usize) {
    let a = start.saturating_sub(96).min(ir.len());
    let end = a.saturating_add(length).min(ir.len());
    let mut w: Vec<_> = (a..end).map(|i| ir.at(i)).collect();
    let k = (w.len() as f64 * taper) as usize;
    let from = w.len() - k;
    for (i, v) in w[from..].iter_mut().enumerate() {
        *v *= 0.5 * (1.0 + (PI * i as f64 / k as f64).cos());
    }
    (w, a)
}

#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(not(test), allow(dead_code))]
pub fn windowed(ir: &Samples, start: usize) -> (Vec<f64>, usize) {
    window(ir, start, (WINDOW_MS / 1000.0 * SR_F) as usize, 0.2)
}

pub fn spectrum(x: &[f64]) -> Vec<C> {
    let mut padded = vec![0.0; N_FFT];
    let n = x.len().min(N_FFT);
    padded[..n].copy_from_slice(&x[..n]);
    fft::rfft(&padded)
}

/// The phase NumPy computes for `-2j * np.pi * f * t`: the imaginary part of
/// two complex multiplications, `0.0 + (-2π·f)·t` (the `0.0 +` is the real
/// part's contribution and turns a zero product into +0).
pub(crate) fn ramp_phase(f: f64, t: f64) -> f64 {
    0.0 + (-2.0 * PI * f) * t
}

/// `_delay`: `np.exp(-2j * np.pi * f * ms / 1000.0)`. NumPy divides the
/// complex array by 1000 as a multiplication by the reciprocal (its complex
/// division loop), so the phase is `ramp·0.001`, not `ramp/1000`; the real
/// part stays zero, so the exponential is `(cos θ, sin θ)`.
pub fn delay_response(ms: f64) -> Vec<C> {
    design_freqs()
        .iter()
        .map(|&f| C::from_polar(1.0, ramp_phase(f, ms) * 0.001))
        .collect()
}

pub fn sub_filter_response(filter: &SubFilter) -> Vec<C> {
    let mut out = vec![C::new(1.0, 0.0); BINS];
    for (hz, kind, typ) in [
        (filter.hp_hz, "HP", filter.hp_type),
        (filter.lp_hz, "LP", filter.lp_type),
    ] {
        if hz > 0.0 {
            // BandType admits only the five names accepted by this primitive.
            if let Ok(h) = response::band_filter(design_freqs(), hz, kind, typ.name()) {
                for (v, h) in out.iter_mut().zip(h) {
                    *v *= h;
                }
            }
        }
    }
    if !filter.peq.is_empty() {
        for (v, h) in out
            .iter_mut()
            .zip(response::peq_response(design_freqs(), &filter.peq))
        {
            *v *= h;
        }
    }
    out
}

/// Ordered cells; cloning copies only the Arc handles, never a spectrum.
#[derive(Debug, Clone, Default)]
pub struct Spectra {
    positions: Vec<u32>,
    cells: Vec<RoleMap<Arc<[C]>>>,
}

impl Spectra {
    pub fn positions(&self) -> &[u32] {
        &self.positions
    }
    pub fn get(&self, position: u32, role: &str) -> Option<&Arc<[C]>> {
        let p = self.positions.binary_search(&position).ok()?;
        self.cells[p].get(role)
    }
    pub fn roles_at(&self, position: u32) -> impl Iterator<Item = &str> {
        self.positions
            .binary_search(&position)
            .ok()
            .into_iter()
            .flat_map(|p| self.cells[p].iter().map(|(role, _)| role))
    }
    pub fn set(&mut self, position: u32, role: &str, value: Arc<[C]>) {
        let p = self.ensure_position(position);
        if let Some(h) = self.cells[p].get_mut(role) {
            *h = value;
        } else {
            self.cells[p].push(role.to_owned(), value);
        }
    }
    pub(crate) fn remove(&mut self, position: u32, role: &str) {
        if let Ok(p) = self.positions.binary_search(&position) {
            self.cells[p].remove(role);
        }
    }
    fn ensure_position(&mut self, position: u32) -> usize {
        match self.positions.binary_search(&position) {
            Ok(p) => p,
            Err(p) => {
                self.positions.insert(p, position);
                self.cells.insert(p, RoleMap::default());
                p
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Prepared {
    #[cfg_attr(not(test), allow(dead_code))]
    pub arrival_s: Vec<(String, f64)>,
    pub align_delay_ms: Vec<(String, f64)>,
    pub base_s: f64,
    pub h: Spectra,
    pub h0: Spectra,
}

fn validate(set: &MeasurementSet, ctx: &secs_compute::Context) -> Result<(), EngineError> {
    let mut previous = None;
    for (pos, roles) in &set.positions {
        if previous.is_some_and(|p| p >= *pos) {
            return Err(EngineError::Input(
                "positions must be strictly ascending".into(),
            ));
        }
        previous = Some(*pos);
        for (i, (role, m)) in roles.iter().enumerate() {
            ctx.cancel().check()?;
            if m.sample_rate != SR {
                return Err(EngineError::MeasurementSampleRate {
                    position: *pos,
                    role: role.clone(),
                    actual_hz: m.sample_rate,
                    expected_hz: SR,
                });
            }
            if m.samples.is_empty()
                || !m.t0.is_finite()
                || (0..m.samples.len()).any(|i| !m.samples.at(i).is_finite())
                || (0..m.samples.len()).all(|i| m.samples.at(i) == 0.0)
            {
                return Err(EngineError::InvalidMeasurement {
                    position: *pos,
                    role: role.clone(),
                });
            }
            if roles[..i].iter().any(|(r, _)| r == role) {
                return Err(EngineError::DuplicateMeasurement {
                    position: *pos,
                    role: role.clone(),
                });
            }
        }
    }
    Ok(())
}

fn build_spectra(
    set: &MeasurementSet,
    base: f64,
    filters: &[(String, SubFilter)],
    length: usize,
    taper: f64,
    ctx: &secs_compute::Context,
) -> Result<Spectra, EngineError> {
    #[cfg(test)]
    SPECTRA_BUILT.with(|built| built.set(built.get() + 1));
    let filters: RoleMap<_> = filters
        .iter()
        .map(|(role, filter)| (role.clone(), sub_filter_response(filter)))
        .collect();
    let mut out = Spectra::default();
    for (pos, roles) in &set.positions {
        out.ensure_position(*pos);
        for (role, m) in roles {
            ctx.cancel().check()?;
            let (w, a) = window(&m.samples, onset_index(&m.samples), length, taper);
            let start_t = m.t0 + a as f64 / SR_F - base;
            let mut h = spectrum(&w);
            for (h, f) in h.iter_mut().zip(design_freqs()) {
                *h *= C::from_polar(1.0, ramp_phase(*f, start_t));
            }
            if let Some(filter) = filters.get(role) {
                for (h, f) in h.iter_mut().zip(filter) {
                    *h *= f;
                }
            }
            out.set(*pos, role, h.into());
        }
    }
    Ok(out)
}

/// `prepare_until` without cancellation.
pub fn prepare(
    set: &MeasurementSet,
    config: &EngineConfig,
    setup: &Setup,
) -> Result<Prepared, EngineError> {
    prepare_until(set, config, setup, &secs_compute::Context::serial())
}

/// Validates the measurements and builds the 500 ms spectra on the internal
/// axis, returning `Err(Cancelled)` at the next IR cell when the context token
/// reads true (validation, reference onsets and FFTs all poll it).
pub fn prepare_until(
    set: &MeasurementSet,
    config: &EngineConfig,
    setup: &Setup,
    ctx: &secs_compute::Context,
) -> Result<Prepared, EngineError> {
    validate(set, ctx)?;
    let main = set
        .positions
        .iter()
        .find(|(p, _)| *p == config.main_position)
        .ok_or(EngineError::MissingReferencePosition {
            position: config.main_position,
        })?;
    if config.mains.is_empty()
        || config
            .mains
            .iter()
            .any(|role| !main.1.iter().any(|(r, _)| r == role))
    {
        return Err(EngineError::MissingMainMeasurement {
            position: config.main_position,
        });
    }
    for role in &config.subs {
        if !main.1.iter().any(|(r, _)| r == role) {
            return Err(EngineError::MissingSubMeasurement {
                position: config.main_position,
                role: role.clone(),
            });
        }
    }
    let arrival_s = main
        .1
        .iter()
        .map(|(r, m)| {
            ctx.cancel().check()?;
            Ok((r.clone(), m.t0 + onset_index(&m.samples) as f64 / SR_F))
        })
        .collect::<Result<Vec<_>, EngineError>>()?;
    let latest = arrival_s
        .iter()
        .filter(|(r, _)| config.mains.contains(r) || config.subs.contains(r))
        .map(|(_, a)| *a)
        .fold(f64::NEG_INFINITY, f64::max);
    let base_s = arrival_s
        .iter()
        .map(|(_, a)| *a)
        .fold(f64::INFINITY, f64::min);
    let latest_main = config.main_delay_off.then(|| {
        arrival_s
            .iter()
            .filter(|(r, _)| config.mains.contains(r))
            .map(|(_, a)| *a)
            .fold(f64::NEG_INFINITY, f64::max)
    });
    let align_delay_ms = arrival_s
        .iter()
        .map(|(r, a)| {
            let a = if config.mains.contains(r) {
                latest_main.as_ref().unwrap_or(a)
            } else {
                a
            };
            (r.clone(), 1000.0 * (latest - a))
        })
        .collect();
    let h = build_spectra(set, base_s, &setup.sub_filters, 24000, 0.2, ctx)?;
    // Upstream copies the dictionaries *after* applying fixed sub filters.
    let h0 = h.clone();
    Ok(Prepared {
        arrival_s,
        align_delay_ms,
        base_s,
        h,
        h0,
    })
}

/// Apply the same last multiplication as build_spectra, sharing untouched cells.
/// `raw` must be built without filters on the requested window and time axis.
pub(crate) fn filtered_spectra(raw: &Spectra, filters: &[(String, SubFilter)]) -> Spectra {
    let filters: RoleMap<_> = filters
        .iter()
        .map(|(role, filter)| (role.clone(), sub_filter_response(filter)))
        .collect();
    let mut out = raw.clone();
    for &position in raw.positions() {
        for role in raw.roles_at(position) {
            if let Some(filter) = filters.get(role) {
                let h = raw.get(position, role).expect("existing cell");
                out.set(
                    position,
                    role,
                    h.iter().zip(filter).map(|(h, f)| h * f).collect(),
                );
            }
        }
    }
    out
}

/// `long_spectra_until` without cancellation.
pub fn long_spectra(
    set: &MeasurementSet,
    prepared: &Prepared,
    sub_filters: &[(String, SubFilter)],
    window_ms: f64,
) -> Result<Spectra, EngineError> {
    long_spectra_until(
        set,
        prepared,
        sub_filters,
        window_ms,
        &secs_compute::Context::serial(),
    )
}

/// `long_spectra`, returning `Err(Cancelled)` at the next IR cell once
/// the context token is cancelled (validation, onsets and FFTs all poll it).
pub fn long_spectra_until(
    set: &MeasurementSet,
    prepared: &Prepared,
    sub_filters: &[(String, SubFilter)],
    window_ms: f64,
    ctx: &secs_compute::Context,
) -> Result<Spectra, EngineError> {
    validate(set, ctx)?;
    if !window_ms.is_finite() || window_ms <= 0.0 || !prepared.base_s.is_finite() {
        return Err(EngineError::Input(
            "invalid long window or spectral origin".into(),
        ));
    }
    let length = (window_ms / 1000.0 * SR_F) as usize;
    // Upstream's w[-0:] broadcasting fails for fewer than ten samples.
    for (_, m) in set.positions.iter().flat_map(|(_, rs)| rs) {
        ctx.cancel().check()?;
        let a = onset_index(&m.samples).saturating_sub(96);
        if m.samples.len().saturating_sub(a).min(length) < 10 {
            return Err(EngineError::Input(
                "long window needs at least ten samples".into(),
            ));
        }
    }
    build_spectra(set, prepared.base_s, sub_filters, length, 0.1, ctx)
}
