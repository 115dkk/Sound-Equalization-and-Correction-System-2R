//! Service rule values the screen shows and the mock service reuses (ADR 0014).
//!
//! The service judges with these named constants instead of literals. This
//! crate's tests also write their values into `ipc/bindings/rules.ts` next to
//! the generated types, so the screen and the mock import them rather than
//! copying numbers by hand; CI's bindings diff (ADR 0003) covers that file.

use serde::Serialize;
use ts_rs::TS;

use crate::role::{HEIGHT_GROUP, PRESETS, TOP_GROUP};

/// Whether `path` starts at a drive letter: never a UNC share or a device
/// path, which the managed service (SYSTEM) would otherwise open on a caller's
/// behalf.
#[must_use]
pub fn local_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// Inclusive `(low, high)` range of each value `calibration_settings_edit`
/// clamps (upstream calibration.py and step_calibration.py constants).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct CalibrationLimits {
    /// Manual low limit in Hz (ADR 0064).
    pub low_limit: (f64, f64),
    /// RC high edge (Hz) when it is not automatic.
    pub rc_hi: (f64, f64),
    /// Either edge of an extra correction band (Hz, ADR 0024).
    pub rc_band: (f64, f64),
    /// Number of extra correction bands (ADR 0024).
    pub rc_bands_max: (f64, f64),
    /// Room volume (m³); a value at or below the low end clears it.
    pub volume: (f64, f64),
    /// One room dimension (m) as entered.
    pub dim: (f64, f64),
    /// One room dimension (m) that yields a room volume.
    pub dim_valid: (f64, f64),
    /// Maximum boost (dB).
    pub boost: (f64, f64),
    /// Latency budget of the ultra mode (ms).
    pub ultra_ms: (f64, f64),
    /// Crossover of one group (Hz).
    pub xo: (f64, f64),
    /// XO PEQ band edges (Hz).
    pub xo_peq: (f64, f64),
    /// Infra crossover (Hz).
    pub infra_hz: (f64, f64),
    /// Maximum infra boost (dB).
    pub infra_boost: (f64, f64),
    /// Extra delay of the mains against the subs (ms).
    pub main_delay: (f64, f64),
    /// Rear-row trim of a sub group (ms).
    pub rear_trim: (f64, f64),
    /// MIMO support upper limit (Hz).
    pub fsiso: (f64, f64),
    /// MIMO low limit (Hz) when it is not automatic.
    pub mimo_low: (f64, f64),
    /// Maximum number of MIMO supports (0 = no cap).
    pub mimo_max: (f64, f64),
    /// Protected MIMO onset interval (ms, ADR 0037).
    pub mimo_early_ms: (f64, f64),
    /// Input PEQ band count (None uses the engine default).
    pub peq_bands: (f64, f64),
}

/// Upstream's clamp of a stored RC low edge (calibration.py), kept for reading
/// project files so a stored 10–19 Hz still computes as before (ADR 0024, D48).
pub const RC_LO_READ: (f64, f64) = (10.0, 200.0);

pub const LOW_LIMIT_MANUAL_START_HZ: f64 = 25.0;

pub const CALIBRATION_LIMITS: CalibrationLimits = CalibrationLimits {
    low_limit: (20.0, 200.0),
    rc_hi: (100.0, 20000.0),
    rc_band: (20.0, 20000.0),
    rc_bands_max: (0.0, 4.0),
    volume: (0.0, 100000.0),
    dim: (0.0, 100.0),
    dim_valid: (0.5, 100.0),
    boost: (0.0, 10.0),
    ultra_ms: (30.0, 200.0),
    xo: (40.0, 200.0),
    xo_peq: (0.0, 1000.0),
    infra_hz: (10.0, 300.0),
    infra_boost: (0.0, 24.0),
    main_delay: (0.0, 100.0),
    rear_trim: (-20.0, 20.0),
    fsiso: (50.0, 150.0),
    mimo_low: (15.0, 150.0),
    mimo_max: (0.0, 12.0),
    mimo_early_ms: (5.0, 60.0),
    peq_bands: (0.0, 64.0),
};

