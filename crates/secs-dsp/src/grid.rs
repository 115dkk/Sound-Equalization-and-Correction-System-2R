//! Adapted from Impulcifer-py313 `crates/impulcifer-dsp/src/stages/room_tuning2/primitives.rs`
//! (MIT, Copyright (c) 2024- 115dkk), corrected against SECS 2/SciPy.
//! See docs/THIRD_PARTY.md and ../THIRD_PARTY_LICENSES.txt.
//! Upstream design frequency grids and fractional-octave resolution.
use crate::{DspError, invalid};

/// NumPy rfftfreq(n, 1/sr). Zero n or zero sr is an upstream division error.
pub fn freqs(n: usize, sr: f64) -> Result<Vec<f64>, DspError> {
    if n == 0 || sr == 0.0 {
        return Err(invalid("zero FFT length or sample rate"));
    }
    let step = 1.0 / (n as f64 * (1.0 / sr));
    Ok((0..=n / 2).map(|k| k as f64 * step).collect())
}

/// Base-10 geometric spacing with exact caller-supplied endpoints.
pub fn geomspace(lo: f64, hi: f64, n: usize) -> Vec<f64> {
    if n < 2 {
        return vec![lo; n];
    }
    let start = lo.log10();
    let step = (hi.log10() - start) / (n - 1) as f64;
    let mut values: Vec<_> = (0..n)
        .map(|index| 10_f64.powf(index as f64 * step + start))
        .collect();
    values[0] = lo;
    values[n - 1] = hi;
    values
}

/// 1/24 below 200 Hz, log-interpolated to 1/6 above 2 kHz. NaNs propagate.
pub fn frac_for(f: &[f64]) -> Vec<f64> {
    f.iter()
        .map(|&f| {
            let lf = if f.is_nan() { f } else { f.max(1e-3) }.log10();
            let t = ((lf - 200_f64.log10()) / (2000_f64.log10() - 200_f64.log10())).clamp(0., 1.);
            24.0 * std::hint::black_box(0.25_f64).powf(t)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geomspace_handles_zero_and_one_point() {
        assert!(geomspace(20., 200., 0).is_empty());
        assert_eq!(geomspace(20., 200., 1), [20.]);
        assert_eq!(geomspace(20., 200., 2), [20., 200.]);
        assert_eq!(geomspace(200., 20., 2), [200., 20.]);
    }
}
