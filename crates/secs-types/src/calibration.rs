//! User-visible calibration settings and their mode-derived engine values.
//!
//! This is the typed form of `calibration.py::CalibrationSettings`. Ordered
//! pairs are used for Python dictionaries so insertion order survives a
//! `.secs` round trip; serde still exposes them as JSON objects.

use std::{collections::BTreeMap, fmt::Write as _};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::chain::BandType;
use crate::rules::CALIBRATION_LIMITS;
use crate::settings_edit::{BandTypeChoice, SubBand, SubLayout, SubModeChoice, SubPatch};

/// The ultra mode's latency budget range (ms).
const ULTRA_MS: (f64, f64) = CALIBRATION_LIMITS.ultra_ms;

fn default_true() -> bool {
    true
}

fn default_mimo_early_ms() -> f64 {
    crate::rules::MIMO_EARLY_DEFAULT_MS
}

fn is_true(value: &bool) -> bool {
    *value
}

// The enum's wire values also describe scalar edits; adding a choice changes both.
macro_rules! scalar_choices {
    ($(#[$attr:meta])* pub enum $name:ident { $( $(#[$variant_attr:meta])* $variant:ident => $wire:literal, )* }) => {
        $(#[$attr])*
        pub enum $name { $( $(#[$variant_attr])* #[serde(rename = $wire)] $variant, )* }
        impl ScalarKind for $name {
            const KIND: crate::rules::ScalarEditValue = crate::rules::ScalarEditValue::Enum { values: &[$($wire,)*] };
        }
    };
}

scalar_choices! {
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Mode {
    Zero => "zero",
    Mixed => "mixed",
    Linear => "linear",
    Ultra => "ultra",
}
}

scalar_choices! {
/// Evidence used to choose an automatic room-correction ceiling (ADR 0021).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RcHiBasis {
    #[default]
    Strict => "strict",
    Lenient => "lenient",
    Agreement => "agreement",
}
}

impl RcHiBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Lenient => "lenient",
            Self::Agreement => "agreement",
        }
    }
}

fn default_rc_hi_transition() -> u8 {
    1
}

/// Low-frequency correction policy (ADR 0064). Manual never adds a high-pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum LowLimit {
    #[default]
    Off,
    Auto,
    Manual {
        hz: f64,
    },
}

impl LowLimit {
    /// Lower edge of the primary RC band, also written as `rc_lo` in `.secs`.
    pub fn rc_start_hz(self) -> f64 {
        match self {
            Self::Off | Self::Auto => CALIBRATION_LIMITS.low_limit.0,
            Self::Manual { hz } => hz,
        }
    }

    /// The frequency below which a manual limit bounds the boost (ADR 0064).
    /// A limit under the edit floor, which only a file saved before that floor
    /// holds, moves the RC edge and guards nothing (D48).
    pub fn guard_hz(self) -> Option<f64> {
        match self {
            Self::Manual { hz } if hz >= CALIBRATION_LIMITS.low_limit.0 => Some(hz),
            _ => None,
        }
    }

    fn checked(self) -> Result<Self, SettingsRefusal> {
        if let Self::Manual { hz } = self {
            refuse_value(
                hz,
                CALIBRATION_LIMITS.low_limit,
                "low_limit",
                "low_limit_range",
            )?;
        }
        Ok(self)
    }
}

/// One extra room-correction band beside the primary band, both edges set by
/// hand (ADR 0024). `20 <= lo_hz < hi_hz <= 20000`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RcBand {
    pub lo_hz: f64,
    pub hi_hz: f64,
}

/// Whether sidecar calibration arrays satisfy the embedded curve rules.
pub fn calibration_curve_is_valid(frequencies: &[f64], gains: &[f64]) -> bool {
    frequencies.len() >= 2
        && frequencies.len() == gains.len()
        && frequencies.iter().zip(gains).all(|(&frequency, &gain)| {
            frequency.is_finite() && frequency > 0.0 && gain.is_finite() && gain.abs() <= 200.0
        })
        && frequencies.windows(2).all(|pair| pair[0] < pair[1])
}

/// Whether one extra room-correction band has finite, ordered edges inside the
/// declared range (ADR 0024).
pub fn rc_band_is_valid(band: &RcBand) -> bool {
    let edge = CALIBRATION_LIMITS.rc_band.0..=CALIBRATION_LIMITS.rc_band.1;
    band.lo_hz.is_finite()
        && band.hi_hz.is_finite()
        && edge.contains(&band.lo_hz)
        && edge.contains(&band.hi_hz)
        && band.lo_hz < band.hi_hz
}

/// The extra bands a calculation may use: valid bands sorted by `lo_hz`, at
/// most `rc_bands_max` (ADR 0024). Settings that did not pass the service's
/// edit checks (a request carrying its own settings) go through this.
pub fn valid_rc_bands(bands: &[RcBand]) -> Vec<RcBand> {
    let limits = crate::rules::CALIBRATION_LIMITS;
    let mut kept: Vec<_> = bands.iter().copied().filter(rc_band_is_valid).collect();
    kept.sort_by(|a, b| {
        a.lo_hz
            .total_cmp(&b.lo_hz)
            .then(a.hi_hz.total_cmp(&b.hi_hz))
    });
    kept.truncate(limits.rc_bands_max.1 as usize);
    kept
}

scalar_choices! {
/// How non-48 kHz measurement responses are prepared for calculation.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SampleRatePolicy {
    /// Preserve the existing validation error for mismatched measurements.
    #[default]
    Reject => "reject",
    /// Resample calculation copies to 48 kHz, leaving stored measurements intact.
    Resample => "resample",
}
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SubEntry {
    pub mode: String,
    pub bundle: String,
    pub gain_db: f64,
    pub delay_ms: f64,
    pub polarity: i8,
    pub allpass: Vec<(f64, f64)>,
    pub mimo_support: bool,
    pub hp_hz: f64,
    pub lp_hz: f64,
    pub peq: Vec<(f64, f64, f64)>,
    pub hp_type: String,
    pub lp_type: String,
    pub dba_row: String,
}

impl Default for SubEntry {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            bundle: "A".into(),
            gain_db: 0.0,
            delay_ms: 0.0,
            polarity: 1,
            allpass: Vec::new(),
            mimo_support: true,
            hp_hz: 0.0,
            lp_hz: 0.0,
            peq: Vec::new(),
            hp_type: "LR24".into(),
            lp_type: "LR24".into(),
            dba_row: "front".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BundleLayoutEntry {
    pub kind: String,
    pub rear_trim_ms: f64,
}

impl Default for BundleLayoutEntry {
    fn default() -> Self {
        Self {
            kind: "values".into(),
            rear_trim_ms: 0.0,
        }
    }
}

macro_rules! engine_key_fields {
    ($( $field:ident => $writer:ident; )*) => {
        engine_key_fields!(@collect [] $( $field => $writer; )*)
    };
    (@collect [$($fields:expr,)*]) => {
        &[$($fields,)*]
    };
    // The low limit occupies the two old key positions, but is one setting.
    (@collect [$($fields:expr,)*] low_limit => guard; $($rest:tt)*) => {
        engine_key_fields!(@collect [$($fields,)*] $($rest)*)
    };
    (@collect [$($fields:expr,)*] manual_key => manual; $($rest:tt)*) => {
        engine_key_fields!(@collect [$($fields,)*] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => $writer:ident; $($rest:tt)*) => {
        engine_key_fields!(@collect [$($fields,)* stringify!($field),] $($rest)*)
    };
}

/// Collects the scalar keys whose write policy omits the default. Every policy
/// is named, so a new one does not compile until it is put on one side: a key
/// missing here lets an old value come back from the file (F16).
macro_rules! optional_project_scalar_keys {
    ($( $field:ident => $writer:ident; )*) => {
        optional_project_scalar_keys!(@collect [] $( $field => $writer; )*)
    };
    (@collect [$($fields:expr,)*]) => {
        &[$($fields,)*]
    };
    (@collect [$($fields:expr,)*] $field:ident => true_only; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)* stringify!($field),] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => false_only; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)* stringify!($field),] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => nonempty_text; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)* stringify!($field),] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => non_default_number; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)* stringify!($field),] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => non_default_integer; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)* stringify!($field),] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => basis; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)* stringify!($field),] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => policy; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)* stringify!($field),] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => manual; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)*] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => mode; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)*] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => boolean; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)*] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => number; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)*] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => optional_number; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)*] $($rest)*)
    };
    (@collect [$($fields:expr,)*] $field:ident => integer; $($rest:tt)*) => {
        optional_project_scalar_keys!(@collect [$($fields,)*] $($rest)*)
    };
}

macro_rules! write_engine_key_part {
    ($out:ident, $settings:ident, $field:ident, low_edge) => {
        $out.push('|');
        $out.push_str(&number($settings.$field.rc_start_hz()));
    };
    ($out:ident, $settings:ident, $field:ident, guard) => {
        if $settings.$field == LowLimit::Auto {
            $out.push_str("|low_protect");
        } else if $settings.$field.guard_hz().is_some() {
            $out.push_str("|low_limit=manual");
        }
    };
    ($out:ident, $settings:ident, $field:ident, mode) => {
        write!(&mut $out, "{:?}", $settings.$field).unwrap();
    };
    ($out:ident, $settings:ident, $field:ident, scalar_separated) => {
        $out.push('|');
        $out.push_str(&$settings.scalar_engine_key(stringify!($field)));
    };
    ($out:ident, $settings:ident, $field:ident, optional_number) => {
        $out.push('|');
        optional_number(&mut $out, $settings.$field);
    };
    ($out:ident, $settings:ident, $field:ident, sorted_f64_map) => {
        $out.push('|');
        sorted_f64_map(&mut $out, &$settings.$field);
    };
    ($out:ident, $settings:ident, $field:ident, ultra) => {
        $out.push('|');
        if $settings.mode == Mode::Ultra {
            $out.push_str(&number($settings.$field));
        } else {
            $out.push('-');
        }
    };
    ($out:ident, $settings:ident, manual_key, manual) => {
        $out.push('|');
        $out.push_str(&$settings.manual_key());
    };
    ($out:ident, $settings:ident, $field:ident, boolean) => {
        write!(&mut $out, "|{}", $settings.$field).unwrap();
    };
    ($out:ident, $settings:ident, $field:ident, basis) => {
        if $settings.$field != RcHiBasis::Strict {
            write!(&mut $out, "|rc_hi_basis={}", $settings.$field.as_str()).unwrap();
        }
    };
    ($out:ident, $settings:ident, $field:ident, transition) => {
        if $settings.$field != 1 {
            write!(&mut $out, "|rc_hi_transition={}", $settings.$field).unwrap();
        }
    };
    ($out:ident, $settings:ident, $field:ident, rc_bands) => {
        if !$settings.$field.is_empty() {
            let mut bands = $settings.$field.clone();
            bands.sort_by(|a, b| {
                a.lo_hz
                    .total_cmp(&b.lo_hz)
                    .then(a.hi_hz.total_cmp(&b.hi_hz))
            });
            $out.push_str("|rc_bands=");
            for (index, band) in bands.iter().enumerate() {
                if index > 0 {
                    $out.push(',');
                }
                write!(&mut $out, "{}-{}", number(band.lo_hz), number(band.hi_hz)).unwrap();
            }
        }
    };
    ($out:ident, $settings:ident, $field:ident, sample_rate_policy) => {
        if $settings.$field == SampleRatePolicy::Resample {
            $out.push_str("|sample_rate_policy=resample");
        }
    };
    ($out:ident, $settings:ident, $field:ident, scalar) => {
        $out.push_str(&$settings.scalar_engine_key(stringify!($field)));
    };
}