/// The RC upper limit (Hz) when it is automatic and neither the room volume
/// nor a band's decay time gives one. The ceiling a found limit is clamped to
/// (500 Hz times the transition factor, secs-engine) is another value.
pub const RC_HI_FALLBACK_HZ: f64 = 500.0;

/// Defaults of settings under 고급 whose folded summary names a changed value.
pub const BOOST_DEFAULT_DB: f64 = 10.0;
pub const MIMO_EARLY_DEFAULT_MS: f64 = 60.0;

/// Safe calibration defaults stored in newly created projects (ADR 0062).
pub const NEW_PROJECT_DIP_LIMIT: bool = true;
pub const NEW_PROJECT_MIMO_MAX_SUPPORTS: i64 = 4;

/// Sweep lengths a measurement plan accepts, shortest first.
pub const SWEEP_LENGTHS: [&str; 7] = ["64k", "128k", "256k", "512k", "1M", "2M", "4M"];

/// Start delays before each measured position, as upstream stores them in
/// `extra['start_delay']` (step 4 of the wizard).
pub const START_DELAYS: [&str; 4] = ["끄기", "5 초", "10 초", "15 초"];

/// How many recent projects the app settings keep.
pub const RECENT_PROJECTS_MAX: usize = 10;

/// Configuration groups in the order the service lists them: the upstream
/// (Korean) group name that keys the XO map, then the presentation id.
pub const CONFIG_GROUPS: [(&str, &str); 9] = [
    ("프론트", "front"),
    ("센터", "center"),
    ("서브", "sub"),
    ("서라운드", "surround"),
    ("백", "back"),
    ("와이드", "wide"),
    (TOP_GROUP, "top"),
    (HEIGHT_GROUP, "height"),
    ("기타", "other"),
];

/// The level (dBFS) that an input of exact zeros reads. Its own level is minus
/// infinity, and JSON has no number for that.
pub const METER_FLOOR_DBFS: f64 = -120.0;

/// Measurement arrangements by position count.
pub const ARRANGEMENT_COUNTS: [usize; 4] = [1, 9, 13, 17];

/// The microphone positions in measuring order, in cm around the listening
/// head (x right, y toward the screen) and a height step of ±20 cm: an
/// arrangement of N uses the first N (upstream `layout_map.py` `arr_points`).
pub const ARRANGEMENT_POINTS: [(f64, f64, i8); 17] = [
    (0.0, 0.0, 0),
    (35.0, 0.0, 0),
    (-35.0, 0.0, 0),
    (0.0, 35.0, 0),
    (0.0, -30.0, 0),
    (25.0, 25.0, 1),
    (-25.0, 25.0, 1),
    (25.0, -20.0, -1),
    (-25.0, -20.0, -1),
    (70.0, 0.0, 0),
    (-70.0, 0.0, 0),
    (0.0, 70.0, 1),
    (0.0, -55.0, 0),
    (55.0, 50.0, 0),
    (-55.0, 50.0, 0),
    (55.0, -50.0, -1),
    (-55.0, -50.0, -1),
];

/// Highest measurement output number a project stores (1-based).
pub const MAX_OUTPUT_NUMBER: i64 = 256;

/// What `target_set_points` stores: each point clamped to these ranges, and
/// at least `min_points` of them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TargetPointLimits {
    pub hz: (f64, f64),
    pub db: (f64, f64),
    pub min_points: usize,
}

pub const TARGET_POINT_LIMITS: TargetPointLimits = TargetPointLimits {
    hz: (10.0, 24_000.0),
    db: (-30.0, 30.0),
    min_points: 2,
};

/// Finished jobs the service keeps in its job list beside every active one
/// (ADR 0009).
pub const JOB_HISTORY_MAX: usize = 32;

/// Calibration fields read directly by `engine_key`; manual-sub fields are in
/// [`MANUAL_KEY_FIELDS`] because `engine_key` includes `manual_key`.
pub use crate::calibration::ENGINE_KEY_FIELDS;

