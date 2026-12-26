//! What the engine is given: measurements and the resolved design settings.
//!
//! Upstream: the arguments of `CorrectionEngine.__init__`
//! (`correction_engine.py:411–417`) as `calibration.make_engine` passes them
//! (`calibration.py:564–581`), plus the attributes it writes after
//! construction (`infra_boost_max_db`, `xo_peq_*`, the lowered
//! `max_boost_db`). The `.secs`-level settings (`CalibrationSettings`) are
//! resolved into these values by the orchestrator, not here.

use secs_types::target::TargetCurve;
use std::sync::Arc;

/// Role-keyed values in insertion order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RoleMap<T>(Vec<(String, T)>);

impl<T> Default for RoleMap<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> RoleMap<T> {
    pub(crate) fn get(&self, role: &str) -> Option<&T> {
        Self::get_from(&self.0, role)
    }

    pub(crate) fn get_mut(&mut self, role: &str) -> Option<&mut T> {
        Self::get_mut_from(&mut self.0, role)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &T)> {
        self.0.iter().map(|(role, value)| (role.as_str(), value))
    }

    pub(crate) fn remove(&mut self, role: &str) {
        self.0.retain(|(name, _)| name != role);
    }
    pub(crate) fn push(&mut self, role: String, value: T) {
        self.0.push((role, value));
    }

    pub(crate) fn get_from<'a>(values: &'a [(String, T)], role: &str) -> Option<&'a T> {
        values
            .iter()
            .find_map(|(candidate, value)| (candidate == role).then_some(value))
    }

    pub(crate) fn get_mut_from<'a>(values: &'a mut [(String, T)], role: &str) -> Option<&'a mut T> {
        values
            .iter_mut()
            .find_map(|(candidate, value)| (candidate == role).then_some(value))
    }
}

impl<T> FromIterator<(String, T)> for RoleMap<T> {
    fn from_iter<I: IntoIterator<Item = (String, T)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// Impulse-response samples in the precision they were stored with.
///
/// Upstream widens every IR to float64 (`np.asarray(ir, float)`) before any
/// arithmetic, which [`Samples::at`] reproduces exactly; keeping float32
/// sources as float32 halves their memory.
#[derive(Debug, Clone)]
pub enum Samples {
    /// WAV, REW and mdat measurements.
    F32(Arc<[f32]>),
    /// Synthetic or computed responses.
    F64(Arc<[f64]>),
}

impl Samples {
    /// Number of samples.
    pub fn len(&self) -> usize {
        match self {
            Self::F32(s) => s.len(),
            Self::F64(s) => s.len(),
        }
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Sample `i` widened to f64 (exact for float32).
    pub fn at(&self, i: usize) -> f64 {
        match self {
            Self::F32(s) => f64::from(s[i]),
            Self::F64(s) => s[i],
        }
    }
}

/// One measured impulse response: upstream's `(ir, sr, t0)` tuple.
#[derive(Debug, Clone)]
pub struct Measurement {
    /// The impulse response.
    pub samples: Samples,
    /// Its sample rate in Hz.
    pub sample_rate: u32,
    /// Time in seconds of sample 0 relative to the measurement's own clock
    /// (REW's `timingOffset`), 0 when unknown.
    pub t0: f64,
}

/// Measurements by position, then role.
///
/// Positions are ascending (upstream iterates `sorted(irs)`); roles keep the
/// order they were given in, which is the order upstream's dictionaries
/// iterate.
#[derive(Debug, Clone, Default)]
pub struct MeasurementSet {
    /// `(position, [(role, measurement)])`, positions strictly ascending.
    pub positions: Vec<(u32, Vec<(String, Measurement)>)>,
}

impl MeasurementSet {
    /// The measurement of `role` at `position`, if any.
    pub fn get(&self, position: u32, role: &str) -> Option<&Measurement> {
        self.positions
            .iter()
            .find(|(p, _)| *p == position)
            .and_then(|(_, roles)| RoleMap::get_from(roles, role))
    }
}

pub use secs_types::chain::{Allpass, BandType, Peq};

/// How BA treats a sub (R27).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubMode {
    /// The engine finds gain, delay, polarity and all-passes.
    Auto,
    /// The values are used as given (they are DSP output values).
    Fixed,
    /// Relative values inside the bundle are kept; the engine finds the
    /// bundle's common gain, delay and polarity.
    Bundle,
}

/// DBA row of a sub in a DBA layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbaRow {
    /// Front array.
    Front,
    /// Rear array (inverted and delayed by the propagation time).
    Rear,
}