// One declaration retains the settings, edit, project and engine-key wire orders.
macro_rules! calibration_settings {
    (
        fields { $( $(#[$attr:meta])* $field:ident: $ty:ty = $default:expr;
            $check:ident($($args:tt)*); $key:tt; project($read:ident, $write:ident); )* }
        edits { $( $(#[$edit_attr:meta])* $variant:ident {
            $( $(#[$payload_attr:meta])* $payload:ident: $payload_ty:ty, )*
        } $( [ $kind:literal, $rule_field:ident ] )?
            => |$settings:ident| $apply:block; )* }
        project_order { $( $project_key:literal ),* $(,)? }
        engine_key { $( $engine_field:ident => $engine_writer:ident; )* }
    ) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
        #[ts(export)]
        pub struct CalibrationSettings { $( $(#[$attr])* pub $field: $ty, )* }
        impl Default for CalibrationSettings {
            fn default() -> Self { Self { $( $field: $default, )* } }
        }
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        #[ts(export)]
        pub enum SettingEdit {
            $( $(#[$edit_attr])* $variant { $( $(#[$payload_attr])* $payload: $payload_ty, )* }, )*
        }
        impl SettingEdit {
            /// Constructs a declared single-payload edit without applying its policy.
            /// Unknown or structured kinds and mismatched payload types return `None`.
            pub fn scalar(kind: &str, value: ScalarValue) -> Option<Self> {
                $( if let Some(edit) = scalar_edit_constructor!(kind, value, [$($kind)?], $variant { $($payload: $payload_ty),* }) {
                    return Some(edit);
                } )*
                None
            }
        }
        #[allow(non_upper_case_globals)]
        mod scalar_rules {
            $( pub const $field: (&str, &str, bool) = scalar_policy!($check($($args)*)); )*
            pub const rear_trim_ms: (&str, &str, bool) = ("rear_trim", "clamp", false);
        }
        #[allow(non_upper_case_globals, dead_code)]
        mod scalar_values {
            use super::*;
            $( pub const $variant: (&str, crate::rules::ScalarEditValue) = scalar_edit_value!([$($kind)?], { $($payload: $payload_ty),* }); )*
        }
        pub const SCALAR_EDITS: &[crate::rules::ScalarEditRule] = &[
            $( $( crate::rules::ScalarEditRule { kind: $kind, field: stringify!($rule_field), limit: scalar_rules::$rule_field.0, policy: scalar_rules::$rule_field.1, round: scalar_rules::$rule_field.2, payload: scalar_values::$variant.0, value: scalar_values::$variant.1 }, )? )*
        ];
        /// Project-file order, including the hand-written structured entries.
        pub const KNOWN_KEYS: &[&str] = &[ $( $project_key, )* ];
        /// Declared scalar project keys omitted when they hold their default value.
        pub const OPTIONAL_PROJECT_SCALAR_KEYS: &[&str] =
            optional_project_scalar_keys!($( $field => $write; )*);
        /// Calibration fields read directly by [`CalibrationSettings::engine_key`].
        /// Fields folded into `manual_key` remain in `MANUAL_KEY_FIELDS`.
        pub const ENGINE_KEY_FIELDS: &[&str] =
            engine_key_fields!($( $engine_field => $engine_writer; )*);
        impl CalibrationSettings {
            $( fn $field(value: $ty) -> Result<$ty, SettingsRefusal> {
                check_scalar!(value, stringify!($field), $check($($args)*))
            } )*
            /// Applies scalar edits; structured edits remain with their adapter.
            pub fn apply_scalar(&mut self, edit: &SettingEdit) -> Result<Applied, SettingsRefusal> {
                match edit {
                    $( SettingEdit::$variant { $($payload,)* } => {
                        $( let _ = $payload; )*
                        let $settings = self;
                        $apply
                    }, )*
                }
            }
            /// Applies edit policies to a complete request. Refusals are reported
            /// in declaration order, before the hand-written cross-field checks.
            pub fn checked(self) -> Result<Self, SettingsRefusal> {
                self.checked_for_subs(|_| true)
            }
            /// Validates a run override without discarding saved settings for
            /// subs the engine skips. A full settings edit uses `checked`.
            pub fn checked_for_subs(mut self, active: impl Fn(&str) -> bool) -> Result<Self, SettingsRefusal> {
                $( let _ = scalar_rules::$field; self.$field = Self::$field(self.$field)?; )*
                self.check_structured(active)?;
                Ok(self)
            }
            /// Loads one declared scalar with the legacy project-file read policy.
            /// `empty` distinguishes an empty calibration from a pre-FIR project.
            pub fn load_project_scalar(&mut self, key: &str, input: Option<ProjectScalarInput<'_>>, empty: bool) {
                match key {
                    $( stringify!($field) => { read_project_scalar!(self, $field, input, empty, $default, $check($($args)*), $read); }, )*
                    _ => {},
                }
            }
            /// Returns a scalar in project-file representation, omitting legacy defaults.
            /// Structured keys are handled by the project adapter.
            pub fn project_scalar(&self, key: &str) -> Option<ScalarValue> {
                match key {
                    $( stringify!($field) => write_project_scalar!(&self.$field, $default, $write), )*
                    _ => None,
                }
            }
            fn scalar_engine_key(&self, field: &str) -> String {
                match field { $( stringify!($field) => scalar_key!(&self.$field, $field, $key), )* _ => unreachable!("declared field") }
            }
            /// Stable staleness fingerprint with the same inclusions and exclusions as upstream.
            pub fn engine_key(&self) -> String {
                let mut out = String::new();
                $( write_engine_key_part!(out, self, $engine_field, $engine_writer); )*
                out
            }
        }
    };
}
trait ScalarKind {
    const KIND: crate::rules::ScalarEditValue;
}
impl ScalarKind for LowLimit {
    const KIND: crate::rules::ScalarEditValue = crate::rules::ScalarEditValue::LowLimit;
}
impl ScalarKind for bool {
    const KIND: crate::rules::ScalarEditValue = crate::rules::ScalarEditValue::Boolean;
}
impl ScalarKind for f64 {
    const KIND: crate::rules::ScalarEditValue = crate::rules::ScalarEditValue::Number;
}
impl ScalarKind for Option<f64> {
    const KIND: crate::rules::ScalarEditValue = crate::rules::ScalarEditValue::OptionalNumber;
}
impl ScalarKind for u8 {
    const KIND: crate::rules::ScalarEditValue = crate::rules::ScalarEditValue::NumberEnum {
        values: &crate::rules::TRANSITION_FACTORS,
    };
}
macro_rules! scalar_edit_value {
    ([], { $($payload:ident: $ty:ty),* }) => {
        ("", crate::rules::ScalarEditValue::Number)
    };
    // XO and rear trim have a structural selector before their numeric payload.
    ([$kind:literal], { $payload:ident: $ty:ty }) => {
        (stringify!($payload), <$ty as ScalarKind>::KIND)
    };
    ([$kind:literal], { $first:ident: $first_ty:ty, $payload:ident: $ty:ty }) => {
        (stringify!($payload), crate::rules::ScalarEditValue::Number)
    };
    ({ $($payload:ident: $ty:ty),* }) => {
        ("", crate::rules::ScalarEditValue::Number)
    };
}
macro_rules! scalar_edit_constructor {
    ($kind:ident, $value:ident, [$wire:literal], $variant:ident { $payload:ident: $ty:ty }) => {
        if $kind == $wire {
            <$ty as ScalarPayload>::from_scalar(&$value).map(|$payload| Self::$variant { $payload })
        } else {
            None
        }
    };
    ($kind:ident, $value:ident, [$($wire:literal)?], $variant:ident { $($payload:ident: $ty:ty),* }) => {
        None::<Self>
    };
}

macro_rules! scalar_key {
    ($value:expr, $field:ident, flag) => {
        if *$value {
            concat!("|", stringify!($field)).into()
        } else {
            String::new()
        }
    };
    ($value:expr, $field:ident, number) => {
        number(*$value)
    };
    ($value:expr, $field:ident, none) => {
        String::new()
    };
}
macro_rules! scalar_policy {
    (low_limit()) => {
        ("low_limit", "refuse", false)
    };
    (identity()) => {
        ("-", "-", false)
    };
    (volume()) => {
        ("volume", "clamp", false)
    };
    (transition()) => {
        ("-", "refuse", false)
    };
    (xo()) => {
        ("xo", "clamp", true)
    };
    (refuse($limit:ident, $($rest:tt)*)) => {
        (stringify!($limit), "refuse", false)
    };
    (optional_refuse($limit:ident, $($rest:tt)*)) => {
        (stringify!($limit), "refuse", false)
    };
    (integer($limit:ident)) => {
        (stringify!($limit), "clamp", true)
    };
    ($policy:ident($limit:ident)) => {
        (stringify!($limit), "clamp", false)
    };
}
macro_rules! check_scalar {
    ($v:ident, $f:expr, low_limit()) => {
        $v.checked()
    };
    ($v:ident, $f:expr, xo()) => {
        Ok($v)
    };
    ($v:ident, $f:expr, identity()) => {
        Ok($v)
    };
    ($v:ident, $f:expr, clamp($limit:ident)) => {
        clamp_value($v, CALIBRATION_LIMITS.$limit, $f)
    };
    ($v:ident, $f:expr, optional_clamp($limit:ident)) => {
        $v.map(|v| clamp_value(v, CALIBRATION_LIMITS.$limit, $f))
            .transpose()
    };
    ($v:ident, $f:expr, integer($limit:ident)) => {
        Ok($v.clamp(
            CALIBRATION_LIMITS.$limit.0 as i64,
            CALIBRATION_LIMITS.$limit.1 as i64,
        ))
    };
    ($v:ident, $f:expr, refuse($limit:ident, $field:literal, $reason:literal)) => {
        refuse_value($v, CALIBRATION_LIMITS.$limit, $field, $reason)
    };
    ($v:ident, $f:expr, optional_refuse($limit:ident, $field:literal, $reason:literal)) => {
        $v.map(|v| refuse_value(v, CALIBRATION_LIMITS.$limit, $field, $reason))
            .transpose()
    };
    ($v:ident, $f:expr, volume()) => {
        Ok($v
            .filter(|v| v.is_finite() && *v > CALIBRATION_LIMITS.volume.0)
            .map(|v| v.min(CALIBRATION_LIMITS.volume.1)))
    };
    ($v:ident, $f:expr, transition()) => {
        if crate::rules::TRANSITION_FACTORS.contains(&$v) {
            Ok($v)
        } else {
            Err(SettingsRefusal::new($f, "rc_hi_transition", (1.0, 4.0)))
        }
    };
}

/// Typed scalar values shared by edit constructors and project-file adapters.
#[derive(Debug, Clone, PartialEq)]
pub enum ScalarValue {
    LowLimit(LowLimit),
    Bool(bool),
    Number(f64),
    OptionalNumber(Option<f64>),
    Integer(i64),
    Text(String),
}

trait ScalarPayload: Sized {
    fn from_scalar(value: &ScalarValue) -> Option<Self>;
}

macro_rules! scalar_payload {
    ($ty:ty, $variant:ident) => {
        impl ScalarPayload for $ty {
            fn from_scalar(value: &ScalarValue) -> Option<Self> {
                match value {
                    ScalarValue::$variant(value) => Some(*value),
                    _ => None,
                }
            }
        }
    };
}
scalar_payload!(LowLimit, LowLimit);
scalar_payload!(bool, Bool);
scalar_payload!(f64, Number);
scalar_payload!(Option<f64>, OptionalNumber);

impl ScalarPayload for u8 {
    fn from_scalar(value: &ScalarValue) -> Option<Self> {
        match value {
            ScalarValue::Number(value) if (0.0..=255.0).contains(value) && value.fract() == 0.0 => {
                Some(*value as u8)
            }
            ScalarValue::Integer(value) => Self::try_from(*value).ok(),
            _ => None,
        }
    }
}

macro_rules! scalar_enum_payload {
    ($($ty:ty),* $(,)?) => {
        $( impl ScalarPayload for $ty {
            fn from_scalar(value: &ScalarValue) -> Option<Self> {
                let ScalarValue::Text(value) = value else { return None; };
                Self::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(value)).ok()
            }
        } )*
    };
}
scalar_enum_payload!(Mode, SampleRatePolicy, RcHiBasis);

/// The legacy JSON reader's scalar conversions. Strings may parse as numbers;
/// integer excludes numeric strings, preserving the transition-factor rule.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProjectScalarInput<'a> {
    pub number: Option<f64>,
    pub integer: Option<i64>,
    pub text: Option<&'a str>,
    pub truthy: bool,
}

fn project_number(input: Option<ProjectScalarInput<'_>>, bounds: (f64, f64)) -> Option<f64> {
    input
        .and_then(|v| v.number)
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(bounds.0, bounds.1))
}

fn xo_maps_equal(left: &[(String, f64)], right: &[(String, f64)]) -> bool {
    let mut left = left.to_vec();
    let mut right = right.to_vec();
    left.sort_by(|a, b| a.0.cmp(&b.0));
    right.sort_by(|a, b| a.0.cmp(&b.0));
    left == right
}

macro_rules! project_bounds {
    (volume()) => {
        (5.0, CALIBRATION_LIMITS.volume.1)
    };
    ($policy:ident($limit:ident $(, $rest:tt)*)) => {
        CALIBRATION_LIMITS.$limit
    };
}
macro_rules! read_project_scalar {
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), manual) => {};
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), number) => {
        $s.$field = project_number($input, project_bounds!($check($($args)*))).unwrap_or($default)
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), optional_number) => {
        $s.$field = project_number($input, project_bounds!($check($($args)*)))
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), integer) => {
        $s.$field = project_number($input, project_bounds!($check($($args)*))).map_or($default, |v| v.round_ties_even() as i64)
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), boolean) => {
        $s.$field = $input.map_or($default, |v| v.truthy)
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), legacy_fir) => {
        $s.$field = $input.map_or($empty, |v| v.truthy)
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), include) => {
        $s.$field = $input.map_or_else(|| $s.infers_xo_rec_include(), |v| v.truthy)
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), text) => {
        $s.$field = $input.and_then(|v| v.text).unwrap_or_default().to_owned()
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), transition) => {
        $s.$field = $input.and_then(|v| v.integer).filter(|v| matches!(v, 1 | 2 | 4)).map_or($default, |v| v as u8)
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), mode) => {
        $s.$field = match $input.and_then(|v| v.text) { Some("zero") => Mode::Zero, Some("linear") => Mode::Linear, Some("ultra") => Mode::Ultra, _ => $default }
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), policy) => {
        $s.$field = match $input.and_then(|v| v.text) { Some("resample") => SampleRatePolicy::Resample, _ => $default }
    };
    ($s:ident, $field:ident, $input:ident, $empty:ident, $default:expr, $check:ident($($args:tt)*), basis) => {
        $s.$field = match $input.and_then(|v| v.text) { Some("lenient") => RcHiBasis::Lenient, Some("agreement") => RcHiBasis::Agreement, _ => $default }
    };
}
macro_rules! write_project_scalar {
    ($v:expr, $default:expr, manual) => {
        None
    };
    ($v:expr, $default:expr, number) => {
        Some(ScalarValue::Number(*$v))
    };
    ($v:expr, $default:expr, non_default_number) => {
        (*$v != $default).then_some(ScalarValue::Number(*$v))
    };
    ($v:expr, $default:expr, optional_number) => {
        Some(ScalarValue::OptionalNumber(*$v))
    };
    ($v:expr, $default:expr, integer) => {
        Some(ScalarValue::Integer(*$v))
    };
    ($v:expr, $default:expr, non_default_integer) => {
        (*$v != $default).then_some(ScalarValue::Integer(i64::from(*$v)))
    };
    ($v:expr, $default:expr, boolean) => {
        Some(ScalarValue::Bool(*$v))
    };
    ($v:expr, $default:expr, true_only) => {
        (*$v).then_some(ScalarValue::Bool(true))
    };
    ($v:expr, $default:expr, false_only) => {
        (!*$v).then_some(ScalarValue::Bool(false))
    };
    ($v:expr, $default:expr, nonempty_text) => {
        (!$v.is_empty()).then(|| ScalarValue::Text($v.clone()))
    };
    ($v:expr, $default:expr, mode) => {
        Some(ScalarValue::Text(mode_tag(*$v).into()))
    };
    ($v:expr, $default:expr, basis) => {
        (*$v != $default).then(|| ScalarValue::Text($v.as_str().into()))
    };
    ($v:expr, $default:expr, policy) => {
        (*$v != $default).then(|| ScalarValue::Text("resample".into()))
    };
}