/// Calibration fields read by `manual_key`.
pub const MANUAL_KEY_FIELDS: &[&str] = &["subs_manual", "bundle_layouts", "sub_main_delay_ms"];

/// Calibration fields read by `mimo_key`.
pub const MIMO_KEY_FIELDS: &[&str] = &[
    "fsiso",
    "mimo_low",
    "subs_manual",
    "mimo_max_supports",
    "mimo_fir",
    "mimo_iir_analytic_derivatives",
    "mimo_seat_guard",
    "mimo_early_ms",
];

/// Exclusive foreground-job groups and the job-kind wire names in each group.
pub const JOB_GROUPS: &[(&str, &[&str])] = &[
    (
        "device",
        &["measure", "sample_load", "mdat_import", "level_monitor"],
    ),
    ("compute", &["calibrate", "recommend_xo", "mimo"]),
    ("export", &["export", "apply"]),
    ("status_watch", &["status_watch"]),
];

/// What a stage's `done` and `total` count (ADR 0047).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StageUnit {
    Items,
    Bytes,
    Seconds,
    Percent,
    Untotalled,
}

/// One progress stage that reaches the screen. Measurement role ids are not stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct StageRule {
    pub id: &'static str,
    pub unit: StageUnit,
    pub measure_phase: bool,
}

macro_rules! job_stages {
    ($($name:ident => ($id:literal, $unit:ident, $phase:literal)),+ $(,)?) => {
        /// Stable progress ids shared by the producers and the stage table.
        pub mod stage {
            $(pub const $name: &str = $id;)+
        }
        pub const JOB_STAGES: &[StageRule] = &[
            $(StageRule {
                id: stage::$name,
                unit: StageUnit::$unit,
                measure_phase: $phase,
            },)+
        ];
        #[cfg(test)]
        const STAGE_IDS: &[(&str, &str)] = &[$((stringify!($name), stage::$name),)+];
    };
}

job_stages! {
    READ_MEASUREMENTS => ("read_measurements", Items, false),
    ENGINE_RESAMPLE => ("engine.resample", Items, false),
    ENGINE_BA_PROBE => ("engine.ba_probe", Untotalled, false),
    ENGINE_TOP_PROBE => ("engine.top_probe", Items, false),
    ENGINE_DESIGN_PROBE => ("engine.design_probe", Items, false),
    ENGINE_BA => ("engine.ba", Untotalled, false),
    ENGINE_TOP => ("engine.top", Items, false),
    ENGINE_DESIGN => ("engine.design", Items, false),
    ENGINE_LATE_ENERGY => ("engine.late_energy", Items, false),
    ENGINE_XO_RECOMMENDATION => ("engine.xo_recommendation", Items, false),
    ENGINE_MIMO_PATHS => ("engine.mimo_paths", Items, false),
    ENGINE_MIMO => ("engine.mimo", Items, false),
    ENGINE_MIMO_IIR => ("engine.mimo_iir", Items, false),
    ENGINE_MIMO_RESPONSES => ("engine.mimo_responses", Items, false),
    FILTERS_CONVOLUTION => ("filters.convolution", Items, false),
    EXPORT_RESPONSES => ("export.responses", Untotalled, false),
    EXPORT_PREPARE => ("export.prepare", Items, false),
    EXPORT_WRITE => ("export.write", Bytes, false),
    EXPORT_INSTALL => ("export.install", Items, false),
    EXPORT_MANIFEST => ("export.manifest", Items, false),
    MDAT_IMPORT => ("mdat_import", Items, false),
    COUNTDOWN => ("countdown", Seconds, false),
    SWEEP => ("sweep", Percent, true),
    RUNNING => ("running", Percent, true),
    PROCESS => ("process", Percent, true),
    DONE => ("done", Percent, true),
    CANCELLED => ("cancelled", Percent, true),
}