/// A sub's manual settings: upstream `calibration.sub_entry()`, normalised.
#[derive(Debug, Clone, PartialEq)]
pub struct SubManual {
    /// BA mode.
    pub mode: SubMode,
    /// Bundle name (`"A"`, `"B"`) when `mode` is [`SubMode::Bundle`].
    pub bundle: String,
    /// Output gain in dB.
    pub gain_db: f64,
    /// Output delay in ms.
    pub delay_ms: f64,
    /// Output polarity, `1` or `-1`.
    pub polarity: i8,
    /// Up to two all-passes.
    pub allpass: Vec<Allpass>,
    /// Whether the sub may serve as a MIMO support (M3).
    pub mimo_support: bool,
    /// Fixed high-pass in Hz, 0 for none.
    pub hp_hz: f64,
    /// High-pass family.
    pub hp_type: BandType,
    /// Fixed low-pass in Hz, 0 for none.
    pub lp_hz: f64,
    /// Low-pass family.
    pub lp_type: BandType,
    /// Fixed PEQ bands, at most three.
    pub peq: Vec<Peq>,
    /// DBA row, used only by a DBA layout.
    pub dba_row: DbaRow,
}

impl SubManual {
    /// The bundle a sub in bundle mode belongs to: an empty name means `"A"`.
    pub(crate) fn bundle_name(&self) -> &str {
        if self.bundle.is_empty() {
            "A"
        } else {
            &self.bundle
        }
    }
}

/// Bundle layout kind (R30).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutKind {
    /// Double bass array: front row, inverted and delayed rear row.
    Dba,
    /// Position-based multi-sub: one common filter, per-sub level.
    Multi,
}

/// A bundle layout (`bundle_layouts` entry other than `'values'`).
#[derive(Debug, Clone, PartialEq)]
pub struct BundleLayout {
    /// Layout kind.
    pub kind: LayoutKind,
    /// User trim of the rear-row delay in ms (DBA).
    pub rear_trim_ms: f64,
}

/// Source of the response guard's lower bound (ADRs 0022 and 0064).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LowGuard {
    /// Keep the original unguarded design.
    Off,
    /// Find each roll-off and protect the subs with a high-pass.
    Measured,
    /// Stop correction below this frequency without cutting the signal.
    Fixed(f64),
}

impl LowGuard {
    pub(crate) fn frequency(self, measure: impl FnOnce() -> Option<f64>) -> Option<f64> {
        match self {
            Self::Off => None,
            Self::Measured => measure(),
            Self::Fixed(hz) => Some(hz),
        }
    }
}

/// The resolved design settings: the engine constructor's surface.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineConfig {
    /// Main roles, in configuration group order.
    pub mains: Vec<String>,
    /// Main roles whose physical outputs are polarity-inverted.
    pub inverted_mains: Vec<String>,
    /// Sub roles, in configuration order.
    pub subs: Vec<String>,
    /// Configuration groups and their roles, in order (`SpeakerConfig.groups()`).
    pub groups: Vec<(String, Vec<String>)>,
    /// Target curve (a copy taken when the computation starts).
    pub target: TargetCurve,
    /// Crossover in Hz per main group, in upstream dictionary order.
    pub xo: Vec<(String, f64)>,
    /// Reference (listening) position.
    pub main_position: u32,
    /// Channel FIR taps; 0 means PEQ only.
    pub taps: usize,
    /// Excess-phase lift in ms, before the FIR-length cap.
    pub lift_ms: f64,
    /// Boost ceiling in dB for RC, and the cap of the XO and bus PEQ boosts.
    pub max_boost_db: f64,
    /// Input PEQ bands; `None` means 16.
    pub peq_bands: Option<usize>,
    /// Total filter latency budget in ms; `None` means lift + 15.
    pub max_latency_ms: Option<f64>,
    /// RC range `(low Hz, high Hz)`; a missing high bound means automatic
    /// (Schroeder frequency, at most 500 Hz).
    pub rc_range: (f64, Option<f64>),
    /// Additional manually bounded correction bands (ADR 0024).
    pub rc_bands: Vec<(f64, f64)>,
    /// Low-frequency response guard, off by default.
    pub low_guard: LowGuard,
    /// Common LF arrival for the mains (ADR 0025), off by default.
    pub lf_align: bool,
    /// Pole-replacing cuts for long modes (ADR 0025), off by default.
    pub mode_decay: bool,
    /// Unwind constant FIR phase above the correction bands (ADR 0030).
    pub hf_phase: bool,
    /// Limit how much one main fills a narrow response dip (ADR 0034).
    pub dip_limit: bool,
    /// Leave the mains without alignment delay between them (ADR 0061).
    pub main_delay_off: bool,
    /// Room volume in m³, for the Schroeder frequency.
    pub room_volume_m3: Option<f64>,
    /// Automatic upper-limit evidence; ignored for a manual RC range.
    pub rc_hi_basis: secs_types::calibration::RcHiBasis,
    /// Schroeder transition multiplier: 1, 2 or 4.
    pub rc_hi_transition: u8,
    /// Octave fraction of the excess-phase smoothing (6, or 24 in linear mode).
    pub phase_frac: f64,
    /// Manual sub settings by role, in the order the settings hold them.
    pub sub_manual: Vec<(String, SubManual)>,
    /// Main output delay added when fixed subs are present, in ms.
    pub sub_main_delay_ms: f64,
    /// Bundle layouts by bundle name, in the order the settings hold them.
    pub bundle_layouts: Vec<(String, BundleLayout)>,
    /// Ceiling in dB of the two-way infra sub level match.
    pub infra_boost_max_db: f64,
    /// Whether the main acoustic-XO PEQ runs.
    pub xo_peq_on: bool,
    /// Lower edge of the XO PEQ fitting range in Hz, 0 for automatic.
    pub xo_peq_lo_hz: f64,
    /// Upper edge of the XO PEQ fitting range in Hz, 0 for automatic.
    pub xo_peq_hi_hz: f64,
}