calibration_settings! {
    fields {

    mode: Mode = Mode::Mixed; identity(); none; project(mode, mode);
    #[serde(default)]
    sample_rate_policy: SampleRatePolicy = SampleRatePolicy::Reject; identity(); none; project(policy, policy);
    #[serde(default)]
    low_limit: LowLimit = LowLimit::Off; low_limit(); none; project(manual, manual);
    /// Common LF arrival for the mains (ADR 0025); off keeps upstream phase.
    #[serde(default)]
    lf_align: bool = false; identity(); flag; project(boolean, true_only);
    /// Shorter long-mode decay through pole-replacing cuts (ADR 0025).
    #[serde(default)]
    mode_decay: bool = false; identity(); flag; project(boolean, true_only);
    /// Unwinds the RC FIR's constant phase above the band (ADR 0030).
    #[serde(default)]
    hf_phase: bool = false; identity(); flag; project(boolean, true_only);
    /// Limits how much one main fills a narrow response dip (ADR 0034).
    #[serde(default)]
    dip_limit: bool = false; identity(); flag; project(boolean, true_only);
    /// Leave the mains without alignment delay between them (ADR 0061).
    #[serde(default)]
    main_delay_off: bool = false; identity(); flag; project(boolean, true_only);
    rc_hi: Option<f64> = None; optional_refuse(rc_hi, "rc_hi", "rc_hi_range"); none; project(optional_number, optional_number);
    #[serde(default)]
    rc_hi_basis: RcHiBasis = RcHiBasis::Strict; identity(); none; project(basis, basis);
    #[serde(default = "default_rc_hi_transition")]
    rc_hi_transition: u8 = 1; transition(); none; project(transition, non_default_integer);
    /// Extra correction bands, sorted by `lo_hz`, at most four (ADR 0024).
    #[serde(default)]
    rc_bands: Vec<RcBand> = Vec::new(); identity(); none; project(manual, manual);
    room_volume_m3: Option<f64> = None; volume(); none; project(optional_number, optional_number);
    room_dims_m: Option<[f64; 3]> = None; identity(); none; project(manual, manual);
    mimo_on: bool = false; identity(); none; project(boolean, boolean);
    fsiso: f64 = 150.0; clamp(fsiso); number; project(number, number);
    mimo_low: Option<f64> = None; optional_clamp(mimo_low); none; project(optional_number, optional_number);
    #[ts(type = "number")]
    mimo_max_supports: i64 = 0; integer(mimo_max); none; project(integer, integer);
    mimo_fir: bool = true; identity(); none; project(legacy_fir, boolean);
    /// Interval after onset protected from MIMO support action (ms, ADR 0037).
    #[serde(default = "default_mimo_early_ms")]
    mimo_early_ms: f64 = default_mimo_early_ms(); refuse(mimo_early_ms, "mimo_early_ms", "mimo_early_range"); none; project(number, non_default_number);
    /// Evaluates MIMO guards at each measured position (ADR 0036).
    #[serde(default)]
    mimo_seat_guard: bool = false; identity(); none; project(boolean, true_only);
    /// Experimental: PEQ fits use closed-form Jacobians (results leave SECS 2).
    #[serde(default)]
    peq_analytic_derivatives: bool = false; identity(); flag; project(boolean, true_only);
    /// Experimental: MIMO IIR fits use closed-form derivatives (results leave SECS 2).
    #[serde(default)]
    mimo_iir_analytic_derivatives: bool = false; identity(); none; project(boolean, true_only);
    #[serde(with = "ordered_f64_map")]
    #[ts(as = "BTreeMap<String, f64>")]
    xo: Vec<(String, f64)> = Vec::new(); xo(); none; project(manual, manual);
    #[serde(with = "ordered_f64_map")]
    #[ts(as = "BTreeMap<String, f64>")]
    xo_rec: Vec<(String, f64)> = Vec::new(); identity(); none; project(manual, manual);
    /// Fingerprint of the inputs used for the stored XO recommendation.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[ts(as = "Option<String>", optional)]
    xo_rec_key: String = String::new(); identity(); none; project(text, nonempty_text);
    /// Recompute the XO recommendation before calibration (ADR 0028).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    #[ts(as = "Option<bool>", optional)]
    xo_rec_include: bool = true; identity(); none; project(include, false_only);
    ultra_ms: f64 = 200.0; clamp(ultra_ms); none; project(number, number);
    #[serde(with = "ordered_sub_map")]
    #[ts(as = "BTreeMap<String, SubEntry>")]
    subs_manual: Vec<(String, SubEntry)> = Vec::new(); identity(); none; project(manual, manual);
    sub_main_delay_ms: f64 = 0.0; clamp(main_delay); number; project(number, number);
    #[serde(with = "ordered_layout_map")]
    #[ts(as = "BTreeMap<String, BundleLayoutEntry>")]
    bundle_layouts: Vec<(String, BundleLayoutEntry)> = Vec::new(); identity(); none; project(manual, manual);
    infra_boost_max_db: f64 = 24.0; clamp(infra_boost); number; project(number, number);
    xo_peq_on: bool = true; identity(); none; project(boolean, boolean);
    boost_max_db: f64 = crate::rules::BOOST_DEFAULT_DB; clamp(boost); number; project(number, number);
    xo_peq_lo: f64 = 0.0; clamp(xo_peq); number; project(number, number);
    xo_peq_hi: f64 = 0.0; clamp(xo_peq); number; project(number, number);
    }
    edits {
    Mode {
        mode: Mode,
        } ["mode", mode] => |s| { s.mode = Self::mode(*mode)?; Ok(Applied::Applied) };
    SampleRatePolicy {
        policy: SampleRatePolicy,
        } ["sample_rate_policy", sample_rate_policy] => |s| { s.sample_rate_policy = Self::sample_rate_policy(*policy)?; Ok(Applied::Applied) };
    UltraMs {
        ms: f64,
        } ["ultra_ms", ultra_ms] => |s| { s.ultra_ms = Self::ultra_ms(*ms)?; Ok(Applied::Applied) };
    LowLimit {
        value: LowLimit,
        } ["low_limit", low_limit] => |s| { s.low_limit = Self::low_limit(*value)?; Ok(Applied::Applied) };
    LfAlign {
        on: bool,
        } ["lf_align", lf_align] => |s| { s.lf_align = Self::lf_align(*on)?; Ok(Applied::Applied) };
    ModeDecay {
        on: bool,
        } ["mode_decay", mode_decay] => |s| { s.mode_decay = Self::mode_decay(*on)?; Ok(Applied::Applied) };
    HfPhase {
        on: bool,
        } ["hf_phase", hf_phase] => |s| { s.hf_phase = Self::hf_phase(*on)?; Ok(Applied::Applied) };
    DipLimit {
        on: bool,
        } ["dip_limit", dip_limit] => |s| { s.dip_limit = Self::dip_limit(*on)?; Ok(Applied::Applied) };
    MainDelayOff {
        on: bool,
        } ["main_delay_off", main_delay_off] => |s| { s.main_delay_off = Self::main_delay_off(*on)?; Ok(Applied::Applied) };
    RcHi {
        hz: Option<f64>,
        } ["rc_hi", rc_hi] => |s| { s.rc_hi = Self::rc_hi(*hz)?; Ok(Applied::Applied) };
    RcHiBasis {
        basis: RcHiBasis,
        } ["rc_hi_basis", rc_hi_basis] => |s| { s.rc_hi_basis = Self::rc_hi_basis(*basis)?; Ok(Applied::Applied) };
    RcHiTransition {
        factor: u8,
        } ["rc_hi_transition", rc_hi_transition] => |s| { s.rc_hi_transition = Self::rc_hi_transition(*factor)?; Ok(Applied::Applied) };
    /// Replaces the whole list of extra correction bands (ADR 0024); an
    /// empty list removes them. Rejected, not clamped, when a band breaks
    /// `CALIBRATION_LIMITS.rc_band` or the list is longer than `rc_bands_max`.
    RcBands {
        bands: Vec<RcBand>,
        }  => |s| { let _ = s; Ok(Applied::Structured) };
    RoomVolume {
        m3: f64,
        } ["room_volume", room_volume_m3] => |s| { s.room_volume_m3 = Self::room_volume_m3(Some(*m3))?; Ok(Applied::Applied) };
    RoomDims {
        dims: [f64; 3],
        }  => |s| { let _ = s; Ok(Applied::Structured) };
    BoostMax {
        db: f64,
        } ["boost_max", boost_max_db] => |s| { s.boost_max_db = Self::boost_max_db(*db)?; Ok(Applied::Applied) };
    /// Sets the crossover of one speaker group. `group` is `ConfigGroup::key`, not
    /// its `id`. A group the project does not have, the sub group, and any group of
    /// a project without subwoofers are ignored: the answer carries the unchanged
    /// settings.
    Xo {
        group: String,
        hz: f64,
        } ["xo", xo] => |s| { let _ = s; Ok(Applied::Structured) };
    XoRecInclude {
        on: bool,
        } ["xo_rec_include", xo_rec_include] => |s| { s.xo_rec_include = Self::xo_rec_include(*on)?; Ok(Applied::Applied) };
    XoPeq {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        on: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        lo: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        hi: Option<f64>,
        }  => |s| { if let Some(v) = on { s.xo_peq_on = *v; }
            if let Some(v) = lo { s.xo_peq_lo = Self::xo_peq_lo(*v)?; }
            if let Some(v) = hi { s.xo_peq_hi = Self::xo_peq_hi(*v)?; } Ok(Applied::Applied) };
    Infra {
        role: Option<String>,
        hz: f64,
        #[serde(rename = "type")]
        typ: BandType,
        subs: Vec<String>,
        }  => |s| { let _ = s; Ok(Applied::Structured) };
    InfraBoost {
        db: f64,
        } ["infra_boost", infra_boost_max_db] => |s| { s.infra_boost_max_db = Self::infra_boost_max_db(*db)?; Ok(Applied::Applied) };
    SubMode {
        role: String,
        mode: SubModeChoice,
        }  => |s| { let _ = s; Ok(Applied::Structured) };
    SubLayout {
        bundle: String,
        layout: SubLayout,
        }  => |s| { let _ = s; Ok(Applied::Structured) };
    RearTrim {
        bundle: String,
        ms: f64,
        } ["rear_trim", rear_trim_ms] => |s| { let _ = s; Ok(Applied::Structured) };
    Sub {
        role: String,
        patch: SubPatch,
        }  => |s| { let _ = s; Ok(Applied::Structured) };
    SubBandType {
        role: String,
        band: SubBand,
        #[serde(rename = "type")]
        typ: BandTypeChoice,
        }  => |s| { let _ = s; Ok(Applied::Structured) };
    MainDelay {
        ms: f64,
        } ["main_delay", sub_main_delay_ms] => |s| { s.sub_main_delay_ms = Self::sub_main_delay_ms(*ms)?; Ok(Applied::Applied) };
    MimoOn {
        on: bool,
        } ["mimo_on", mimo_on] => |s| { s.mimo_on = Self::mimo_on(*on)?; Ok(Applied::Applied) };
    Fsiso {
        hz: f64,
        } ["fsiso", fsiso] => |s| { s.fsiso = Self::fsiso(*hz)?; Ok(Applied::Applied) };
    MimoLow {
        hz: Option<f64>,
        } ["mimo_low", mimo_low] => |s| { s.mimo_low = Self::mimo_low(*hz)?; Ok(Applied::Applied) };
    MimoMax {
        count: f64,
        } ["mimo_max", mimo_max_supports] => |s| { s.mimo_max_supports = Self::mimo_max_supports(clamp_value(*count, CALIBRATION_LIMITS.mimo_max, "mimo_max_supports")?.round_ties_even() as i64)?; Ok(Applied::Applied) };
    MimoFir {
        on: bool,
        } ["mimo_fir", mimo_fir] => |s| { s.mimo_fir = Self::mimo_fir(*on)?; Ok(Applied::Applied) };
    MimoEarly {
        ms: f64,
        } ["mimo_early", mimo_early_ms] => |s| { s.mimo_early_ms = Self::mimo_early_ms(*ms)?; Ok(Applied::Applied) };
    MimoSeatGuard {
        on: bool,
        } ["mimo_seat_guard", mimo_seat_guard] => |s| { s.mimo_seat_guard = Self::mimo_seat_guard(*on)?; Ok(Applied::Applied) };
    /// Experimental closed-form derivatives (D43, D44); an absent part keeps its value.
    AnalyticDerivatives {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        peq: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        mimo_iir: Option<bool>,
        }  => |s| { if let Some(v) = peq { s.peq_analytic_derivatives = *v; }
            if let Some(v) = mimo_iir { s.mimo_iir_analytic_derivatives = *v; } Ok(Applied::Applied) };
    }
    project_order { "mode", "rc_lo", "rc_hi", "room_volume_m3", "room_dims_m", "mimo_on", "fsiso", "mimo_low", "mimo_max_supports", "mimo_fir", "xo", "xo_rec", "ultra_ms", "subs_manual", "sub_main_delay_ms", "bundle_layouts", "infra_boost_max_db", "xo_peq_on", "boost_max_db", "xo_peq_lo", "xo_peq_hi", "rc_bands", "low_limit", "lf_align", "mode_decay", "hf_phase", "dip_limit", "main_delay_off", "rc_hi_basis", "rc_hi_transition", "sample_rate_policy", "peq_analytic_derivatives", "mimo_iir_analytic_derivatives", "mimo_seat_guard", "mimo_early_ms", "xo_rec_key", "xo_rec_include" }
    engine_key {
        mode => mode;
        low_limit => low_edge;
        rc_hi => optional_number;
        room_volume_m3 => optional_number;
        xo => sorted_f64_map;
        ultra_ms => ultra;
        manual_key => manual;
        infra_boost_max_db => scalar_separated;
        xo_peq_on => boolean;
        xo_peq_lo => scalar_separated;
        xo_peq_hi => scalar_separated;
        boost_max_db => scalar_separated;
        rc_hi_basis => basis;
        rc_hi_transition => transition;
        rc_bands => rc_bands;
        sample_rate_policy => sample_rate_policy;
        low_limit => guard;
        lf_align => scalar;
        mode_decay => scalar;
        hf_phase => scalar;
        dip_limit => scalar;
        peq_analytic_derivatives => scalar;
        main_delay_off => scalar;
    }
}