macro_rules! host_log_events {
    ($($(#[$doc:meta])* $variant:ident => ($name:literal, [$($field:literal),*])),+ $(,)?) => {
        /// Every line the managed host and its shell write to the host log.
        ///
        /// They can only write lines from this list, and the screen must have a
        /// sentence for each of them (audit #266 TD-374).
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum HostLogEvent {
            $($(#[$doc])* $variant,)+
        }

        impl HostLogEvent {
            pub const ALL: &[Self] = &[$(Self::$variant,)+];

            /// The stable name in the log file.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                }
            }

            /// The fields every line of this event carries.
            #[must_use]
            pub const fn fields(self) -> &'static [&'static str] {
                match self {
                    $(Self::$variant => &[$($field),*],)+
                }
            }
        }
    };
}

host_log_events! {
    Launch => ("launch", ["pid", "design_id"]),
    /// `code` is `unknown` when Windows did not give it.
    Exit => ("exit", ["pid", "code"]),
    Restart => ("restart", ["after_ms"]),
    GivenUp => ("given_up", ["reason"]),
    LaunchFailed => ("launch_failed", ["detail"]),
    PortBusy => ("port_busy", ["port", "reason", "detail"]),
    Takeover => ("takeover", ["port"]),
    TakeoverTerminated => ("takeover_terminated", ["port", "pid"]),
    StopFailed => ("stop_failed", ["detail"]),
    WaitFailed => ("wait_failed", ["detail"]),
    Repair => ("repair", ["path", "design_id", "timestamp", "helper_pid"]),
    RepairFailed => ("repair_failed", ["attempt", "detail"]),
    WatcherFailed => ("watcher_failed", ["detail"]),
    SessionLogon => ("session_logon", ["session"]),
    SessionLogoff => ("session_logoff", ["session"]),
    ConsoleConnect => ("console_connect", ["session"]),
    ConsoleDisconnect => ("console_disconnect", ["session"]),
    OtherUser => ("other_user", ["session"]),
    SessionLookupFailed => ("session_lookup_failed", ["detail"]),
    StateCorrupt => ("state_corrupt", ["detail"]),
    StateSaveFailed => ("state_save_failed", ["detail"]),
    PipeCreateFailed => ("pipe_create_failed", ["detail"]),
    PipeError => ("pipe_error", ["detail"]),
    ServiceError => ("service_error", ["detail"]),
    RecoveryFailed => ("recovery_failed", ["detail"]),
    UpdateStaged => ("update_staged", ["version"]),
    UpdateDone => ("update_done", ["version"]),
    UpdateFailed => ("update_failed", ["version", "reason"]),
    UpdateRejected => ("update_rejected", ["reason", "detail"]),
    UpdateTimeout => ("update_timeout", ["version"]),
    OldCleanupFailed => ("old_cleanup_failed", ["path", "reason"]),
    /// The shell's own line; `result` is `ok` or `error`.
    UpdateSelfAnswer => ("update_self_answer", ["version", "result"]),
    /// The shell's own line: it could not check for, download or install a
    /// new version of SECS 2R while the app was closed.
    AppUpdateFailed => ("app_update_failed", ["detail"]),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScalarEditValue {
    LowLimit,
    Number,
    OptionalNumber,
    Boolean,
    Enum { values: &'static [&'static str] },
    NumberEnum { values: &'static [u8] },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ScalarEditRule {
    pub kind: &'static str,
    pub field: &'static str,
    pub limit: &'static str,
    pub policy: &'static str,
    pub round: bool,
    pub payload: &'static str,
    pub value: ScalarEditValue,
}

/// Scalar edit rules the mock can apply without copying the service match.
pub use crate::calibration::{KNOWN_KEYS, SCALAR_EDITS};

/// Folder tag used by each `ExportKind` wire name.
pub const EXPORT_FOLDER_TAGS: &[(&str, &str)] = &[
    ("camilla_dsp", "camilla"),
    ("before_after_mdat", "mdat"),
    ("staged_mdat", "mdat"),
    ("filter_text", "text"),
    ("equalizer_apo", "eqapo"),
    ("convolution", "convolution"),
];

/// Portable design-folder name limits, shared with live typing hints.
pub const DESIGN_NAME_MAX_CHARS: usize = 64;
pub const DESIGN_NAME_FORBIDDEN: &str = r#"\/:*?"<>|"#;
pub const DESIGN_NAME_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub const MIMO_MIN_POSITIONS: usize = 3;
pub const DESIGN_RATE: u32 = 48_000;
pub const OUTPUT_RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubLimits {
    pub gain: (f64, f64),
    pub delay: (f64, f64),
    pub ap_hz: (f64, f64),
    pub ap_q: (f64, f64),
    pub filter_hz: (f64, f64),
    pub peq_gain: (f64, f64),
}

pub const SUB_LIMITS: SubLimits = SubLimits {
    gain: (-60.0, 20.0),
    delay: (0.0, 500.0),
    ap_hz: (10.0, 500.0),
    ap_q: (0.1, 20.0),
    filter_hz: (10.0, 300.0),
    peq_gain: (-30.0, 12.0),
};
pub const INFRA_DEFAULT_HZ: f64 = 25.0;
pub const ALLPASS_Q_DEFAULT: f64 = 0.71;
pub const TRANSITION_FACTORS: [u8; 3] = [1, 2, 4];
pub const AGREEMENT_MIN_POSITIONS: usize = 3;
pub const REPETITIONS: [u8; 4] = [1, 2, 4, 8];
const fn preset_names() -> [&'static str; PRESETS.len()] {
    let mut names = [""; PRESETS.len()];
    let mut index = 0;
    while index < PRESETS.len() {
        names[index] = PRESETS[index].0;
        index += 1;
    }
    names
}

pub const NEW_PROJECT_PRESETS: [&str; PRESETS.len()] = preset_names();

#[cfg(test)]
mod typescript {
    //! `rules.ts`: the values above as TypeScript, deterministic text.
    use serde::Serialize;
    use serde_json::Value;

    use super::*;

    const HEADER: &str = "// This file was generated by `cargo test -p secs-types` from crates/secs-types/src/rules.rs. Do not edit this file manually.\n";

    fn literal(value: &Value) -> String {
        match value {
            Value::Null => "null".into(),
            Value::Bool(value) => value.to_string(),
            // Display prints the shortest round-trip form without a trailing
            // `.0`, as JavaScript does for these magnitudes.
            Value::Number(number) => match (number.as_i64(), number.as_f64()) {
                (Some(int), _) => int.to_string(),
                (None, Some(float)) => float.to_string(),
                (None, None) => number.to_string(),
            },
            Value::String(_) => value.to_string(),
            Value::Array(items) => {
                format!(
                    "[{}]",
                    items.iter().map(literal).collect::<Vec<_>>().join(", ")
                )
            }
            Value::Object(fields) => format!(
                "{{\n{}}}",
                fields
                    .iter()
                    .map(|(key, value)| format!("  {key}: {},\n", literal(value)))
                    .collect::<String>()
            ),
        }
    }

    /// One `export const`; arrays and objects are `as const`.
    pub(super) fn constant(name: &str, ty: Option<&str>, value: &impl Serialize) -> String {
        let value = serde_json::to_value(value).expect("rule constants serialize");
        let annotation = ty.map(|ty| format!(": {ty}")).unwrap_or_default();
        let suffix = if value.is_array() || value.is_object() {
            " as const"
        } else {
            ""
        };
        format!(
            "export const {name}{annotation} = {}{suffix};\n",
            literal(&value)
        )
    }

    pub(super) fn rules_ts() -> String {
        [
            HEADER.to_owned(),
            "import type { CalibrationLimits } from \"./CalibrationLimits\";\n\n".to_owned(),
            constant(
                "CALIBRATION_LIMITS",
                Some("CalibrationLimits"),
                &CALIBRATION_LIMITS,
            ),
            constant("SWEEP_LENGTHS", None, &SWEEP_LENGTHS),
            constant("START_DELAYS", None, &START_DELAYS),
            constant("RECENT_PROJECTS_MAX", None, &RECENT_PROJECTS_MAX),
            constant("CONFIG_GROUPS", None, &CONFIG_GROUPS),
            constant("ROLE_TABLE", None, &crate::role::ROLE_TABLE),
            constant("ROLES", None, &crate::role::ROLES),
            constant("PRESETS", None, &PRESETS),
            constant("ARRANGEMENT_COUNTS", None, &ARRANGEMENT_COUNTS),
            constant("ARRANGEMENT_POINTS", None, &ARRANGEMENT_POINTS),
            constant("MAX_OUTPUT_NUMBER", None, &MAX_OUTPUT_NUMBER),
            constant("TARGET_POINT_LIMITS", None, &TARGET_POINT_LIMITS),
            constant("JOB_HISTORY_MAX", None, &JOB_HISTORY_MAX),
            constant("ENGINE_KEY_FIELDS", None, &ENGINE_KEY_FIELDS),
            constant("MANUAL_KEY_FIELDS", None, &MANUAL_KEY_FIELDS),
            constant("MIMO_KEY_FIELDS", None, &MIMO_KEY_FIELDS),
            constant("JOB_GROUPS", None, &JOB_GROUPS),
            constant("JOB_STAGES", None, &JOB_STAGES),
            constant(
                "STAGE",
                None,
                &STAGE_IDS
                    .iter()
                    .map(|(name, id)| ((*name).to_owned(), Value::String((*id).to_owned())))
                    .collect::<serde_json::Map<_, _>>(),
            ),
            constant(
                "HOST_LOG_EVENTS",
                None,
                &HostLogEvent::ALL
                    .iter()
                    .map(|event| serde_json::json!({ "name": event.name(), "fields": event.fields() }))
                    .collect::<Vec<_>>(),
            ),
            constant("SCALAR_EDITS", None, &SCALAR_EDITS),
            constant("KNOWN_KEYS", None, &KNOWN_KEYS),
            constant("EXPORT_FOLDER_TAGS", None, &EXPORT_FOLDER_TAGS),
            constant("DESIGN_NAME_MAX_CHARS", None, &DESIGN_NAME_MAX_CHARS),
            constant("DESIGN_NAME_FORBIDDEN", None, &DESIGN_NAME_FORBIDDEN),
            constant("DESIGN_NAME_RESERVED", None, &DESIGN_NAME_RESERVED),
            constant("MIMO_MIN_POSITIONS", None, &MIMO_MIN_POSITIONS),
            constant("DESIGN_RATE", None, &DESIGN_RATE),
            constant("OUTPUT_RATES", None, &OUTPUT_RATES),
            constant("SUB_LIMITS", None, &SUB_LIMITS),
            constant("INFRA_DEFAULT_HZ", None, &INFRA_DEFAULT_HZ),
            constant("ALLPASS_Q_DEFAULT", None, &ALLPASS_Q_DEFAULT),
            constant("TRANSITION_FACTORS", None, &TRANSITION_FACTORS),
            constant("AGREEMENT_MIN_POSITIONS", None, &AGREEMENT_MIN_POSITIONS),
            constant(
                "LOW_LIMIT_MANUAL_START_HZ",
                None,
                &LOW_LIMIT_MANUAL_START_HZ,
            ),
            constant("RC_HI_FALLBACK_HZ", None, &RC_HI_FALLBACK_HZ),
            constant("BOOST_DEFAULT_DB", None, &BOOST_DEFAULT_DB),
            constant("MIMO_EARLY_DEFAULT_MS", None, &MIMO_EARLY_DEFAULT_MS),
            constant("REPETITIONS", None, &REPETITIONS),
            constant("NEW_PROJECT_PRESETS", None, &NEW_PROJECT_PRESETS),
            constant("NEW_PROJECT_DIP_LIMIT", None, &NEW_PROJECT_DIP_LIMIT),
            constant(
                "NEW_PROJECT_MIMO_MAX_SUPPORTS",
                None,
                &NEW_PROJECT_MIMO_MAX_SUPPORTS,
            ),
        ]
        .concat()
    }
}

#[cfg(test)]
mod tests {
    use super::typescript::{constant, rules_ts};
    use super::*;

    #[test]
    fn stage_ids_are_unique_and_measurement_phases_count_percent() {
        let mut ids = std::collections::BTreeSet::new();
        for rule in JOB_STAGES {
            assert!(ids.insert(rule.id), "duplicate stage: {}", rule.id);
            assert_eq!(rule.measure_phase, rule.unit == StageUnit::Percent);
        }
        assert_eq!(ids.len(), STAGE_IDS.len());
    }

    #[test]
    fn renders_constants_as_typescript() {
        assert_eq!(
            constant("RECENT_PROJECTS_MAX", None, &RECENT_PROJECTS_MAX),
            "export const RECENT_PROJECTS_MAX = 10;\n"
        );
        assert_eq!(
            constant("EDGES", None, &[(0.5, 100.0), (-20.0, 0.71)]),
            "export const EDGES = [[0.5, 100], [-20, 0.71]] as const;\n"
        );
        assert_eq!(
            constant("GROUPS", None, &[("탑", "top")]),
            "export const GROUPS = [[\"탑\", \"top\"]] as const;\n"
        );
        let limits = constant("LIMITS", Some("CalibrationLimits"), &CALIBRATION_LIMITS);
        assert!(
            limits.starts_with(
                "export const LIMITS: CalibrationLimits = {\n  low_limit: [20, 200],\n  rc_hi: [100, 20000],\n  rc_band: [20, 20000],\n  rc_bands_max: [0, 4],\n"
            ),
            "{limits}"
        );
        assert!(
            limits.ends_with("  mimo_max: [0, 12],\n  mimo_early_ms: [5, 60],\n  peq_bands: [0, 64],\n} as const;\n"),
            "{limits}"
        );
    }

    /// Writes `rules.ts` where ts-rs writes the bindings (`TS_RS_EXPORT_DIR`,
    /// `./bindings` by default), so CI's bindings diff compares it too.
    #[test]
    fn exports_architecture_tables_to_typescript() {
        let text = rules_ts();
        assert!(text.contains("peq_bands: [0, 64]"));
        assert!(text.contains("filterHz: [10, 300]"));
        for name in [
            "ROLE_TABLE",
            "ROLES",
            "PRESETS",
            "ENGINE_KEY_FIELDS",
            "MANUAL_KEY_FIELDS",
            "MIMO_KEY_FIELDS",
            "JOB_GROUPS",
            "JOB_STAGES",
            "STAGE",
            "HOST_LOG_EVENTS",
            "SCALAR_EDITS",
            "KNOWN_KEYS",
            "EXPORT_FOLDER_TAGS",
            "MIMO_MIN_POSITIONS",
            "DESIGN_RATE",
            "OUTPUT_RATES",
            "SUB_LIMITS",
            "INFRA_DEFAULT_HZ",
            "ALLPASS_Q_DEFAULT",
            "TRANSITION_FACTORS",
            "AGREEMENT_MIN_POSITIONS",
            "LOW_LIMIT_MANUAL_START_HZ",
            "ARRANGEMENT_POINTS",
            "MAX_OUTPUT_NUMBER",
            "TARGET_POINT_LIMITS",
            "RC_HI_FALLBACK_HZ",
            "BOOST_DEFAULT_DB",
            "MIMO_EARLY_DEFAULT_MS",
            "REPETITIONS",
            "NEW_PROJECT_PRESETS",
            "NEW_PROJECT_DIP_LIMIT",
            "NEW_PROJECT_MIMO_MAX_SUPPORTS",
        ] {
            assert!(text.contains(&format!("export const {name}")), "{name}");
        }
    }

    #[test]
    fn export_rules_ts() {
        let dir = ts_rs::Config::from_env().out_dir().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rules.ts"), rules_ts()).unwrap();
    }
}