/// Which positions the common excess phase is measured over (`SECS_PHASE_POS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhasePositions {
    /// All positions where the channel was measured (default).
    Common,
    /// The reference position only.
    Main,
}

/// BA all-pass policy (constructor `sub_allpass`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubAllpass {
    /// No all-passes (production; their DE variables still exist, D11).
    None,
    /// Q up to 3.
    Full,
    /// Q up to 1.
    LowQ,
}

/// Bundle gain policy (constructor `bundle_gain`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleGain {
    /// The engine finds the bundle's common gain (production).
    Auto,
    /// The bundle keeps the gains as entered.
    Fixed,
}

/// Engine knobs SECS 2 kept in environment variables or constructor
/// defaults that production never changes. Defaults are upstream's.
#[derive(Debug, Clone, PartialEq)]
pub struct Tuning {
    /// `SECS_BOOST_RING_MS`: ringing cap of RC PEQ bands in ms; `None` disables.
    pub boost_ring_ms: Option<f64>,
    /// `SECS_BA_DELAY_MS`: BA fine-delay search half-width in ms.
    pub ba_delay_ms: f64,
    /// `SECS_BA_EFF`: weight of the summing-efficiency reward in the BA cost.
    pub ba_eff_weight: f64,
    /// `SECS_SUB_BUS_FIX`: bus PEQ capped at 1.25 × XO and the second BA pass.
    pub sub_bus_fix: bool,
    /// `SECS_MAIN_W_LO`: reference-position weight below 200 Hz in RC.
    pub main_weight_lo: f64,
    /// `SECS_PHASE_POS`: positions of the common excess phase.
    pub phase_positions: PhasePositions,
    /// `SECS_LONG_BOOST_DB`: boost ceiling at long room modes in dB.
    pub long_boost_db: f64,
    /// `SECS_NOBOOST_MS`: GD-spike threshold of the no-boost mask in ms
    /// (default 1e9, effectively off).
    pub noboost_ms: f64,
    /// Constructor `xo_stage`: acoustic-XO target PEQ and bus PEQ.
    pub xo_stage: bool,
    /// Constructor `sub_allpass`.
    pub sub_allpass: SubAllpass,
    /// Constructor `gd_cuts`: high-Q cuts at excess-GD peaks.
    pub gd_cuts: bool,
    /// Constructor `bundle_gain`.
    pub bundle_gain: BundleGain,
    /// `SECS_MIMO_BAND_DB`: MIMO path PEQ gain limit (dB).
    pub mimo_band_db: f64,
    /// `SECS_MIMO_Q_MAX`: MIMO path PEQ Q upper bound.
    pub mimo_q_max: f64,
    /// `SECS_MIMO_IN_BAND`: keep MIMO path PEQ and all-pass centres inside the support band.
    pub mimo_in_band: bool,
    /// `SECS_MIMO_BAND_REG`: MIMO path band-gain penalty weight.
    pub mimo_band_reg: f64,
    /// `SECS_MIMO_EFFORT`: MIMO support output penalty, larger where coupling is weak.
    pub mimo_effort: f64,
    /// `SECS_MIMO_WORSE_DB`: band late-energy worsening that lowers MIMO support gain (dB).
    pub mimo_worse_db: f64,
    /// `SECS_MIMO_GAIN_MAX_DB`: MIMO path gain upper bound (dB).
    pub mimo_gain_max_db: f64,
    /// `K_BANDS`: peaking biquads per MIMO path.
    pub mimo_k_bands: usize,
    /// `A_BANDS`: all-pass sections per MIMO path.
    pub mimo_a_bands: usize,
    /// `MAX_NFEV`: residual evaluations of the joint MIMO IIR fit.
    pub mimo_max_nfev: usize,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            boost_ring_ms: Some(30.0),
            ba_delay_ms: 12.0,
            ba_eff_weight: 1.0,
            sub_bus_fix: false,
            main_weight_lo: 5.0,
            phase_positions: PhasePositions::Common,
            long_boost_db: 3.0,
            noboost_ms: 1e9,
            xo_stage: true,
            sub_allpass: SubAllpass::None,
            gd_cuts: false,
            bundle_gain: BundleGain::Auto,
            mimo_band_db: 15.0,
            mimo_q_max: 10.0,
            mimo_in_band: true,
            mimo_band_reg: 0.05,
            mimo_effort: 0.05,
            mimo_worse_db: 1.0,
            mimo_gain_max_db: 20.0,
            mimo_k_bands: 9,
            mimo_a_bands: 3,
            mimo_max_nfev: 150,
        }
    }
}