/// Settings that no longer exist, each with the one that took its place. The
/// service refuses a request that still sends one. Every setting that is removed
/// gets an entry; project files have their own migration. ADR 0064 replaced
/// these three.
pub const RETIRED_SETTINGS: [(&str, &str); 3] = [
    ("rc_lo", "low_limit"),
    ("low_protect", "low_limit"),
    ("input_hp_hz", "low_limit"),
];
/// The `kind`s of [`SettingEdit`] that went with [`RETIRED_SETTINGS`], each with
/// the one that took its place.
pub const RETIRED_EDITS: [(&str, &str); 3] = [
    ("rc_lo", "low_limit"),
    ("low_protect", "low_limit"),
    ("input_hp", "low_limit"),
];

/// Whether an edit belongs to the scalar declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Applied,
    Structured,
}
/// A rejected setting and its screen message parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsRefusal {
    pub field: String,
    pub reason: &'static str,
    pub min: f64,
    pub max: f64,
}
impl SettingsRefusal {
    fn new(field: impl Into<String>, reason: &'static str, bounds: (f64, f64)) -> Self {
        Self {
            field: field.into(),
            reason,
            min: bounds.0,
            max: bounds.1,
        }
    }
}
impl From<SettingsRefusal> for crate::ipc::IpcError {
    fn from(value: SettingsRefusal) -> Self {
        let detail = match value.reason {
            "low_limit_range" => "RC lower limit is outside its range",
            "rc_hi_range" => "RC upper limit is outside its range",
            "mimo_early_range" => "MIMO early interval is outside its range",
            "rc_hi_transition" => "RC transition factor must be 1, 2 or 4",
            _ => "calibration setting is outside its range",
        };
        let mut error = Self::new(crate::ipc::ErrorCode::InvalidRequest, detail)
            .with_param("field", value.field);
        // Preserve the existing transition rejection envelope.
        if value.reason != "rc_hi_transition" {
            error = error
                .with_param("reason", value.reason)
                .with_param("min", value.min.to_string())
                .with_param("max", value.max.to_string());
        }
        error
    }
}
fn refuse_value(
    value: f64,
    bounds: (f64, f64),
    field: &str,
    reason: &'static str,
) -> Result<f64, SettingsRefusal> {
    if value.is_finite() && (bounds.0..=bounds.1).contains(&value) {
        Ok(value)
    } else {
        Err(SettingsRefusal::new(field, reason, bounds))
    }
}
fn clamp_value(value: f64, bounds: (f64, f64), field: &str) -> Result<f64, SettingsRefusal> {
    if value.is_nan() {
        Err(SettingsRefusal::new(field, "not_finite", bounds))
    } else {
        Ok(value.clamp(bounds.0, bounds.1))
    }
}
impl CalibrationSettings {
    fn check_structured(&mut self, active: impl Fn(&str) -> bool) -> Result<(), SettingsRefusal> {
        if self
            .rc_hi
            .is_some_and(|hi| self.low_limit.rc_start_hz() >= hi)
        {
            return Err(SettingsRefusal::new(
                "low_limit",
                "low_limit_above_hi",
                CALIBRATION_LIMITS.low_limit,
            ));
        }
        if self.rc_bands.len() > CALIBRATION_LIMITS.rc_bands_max.1 as usize {
            return Err(SettingsRefusal::new(
                "rc_bands",
                "rc_band_count",
                CALIBRATION_LIMITS.rc_bands_max,
            ));
        }
        for band in &self.rc_bands {
            if !rc_band_is_valid(band) {
                return Err(SettingsRefusal::new(
                    "rc_bands",
                    "rc_band_range",
                    CALIBRATION_LIMITS.rc_band,
                ));
            }
        }
        self.rc_bands = valid_rc_bands(&self.rc_bands);
        for (role, sub) in &self.subs_manual {
            if !active(role) {
                continue;
            }
            for (name, bounds, finite) in [
                (
                    "gain_db",
                    crate::rules::SUB_LIMITS.gain,
                    sub.gain_db.is_finite(),
                ),
                (
                    "delay_ms",
                    crate::rules::SUB_LIMITS.delay,
                    sub.delay_ms.is_finite(),
                ),
                (
                    "allpass",
                    crate::rules::SUB_LIMITS.ap_hz,
                    sub.allpass
                        .iter()
                        .all(|(hz, q)| hz.is_finite() && q.is_finite()),
                ),
                (
                    "peq",
                    crate::rules::SUB_LIMITS.peq_gain,
                    sub.peq
                        .iter()
                        .all(|(hz, q, db)| hz.is_finite() && q.is_finite() && db.is_finite()),
                ),
            ] {
                if !finite {
                    return Err(SettingsRefusal::new(
                        format!("subs_manual.{role}.{name}"),
                        "not_finite",
                        bounds,
                    ));
                }
            }
            for (name, hz) in [("hp_hz", sub.hp_hz), ("lp_hz", sub.lp_hz)] {
                if hz != 0.0 {
                    refuse_value(
                        hz,
                        crate::rules::SUB_LIMITS.filter_hz,
                        &format!("subs_manual.{role}.{name}"),
                        "sub_filter_range",
                    )?;
                }
            }
            if sub.hp_hz != 0.0 && sub.lp_hz != 0.0 && sub.hp_hz >= sub.lp_hz {
                return Err(SettingsRefusal::new(
                    format!("subs_manual.{role}.hp_hz"),
                    "sub_filter_order",
                    crate::rules::SUB_LIMITS.filter_hz,
                ));
            }
        }
        for (bundle, layout) in &self.bundle_layouts {
            if !layout.rear_trim_ms.is_finite() {
                return Err(SettingsRefusal::new(
                    format!("bundle_layouts.{bundle}.rear_trim_ms"),
                    "not_finite",
                    CALIBRATION_LIMITS.rear_trim,
                ));
            }
        }
        for (_, hz) in &mut self.xo {
            *hz = clamp_value(*hz, CALIBRATION_LIMITS.xo, "xo")?.round_ties_even();
        }
        Ok(())
    }
}

impl CalibrationSettings {
    /// Safe calibration defaults stored in newly created projects (ADR 0062).
    /// Existing `.secs` files and [`Default`] stay on the upstream defaults
    /// (`dip_limit = false`, `mimo_max_supports = 0`).
    pub fn new_project() -> Self {
        Self {
            dip_limit: crate::rules::NEW_PROJECT_DIP_LIMIT,
            mimo_max_supports: crate::rules::NEW_PROJECT_MIMO_MAX_SUPPORTS,
            ..Self::default()
        }
    }

    /// What a project file without `xo_rec_include` says about it: on, unless
    /// the crossovers differ from the last recommendation (ADR 0028).
    pub fn infers_xo_rec_include(&self) -> bool {
        self.xo.is_empty() || xo_maps_equal(&self.xo, &self.xo_rec)
    }

    /// Turns `xo_rec_include` off when these settings bring crossovers of their
    /// own in place of the `stored` ones, as editing a crossover does. A request
    /// that leaves the switch out reads as on, and the next recommendation
    /// would replace what the caller sent.
    pub fn keep_sent_xo(&mut self, stored: &Self) {
        if !xo_maps_equal(&self.xo, &stored.xo) && !self.infers_xo_rec_include() {
            self.xo_rec_include = false;
        }
    }

    /// Korean user-visible name of the selected calibration mode.
    pub fn label(&self) -> String {
        mode_label(self.mode, Some(self.ultra_ms))
    }

    /// Stable fingerprint of the sub settings which affect the correction engine.
    pub fn manual_key(&self) -> String {
        let mut entries: Vec<_> = self.subs_manual.iter().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = String::new();
        for (role, entry) in entries {
            let filters = filter_key(entry);
            if entry.mode == "auto" {
                if entry.hp_hz != 0.0 || entry.lp_hz != 0.0 || !entry.peq.is_empty() {
                    write!(&mut out, "{role}:auto:{filters};").unwrap();
                }
                continue;
            }
            let layout = if entry.mode == "bundle" {
                self.bundle_layouts
                    .iter()
                    .find(|(name, _)| name == &entry.bundle)
                    .map_or("values", |(_, layout)| layout.kind.as_str())
            } else {
                "values"
            };
            if layout != "values" {
                let row = if layout == "dba" {
                    entry.dba_row.as_str()
                } else {
                    ""
                };
                let trim = if layout == "dba" {
                    self.bundle_layouts
                        .iter()
                        .find(|(name, _)| name == &entry.bundle)
                        .map_or(0.0, |(_, value)| value.rear_trim_ms)
                } else {
                    0.0
                };
                write!(
                    &mut out,
                    "{role}:bundle:{}:{layout}:{row}:{}:{filters};",
                    entry.bundle,
                    number(trim)
                )
                .unwrap();
            } else {
                let bundle = if entry.mode == "bundle" {
                    entry.bundle.as_str()
                } else {
                    ""
                };
                write!(
                    &mut out,
                    "{role}:{}:{bundle}:{}:{}:{}:",
                    entry.mode,
                    number(entry.gain_db),
                    number(entry.delay_ms),
                    entry.polarity
                )
                .unwrap();
                for &(frequency, q) in &entry.allpass {
                    write!(&mut out, "{},{};", number(frequency), number(q)).unwrap();
                }
                write!(&mut out, ":{filters};").unwrap();
            }
        }
        let fixed = self.subs_manual.iter().any(|(_, e)| e.mode == "fixed");
        if fixed {
            write!(&mut out, "|{}", self.scalar_engine_key("sub_main_delay_ms")).unwrap();
        } else {
            out.push_str("|-");
        }
        out
    }

    /// Stable fingerprint of settings used only by MIMO.
    pub fn mimo_key(&self) -> String {
        let mut excluded: Vec<_> = self
            .subs_manual
            .iter()
            .filter(|(_, entry)| !entry.mimo_support)
            .map(|(role, _)| role.as_str())
            .collect();
        excluded.sort_unstable();
        let mut out = format!("{}|", self.scalar_engine_key("fsiso"));
        optional_number(&mut out, self.mimo_low);
        write!(
            &mut out,
            "|{}|{}|{}",
            excluded.join(","),
            self.mimo_max_supports,
            self.mimo_fir
        )
        .unwrap();
        if self.mimo_iir_analytic_derivatives {
            out.push_str("|mimo_iir_analytic_derivatives");
        }
        if self.mimo_seat_guard {
            out.push_str("|seat_guard");
        }
        if self.mimo_early_ms != default_mimo_early_ms() {
            write!(&mut out, "|early={}", number(self.mimo_early_ms)).unwrap();
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ModeParams {
    pub taps: usize,
    pub lift_ms: f64,
    pub peq_bands: Option<usize>,
    pub phase_frac: f64,
    pub max_latency_ms: f64,
}

/// Stable ASCII correction-mode tag used by export names and metadata.
pub fn mode_tag(mode: Mode) -> &'static str {
    match mode {
        Mode::Zero => "zero",
        Mode::Mixed => "mixed",
        Mode::Linear => "linear",
        Mode::Ultra => "ultra",
    }
}

/// Korean user-visible mode name, including the clamped ultra latency when supplied.
pub fn mode_label(mode: Mode, ultra_ms: Option<f64>) -> String {
    let name = match mode {
        Mode::Zero => "최소 지연 모드",
        Mode::Mixed => "저지연 모드",
        Mode::Linear => "표준 모드",
        Mode::Ultra => "초고지연 모드",
    };
    if mode == Mode::Ultra
        && let Some(ms) = ultra_ms
    {
        let (lo, hi) = ULTRA_MS;
        format!("{name} {} ms", python_g(ms.clamp(lo, hi)))
    } else {
        name.into()
    }
}

fn python_g(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let mut exponent = value.abs().log10().floor() as i32;
    let places = 5 - exponent;
    let scale = 10_f64.powi(places);
    let rounded = if places >= 0 {
        (value * scale).round_ties_even() / scale
    } else {
        (value / scale.recip()).round_ties_even() * scale.recip()
    };
    if rounded != 0.0 {
        exponent = rounded.abs().log10().floor() as i32;
    }
    if !(-4..6).contains(&exponent) {
        let mut text = format!("{rounded:.5e}");
        let e = text.find('e').expect("scientific format");
        while text[..e].ends_with('0') {
            text.remove(e - 1);
        }
        if text[..text.find('e').unwrap()].ends_with('.') {
            text.remove(text.find('e').unwrap() - 1);
        }
        let e = text.find('e').unwrap();
        let power = text[e + 1..].parse::<i32>().expect("scientific exponent");
        format!(
            "{}e{}{:02}",
            &text[..e],
            if power >= 0 { '+' } else { '-' },
            power.abs()
        )
    } else {
        let places = (5 - exponent).max(0) as usize;
        let mut text = format!("{rounded:.places$}");
        while text.contains('.') && text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
        text
    }
}

pub fn mode_params(mode: Mode, ultra_ms: f64) -> ModeParams {
    match mode {
        Mode::Zero => ModeParams {
            taps: 0,
            lift_ms: 0.0,
            peq_bands: Some(32),
            phase_frac: 6.0,
            max_latency_ms: 0.0,
        },
        Mode::Mixed => ModeParams {
            taps: 2048,
            lift_ms: 8.0,
            peq_bands: None,
            phase_frac: 6.0,
            max_latency_ms: 10.0,
        },
        Mode::Linear => ModeParams {
            taps: 2048,
            lift_ms: 28.0,
            peq_bands: None,
            phase_frac: 24.0,
            max_latency_ms: 30.0,
        },
        Mode::Ultra => {
            let ms = ultra_ms.clamp(ULTRA_MS.0, ULTRA_MS.1);
            let lift_ms = ms - 2.0;
            let mut taps = 2048;
            while taps < 16384 && 0.7 * taps as f64 / 48_000.0 * 1000.0 < lift_ms {
                taps *= 2;
            }
            ModeParams {
                taps,
                lift_ms,
                peq_bands: None,
                phase_frac: 24.0,
                max_latency_ms: ms,
            }
        }
    }
}

fn number(value: f64) -> String {
    if value == 0.0 {
        "0".into()
    } else {
        format!("{:016x}", value.to_bits())
    }
}

fn optional_number(out: &mut String, value: Option<f64>) {
    if let Some(value) = value {
        out.push_str(&number(value));
    } else {
        out.push('-');
    }
}

fn sorted_f64_map(out: &mut String, values: &[(String, f64)]) {
    let mut values: Vec<_> = values.iter().collect();
    values.sort_by(|a, b| a.0.cmp(&b.0));
    for (key, value) in values {
        write!(out, "{key}={};", number(*value)).unwrap();
    }
}

fn filter_key(entry: &SubEntry) -> String {
    let mut out = format!(
        "{}:{}:{}:{}:",
        number(entry.hp_hz),
        if entry.hp_hz != 0.0 {
            &entry.hp_type
        } else {
            ""
        },
        number(entry.lp_hz),
        if entry.lp_hz != 0.0 {
            &entry.lp_type
        } else {
            ""
        }
    );
    for &(frequency, q, gain) in &entry.peq {
        write!(
            &mut out,
            "{},{},{};",
            number(frequency),
            number(q),
            number(gain)
        )
        .unwrap();
    }
    out
}

macro_rules! ordered_map {
    ($module:ident, $value:ty) => {
        mod $module {
            use serde::{Deserialize, Deserializer, Serializer};
            use std::collections::BTreeMap;

            pub fn serialize<S>(
                values: &Vec<(String, $value)>,
                serializer: S,
            ) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                use serde::ser::SerializeMap as _;
                let mut map = serializer.serialize_map(Some(values.len()))?;
                for (key, value) in values {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }

            pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<(String, $value)>, D::Error>
            where
                D: Deserializer<'de>,
            {
                // Deserialization is for IPC values. `.secs` parsing uses PyJson
                // directly to retain insertion order.
                Ok(BTreeMap::<String, $value>::deserialize(deserializer)?
                    .into_iter()
                    .collect())
            }
        }
    };
}

ordered_map!(ordered_f64_map, f64);
ordered_map!(ordered_sub_map, super::SubEntry);
ordered_map!(ordered_layout_map, super::BundleLayoutEntry);

#[cfg(test)]
mod tests {
    use super::*;

    fn band(lo_hz: f64, hi_hz: f64) -> RcBand {
        RcBand { lo_hz, hi_hz }
    }

    #[test]
    fn scalar_constructor_uses_declared_kind_and_payload() {
        assert_eq!(
            SettingEdit::scalar("dip_limit", ScalarValue::Bool(true)),
            Some(SettingEdit::DipLimit { on: true })
        );
        assert_eq!(
            SettingEdit::scalar("mimo_early", ScalarValue::Number(20.0)),
            Some(SettingEdit::MimoEarly { ms: 20.0 })
        );
        assert_eq!(
            SettingEdit::scalar("rc_hi_transition", ScalarValue::Number(2.0)),
            Some(SettingEdit::RcHiTransition { factor: 2 })
        );
        assert_eq!(
            SettingEdit::scalar("mode", ScalarValue::Text("linear".into())),
            Some(SettingEdit::Mode { mode: Mode::Linear })
        );
        assert_eq!(
            SettingEdit::scalar("dip_limit", ScalarValue::Number(1.0)),
            None
        );
        assert_eq!(
            SettingEdit::scalar("unknown", ScalarValue::Bool(true)),
            None
        );
        assert_eq!(SettingEdit::scalar("xo", ScalarValue::Number(80.0)), None);
        assert_eq!(
            SettingEdit::scalar("rc_hi_transition", ScalarValue::Number(2.5)),
            None
        );
        assert_eq!(
            SettingEdit::scalar("rc_hi_transition", ScalarValue::Number(f64::NAN)),
            None
        );
    }

    #[test]
    fn scalar_settings_table_round_trips_defaults_and_keeps_engine_keys() {
        use crate::settings_edit::SettingEdit;
        let defaults = CalibrationSettings::default();
        let json = serde_json::to_value(&defaults).unwrap();
        let round: CalibrationSettings = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(defaults, round);
        let limits = serde_json::to_value(CALIBRATION_LIMITS).unwrap();
        for row in crate::rules::SCALAR_EDITS {
            if row.kind == "rear_trim" {
                continue;
            }
            assert!(
                json.get(row.field).is_some() || row.field == "xo_rec_include",
                "{}",
                row.field
            );
            if row.limit != "-" {
                assert!(limits.get(row.limit).is_some(), "{}", row.limit);
            }
            let mut edit = serde_json::to_value(SettingEdit::DipLimit { on: true }).unwrap();
            edit["kind"] = row.kind.into();
            let error = serde_json::from_value::<SettingEdit>(edit).err();
            assert!(
                !error.is_some_and(|e| e.to_string().contains("unknown variant")),
                "{}",
                row.kind
            );
        }
        assert!(
            crate::rules::SCALAR_EDITS
                .iter()
                .any(|r| r.kind == "dip_limit")
        );
        assert_eq!(
            defaults.engine_key(),
            "Mixed|4034000000000000|-|-||-||-|4038000000000000|true|0|0|4024000000000000"
        );
    }
    #[test]
    fn apply_scalar_clamps_and_refuses_by_policy() {
        use crate::settings_edit::SettingEdit;
        let mut settings = CalibrationSettings::default();
        assert_eq!(
            settings.apply_scalar(&SettingEdit::BoostMax { db: 1e9 }),
            Ok(Applied::Applied)
        );
        assert_eq!(settings.boost_max_db, 10.0);
        assert_eq!(
            settings.apply_scalar(&SettingEdit::LowLimit {
                value: LowLimit::Manual { hz: 5.0 }
            }),
            Err(SettingsRefusal {
                field: "low_limit".into(),
                reason: "low_limit_range",
                min: 20.0,
                max: 200.0,
            })
        );
        settings
            .apply_scalar(&SettingEdit::DipLimit { on: true })
            .unwrap();
        assert!(settings.dip_limit);
    }
    #[test]
    fn checked_refuses_manual_sub_values_that_are_not_finite() {
        let refused = |sub: SubEntry| {
            let settings = CalibrationSettings {
                subs_manual: vec![("SW1".into(), sub)],
                ..Default::default()
            };
            settings.checked().unwrap_err()
        };
        let delay = refused(SubEntry {
            delay_ms: f64::NAN,
            ..Default::default()
        });
        assert_eq!(
            (delay.field.as_str(), delay.reason),
            ("subs_manual.SW1.delay_ms", "not_finite")
        );
        refused(SubEntry {
            gain_db: f64::INFINITY,
            ..Default::default()
        });
        refused(SubEntry {
            allpass: vec![(50.0, f64::NAN)],
            ..Default::default()
        });
        refused(SubEntry {
            peq: vec![(50.0, 1.0, f64::NAN)],
            ..Default::default()
        });
    }

    #[test]
    fn checked_refuses_bundle_layout_rear_trim_that_is_not_finite() {
        for trim in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let settings = CalibrationSettings {
                bundle_layouts: vec![(
                    "A".into(),
                    BundleLayoutEntry {
                        kind: "dba".into(),
                        rear_trim_ms: trim,
                    },
                )],
                ..Default::default()
            };
            let error = settings.checked().unwrap_err();
            assert_eq!(
                (error.field.as_str(), error.reason),
                ("bundle_layouts.A.rear_trim_ms", "not_finite")
            );
        }
    }

    #[test]
    fn checked_applies_every_policy_to_a_whole_value() {
        let mut settings = CalibrationSettings {
            boost_max_db: 1e9,
            ultra_ms: 1.0,
            low_limit: LowLimit::Manual { hz: 5.0 },
            ..Default::default()
        };
        assert_eq!(settings.clone().checked().unwrap_err().field, "low_limit");
        settings.low_limit = LowLimit::Off;
        let checked = settings.checked().unwrap();
        assert_eq!(checked.boost_max_db, 10.0);
        assert_eq!(checked.ultra_ms, 30.0);
    }
    #[test]
    fn limits_table_has_the_two_new_entries() {
        assert_eq!(CALIBRATION_LIMITS.peq_bands, (0.0, 64.0));
        assert_eq!(crate::rules::SUB_LIMITS.filter_hz, (10.0, 300.0));
    }

    #[test]
    fn valid_rc_bands_drop_broken_bands_sort_and_keep_four() {
        let kept = valid_rc_bands(&[
            band(15_000.0, 20_000.0),
            band(10.0, 30.0),
            band(f64::NAN, 100.0),
            band(500.0, 400.0),
            band(300.0, 300.0),
            band(19_000.0, 21_000.0),
            band(1_000.0, 2_000.0),
            band(30.0, 60.0),
            band(5_000.0, 6_000.0),
            band(100.0, 200.0),
        ]);
        assert_eq!(
            kept,
            [
                band(30.0, 60.0),
                band(100.0, 200.0),
                band(1_000.0, 2_000.0),
                band(5_000.0, 6_000.0)
            ]
        );
        assert!(valid_rc_bands(&[]).is_empty());
    }

    #[test]
    fn engine_key_reads_every_exported_field() {
        type Change = (
            &'static str,
            fn(&mut CalibrationSettings),
            fn(&mut CalibrationSettings),
        );
        fn unchanged(_: &mut CalibrationSettings) {}
        fn ultra_mode(settings: &mut CalibrationSettings) {
            settings.mode = Mode::Ultra;
        }

        let changes: &[Change] = &[
            ("mode", unchanged, |s| s.mode = Mode::Zero),
            ("low_limit", unchanged, |s| {
                s.low_limit = LowLimit::Manual { hz: 21.0 }
            }),
            ("rc_hi", unchanged, |s| s.rc_hi = Some(100.0)),
            ("room_volume_m3", unchanged, |s| {
                s.room_volume_m3 = Some(50.0)
            }),
            ("xo", unchanged, |s| s.xo = vec![("프론트".into(), 80.0)]),
            ("ultra_ms", ultra_mode, |s| s.ultra_ms = 100.0),
            ("infra_boost_max_db", unchanged, |s| {
                s.infra_boost_max_db = 23.0
            }),
            ("xo_peq_on", unchanged, |s| s.xo_peq_on = false),
            ("xo_peq_lo", unchanged, |s| s.xo_peq_lo = 1.0),
            ("xo_peq_hi", unchanged, |s| s.xo_peq_hi = 2.0),
            ("boost_max_db", unchanged, |s| s.boost_max_db = 9.0),
            ("rc_hi_basis", unchanged, |s| {
                s.rc_hi_basis = RcHiBasis::Lenient
            }),
            ("rc_hi_transition", unchanged, |s| s.rc_hi_transition = 2),
            ("rc_bands", unchanged, |s| {
                s.rc_bands = vec![band(100.0, 200.0)]
            }),
            ("sample_rate_policy", unchanged, |s| {
                s.sample_rate_policy = SampleRatePolicy::Resample
            }),
            ("lf_align", unchanged, |s| s.lf_align = true),
            ("mode_decay", unchanged, |s| s.mode_decay = true),
            ("hf_phase", unchanged, |s| s.hf_phase = true),
            ("dip_limit", unchanged, |s| s.dip_limit = true),
            ("peq_analytic_derivatives", unchanged, |s| {
                s.peq_analytic_derivatives = true
            }),
            ("main_delay_off", unchanged, |s| s.main_delay_off = true),
        ];

        for &field in crate::rules::ENGINE_KEY_FIELDS {
            let &(_, prepare, mutate) = changes
                .iter()
                .find(|(name, ..)| *name == field)
                .unwrap_or_else(|| panic!("missing engine-key mutation for {field}"));
            let mut before = CalibrationSettings::default();
            prepare(&mut before);
            let mut after = before.clone();
            mutate(&mut after);
            assert_ne!(before, after, "mutation did not change {field}");
            assert_ne!(
                before.engine_key(),
                after.engine_key(),
                "engine_key did not read {field}"
            );
        }
        let mutation_names = changes
            .iter()
            .map(|(name, ..)| *name)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            mutation_names,
            crate::rules::ENGINE_KEY_FIELDS.iter().copied().collect()
        );

        let settings = serde_json::to_value(CalibrationSettings::default()).unwrap();
        let fields = settings
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        let keyed = crate::rules::ENGINE_KEY_FIELDS
            .iter()
            .chain(crate::rules::MANUAL_KEY_FIELDS)
            .chain(crate::rules::MIMO_KEY_FIELDS)
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        let excluded = ["room_dims_m", "mimo_on", "xo_rec"]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        assert!(keyed.is_disjoint(&excluded));
        assert_eq!(fields, keyed.union(&excluded).copied().collect());
    }

    /// A field listed for a key but not read by it would leave results current
    /// after it changes (audit #266 TD-328): `mimo_key` and `manual_key` are
    /// written by hand, so each listed field is changed and must show.
    #[test]
    fn mimo_and_manual_keys_read_every_exported_field() {
        type Change = (
            &'static str,
            fn(&mut CalibrationSettings),
            fn(&mut CalibrationSettings),
        );
        fn unchanged(_: &mut CalibrationSettings) {}
        /// One sub in the mode the key reads the field in.
        fn sub(settings: &mut CalibrationSettings, mode: &str) {
            let entry = SubEntry {
                mode: mode.into(),
                ..SubEntry::default()
            };
            settings.subs_manual = vec![("SW1".into(), entry)];
        }
        fn fixed(settings: &mut CalibrationSettings) {
            sub(settings, "fixed");
        }
        fn rear_bundle(settings: &mut CalibrationSettings) {
            sub(settings, "bundle");
            settings.subs_manual[0].1.dba_row = "rear".into();
        }
        let mimo: &[Change] = &[
            ("fsiso", unchanged, |s| s.fsiso = 100.0),
            ("mimo_low", unchanged, |s| s.mimo_low = Some(25.0)),
            ("subs_manual", fixed, |s| {
                s.subs_manual[0].1.mimo_support = false
            }),
            ("mimo_max_supports", unchanged, |s| s.mimo_max_supports = 3),
            ("mimo_fir", unchanged, |s| s.mimo_fir = false),
            ("mimo_iir_analytic_derivatives", unchanged, |s| {
                s.mimo_iir_analytic_derivatives = true
            }),
            ("mimo_seat_guard", unchanged, |s| s.mimo_seat_guard = true),
            ("mimo_early_ms", unchanged, |s| s.mimo_early_ms = 30.0),
        ];
        let manual: &[Change] = &[
            ("subs_manual", fixed, |s| s.subs_manual[0].1.gain_db = -3.0),
            ("bundle_layouts", rear_bundle, |s| {
                let layout = BundleLayoutEntry {
                    kind: "dba".into(),
                    rear_trim_ms: 1.0,
                };
                s.bundle_layouts = vec![(s.subs_manual[0].1.bundle.clone(), layout)];
            }),
            ("sub_main_delay_ms", fixed, |s| s.sub_main_delay_ms = 2.0),
        ];
        let read =
            |fields: &[&str], changes: &[Change], key: fn(&CalibrationSettings) -> String| {
                let names: Vec<_> = changes.iter().map(|(name, ..)| *name).collect();
                assert_eq!(names, fields, "one change per listed field, in its order");
                for (field, prepare, mutate) in changes {
                    let mut before = CalibrationSettings::default();
                    prepare(&mut before);
                    let mut after = before.clone();
                    mutate(&mut after);
                    assert_ne!(key(&before), key(&after), "the key did not read {field}");
                }
            };
        read(
            crate::rules::MIMO_KEY_FIELDS,
            mimo,
            CalibrationSettings::mimo_key,
        );
        read(
            crate::rules::MANUAL_KEY_FIELDS,
            manual,
            CalibrationSettings::manual_key,
        );
    }

    #[test]
    fn retired_settings_are_gone_and_their_replacements_are_not_td276() {
        let settings = serde_json::to_value(CalibrationSettings::default()).unwrap();
        for (retired, replacement) in RETIRED_SETTINGS {
            assert!(settings.get(retired).is_none(), "{retired} is a setting");
            assert!(settings.get(replacement).is_some(), "{replacement} is not");
        }
        let is_edit = |kind| SCALAR_EDITS.iter().any(|rule| rule.kind == kind);
        for (retired, replacement) in RETIRED_EDITS {
            assert!(!is_edit(retired), "{retired} is an edit");
            assert!(is_edit(replacement), "{replacement} is not");
        }
    }

    #[test]
    fn engine_key_lists_extra_bands_sorted_and_only_when_present() {
        let baseline = CalibrationSettings::default();
        assert!(!baseline.engine_key().contains("rc_bands"));
        let forward = CalibrationSettings {
            rc_bands: vec![band(100.0, 200.0), band(15_000.0, 20_000.0)],
            ..baseline.clone()
        };
        let backward = CalibrationSettings {
            rc_bands: vec![band(15_000.0, 20_000.0), band(100.0, 200.0)],
            ..baseline
        };
        assert_eq!(forward.engine_key(), backward.engine_key());
        let expected = format!(
            "|rc_bands={}-{},{}-{}",
            number(100.0),
            number(200.0),
            number(15_000.0),
            number(20_000.0)
        );
        assert!(forward.engine_key().ends_with(&expected));
    }

    #[test]
    fn rc_upper_defaults_and_each_setting_change_engine_key() {
        let baseline = CalibrationSettings::default();
        let mut json = serde_json::to_value(&baseline).unwrap();
        json.as_object_mut().unwrap().remove("rc_hi_basis");
        json.as_object_mut().unwrap().remove("rc_hi_transition");
        let legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert_eq!(legacy, baseline);
        for basis in [RcHiBasis::Lenient, RcHiBasis::Agreement] {
            let settings = CalibrationSettings {
                rc_hi_basis: basis,
                ..baseline.clone()
            };
            assert_ne!(settings.engine_key(), baseline.engine_key());
            assert_eq!(settings.mimo_key(), baseline.mimo_key());
            assert_eq!(
                serde_json::to_value(&settings).unwrap()["rc_hi_basis"],
                basis.as_str()
            );
        }
        for factor in [2, 4] {
            let settings = CalibrationSettings {
                rc_hi_transition: factor,
                ..baseline.clone()
            };
            assert_ne!(settings.engine_key(), baseline.engine_key());
            assert_eq!(settings.mimo_key(), baseline.mimo_key());
        }
    }

    #[test]
    fn sample_rate_policy_defaults_for_legacy_settings_and_changes_engine_key() {
        let baseline = CalibrationSettings::default();
        let mut json = serde_json::to_value(&baseline).unwrap();
        assert_eq!(json["sample_rate_policy"], "reject");
        json.as_object_mut().unwrap().remove("sample_rate_policy");
        let legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert_eq!(legacy, baseline);
        let mut resampled = legacy.clone();
        resampled.sample_rate_policy = SampleRatePolicy::Resample;
        assert_ne!(resampled.engine_key(), legacy.engine_key());
        assert_eq!(
            serde_json::to_value(&resampled).unwrap()["sample_rate_policy"],
            "resample"
        );
        resampled.sample_rate_policy = SampleRatePolicy::Reject;
        assert_eq!(resampled.engine_key(), legacy.engine_key());
    }

    #[test]
    fn low_limit_preserves_legacy_keys_and_distinguishes_manual() {
        let mut settings = CalibrationSettings::default();
        let key = settings.engine_key();
        assert_eq!(settings.low_limit, LowLimit::Off);
        let mut json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            json.as_object_mut().unwrap().remove("low_limit"),
            Some(serde_json::json!({"kind":"off"}))
        );
        assert_eq!(
            serde_json::from_value::<CalibrationSettings>(json).unwrap(),
            settings
        );
        settings.low_limit = LowLimit::Auto;
        assert_eq!(settings.engine_key(), format!("{key}|low_protect"));
        settings.low_limit = LowLimit::Manual { hz: 15.0 };
        assert_eq!(
            settings.engine_key(),
            "Mixed|402e000000000000|-|-||-||-|4038000000000000|true|0|0|4024000000000000"
        );
        assert_eq!(
            settings.clone().checked().unwrap_err().reason,
            "low_limit_range"
        );
        settings.low_limit = LowLimit::Manual { hz: 20.0 };
        assert_eq!(settings.engine_key(), format!("{key}|low_limit=manual"));
        for hz in [20.0, 25.0, 200.0] {
            let edit: SettingEdit = serde_json::from_value(
                serde_json::json!({"kind":"low_limit", "value":{"kind":"manual","hz":hz}}),
            )
            .unwrap();
            settings.apply_scalar(&edit).unwrap();
            assert_eq!(settings.low_limit, LowLimit::Manual { hz });
            assert_eq!(settings.clone().checked().unwrap(), settings);
            assert!(
                settings
                    .engine_key()
                    .starts_with(&format!("Mixed|{}|", number(hz)))
            );
        }
        for hz in [15.0, 19.99, 200.01, f64::NAN, f64::INFINITY] {
            let value = LowLimit::Manual { hz };
            let err = settings
                .apply_scalar(&SettingEdit::LowLimit { value })
                .unwrap_err();
            assert_eq!(err.reason, "low_limit_range");
            assert_eq!(settings.low_limit, LowLimit::Manual { hz: 200.0 });
        }
    }

    #[test]
    fn lf_align_and_mode_decay_default_off_and_extend_the_key_only_when_on() {
        let baseline = CalibrationSettings::default();
        assert!(!baseline.lf_align && !baseline.mode_decay);
        let key = baseline.engine_key();
        assert!(!key.contains("lf_align") && !key.contains("mode_decay"));
        let mut json = serde_json::to_value(&baseline).unwrap();
        json.as_object_mut().unwrap().remove("lf_align");
        json.as_object_mut().unwrap().remove("mode_decay");
        let mut legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert_eq!(legacy, baseline);
        legacy.lf_align = true;
        assert_eq!(legacy.engine_key(), format!("{key}|lf_align"));
        legacy.mode_decay = true;
        assert_eq!(legacy.engine_key(), format!("{key}|lf_align|mode_decay"));
        legacy.lf_align = false;
        assert_eq!(legacy.engine_key(), format!("{key}|mode_decay"));
        for (kind, expected) in [
            (
                "lf_align",
                crate::settings_edit::SettingEdit::LfAlign { on: true },
            ),
            (
                "mode_decay",
                crate::settings_edit::SettingEdit::ModeDecay { on: true },
            ),
        ] {
            let edit: crate::settings_edit::SettingEdit =
                serde_json::from_value(serde_json::json!({"kind": kind, "on": true})).unwrap();
            assert_eq!(edit, expected);
        }
    }

    #[test]
    fn hf_phase_defaults_off_and_extends_the_key_only_when_on() {
        let baseline = CalibrationSettings::default();
        assert!(!baseline.hf_phase);
        let key = baseline.engine_key();
        assert!(!key.contains("hf_phase"));
        let mut json = serde_json::to_value(&baseline).unwrap();
        json.as_object_mut().unwrap().remove("hf_phase");
        let mut legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert_eq!(legacy, baseline);
        legacy.hf_phase = true;
        assert_eq!(legacy.engine_key(), format!("{key}|hf_phase"));
        legacy.mode_decay = true;
        assert_eq!(legacy.engine_key(), format!("{key}|mode_decay|hf_phase"));
        let edit: crate::settings_edit::SettingEdit =
            serde_json::from_value(serde_json::json!({"kind": "hf_phase", "on": true})).unwrap();
        assert_eq!(
            edit,
            crate::settings_edit::SettingEdit::HfPhase { on: true }
        );
    }

    #[test]
    fn main_delay_off_defaults_off_and_extends_the_key_only_when_on() {
        let baseline = CalibrationSettings::default();
        assert!(!baseline.main_delay_off);
        let key = baseline.engine_key();
        assert!(!key.contains("main_delay_off"));
        let mut json = serde_json::to_value(&baseline).unwrap();
        json.as_object_mut().unwrap().remove("main_delay_off");
        let mut legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert_eq!(legacy, baseline);
        legacy.main_delay_off = true;
        assert_eq!(legacy.engine_key(), format!("{key}|main_delay_off"));
        legacy.dip_limit = true;
        legacy.peq_analytic_derivatives = true;
        assert_eq!(
            legacy.engine_key(),
            format!("{key}|dip_limit|peq_analytic_derivatives|main_delay_off")
        );
        legacy.main_delay_off = false;
        assert_eq!(
            legacy.engine_key(),
            format!("{key}|dip_limit|peq_analytic_derivatives")
        );
        let edit: crate::settings_edit::SettingEdit =
            serde_json::from_value(serde_json::json!({"kind": "main_delay_off", "on": true}))
                .unwrap();
        assert_eq!(
            edit,
            crate::settings_edit::SettingEdit::MainDelayOff { on: true }
        );
        legacy.apply_scalar(&edit).unwrap();
        assert!(legacy.main_delay_off);
    }

    #[test]
    fn dip_limit_defaults_off_and_preserves_legacy_engine_key() {
        let baseline = CalibrationSettings::default();
        assert!(!baseline.dip_limit);
        let key = baseline.engine_key();
        assert!(!key.contains("dip_limit"));
        let mut json = serde_json::to_value(&baseline).unwrap();
        json.as_object_mut().unwrap().remove("dip_limit");
        let mut legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert_eq!(legacy, baseline);
        legacy.dip_limit = true;
        assert_eq!(legacy.engine_key(), format!("{key}|dip_limit"));
        legacy.dip_limit = false;
        assert_eq!(legacy.engine_key(), key);
        let edit: crate::settings_edit::SettingEdit =
            serde_json::from_value(serde_json::json!({"kind": "dip_limit", "on": true})).unwrap();
        assert_eq!(
            edit,
            crate::settings_edit::SettingEdit::DipLimit { on: true }
        );
    }

    #[test]
    fn new_project_defaults_stay_separate_from_legacy_default() {
        let legacy = CalibrationSettings::default();
        assert!(!legacy.dip_limit);
        assert_eq!(legacy.mimo_max_supports, 0);
        let fresh = CalibrationSettings::new_project();
        assert!(fresh.dip_limit);
        assert_eq!(fresh.mimo_max_supports, 4);
        assert_eq!(
            fresh.engine_key(),
            format!("{}|dip_limit", legacy.engine_key())
        );
        assert_ne!(fresh.mimo_key(), legacy.mimo_key());
        // `#[serde(default)]` matches `Default`, not `new_project()`.
        let mut json = serde_json::to_value(&fresh).unwrap();
        json.as_object_mut().unwrap().remove("dip_limit");
        let parsed: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert!(!parsed.dip_limit);
    }

    #[test]
    fn xo_recommendation_metadata_defaults_on_and_does_not_change_engine_key() {
        let baseline = CalibrationSettings::default();
        let key = baseline.engine_key();
        assert!(baseline.xo_rec_include);
        assert!(baseline.xo_rec_key.is_empty());
        let wire = serde_json::to_value(&baseline).unwrap();
        assert!(wire.get("xo_rec_include").is_none());
        assert!(wire.get("xo_rec_key").is_none());

        let legacy: CalibrationSettings = serde_json::from_value(wire).unwrap();
        assert!(legacy.xo_rec_include);
        let changed = CalibrationSettings {
            xo_rec_include: false,
            xo_rec_key: "recommendation".into(),
            ..legacy
        };
        assert_eq!(changed.engine_key(), key);
    }

    #[test]
    fn analytic_derivative_settings_default_off_and_change_only_their_keys() {
        let baseline = CalibrationSettings::default();
        let engine_key = baseline.engine_key();
        let mimo_key = baseline.mimo_key();
        let mut json = serde_json::to_value(&baseline).unwrap();
        let object = json.as_object_mut().unwrap();
        object.remove("peq_analytic_derivatives");
        object.remove("mimo_iir_analytic_derivatives");
        let legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert!(!legacy.peq_analytic_derivatives);
        assert!(!legacy.mimo_iir_analytic_derivatives);
        assert_eq!(legacy.engine_key(), engine_key);
        assert_eq!(legacy.mimo_key(), mimo_key);

        let mut peq = legacy.clone();
        peq.peq_analytic_derivatives = true;
        assert_eq!(
            peq.engine_key(),
            format!("{engine_key}|peq_analytic_derivatives")
        );
        assert_eq!(peq.mimo_key(), mimo_key);

        let mut mimo = legacy;
        mimo.mimo_iir_analytic_derivatives = true;
        assert_eq!(mimo.engine_key(), engine_key);
        assert_eq!(
            mimo.mimo_key(),
            format!("{mimo_key}|mimo_iir_analytic_derivatives")
        );
    }

    #[test]
    fn mimo_seat_guard_defaults_off_and_preserves_legacy_mimo_key() {
        let baseline = CalibrationSettings::default();
        let engine_key = baseline.engine_key();
        let mimo_key = baseline.mimo_key();
        assert!(!baseline.mimo_seat_guard);
        assert!(!mimo_key.contains("seat_guard"));

        let mut json = serde_json::to_value(&baseline).unwrap();
        json.as_object_mut().unwrap().remove("mimo_seat_guard");
        let mut legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert!(!legacy.mimo_seat_guard);
        assert_eq!(legacy.engine_key(), engine_key);
        assert_eq!(legacy.mimo_key(), mimo_key);

        legacy.mimo_seat_guard = true;
        assert_eq!(legacy.engine_key(), engine_key);
        assert_eq!(legacy.mimo_key(), format!("{mimo_key}|seat_guard"));
        let edit: crate::settings_edit::SettingEdit =
            serde_json::from_value(serde_json::json!({"kind": "mimo_seat_guard", "on": true}))
                .unwrap();
        assert_eq!(
            edit,
            crate::settings_edit::SettingEdit::MimoSeatGuard { on: true }
        );
    }

    #[test]
    fn mimo_early_defaults_sixty_and_preserves_legacy_mimo_key() {
        let baseline = CalibrationSettings::default();
        let engine_key = baseline.engine_key();
        let mimo_key = baseline.mimo_key();
        assert_eq!(baseline.mimo_early_ms, 60.0);
        assert!(!mimo_key.contains("|early="));

        let mut json = serde_json::to_value(&baseline).unwrap();
        json.as_object_mut().unwrap().remove("mimo_early_ms");
        let mut legacy: CalibrationSettings = serde_json::from_value(json).unwrap();
        assert_eq!(legacy.mimo_early_ms, 60.0);
        assert_eq!(legacy.engine_key(), engine_key);
        assert_eq!(legacy.mimo_key(), mimo_key);

        legacy.mimo_early_ms = 20.0;
        assert_eq!(legacy.engine_key(), engine_key);
        assert_eq!(
            legacy.mimo_key(),
            format!("{mimo_key}|early={}", number(20.0))
        );
        let edit: crate::settings_edit::SettingEdit =
            serde_json::from_value(serde_json::json!({"kind": "mimo_early", "ms": 20.0})).unwrap();
        assert_eq!(
            edit,
            crate::settings_edit::SettingEdit::MimoEarly { ms: 20.0 }
        );
    }

    #[test]
    fn mode_labels_match_upstream() {
        assert_eq!(mode_label(Mode::Zero, None), "최소 지연 모드");
        assert_eq!(mode_label(Mode::Mixed, Some(120.0)), "저지연 모드");
        assert_eq!(mode_label(Mode::Linear, None), "표준 모드");
        assert_eq!(mode_label(Mode::Ultra, None), "초고지연 모드");
        assert_eq!(mode_label(Mode::Ultra, Some(20.0)), "초고지연 모드 30 ms");
        assert_eq!(
            mode_label(Mode::Ultra, Some(123.456_789)),
            "초고지연 모드 123.457 ms"
        );
        assert_eq!(mode_label(Mode::Ultra, Some(250.0)), "초고지연 모드 200 ms");

        let settings = CalibrationSettings {
            mode: Mode::Ultra,
            ultra_ms: 30.123_456_7,
            ..CalibrationSettings::default()
        };
        assert_eq!(settings.label(), "초고지연 모드 30.1235 ms");
    }
}
