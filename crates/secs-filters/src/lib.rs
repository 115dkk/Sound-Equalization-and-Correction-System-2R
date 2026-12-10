#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
//! Filter-value text and Equalizer APO configuration export.
//!
//! Upstream sources: `export_filters.py` and the calibration-level wrappers in
//! `calibration.py`. The writers serialise the plan of an [`ExportGraph`],
//! whose construction is the only validation of the [`SignalChain`] and its
//! optional [`MimoPaths`]; a run's own label, stamp and numbers are checked
//! here. Validation and serialization finish before the first filesystem
//! change.

pub mod playback;
pub mod render;

pub use render::{
    RenderedPath, RenderedPaths, render_paths, render_paths_at, render_paths_at_cancellable,
};

use secs_dsp::Complex64;
use secs_graph::emit::guard::find_ops;
use secs_graph::emit::pyfmt::{format_fixed, round_ndigits};
use secs_graph::emit::{grouped, guard};
use secs_graph::files::{wav_bytes, write_bundle_observed, write_bundle_reported};
use secs_graph::{
    ExportGraph, GraphError, LFE_GAIN_DB, LFE_LP_HZ, LfeChoice, SAMPLE_RATE, is_negative_delay,
};
pub use secs_graph::{FilterPlan, MimoFeed, Op, SubFeed};
use secs_types::chain::{BandType, MimoPaths, SignalChain};
use secs_types::ipc::{ExportBlock, ExportKind, filter_export_block};
use std::borrow::Cow;

use std::path::{Path, PathBuf};

/// Equalizer APO application guide filename.
pub const EQAPO_GUIDE: &str = "EqAPO 적용 방법.txt";
/// Complete convolution bundle application guide filename.
pub const CONVOLUTION_GUIDE: &str = "컨볼루션 적용 방법.txt";

/// Returns the Equalizer APO entry file for one applied generation.
#[must_use]
pub fn generation_entry(name: &str) -> String {
    format!("Include: {name}\\config.txt\r\n")
}

/// Read the generation name from an entry written by [`generation_entry`].
#[must_use]
pub fn generation_from_entry(entry: &[u8]) -> Option<&str> {
    let entry = std::str::from_utf8(entry).ok()?;
    let generation = entry
        .strip_suffix("\r\n")?
        .strip_prefix("Include: ")?
        .strip_suffix("\\config.txt")?;
    (!generation.is_empty()
        && !matches!(generation, "." | "..")
        && !generation.contains(['\\', '/', '\0', '\r', '\n']))
    .then_some(generation)
}

/// Maximum impulse-response length of a convolution export.
pub const CONVOLUTION_MAX_LEN: usize = 1 << 20;

/// Band-filter family and the Q values of its second-order sections.
#[allow(clippy::approx_constant)] // Upstream deliberately rounds these Q values to five decimals.
pub const SECTION_Q: [(&str, &[f64]); 6] = [
    ("LR12", &[0.5]),
    ("LR24", &[0.70711, 0.70711]),
    ("LR48", &[0.5412, 1.30656, 0.5412, 1.30656]),
    ("BW12", &[0.70711]),
    ("BW24", &[0.5412, 1.30656]),
    // 1 / (2·cos((2k − 1)·π/16)), the common input high-pass (ADR 0031).
    ("BW48", &[0.5098, 0.60134, 0.89998, 2.56292]),
];

const WINDOWS_POSITION: [(&str, usize); 14] = [
    ("L", 0),
    ("R", 1),
    ("C", 2),
    ("LFE", 3),
    ("Lb", 4),
    ("Rb", 5),
    ("Lw", 6),
    ("Rw", 7),
    ("Ls", 9),
    ("Rs", 10),
    ("Tfl", 12),
    ("Tfr", 14),
    ("Tbl", 15),
    ("Tbr", 17),
];
const WINDOWS_NAMES: [&str; 18] = [
    "FL", "FR", "FC", "LFE", "BL", "BR", "FLC", "FRC", "BC", "SL", "SR", "TC", "TFL", "TFC", "TFR",
    "TBL", "TBC", "TBR",
];

/// One Windows speaker layout in device-channel order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceLayout {
    /// English layout name used in the Equalizer APO configuration.
    pub name_en: &'static str,
    /// Korean layout name used in the application guide.
    pub name_ko: &'static str,
    /// SECS roles in device-channel order.
    pub roles: &'static [&'static str],
    /// Windows speaker-position names in device-channel order.
    pub windows_names: &'static [&'static str],
}

const DEVICE_LAYOUTS: [DeviceLayout; 7] = [
    DeviceLayout {
        name_en: "stereo",
        name_ko: "스테레오",
        roles: &["L", "R"],
        windows_names: &["FL", "FR"],
    },
    DeviceLayout {
        name_en: "quadraphonic",
        name_ko: "쿼드",
        roles: &["L", "R", "Ls", "Rs"],
        windows_names: &["FL", "FR", "BL", "BR"],
    },
    DeviceLayout {
        name_en: "quadraphonic",
        name_ko: "쿼드",
        roles: &["L", "R", "Lb", "Rb"],
        windows_names: &["FL", "FR", "BL", "BR"],
    },
    DeviceLayout {
        name_en: "5.1",
        name_ko: "5.1",
        roles: &["L", "R", "C", "LFE", "Ls", "Rs"],
        windows_names: &["FL", "FR", "FC", "LFE", "SL", "SR"],
    },
    DeviceLayout {
        name_en: "5.1",
        name_ko: "5.1",
        roles: &["L", "R", "C", "LFE", "Lb", "Rb"],
        windows_names: &["FL", "FR", "FC", "LFE", "BL", "BR"],
    },
    DeviceLayout {
        name_en: "7.1",
        name_ko: "7.1",
        roles: &["L", "R", "C", "LFE", "Lb", "Rb", "Ls", "Rs"],
        windows_names: &["FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR"],
    },
    DeviceLayout {
        name_en: "7.1.4",
        name_ko: "7.1.4",
        roles: &[
            "L", "R", "C", "LFE", "Lb", "Rb", "Ls", "Rs", "Tfl", "Tfr", "Tbl", "Tbr",
        ],
        windows_names: &[
            "FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR", "TFL", "TFR", "TBL", "TBR",
        ],
    },
];

/// Output-rate options for filter exporters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Main output sample rate in Hz.
    pub output_rate: u32,
    /// Additional rates written by convolution export into `<rate>Hz` folders.
    pub extra_rates: Vec<u32>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            output_rate: SAMPLE_RATE,
            extra_rates: Vec::new(),
        }
    }
}

/// Files installed by an observed writer and any backup it could not remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub files: Vec<PathBuf>,
    pub leftover_backup: Option<(PathBuf, String)>,
}

/// Values read by upstream's calibration-level filter export wrappers.
#[derive(Debug, Clone, Copy)]
pub struct FilterRun<'a> {
    /// Designed signal chain.
    pub chain: &'a SignalChain,
    /// MIMO paths only when the run includes MIMO.
    pub mimo: Option<&'a MimoPaths>,
    /// Mode name (`secs_graph::emit::note::mode_name`).
    pub mode: &'a str,
    /// Equalizer APO's ASCII header note (`secs_graph::emit::note::eqapo_note`).
    pub note: &'a str,
    /// Human-facing mode label.
    pub label: &'a str,
    /// Total filter latency.
    pub latency_ms: f64,
    /// Upstream `rc_pieces(run)` strings.
    pub rc_pieces: &'a [String],
    /// Caller-supplied `%Y-%m-%d %H:%M` stamp.
    pub stamp: &'a str,
}

/// Filter export failure.
#[derive(Debug, thiserror::Error)]
pub enum FiltersError {
    /// The chosen format cannot carry the run.
    #[error("filter export scope blocked: {0:?}")]
    Scope(ExportBlock),
    /// Validation failed before any filesystem change.
    #[error("invalid filter export: {0}")]
    Invalid(String),
    /// Validation of the shared export graph failed.
    #[error(transparent)]
    Graph(#[from] GraphError),
    /// The caller cancelled a long-running calculation before installation.
    #[error("filter export cancelled")]
    Cancelled,
    /// Filesystem operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<secs_compute::Cancelled> for FiltersError {
    fn from(_: secs_compute::Cancelled) -> Self {
        Self::Cancelled
    }
}

fn validate_options(options: &Options, convolution: bool) -> Result<(), FiltersError> {
    if !secs_dsp::rate::is_output_rate(options.output_rate) {
        return Err(FiltersError::Invalid(
            "unsupported output sample rate".into(),
        ));
    }
    if !convolution && !options.extra_rates.is_empty() {
        return Err(FiltersError::Invalid(
            "extra output rates only apply to convolution export".into(),
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for &rate in &options.extra_rates {
        if !secs_dsp::rate::is_output_rate(rate) {
            return Err(FiltersError::Invalid(format!(
                "unsupported extra output sample rate {rate}"
            )));
        }
        if rate == options.output_rate || !seen.insert(rate) {
            return Err(FiltersError::Invalid(format!(
                "extra output sample rate {rate} must be distinct from the main rate and other extra rates"
            )));
        }
    }
    Ok(())
}

/// Convert a signal-chain value into the upstream filter plan, with
/// upstream's Dolby LFE.
pub fn make_plan(
    chain: &SignalChain,
    mimo: Option<&MimoPaths>,
) -> Result<FilterPlan, FiltersError> {
    make_plan_with_lfe(chain, mimo, Some(LFE_GAIN_DB), LFE_LP_HZ)
}

/// Convert a signal-chain value with an explicit optional LFE feed: the
/// plan of [`ExportGraph::build`].
pub fn make_plan_with_lfe(
    chain: &SignalChain,
    mimo: Option<&MimoPaths>,
    lfe_gain_db: Option<f64>,
    lfe_lp_hz: f64,
) -> Result<FilterPlan, FiltersError> {
    let lfe = lfe_gain_db.map_or(LfeChoice::Omit, |gain_db| LfeChoice::Include {
        gain_db,
        lp_hz: lfe_lp_hz,
    });
    plain_roles(chain, mimo)?;
    let graph = ExportGraph::build(chain, mimo, lfe)?;
    // The low-pass stays a checked parameter even when no LFE input is built.
    finite("lfe_lp_hz", lfe_lp_hz)?;
    Ok(graph.plan().clone())
}

/// [`secs_graph::plan_responses`]: electrical responses from one input to
/// every reachable output, on the 48 kHz real-FFT grid when the plan holds a
/// FIR.
pub fn plan_responses(
    plan: &FilterPlan,
    f: &[f64],
    source: &str,
    skip_fixed: bool,
) -> Result<Vec<(String, Vec<Complex64>)>, FiltersError> {
    Ok(secs_graph::plan_responses(plan, f, source, skip_fixed)?)
}

/// [`secs_graph::headroom_db`]: the largest non-LFE output boost from 20 Hz
/// through 20 kHz.
pub fn headroom_db(plan: &FilterPlan) -> Result<f64, FiltersError> {
    Ok(secs_graph::headroom_db(plan)?)
}

fn position(role: &str) -> Option<usize> {
    WINDOWS_POSITION
        .iter()
        .find(|(name, _)| *name == role)
        .map(|(_, value)| *value)
}

/// One ordered role-to-channel-number table.
pub type ChannelNumbers = Vec<(String, usize)>;

/// Device layout and one-based input and output channel numbers for an export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceChannels {
    /// First Windows speaker layout that carries all inputs and output numbers.
    pub layout: &'static DeviceLayout,
    /// Input roles numbered by their position in [`Self::layout`].
    pub inputs: ChannelNumbers,
    /// Output roles numbered by the caller's system-stage output table.
    pub outputs: ChannelNumbers,
}

/// Choose Windows input channels and caller-supplied system-stage outputs.
///
/// Returns `None` when the output table or available Windows layouts cannot
/// represent the plan. Callers can then retain [`windows_channels`] exactly.
pub fn device_channels(
    plan: &FilterPlan,
    outputs: &[(String, usize)],
) -> Result<Option<DeviceChannels>, FiltersError> {
    plan.check_structure()?;
    let mut used = std::collections::BTreeSet::new();
    if outputs
        .iter()
        .any(|(_, number)| !(1..=256).contains(number) || !used.insert(*number))
    {
        return Ok(None);
    }
    let outputs = plan
        .outputs
        .iter()
        .map(|role| {
            outputs
                .iter()
                .find(|(name, _)| name == role)
                .map(|(_, number)| (role.clone(), *number))
        })
        .collect::<Option<Vec<_>>>();
    let Some(outputs) = outputs else {
        return Ok(None);
    };
    let largest_output = outputs.iter().map(|(_, number)| *number).max().unwrap_or(0);
    let Some(layout) = DEVICE_LAYOUTS.iter().find(|layout| {
        largest_output <= layout.roles.len()
            && plan
                .inputs
                .iter()
                .all(|role| layout.roles.contains(&role.as_str()))
    }) else {
        return Ok(None);
    };
    let inputs = plan
        .inputs
        .iter()
        .map(|role| {
            let number = layout
                .roles
                .iter()
                .position(|candidate| *candidate == role)
                .expect("chosen layout contains every input")
                + 1;
            (role.clone(), number)
        })
        .collect();
    Ok(Some(DeviceChannels {
        layout,
        inputs,
        outputs,
    }))
}

/// Return default one-based Windows input and output channel numbers.
pub fn windows_channels(
    plan: &FilterPlan,
) -> Result<(ChannelNumbers, ChannelNumbers), FiltersError> {
    plan.check_structure()?;
    let subs = plan
        .outputs
        .iter()
        .filter(|role| plan.subs.iter().any(|(name, _)| name == *role))
        .collect::<Vec<_>>();
    let mut placed = Vec::<(String, usize)>::new();
    for role in &plan.outputs {
        if plan.subs.iter().any(|(name, _)| name == role) {
            if subs.first().is_some_and(|first| *first == role) {
                placed.push((role.clone(), 3));
            }
        } else if let Some(value) = position(role) {
            placed.push((role.clone(), value));
        }
    }
    let mut used = placed.iter().map(|(_, value)| *value).collect::<Vec<_>>();
    if plan.inputs.iter().any(|role| role == "LFE") {
        used.push(3);
    }
    used.sort_unstable();
    used.dedup();
    let mut outputs = placed
        .into_iter()
        .map(|(role, value)| {
            let number =
                used.iter().position(|item| *item == value).ok_or_else(|| {
                    FiltersError::Invalid(format!("unnumbered output role {role}"))
                })? + 1;
            Ok((role, number))
        })
        .collect::<Result<Vec<_>, FiltersError>>()?;
    let mut next = used.len();
    for role in &plan.outputs {
        if !outputs.iter().any(|(name, _)| name == role) {
            next += 1;
            outputs.push((role.clone(), next));
        }
    }
    let inputs = plan
        .inputs
        .iter()
        .map(|role| {
            let number = if role == "LFE" {
                used.iter()
                    .position(|item| *item == 3)
                    .ok_or_else(|| FiltersError::Invalid("missing LFE channel position".into()))?
                    + 1
            } else {
                outputs
                    .iter()
                    .find(|(name, _)| name == role)
                    .ok_or_else(|| FiltersError::Invalid(format!("missing main output {role}")))?
                    .1
            };
            Ok((role.clone(), number))
        })
        .collect::<Result<Vec<_>, FiltersError>>()?;
    Ok((inputs, outputs))
}

/// Windows speaker-position name for the guide, or `-` when none exists.
pub fn windows_name(role: &str, plan: &FilterPlan) -> &'static str {
    let first_sub = plan
        .outputs
        .iter()
        .find(|candidate| plan.subs.iter().any(|(name, _)| name == *candidate));
    if role == "LFE" || first_sub.is_some_and(|first| first == role) {
        return "LFE";
    }
    if plan.subs.iter().any(|(name, _)| name == role) {
        return "-";
    }
    position(role).map_or("-", |value| WINDOWS_NAMES[value])
}

fn virtual_channel(kind: &str, role: &str) -> String {
    format!(
        "{}{}",
        match kind {
            "main" => "VM",
            "send" => "VS",
            _ => "VB",
        },
        role.to_ascii_uppercase()
    )
}
fn path_channel(index: usize) -> String {
    format!("VP{}", index + 1)
}
fn input_channel(role: &str) -> String {
    if role == "LFE" {
        "VLFE".into()
    } else {
        virtual_channel("main", role)
    }
}
fn q_values(kind: BandType) -> Result<&'static [f64], FiltersError> {
    SECTION_Q
        .iter()
        .find(|(name, _)| *name == kind.name())
        .map(|(_, values)| *values)
        .ok_or_else(|| FiltersError::Invalid(format!("unknown band type {}", kind.name())))
}
fn map_number(items: &[(String, usize)], role: &str) -> Result<usize, FiltersError> {
    items
        .iter()
        .find(|(name, _)| name == role)
        .map(|(_, number)| *number)
        .ok_or_else(|| FiltersError::Invalid(format!("unnumbered role {role}")))
}

fn eqapo_ops<'a>(
    ops: impl IntoIterator<Item = &'a Op>,
    channel: &str,
    firs: &[(String, String)],
) -> Result<Vec<String>, FiltersError> {
    let mut lines = Vec::new();
    for op in ops {
        match op {
            Op::Peq {
                frequency,
                q,
                gain_db,
                ..
            } => lines.push(format!(
                "Filter: ON PK Fc {} Hz Gain {} dB Q {}",
                format_fixed(*frequency, 2, false),
                format_fixed(*gain_db, 2, false),
                format_fixed(*q, 4, false)
            )),
            Op::Fir { name, .. } | Op::FirLowRate { name, .. } => lines.push(format!(
                "Convolution: {}",
                firs.iter()
                    .find(|(key, _)| key == name)
                    .ok_or_else(|| FiltersError::Invalid(format!("missing FIR {name}")))?
                    .1
            )),
            Op::Gain { db, .. } if db.abs() >= 0.005 => {
                lines.push(format!("Preamp: {} dB", format_fixed(*db, 2, false)))
            }
            Op::Gain { .. } => {}
            Op::Invert { .. } => lines.push(format!("Copy: {channel}=-1.0*{channel}")),
            Op::Hp {
                frequency, kind, ..
            }
            | Op::Lp {
                frequency, kind, ..
            } => {
                let prefix = if matches!(op, Op::Hp { .. }) {
                    "HPQ"
                } else {
                    "LPQ"
                };
                for q in q_values(*kind)? {
                    lines.push(format!(
                        "Filter: ON {prefix} Fc {} Hz Q {}",
                        format_fixed(*frequency, 2, false),
                        format_fixed(*q, 4, false)
                    ));
                }
            }
            Op::Ap { frequency, q, .. } => lines.push(format!(
                "Filter: ON AP Fc {} Hz Q {}",
                format_fixed(*frequency, 2, false),
                format_fixed(*q, 4, false)
            )),
            Op::Delay { ms, .. } if *ms > 0.0 => {
                lines.push(format!("Delay: {} ms", format_fixed(*ms, 3, false)))
            }
            Op::Delay { .. } => {}
        }
    }
    Ok(lines)
}

struct SendGroup<'a> {
    ops: &'a [Op],
    signature: Vec<String>,
    members: Vec<&'a str>,
    membership: Vec<usize>,
}

struct BassGroup {
    sources: Vec<String>,
    signature: Vec<String>,
    channel: String,
}

struct ApoSupportGroup {
    support: String,
    common: Vec<Op>,
    signature: Vec<String>,
    members: Vec<usize>,
}

fn send_groups<'a>(
    plan: &'a FilterPlan,
    firs: &[(String, String)],
    lines: &mut Vec<String>,
) -> Result<Vec<SendGroup<'a>>, FiltersError> {
    // Compare rendered coefficients, so merging cannot change the writer's
    // existing Fc/Q rounding. Membership also guards hand-constructed plans
    // in which different sub outputs use different subsets of the inputs.
    let mut sends: Vec<SendGroup<'_>> = Vec::new();
    for (role, ops) in &plan.send_ops {
        let signature = eqapo_ops(ops, "VX", firs)?;
        let membership = plan
            .subs
            .iter()
            .map(|(_, feed)| feed.sources.iter().filter(|source| *source == role).count())
            .collect::<Vec<_>>();
        if let Some(group) = sends
            .iter_mut()
            .find(|group| group.signature == signature && group.membership == membership)
        {
            group.members.push(role);
        } else {
            sends.push(SendGroup {
                ops,
                signature,
                members: vec![role],
                membership,
            });
        }
    }
    if !sends.is_empty() {
        lines.extend([
            String::new(),
            "# 2) sum equal-XO sends, then filter once".into(),
        ]);
    }
    for (index, group) in sends.iter().enumerate() {
        let channel = format!("VX{}", index + 1);
        lines.push(format!(
            "Copy: {channel}={}",
            group
                .members
                .iter()
                .map(|role| virtual_channel("main", role))
                .collect::<Vec<_>>()
                .join("+")
        ));
        lines.push(format!("Channel: {channel}"));
        lines.extend(eqapo_ops(group.ops, &channel, firs)?);
    }
    Ok(sends)
}

fn bass_buses(
    plan: &FilterPlan,
    firs: &[(String, String)],
    sends: &[SendGroup<'_>],
    fixed: &[Vec<Op>],
    lines: &mut Vec<String>,
) -> Result<(), FiltersError> {
    let mut buses: Vec<BassGroup> = Vec::new();
    for (sub_index, (role, feed)) in plan.subs.iter().enumerate() {
        let prefix = feed
            .ops
            .iter()
            .take_while(|op| matches!(op, Op::Peq { fixed: false, .. }))
            .count();
        let signature = eqapo_ops(&feed.ops[..prefix], "VBASS", firs)?;
        let mut sources = Vec::new();
        for (index, group) in sends.iter().enumerate() {
            for _ in 0..group.membership[sub_index] {
                sources.push(format!("VX{}", index + 1));
            }
        }
        sources.extend(
            feed.sources
                .iter()
                .filter(|source| source.as_str() == "LFE")
                .map(|_| "VLFE".to_owned()),
        );
        let bus_index = if let Some(index) = buses
            .iter()
            .position(|bus| bus.sources == sources && bus.signature == signature)
        {
            index
        } else {
            let channel = format!("VBASS{}", buses.len() + 1);
            lines.extend([
                String::new(),
                format!(
                    "Copy: {channel}={}",
                    if sources.is_empty() {
                        "0.0".to_owned()
                    } else {
                        sources.join("+")
                    }
                ),
                format!("Channel: {channel}"),
            ]);
            lines.extend(eqapo_ops(&feed.ops[..prefix], &channel, firs)?);
            buses.push(BassGroup {
                sources,
                signature,
                channel,
            });
            buses.len() - 1
        };
        let channel = virtual_channel("sub", role);
        let factor = f64::from(feed.polarity) * 10_f64.powf(feed.gain_db / 20.0);
        // Keep the old six-place linear gain exactly, moving its application
        // after the common bass sum and PEQ.
        lines.extend([
            format!(
                "Copy: {channel}={}*{}",
                format_fixed(factor, 6, false),
                buses[bus_index].channel
            ),
            format!("Channel: {channel}"),
        ]);
        let ops = feed.ops[prefix..]
            .iter()
            .filter(|op| fixed[sub_index].is_empty() || !op.is_fixed())
            .cloned()
            .collect::<Vec<_>>();
        lines.extend(eqapo_ops(&ops, &channel, firs)?);
    }

    Ok(())
}

fn share_delay(
    plan: &FilterPlan,
    members: &[usize],
    firs: &[(String, String)],
) -> Result<(bool, Vec<Op>), FiltersError> {
    let delays = |index: usize| {
        plan.mimo[index]
            .ops
            .iter()
            .filter(|op| matches!(op, Op::Delay { fixed: false, .. }))
            .cloned()
            .collect::<Vec<_>>()
    };
    let common_delays = delays(members[0]);
    let delay_key = eqapo_ops(&common_delays, "VG", firs)?;
    for &index in members {
        if eqapo_ops(&delays(index), "VG", firs)? != delay_key {
            return Ok((false, common_delays));
        }
    }
    Ok((true, common_delays))
}

fn move_fixed(
    plan: &FilterPlan,
    path: &MimoFeed,
    main_fixed: &[(&str, Vec<Op>)],
    fixed: &[Vec<Op>],
) -> bool {
    main_fixed
        .iter()
        .find(|(role, _)| *role == path.support)
        .is_some_and(|(_, ops)| !ops.is_empty())
        || plan
            .subs
            .iter()
            .position(|(role, _)| *role == path.support)
            .is_some_and(|sub_index| !fixed[sub_index].is_empty())
}

fn support_groups_apo(
    plan: &FilterPlan,
    firs: &[(String, String)],
    main_fixed: &[(&str, Vec<Op>)],
    fixed: &[Vec<Op>],
    lines: &mut Vec<String>,
) -> Result<(), FiltersError> {
    // The export graph's support groups key on output, family and exact low
    // edge. This writer renders the shared HP (and an IIR path's Fsiso LP) at
    // two decimals and shares one VG channel among the paths of one support
    // whose rendered filters coincide, which only joins graph groups. Its
    // entry points take a FilterPlan, which may be built by hand, so it
    // buckets the plan's MIMO feeds by that rendered text itself; for a plan
    // from `ExportGraph::build` the buckets are the graph's groups joined by
    // rendered text.
    let mut groups: Vec<ApoSupportGroup> = Vec::new();
    for (index, path) in plan.mimo.iter().enumerate() {
        let common = path
            .ops
            .iter()
            .filter(|op| {
                matches!(
                    op,
                    Op::Hp { fixed: false, .. } | Op::Lp { fixed: false, .. }
                )
            })
            .cloned()
            .collect::<Vec<_>>();
        let signature = eqapo_ops(&common, "VG", firs)?;
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.support == path.support && group.signature == signature)
        {
            group.members.push(index);
        } else {
            groups.push(ApoSupportGroup {
                support: path.support.clone(),
                common,
                signature,
                members: vec![index],
            });
        }
    }
    for (group_index, group) in groups.iter().enumerate() {
        let (share_delay, common_delays) = share_delay(plan, &group.members, firs)?;
        for &index in &group.members {
            let path = &plan.mimo[index];
            let channel = path_channel(index);
            let move_fixed = move_fixed(plan, path, main_fixed, fixed);
            let private = path
                .ops
                .iter()
                .filter(|op| {
                    !(matches!(
                        op,
                        Op::Hp { fixed: false, .. } | Op::Lp { fixed: false, .. }
                    ) || (share_delay && matches!(op, Op::Delay { fixed: false, .. }))
                        || (move_fixed && op.is_fixed()))
                })
                .collect::<Vec<_>>();
            lines.extend([
                String::new(),
                format!("# support {} -> {}", path.input, path.support),
                format!("Channel: {channel}"),
            ]);
            lines.extend(eqapo_ops(private, &channel, firs)?);
        }
        let channel = format!("VG{}", group_index + 1);
        lines.extend([
            format!(
                "Copy: {channel}={}",
                group
                    .members
                    .iter()
                    .map(|&index| path_channel(index))
                    .collect::<Vec<_>>()
                    .join("+")
            ),
            format!("Channel: {channel}"),
        ]);
        if share_delay {
            lines.extend(eqapo_ops(&common_delays, &channel, firs)?);
        }
        lines.extend(eqapo_ops(&group.common, &channel, firs)?);
    }
    // Fold support sums into the ordinary output channels before applying the
    // speaker's fixed chain. config.txt then routes one channel per output.
    for role in &plan.outputs {
        let sub_index = plan.subs.iter().position(|(name, _)| name == role);
        let channel = virtual_channel(if sub_index.is_some() { "sub" } else { "main" }, role);
        let additions = groups
            .iter()
            .enumerate()
            .filter(|(_, group)| group.support == *role)
            .map(|(index, _)| format!("VG{}", index + 1))
            .collect::<Vec<_>>();
        if !additions.is_empty() {
            lines.push(format!("Copy: {channel}={channel}+{}", additions.join("+")));
        }
        let output_fixed = if let Some(index) = sub_index.filter(|&index| !fixed[index].is_empty())
        {
            Some(fixed[index].as_slice())
        } else {
            main_fixed
                .iter()
                .find(|(name, _)| *name == role)
                .map(|(_, ops)| ops.as_slice())
                .filter(|ops| !ops.is_empty())
        };
        if let Some(ops) = output_fixed {
            lines.push(format!("Channel: {channel}"));
            lines.extend(eqapo_ops(ops, &channel, firs)?);
        }
    }
    Ok(())
}

/// Build the ASCII Equalizer APO filter body.
pub fn eqapo_filters(
    plan: &FilterPlan,
    firs: &[(String, String)],
    note: &str,
) -> Result<String, FiltersError> {
    plan.check_structure()?;
    let mut lines = vec![
        "# SECS 2 calibration filters for Equalizer APO (generated - do not edit).".into(),
        "# Included by config.txt between the input Copy and the output Copy.".into(),
    ];
    if !note.is_empty() {
        lines.push(format!(
            "# {}",
            note.chars().filter(char::is_ascii).collect::<String>()
        ));
    }
    if !plan.pre_ops.is_empty() {
        lines.extend([
            String::new(),
            "# Common input high-pass (before MIMO copies)".into(),
        ]);
        for role in &plan.inputs {
            let channel = input_channel(role);
            lines.push(format!("Channel: {channel}"));
            lines.extend(eqapo_ops(&plan.pre_ops, &channel, firs)?);
        }
    }
    if !plan.mimo.is_empty() {
        lines.extend([
            String::new(),
            "# Raw input copies for MIMO support".into(),
            format!(
                "Copy: {}",
                plan.mimo
                    .iter()
                    .enumerate()
                    .map(|(index, path)| format!(
                        "{}={}",
                        path_channel(index),
                        virtual_channel("main", &path.input)
                    ))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        ]);
    }
    lines.extend([String::new(), "# 1) input correction (PEQ -> FIR)".into()]);
    for (role, ops) in &plan.input_ops {
        let channel = virtual_channel("main", role);
        let body = eqapo_ops(ops, &channel, firs)?;
        if !body.is_empty() {
            lines.push(format!("Channel: {channel}"));
            lines.extend(body);
        }
    }

    let sends = send_groups(plan, firs, &mut lines)?;
    let main_fixed = plan
        .main_ops
        .iter()
        .map(|(role, ops)| {
            (
                role.as_str(),
                ops.iter()
                    .filter(|op| op.is_fixed())
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    lines.extend([String::new(), "# 3) main output paths".into()]);
    for (role, ops) in &plan.main_ops {
        let channel = virtual_channel("main", role);
        let body = eqapo_ops(ops.iter().filter(|op| !op.is_fixed()), &channel, firs)?;
        if !body.is_empty() {
            lines.push(format!("Channel: {channel}"));
            lines.extend(body);
        }
    }
    if !plan.lfe_ops.is_empty() {
        lines.extend([
            String::new(),
            "# 4) LFE input".into(),
            "Channel: VLFE".into(),
        ]);
        lines.extend(eqapo_ops(&plan.lfe_ops, "VLFE", firs)?);
    }

    // Fixed sub filters can move past the final sum only if every contributing
    // support uses the same filters. make_plan establishes this invariant;
    // the check keeps the public writer safe for independently built plans.
    let fixed: Vec<Vec<Op>> = plan
        .subs
        .iter()
        .map(|(role, feed)| {
            let filters = feed
                .ops
                .iter()
                .filter(|op| op.is_fixed())
                .cloned()
                .collect::<Vec<_>>();
            if plan
                .mimo
                .iter()
                .filter(|path| path.support == *role)
                .all(|path| {
                    path.ops
                        .iter()
                        .filter(|op| op.is_fixed())
                        .eq(filters.iter())
                })
            {
                filters
            } else {
                Vec::new()
            }
        })
        .collect();
    bass_buses(plan, firs, &sends, &fixed, &mut lines)?;

    support_groups_apo(plan, firs, &main_fixed, &fixed, &mut lines)?;
    lines.extend([String::new(), "Channel: all".into()]);
    Ok(lines.join("\n") + "\n")
}

fn guarded(var: &str, count: &str, line: String) -> [String; 3] {
    [
        format!("If: {var} >= 1 && {var} <= {count}"),
        format!("  {line}"),
        "EndIf:".into(),
    ]
}

/// Build the top-level ASCII Equalizer APO `config.txt`.
pub fn eqapo_config(
    plan: &FilterPlan,
    include: &str,
    preamp_db: f64,
    in_num: &[(String, usize)],
    out_num: &[(String, usize)],
    latency_ms: Option<f64>,
) -> Result<String, FiltersError> {
    eqapo_config_at(
        plan,
        include,
        preamp_db,
        in_num,
        out_num,
        latency_ms,
        SAMPLE_RATE,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn eqapo_config_at(
    plan: &FilterPlan,
    include: &str,
    preamp_db: f64,
    in_num: &[(String, usize)],
    out_num: &[(String, usize)],
    latency_ms: Option<f64>,
    output_rate: u32,
    device: Option<&DeviceChannels>,
) -> Result<String, FiltersError> {
    plan.check_structure()?;
    let mut rows = plan
        .inputs
        .iter()
        .map(|role| {
            Ok(format!(
                "#   {role:<6} input {:>2}{}",
                map_number(in_num, role)?,
                if plan.outputs.iter().any(|item| item == role) {
                    format!("   output {:>2}", map_number(out_num, role)?)
                } else {
                    String::new()
                }
            ))
        })
        .collect::<Result<Vec<_>, FiltersError>>()?;
    rows.extend(
        plan.outputs
            .iter()
            .filter(|role| !plan.inputs.iter().any(|item| item == *role))
            .map(|role| {
                Ok(format!(
                    "#   {role:<6}            output {:>2}",
                    map_number(out_num, role)?
                ))
            })
            .collect::<Result<Vec<_>, FiltersError>>()?,
    );
    let mut lines = vec!["# SECS 2 calibration - Equalizer APO config (generated)".into(),
        "# Copy everything in this folder into the Equalizer APO config folder".into(),
        "# (C:\\Program Files\\EqualizerAPO\\config) - keep the old config.txt somewhere first.".into(),
        format!("# Device format: {output_rate} Hz (the FIR wav files are {} kHz). Speaker setup: enough channels for the numbers below.", format_rate_khz(output_rate)), "#".into(),
        "# Default channel numbers (1 = first channel of the device, Windows order FL FR FC LFE BL BR SL SR ...):".into()];
    if let Some(device) = device {
        lines[3] = format!(
            "# Device format: {output_rate} Hz (the FIR wav files are {} kHz). Speaker setup: {}.",
            format_rate_khz(output_rate),
            device.layout.name_en
        );
        lines[5] = format!(
            "# Default channel numbers (1 = first channel of the device): inputs follow the Windows {} speaker setup, outputs the outputs set in the SECS system step.",
            device.layout.name_en
        );
    }
    lines.extend(rows);
    if let Some(ms) = latency_ms {
        lines.push(format!("# Latency of the filters: {} ms (video: delay the picture or set the player audio offset).", format_fixed(ms, 1, false)));
    }
    lines.extend([String::new(), "# ==== EDIT ONLY THE CHANNEL NUMBERS BELOW: device channel number of each SECS input / output (0 = not used) ====".into()]);
    // F11: Equalizer APO's expression parser accepts one assignment per Eval.
    // A semicolon-separated list fails before the routing variables are set.
    for role in &plan.inputs {
        lines.push(format!("Eval: in{role} = {}", map_number(in_num, role)?));
    }
    for role in &plan.outputs {
        lines.push(format!("Eval: out{role} = {}", map_number(out_num, role)?));
    }
    lines.extend(["# ==== do not edit below ====".into(), String::new(), "# Headroom for the largest boost of the correction (avoids clipping).".into(), "Channel: all".into(),
        if preamp_db > 0.0 { format!("Preamp: -{} dB", format_fixed(preamp_db, 1, false)) } else { "Preamp: 0.0 dB".into() }, String::new(),
        "# Inputs: start silent, then copy each device channel that exists (a missing channel stays silent).".into(),
        format!("Copy: {}", plan.inputs.iter().map(|role| format!("{}=0.0", input_channel(role))).collect::<Vec<_>>().join(" "))]);
    for role in &plan.inputs {
        lines.extend(guarded(
            &format!("in{role}"),
            "inputChannelCount",
            format!("Copy: {}=`in{role}`", input_channel(role)),
        ));
    }
    lines.extend([String::new(), format!("Include: {include}"), String::new(), "# Outputs: clear the input channels first (no raw signal leaks), then write each SECS output.".into()]);
    for role in &plan.inputs {
        lines.extend(guarded(
            &format!("in{role}"),
            "outputChannelCount",
            format!("Copy: `in{role}`=0.0"),
        ));
    }
    for role in &plan.outputs {
        let own = if plan.subs.iter().any(|(name, _)| name == role) {
            virtual_channel("sub", role)
        } else {
            virtual_channel("main", role)
        };
        let source = own;
        lines.extend(guarded(
            &format!("out{role}"),
            "outputChannelCount",
            format!("Copy: `out{role}`={source}"),
        ));
    }
    lines.push("Channel: all".into());
    Ok(lines.join("\n") + "\n")
}

/// Build the Korean Equalizer APO application guide.
pub fn eqapo_guide(
    plan: &FilterPlan,
    in_num: &[(String, usize)],
    out_num: &[(String, usize)],
    sub_dir: &str,
    mode_label: &str,
    latency_ms: Option<f64>,
    preamp_db: f64,
) -> String {
    eqapo_guide_at(
        plan,
        in_num,
        out_num,
        sub_dir,
        mode_label,
        latency_ms,
        preamp_db,
        SAMPLE_RATE,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn eqapo_guide_at(
    plan: &FilterPlan,
    in_num: &[(String, usize)],
    out_num: &[(String, usize)],
    sub_dir: &str,
    mode_label: &str,
    latency_ms: Option<f64>,
    preamp_db: f64,
    output_rate: u32,
    device: Option<&DeviceChannels>,
) -> String {
    let mut lines = vec![format!("SECS 2 보정 → Equalizer APO ({mode_label})"), String::new(), "■ 적용 순서".into(),
        "1. Equalizer APO 를 설치하고 Configurator 에서 쓸 출력 장치(오디오 인터페이스)에 체크한 뒤 재부팅합니다.".into(),
        "2. 윈도우 소리 설정에서 그 장치의 형식을 48000 Hz 로, 스피커 구성을 아래 번호가 다 들어가는 채널 수로 맞춥니다.".into(),
        "   (FIR wav 가 48 kHz 라 샘플레이트가 다르면 FIR 이 빠집니다.)".into(),
        "3. C:\\Program Files\\EqualizerAPO\\config 의 config.txt 를 다른 이름으로 보관합니다(예: config_old.txt).".into(),
        format!("4. 이 폴더 안의 것(config.txt 와 {sub_dir} 폴더)을 그대로 C:\\Program Files\\EqualizerAPO\\config 에 복사합니다."),
        "5. 끝 — EqAPO 는 저장하면 바로 다시 읽습니다. Editor 를 열어 config.txt 에 빨간 줄(오류)이 없는지 봅니다.".into(), String::new(),
        "■ 채널 번호(장치 채널, 1부터 — 윈도우 순서 FL FR FC LFE BL BR SL SR …)".into(), "   역할    입력  출력  윈도우 이름".into()];
    if output_rate != SAMPLE_RATE {
        lines[4] = format!(
            "2. 윈도우 소리 설정에서 그 장치의 형식을 {output_rate} Hz로, 스피커 구성을 아래 번호가 모두 들어가는 채널 수로 맞추십시오."
        );
        lines[5] = format!(
            "   (필터 파일은 {} kHz용이므로 샘플레이트가 다르면 적용되지 않습니다.)",
            format_rate_khz(output_rate)
        );
    }
    if let Some(device) = device {
        lines[4] = format!(
            "2. 윈도우 소리 설정에서 그 장치의 형식을 {output_rate} Hz로, 스피커 구성을 {}로 맞추십시오.",
            device.layout.name_ko
        );
        lines[10] = format!(
            "■ 채널 번호(장치 채널, 1부터. 입력은 윈도우 {} 배치의 채널, 출력은 SECS 시스템 단계에서 정한 출력)",
            device.layout.name_ko
        );
        lines[11] = "   역할    입력        출력".into();
    }
    for role in plan.inputs.iter().chain(
        plan.outputs
            .iter()
            .filter(|role| !plan.inputs.iter().any(|item| item == *role)),
    ) {
        let input = in_num
            .iter()
            .find(|(name, _)| name == role)
            .map_or("   -".into(), |(_, n)| format!("{n:4}"));
        let output = out_num
            .iter()
            .find(|(name, _)| name == role)
            .map_or("   -".into(), |(_, n)| format!("{n:4}"));
        if let Some(device) = device {
            let name = |number: Option<usize>, missing: &str| {
                number.map_or_else(String::new, |number| {
                    device
                        .layout
                        .windows_names
                        .get(number - 1)
                        .copied()
                        .unwrap_or(missing)
                        .to_owned()
                })
            };
            let input_number = in_num
                .iter()
                .find(|(name, _)| name == role)
                .map(|(_, number)| *number);
            let output_number = out_num
                .iter()
                .find(|(name, _)| name == role)
                .map(|(_, number)| *number);
            let row = format!(
                "   {role:<6} {input} {:<5} {output} {}",
                name(input_number, "-"),
                name(output_number, "-")
            );
            lines.push(row.trim_end().to_owned());
        } else {
            lines.push(format!(
                "   {role:<6} {input}  {output}  {}",
                windows_name(role, plan)
            ));
        }
    }
    lines.extend(["   배선이 다르면 config.txt 맨 위 입력·출력 Eval 줄의 숫자만 고칩니다(0 = 안 씀, 장치에 없는 번호는 저절로 건너뜀):".into(),
        "   · 입력: \"Eval: inL = 1\" — 그 소리가 들어오는 장치 채널".into(), "   · 출력: \"Eval: outL = 1\" — 그 스피커가 꽂힌 장치 채널".into(),
        format!("   필터 본체({sub_dir} 폴더 안)는 고치지 않습니다."), String::new(), "■ 알아 둘 것".into(),
        format!("· 머리 여유: 보정의 가장 큰 부스트만큼 Preamp 를 {} dB 낮춰 두었습니다(클리핑 방지). 앰프·인터페이스 볼륨으로 레벨을 다시 맞춥니다.", format_fixed(preamp_db, 1, false)),
        "· 기존 EQ·룸 보정(다른 config 파일, 플레이어 EQ, 장치 드라이버의 베이스 관리·업믹스)은 끕니다 — 겹치면 보정이 틀어집니다.".into()]);
    if let Some(ms) = latency_ms {
        lines.push(format!(
            "· 지연: 필터 {} ms. 영상은 플레이어의 오디오 지연으로 맞춥니다.",
            format_fixed(ms, 1, false)
        ));
    }
    if !plan.lfe_ops.is_empty() {
        lines.push("· LFE 입력은 +10 dB, 120 Hz 로우패스 뒤 모든 서브로 갑니다(돌비 재생 표준). 머리 여유에는 넣지 않았습니다 — 영화에서 서브가 찢어지면 config.txt 의 Preamp 를 더 낮춥니다.".into());
    }
    lines.join("\n") + "\n"
}

fn db(value: f64) -> String {
    let rounded = round_ndigits(value, 2) + 0.0;
    format_fixed(rounded, 2, true)
}
fn format_rate_khz(rate: u32) -> String {
    if rate.is_multiple_of(1000) {
        (rate / 1000).to_string()
    } else {
        format!("{:.1}", f64::from(rate) / 1000.0)
    }
}
fn text_ops(
    ops: &[Op],
    firs: &[(String, String)],
    output_rate: u32,
) -> Result<Vec<String>, FiltersError> {
    let mut lines = Vec::new();
    let mut peq = 0;
    for op in ops {
        let tag = if op.is_fixed() { " (고정)" } else { "" };
        match op {
            Op::Peq {
                frequency,
                q,
                gain_db,
                ..
            } => {
                peq += 1;
                lines.push(format!(
                    "  PEQ {peq:<3}  {:>9} Hz   Q {:>7}   {:>7} dB{tag}",
                    format_fixed(*frequency, 2, false),
                    format_fixed(*q, 3, false),
                    db(*gain_db)
                ));
            }
            Op::Fir { name, taps, .. } => lines.push(format!(
                "  FIR      {} ({} 탭, {} kHz)",
                firs.iter()
                    .find(|(key, _)| key == name)
                    .ok_or_else(|| FiltersError::Invalid(format!("missing FIR {name}")))?
                    .1,
                grouped(secs_dsp::rate::taps_at(taps.len(), output_rate)),
                format_rate_khz(output_rate)
            )),
            Op::FirLowRate {
                name,
                taps_low,
                fs_low,
                ..
            } => lines.push(format!(
                "  FIR      {} ({} 탭, {} kHz)",
                firs.iter()
                    .find(|(key, _)| key == name)
                    .ok_or_else(|| FiltersError::Invalid(format!("missing FIR {name}")))?
                    .1,
                grouped(
                    (taps_low.len() as f64 * (f64::from(output_rate) / fs_low)).ceil() as usize
                ),
                format_rate_khz(output_rate)
            )),
            Op::Gain { db: value, .. } => lines.push(format!("  게인     {} dB", db(*value))),
            Op::Invert { .. } => lines.push("  극성     반전".into()),
            Op::Hp {
                frequency, kind, ..
            }
            | Op::Lp {
                frequency, kind, ..
            } => lines.push(format!(
                "  {}       {} {}   {:>9} Hz{tag}",
                if matches!(op, Op::Hp { .. }) {
                    "HP"
                } else {
                    "LP"
                },
                &kind.name()[..2],
                &kind.name()[2..],
                format_fixed(*frequency, 2, false)
            )),
            Op::Ap { frequency, q, .. } => lines.push(format!(
                "  올패스   {:>9} Hz   Q {:>7}   (2차)",
                format_fixed(*frequency, 2, false),
                format_fixed(*q, 3, false)
            )),
            Op::Delay { ms, .. } => lines.push(format!(
                "  딜레이   {} ms ({} 샘플 @ {} kHz)",
                format_fixed(*ms, 3, false),
                secs_dsp::rate::delay_samples(*ms, output_rate),
                format_rate_khz(output_rate)
            )),
        }
    }
    Ok(if lines.is_empty() {
        vec!["  (없음)".into()]
    } else {
        lines
    })
}

/// Build the human-readable Korean filter-value text.
pub fn filter_text(
    plan: &FilterPlan,
    firs: &[(String, String)],
    title: &str,
    info: &[String],
) -> Result<String, FiltersError> {
    filter_text_at(plan, firs, title, info, SAMPLE_RATE)
}

fn filter_text_at(
    plan: &FilterPlan,
    firs: &[(String, String)],
    title: &str,
    info: &[String],
    output_rate: u32,
) -> Result<String, FiltersError> {
    plan.check_structure()?;
    let mut lines = vec![title.into()];
    lines.extend_from_slice(info);
    lines.extend([
        String::new(),
        "필터는 위에서 아래 순서로 겁니다.".into(),
        "· PEQ = 피킹(RBJ 바이쿼드): 중심 주파수 · Q · 게인".into(),
    ]);
    if !plan.send_ops.is_empty() || !plan.subs.is_empty() {
        lines.extend(["· HP · LP: LR 24 = 링크위츠-라일리 24 dB/oct(버터워스 2차 Q 0.7071 두 개), LR 12 = 2차 Q 0.5 하나, LR 48 = 버터워스 4차 두 번, BW = 버터워스".into(), "· 올패스 = 2차 올패스: 중심 주파수 · Q".into()]);
    }
    lines.extend([
        format!(
            "· FIR = 같은 폴더의 wav({} kHz, 32비트 float 모노)",
            format_rate_khz(output_rate)
        ),
        String::new(),
        "[신호 흐름]".into(),
    ]);
    if !plan.send_ops.is_empty() {
        lines.extend([
            "  입력 → 입력 보정(PEQ → FIR) ─┬─ 메인 경로(게인 → XO PEQ → HP → 딜레이) → 메인 출력"
                .into(),
            "                                └─ 서브 센드(LP) → 서브 버스".into(),
        ]);
    } else {
        lines.push("  채널마다: 입력 → PEQ → FIR → 게인 → 딜레이 → 출력".into());
    }
    if !plan.lfe_ops.is_empty() {
        lines.push("  LFE 입력 → 게인 → LP → 서브 버스".into());
    }
    if !plan.subs.is_empty() {
        lines.push("  서브 버스: 센드 합 × 서브별 게인 · 극성 → 버스 PEQ → 고정 필터 → 올패스 → 딜레이 → 서브 출력".into());
    }
    if !plan.mimo.is_empty() {
        lines.push(
            "  MIMO 서포트: 입력 원신호(입력 보정 전) → 경로 필터 → 서포트 스피커 출력에 더함"
                .into(),
        );
    }
    for op in &plan.pre_ops {
        if let Op::Hp { frequency, .. } = op {
            lines.push(format!(
                "  극저역 보호(수동, 모든 입력, LFE 포함)  {} Hz · 버터워스 48 dB/oct",
                format_fixed(*frequency, 2, false)
            ));
        }
    }
    let rc_only = plan.send_ops.is_empty() && plan.subs.is_empty() && plan.mimo.is_empty();
    for (role, input) in &plan.input_ops {
        lines.push(String::new());
        if rc_only {
            lines.push(format!("== {role} =="));
            let mut ops = input.clone();
            ops.extend_from_slice(find_ops(&plan.main_ops, role).ok_or_else(|| {
                FiltersError::Invalid(format!("missing main operations for input {role}"))
            })?);
            lines.extend(text_ops(&ops, firs, output_rate)?);
        } else {
            lines.extend([format!("== 메인 {role} =="), "입력 보정".into()]);
            lines.extend(text_ops(input, firs, output_rate)?);
            lines.push("메인 경로".into());
            lines.extend(text_ops(
                find_ops(&plan.main_ops, role).ok_or_else(|| {
                    FiltersError::Invalid(format!("missing main operations for input {role}"))
                })?,
                firs,
                output_rate,
            )?);
            if let Some(send) = find_ops(&plan.send_ops, role) {
                lines.push("서브 센드".into());
                lines.extend(text_ops(send, firs, output_rate)?);
            }
        }
    }
    if !plan.lfe_ops.is_empty() {
        lines.extend([String::new(), "== LFE 입력 ==".into()]);
        lines.extend(text_ops(&plan.lfe_ops, firs, output_rate)?);
    }
    for (role, feed) in &plan.subs {
        let source = if feed.sources.is_empty() {
            "(없음 — 무음)".into()
        } else {
            feed.sources
                .iter()
                .map(|item| {
                    if item == "LFE" {
                        item.clone()
                    } else {
                        format!("{item} 센드")
                    }
                })
                .collect::<Vec<_>>()
                .join(" · ")
        };
        lines.extend([
            String::new(),
            format!("== 서브 {role} =="),
            format!("  입력     {source} 의 합"),
            format!("  게인     {} dB", db(feed.gain_db)),
            format!(
                "  극성     {}",
                if feed.polarity > 0 {
                    "정상"
                } else {
                    "반전"
                }
            ),
        ]);
        lines.extend(text_ops(&feed.ops, firs, output_rate)?);
    }
    for (index, path) in plan.mimo.iter().enumerate() {
        lines.extend([
            String::new(),
            format!(
                "== MIMO 서포트 {}: 입력 {} → 스피커 {} 출력에 더함 ==",
                index + 1,
                path.input,
                path.support
            ),
        ]);
        lines.extend(text_ops(&path.ops, firs, output_rate)?);
    }
    Ok(lines.join("\n") + "\n")
}

type FirNames = Vec<(String, String)>;
type ExportFiles = Vec<(String, Vec<u8>)>;

fn fir_files_reported(
    plan: &FilterPlan,
    prefix: &str,
    output_rate: u32,
    made: &dyn Fn(u64, u64),
) -> Result<(FirNames, ExportFiles), FiltersError> {
    let files = secs_graph::emit::fir_files_reported(plan, prefix, output_rate, made)
        .map_err(|error| FiltersError::Invalid(error.to_string()))?;
    let names = plan
        .firs()
        .into_iter()
        .zip(&files)
        .map(|((stem, _), (filename, _))| (stem.to_owned(), filename.clone()))
        .collect();
    Ok((names, files))
}

fn utf8_bom(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xef, 0xbb, 0xbf];
    bytes.extend_from_slice(text.as_bytes());
    bytes
}
fn ensure_safe_component(name: &str) -> Result<String, FiltersError> {
    guard::safe_component(name).map_err(|error| FiltersError::Invalid(error.to_string()))
}

fn write_bundle_observed_reported(
    root: &Path,
    files: &[(PathBuf, Vec<u8>)],
    entry: &Path,
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
    written: &dyn Fn(u64, u64),
    installed: &dyn Fn(u64, u64),
) -> Result<secs_graph::files::BundleInstall, std::io::Error> {
    let total = files.iter().fold(0_u64, |total, (_, bytes)| {
        total
            .checked_add(u64::try_from(bytes.len()).expect("one file length fits in u64"))
            .expect("resident bundle bytes fit in u64")
    });
    if total != 0 {
        written(0, total);
    }
    let done = std::cell::Cell::new(0_u64);
    let install_total =
        u64::try_from(files.len()).expect("the resident bundle file count fits in u64");
    let installation = write_bundle_observed(
        root,
        files,
        entry,
        &|index, path| {
            after_stage_write(index, path)?;
            if total != 0 {
                let next = done
                    .get()
                    .checked_add(
                        u64::try_from(files[index].1.len()).expect("one file length fits in u64"),
                    )
                    .expect("staged bundle bytes do not exceed the total");
                done.set(next);
                written(next, total);
            }
            Ok(())
        },
        &|index, _| {
            if install_total != 0 {
                installed(
                    u64::try_from(index).expect("the installed file count fits in u64"),
                    install_total,
                );
            }
            Ok(())
        },
    )?;
    if install_total != 0 {
        installed(install_total, install_total);
    }
    Ok(installation)
}

/// Write a filter-value text file and its FIR WAV files.
///
/// This plain variant returns the files and discards a leftover-backup warning.
pub fn write_text(
    plan: &FilterPlan,
    out: &Path,
    file_name: &str,
    wav_prefix: &str,
    title: &str,
    info: &[String],
) -> Result<Vec<PathBuf>, FiltersError> {
    Ok(write_text_observed_at(
        plan,
        out,
        file_name,
        wav_prefix,
        title,
        info,
        SAMPLE_RATE,
        &|_, _| {},
        &|_, _| {},
        &|_, _| Ok(()),
        &|_, _| {},
    )?
    .files)
}

/// Audit-only staging seam invoked after each complete staged file.
#[doc(hidden)]
pub fn write_text_observed(
    plan: &FilterPlan,
    out: &Path,
    file_name: &str,
    wav_prefix: &str,
    title: &str,
    info: &[String],
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
) -> Result<Installed, FiltersError> {
    write_text_observed_at(
        plan,
        out,
        file_name,
        wav_prefix,
        title,
        info,
        SAMPLE_RATE,
        &|_, _| {},
        &|_, _| {},
        after_stage_write,
        &|_, _| {},
    )
}

#[allow(clippy::too_many_arguments)]
fn write_text_observed_at(
    plan: &FilterPlan,
    out: &Path,
    file_name: &str,
    wav_prefix: &str,
    title: &str,
    info: &[String],
    output_rate: u32,
    made: &dyn Fn(u64, u64),
    written: &dyn Fn(u64, u64),
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
    installed: &dyn Fn(u64, u64),
) -> Result<Installed, FiltersError> {
    if file_name.contains(['/', '\\', '\0']) || matches!(file_name, "." | "..") {
        return Err(FiltersError::Invalid(format!(
            "unsafe text filename {file_name:?}"
        )));
    }
    let prefix = format!("{}_", ensure_safe_component(wav_prefix)?);
    validate_plan_delays(plan)?;
    let (firs, wavs) = fir_files_reported(plan, &prefix, output_rate, made)?;
    let text = utf8_bom(&filter_text_at(plan, &firs, title, info, output_rate)?);
    let entry = PathBuf::from(file_name);
    let mut bundle = wavs
        .iter()
        .map(|(name, bytes)| (PathBuf::from(name), bytes.clone()))
        .collect::<Vec<_>>();
    bundle.push((entry.clone(), text));
    let installed = write_bundle_observed_reported(
        out,
        &bundle,
        &entry,
        after_stage_write,
        written,
        installed,
    )?;
    let path = out.join(file_name);
    let mut written = vec![path];
    written.extend(wavs.into_iter().map(|(name, _)| out.join(name)));
    Ok(Installed {
        files: written,
        leftover_backup: installed.leftover_backup,
    })
}

/// Write a complete Equalizer APO folder.
///
/// This plain variant returns the files and discards a leftover-backup warning.
pub fn write_eqapo(
    plan: &FilterPlan,
    out: &Path,
    name: &str,
    mode_label: &str,
    note: &str,
    latency_ms: Option<f64>,
) -> Result<Vec<PathBuf>, FiltersError> {
    Ok(write_eqapo_observed_at(
        plan,
        out,
        name,
        mode_label,
        note,
        latency_ms,
        SAMPLE_RATE,
        None,
        &|_, _| {},
        &|_, _| {},
        &|_, _| Ok(()),
        &|_, _| {},
    )?
    .files)
}

/// Audit-only staging seam invoked after each complete staged file.
#[doc(hidden)]
pub fn write_eqapo_observed(
    plan: &FilterPlan,
    out: &Path,
    name: &str,
    mode_label: &str,
    note: &str,
    latency_ms: Option<f64>,
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
) -> Result<Installed, FiltersError> {
    write_eqapo_observed_at(
        plan,
        out,
        name,
        mode_label,
        note,
        latency_ms,
        SAMPLE_RATE,
        None,
        &|_, _| {},
        &|_, _| {},
        after_stage_write,
        &|_, _| {},
    )
}

#[allow(clippy::too_many_arguments)]
fn write_eqapo_observed_at(
    plan: &FilterPlan,
    out: &Path,
    name: &str,
    mode_label: &str,
    note: &str,
    latency_ms: Option<f64>,
    output_rate: u32,
    device: Option<&DeviceChannels>,
    made: &dyn Fn(u64, u64),
    written: &dyn Fn(u64, u64),
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
    installed: &dyn Fn(u64, u64),
) -> Result<Installed, FiltersError> {
    let safe = ensure_safe_component(name)?;
    validate_plan_delays(plan)?;
    let sub = out.join(&safe);
    let (firs, wavs) = fir_files_reported(plan, &format!("{safe}_"), output_rate, made)?;
    let body = eqapo_filters(plan, &firs, note)?.into_bytes();
    let fallback = device
        .is_none()
        .then(|| windows_channels(plan))
        .transpose()?;
    let (inputs, outputs) = match device {
        Some(device) => (device.inputs.as_slice(), device.outputs.as_slice()),
        None => {
            let (inputs, outputs) = fallback
                .as_ref()
                .expect("fallback channels were built without a device layout");
            (inputs.as_slice(), outputs.as_slice())
        }
    };
    let preamp = secs_graph::headroom_db_half_db(plan)?;
    let config = eqapo_config_at(
        plan,
        &format!("{safe}\\{safe}.txt"),
        preamp,
        inputs,
        outputs,
        latency_ms,
        output_rate,
        device,
    )?
    .into_bytes();
    let guide = utf8_bom(&eqapo_guide_at(
        plan,
        inputs,
        outputs,
        &safe,
        mode_label,
        latency_ms,
        preamp,
        output_rate,
        device,
    ));
    let body_relative = PathBuf::from(&safe).join(format!("{safe}.txt"));
    let guide_relative = PathBuf::from(EQAPO_GUIDE);
    let config_relative = PathBuf::from("config.txt");
    let mut bundle = wavs
        .iter()
        .map(|(filename, bytes)| (PathBuf::from(&safe).join(filename), bytes.clone()))
        .collect::<Vec<_>>();
    bundle.extend([
        (body_relative.clone(), body),
        (guide_relative.clone(), guide),
        (config_relative.clone(), config),
    ]);
    let installed = write_bundle_observed_reported(
        out,
        &bundle,
        &config_relative,
        after_stage_write,
        written,
        installed,
    )?;
    let config_path = out.join(&config_relative);
    let body_path = out.join(&body_relative);
    let guide_path = out.join(&guide_relative);
    let mut written = vec![config_path, body_path, guide_path];
    written.extend(wavs.into_iter().map(|(name, _)| sub.join(name)));
    Ok(Installed {
        files: written,
        leftover_backup: installed.leftover_backup,
    })
}

/// Calibration-level filter-value export wrapper.
pub fn export_filter_text(
    run: &FilterRun<'_>,
    folder: &Path,
) -> Result<Vec<PathBuf>, FiltersError> {
    export_filter_text_with_options(run, folder, &Options::default())
}

/// Export filter values at an explicit output rate.
///
/// This plain variant returns the files and discards a leftover-backup warning.
pub fn export_filter_text_with_options(
    run: &FilterRun<'_>,
    folder: &Path,
    options: &Options,
) -> Result<Vec<PathBuf>, FiltersError> {
    Ok(export_filter_text_observed_with_options(run, folder, options)?.files)
}

/// Export filter values and report an undeletable backup.
pub fn export_filter_text_observed_with_options(
    run: &FilterRun<'_>,
    folder: &Path,
    options: &Options,
) -> Result<Installed, FiltersError> {
    export_filter_text_reported(run, folder, options, &|_, _| {}, &|_, _| {}, &|_, _| {})
}

/// Exports filter values while reporting FIR files made, staged bytes written,
/// and files moved into place.
pub fn export_filter_text_reported(
    run: &FilterRun<'_>,
    folder: &Path,
    options: &Options,
    made: &dyn Fn(u64, u64),
    written: &dyn Fn(u64, u64),
    installed: &dyn Fn(u64, u64),
) -> Result<Installed, FiltersError> {
    validate_options(options, false)?;
    if let Some(block) = filter_export_block(
        ExportKind::FilterText,
        !run.chain.subs.is_empty(),
        run.mimo.is_some(),
    ) {
        return Err(FiltersError::Scope(block));
    }
    validate_run(run)?;
    let graph = ExportGraph::build(run.chain, run.mimo, LfeChoice::DOLBY)?;
    let mode = run.mode;
    let info = vec![
        format!(
            "만든 때 {} · 전체 지연 {} ms · {}",
            run.stamp,
            format_fixed(run.latency_ms, 1, false),
            run.rc_pieces.join(" · ")
        ),
        format!(
            "샘플레이트 {} Hz(FIR wav · 딜레이 샘플 수 기준)",
            options.output_rate
        ),
    ];
    write_text_observed_at(
        graph.plan(),
        folder,
        &format!("SECS 필터 {}.txt", run.label),
        &format!("secs_{mode}"),
        &format!("SECS 2 보정 필터 — {}", run.label),
        &info,
        options.output_rate,
        made,
        written,
        &|_, _| Ok(()),
        installed,
    )
}

/// Calibration-level Equalizer APO export wrapper.
pub fn export_eqapo(run: &FilterRun<'_>, folder: &Path) -> Result<Vec<PathBuf>, FiltersError> {
    export_eqapo_with_options(run, folder, &Options::default())
}

/// Export Equalizer APO files at an explicit output rate.
///
/// This plain variant returns the files and discards a leftover-backup warning.
pub fn export_eqapo_with_options(
    run: &FilterRun<'_>,
    folder: &Path,
    options: &Options,
) -> Result<Vec<PathBuf>, FiltersError> {
    Ok(export_eqapo_observed_with_options(run, folder, options)?.files)
}

/// Export Equalizer APO files and report an undeletable backup.
pub fn export_eqapo_observed_with_options(
    run: &FilterRun<'_>,
    folder: &Path,
    options: &Options,
) -> Result<Installed, FiltersError> {
    export_eqapo_observed_with_channels(run, folder, options, None)
}

/// Export Equalizer APO files with optional system-stage output channels.
///
/// Invalid, incomplete, or unrepresentable output tables retain the same
/// channel numbers and text as [`export_eqapo_observed_with_options`].
pub fn export_eqapo_observed_with_channels(
    run: &FilterRun<'_>,
    folder: &Path,
    options: &Options,
    outputs: Option<&[(String, usize)]>,
) -> Result<Installed, FiltersError> {
    export_eqapo_reported(
        run,
        folder,
        options,
        outputs,
        &|_, _| {},
        &|_, _| {},
        &|_, _| {},
    )
}

/// Exports Equalizer APO files while reporting FIR files made, staged bytes
/// written, and files moved into place.
pub fn export_eqapo_reported(
    run: &FilterRun<'_>,
    folder: &Path,
    options: &Options,
    outputs: Option<&[(String, usize)]>,
    made: &dyn Fn(u64, u64),
    written: &dyn Fn(u64, u64),
    installed: &dyn Fn(u64, u64),
) -> Result<Installed, FiltersError> {
    validate_options(options, false)?;
    if let Some(block) = filter_export_block(
        ExportKind::EqualizerApo,
        !run.chain.subs.is_empty(),
        run.mimo.is_some(),
    ) {
        return Err(FiltersError::Scope(block));
    }
    validate_run(run)?;
    let graph = ExportGraph::build(run.chain, run.mimo, LfeChoice::DOLBY)?;
    let device = outputs
        .map(|outputs| device_channels(graph.plan(), outputs))
        .transpose()?
        .flatten();
    let mode = run.mode;
    write_eqapo_observed_at(
        graph.plan(),
        folder,
        &format!("secs_{mode}"),
        run.label,
        run.note,
        Some(run.latency_ms),
        options.output_rate,
        device.as_ref(),
        made,
        written,
        &|_, _| Ok(()),
        installed,
    )
}

#[derive(serde::Serialize)]
struct ConvolutionRouting<'a> {
    schema: u32,
    sample_rate: u32,
    length: usize,
    format: &'static str,
    headroom_db: f64,
    inputs: &'a [String],
    outputs: &'a [String],
    paths: Vec<ConvolutionRoute>,
}

#[derive(serde::Serialize)]
struct ConvolutionRoute {
    input: String,
    output: String,
    wav: String,
    csv: String,
    peak_gain_db: f64,
    delay_ms: f64,
}

fn convolution_grid(rate: u32) -> Vec<f64> {
    let end = f64::from(rate) / 2.0;
    let mut frequencies = Vec::new();
    let mut index = 0_u32;
    loop {
        let frequency = 10.0 * 2_f64.powf(f64::from(index) / 48.0);
        if frequency >= end {
            break;
        }
        frequencies.push(frequency);
        index += 1;
    }
    frequencies.push(end);
    frequencies
}

fn exact_dtft_cancellable(
    samples: &[f64],
    frequency: f64,
    rate: u32,
    ctx: &secs_compute::Context,
) -> Result<Complex64, FiltersError> {
    let step = Complex64::from_polar(
        1.0,
        -2.0 * std::f64::consts::PI * frequency / f64::from(rate),
    );
    let mut phase = Complex64::new(1.0, 0.0);
    let mut response = Complex64::new(0.0, 0.0);
    for (index, &sample) in samples.iter().enumerate() {
        if index.is_multiple_of(4096) {
            ctx.cancel().check()?;
        }
        response += phase * sample;
        phase *= step;
    }
    Ok(response)
}

fn convolution_csv(
    samples: &[f64],
    frequencies: &[f64],
    rate: u32,
    ctx: &secs_compute::Context,
) -> Result<(String, f64), FiltersError> {
    let mut text = String::from("frequency_hz,magnitude_db,phase_deg\n");
    let mut peak = 0.0_f64;
    for &frequency in frequencies {
        let response = exact_dtft_cancellable(samples, frequency, rate, ctx)?;
        let magnitude = response.norm();
        if (20.0..=20_000.0).contains(&frequency) {
            peak = peak.max(magnitude);
        }
        let magnitude_db = if magnitude == 0.0 {
            -200.0
        } else {
            20.0 * magnitude.log10()
        };
        let mut phase = if magnitude == 0.0 {
            0.0
        } else {
            response.arg().to_degrees()
        };
        if phase <= -180.0 {
            phase += 360.0;
        }
        text.push_str(&format!(
            "{frequency},{magnitude_db:.6},{:.3}\n",
            phase + 0.0
        ));
    }
    Ok((text, peak))
}

fn convolution_guide(
    rate: u32,
    length: usize,
    headroom_db: f64,
    paths: &[ConvolutionRoute],
    extra_rates: &[u32],
) -> String {
    let headroom = format_fixed(headroom_db, 1, false);
    let mut lines = vec![
        "SECS 2R 컨볼루션 IR".to_owned(),
        String::new(),
        "이 폴더의 WAV는 보정 필터 전체(FIR, PEQ, 크로스오버, 올패스, 게인, 극성, 딜레이)를 입력과 출력 쌍마다 하나로 합친 임펄스 응답입니다.".to_owned(),
        format!("형식: {rate} Hz, 32비트 float, 모노. 모든 파일의 길이는 {length} 샘플로 같습니다."),
        format!("헤드룸: 클리핑을 막으려고 모든 파일에 {headroom} dB 감쇠를 넣었습니다. 컨볼버에서 따로 줄이지 않아도 됩니다."),
        String::new(),
        "거는 법".to_owned(),
        "- 아래 표의 한 줄은 입력 채널 하나를 그 WAV로 컨볼루션해 출력 채널 하나로 보내는 연결입니다.".to_owned(),
        "- 같은 출력으로 가는 줄이 여럿이면 결과를 더하십시오(서브 합산, LFE, MIMO 서포트).".to_owned(),
        "- 입력과 출력의 이름이 같고 그 출력으로 가는 줄이 하나뿐이면 그 WAV 하나만 거십시오.".to_owned(),
        format!("- 재생 장치와 컨볼버의 샘플레이트를 {rate} Hz로 맞추십시오."),
        String::new(),
        "입력 → 출력 | 파일 | 최대 이득 | 지연".to_owned(),
    ];
    if !extra_rates.is_empty() {
        lines.extend([
            String::new(),
            format!(
                "추가 샘플레이트 폴더: {}",
                extra_rates
                    .iter()
                    .map(|rate| format!("{rate}Hz/"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ]);
    }
    lines.extend(paths.iter().map(|path| {
        format!(
            "{} → {} | {} | {} dB | {} ms",
            path.input,
            path.output,
            path.wav,
            format_fixed(path.peak_gain_db, 1, true),
            format_fixed(path.delay_ms, 3, false)
        )
    }));
    lines.extend([
        String::new(),
        "같은 이름의 .csv에는 줄마다 주파수 응답(Hz, dB, 위상)이 있습니다. 기계가 읽는 표는 routing.json입니다.".to_owned(),
        String::new(),
        "REAPER에서는 secs2r_reaper.lua로 보정 트랙과 출력을 한 번에 연결합니다. Actions → Show action list → New action → Load ReaScript에서 이 파일을 불러온 뒤, 원본 트랙을 선택하고 실행하십시오. 원본의 채널 순서는 내보낸 입력 순서와 같아야 합니다. 원본의 마스터/상위 폴더 보내기는 꺼지고, 보정 신호만 출력합니다. 같은 원본을 선택해 다시 실행하면 이전 보정 트랙을 바꿉니다. WAV와 스크립트는 같은 폴더에 두십시오.".to_owned(),
    ]);
    lines.join("\r\n") + "\r\n"
}

/// Quote UTF-8 for Lua without JSON-only escapes such as `\uXXXX`.
fn lua_string(value: &str) -> String {
    let mut quoted = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            ch if ch.is_control() => {
                for byte in ch.to_string().bytes() {
                    quoted.push_str(&format!("\\{byte:03}"));
                }
            }
            ch => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

/// The routing table, not a second graph traversal, is the source of both exports.
fn convolution_reaper(routing: &ConvolutionRouting<'_>, design_name: Option<&str>) -> String {
    let name = design_name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("보정");
    let mut script = format!(
        "local design_name = {}\nlocal sample_rate = {}\nlocal input_channels = {}\nlocal output_channels = {}\nlocal paths = {{\n",
        lua_string(name),
        routing.sample_rate,
        routing.inputs.len().max(2).next_multiple_of(2),
        routing.outputs.len().max(2).next_multiple_of(2),
    );
    for path in &routing.paths {
        let input = routing
            .inputs
            .iter()
            .position(|input| input == &path.input)
            .expect("rendered input")
            + 1;
        let output = routing
            .outputs
            .iter()
            .position(|output| output == &path.output)
            .expect("rendered output")
            + 1;
        script.push_str(&format!(
            "  {{input = {input}, output = {output}, wav = {}, name = {}}},\n",
            lua_string(&path.wav),
            lua_string(&format!("{} → {}", path.input, path.output)),
        ));
    }
    script.push_str("}\n\n");
    // Git's Windows checkout may use CRLF; bundle bytes must not depend on it.
    script.push_str(&include_str!("convolution_reaper.lua").replace("\r\n", "\n"));
    script
}

/// Write complete per-path convolution WAV, CSV, routing, ReaScript and guide files.
pub fn export_convolution(
    run: &FilterRun<'_>,
    folder: &Path,
) -> Result<Vec<PathBuf>, FiltersError> {
    export_convolution_with_options(run, folder, &Options::default())
}

/// Write a convolution bundle with an optional display name for its REAPER folder.
/// The name is quoted as Lua data, never interpreted as script or a filename.
pub fn export_convolution_named(
    run: &FilterRun<'_>,
    folder: &Path,
    design_name: Option<&str>,
) -> Result<Vec<PathBuf>, FiltersError> {
    export_convolution_named_with_options(run, folder, &Options::default(), design_name)
}

/// Export convolution bundles at the main and additional output rates.
pub fn export_convolution_with_options(
    run: &FilterRun<'_>,
    folder: &Path,
    options: &Options,
) -> Result<Vec<PathBuf>, FiltersError> {
    export_convolution_named_with_options(run, folder, options, None)
}

/// A complete convolution bundle held in memory until its caller starts the
/// non-cancellable installation phase.
#[derive(Debug)]
pub struct PreparedConvolution {
    files: Vec<(PathBuf, Vec<u8>)>,
}

impl PreparedConvolution {
    /// Install every prepared file, switching `routing.json` last.
    ///
    /// This plain variant returns the files and discards a leftover-backup warning.
    pub fn install(self, folder: &Path) -> Result<Vec<PathBuf>, FiltersError> {
        Ok(self.install_observed(folder)?.files)
    }

    /// Install every prepared file and report an undeletable backup.
    pub fn install_observed(self, folder: &Path) -> Result<Installed, FiltersError> {
        self.install_reported(folder, &|_, _| {}, &|_, _| {})
    }

    /// Installs every prepared file, reporting staged and synced bytes and files
    /// moved into place.
    pub fn install_reported(
        self,
        folder: &Path,
        written: &dyn Fn(u64, u64),
        installed: &dyn Fn(u64, u64),
    ) -> Result<Installed, FiltersError> {
        let entry = PathBuf::from("routing.json");
        let installed = write_bundle_reported(folder, &self.files, &entry, written, installed)?;
        Ok(Installed {
            files: self
                .files
                .into_iter()
                .map(|(relative, _)| folder.join(relative))
                .collect(),
            leftover_backup: installed.leftover_backup,
        })
    }
}

/// Compute convolution bundles without changing the filesystem.
pub fn prepare_convolution_named_with_options(
    run: &FilterRun<'_>,
    options: &Options,
    design_name: Option<&str>,
    ctx: &secs_compute::Context,
) -> Result<PreparedConvolution, FiltersError> {
    validate_options(options, true)?;
    if let Some(block) = filter_export_block(
        ExportKind::Convolution,
        !run.chain.subs.is_empty(),
        run.mimo.is_some(),
    ) {
        return Err(FiltersError::Scope(block));
    }
    validate_run(run)?;
    let graph = ExportGraph::build(run.chain, run.mimo, LfeChoice::DOLBY)?;
    let plan = graph.plan();
    let headroom_db = secs_graph::headroom_db_half_db(plan)?;
    let attenuation = 10_f64.powf(-headroom_db / 20.0);
    let rates = u64::try_from(1 + options.extra_rates.len())
        .expect("the resident output-rate list length fits in u64");
    let pairs = u64::try_from(plan.inputs.len())
        .expect("the resident input list length fits in u64")
        .checked_mul(
            u64::try_from(plan.outputs.len()).expect("the resident output list length fits in u64"),
        )
        .ok_or_else(|| FiltersError::Invalid("convolution pair count overflow".into()))?;
    let total = rates
        .checked_mul(2)
        .and_then(|count| count.checked_mul(pairs))
        .ok_or_else(|| FiltersError::Invalid("convolution progress count overflow".into()))?;
    let progress = (total != 0).then(|| ctx.stage("filters.convolution", total));
    ctx.cancel().check()?;
    let mut files = Vec::new();
    for (rate, prefix) in std::iter::once((options.output_rate, PathBuf::new())).chain(
        options
            .extra_rates
            .iter()
            .map(|&rate| (rate, PathBuf::from(format!("{rate}Hz")))),
    ) {
        let rendered = render::render_paths_at_cancellable_reported(
            plan,
            CONVOLUTION_MAX_LEN,
            rate,
            ctx,
            &|| {
                if let Some(progress) = &progress {
                    progress.advance(1);
                }
            },
        )?;
        let frequencies = convolution_grid(rate);
        let mut routes = Vec::with_capacity(rendered.paths.len());
        for path in &rendered.paths {
            ctx.cancel().check()?;
            let stem = format!("{}_to_{}", path.input, path.output);
            let wav = format!("{stem}.wav");
            let csv = format!("{stem}.csv");
            let written = path
                .response
                .iter()
                .map(|sample| f64::from((*sample * attenuation) as f32))
                .collect::<Vec<_>>();
            let (csv_text, written_peak) = convolution_csv(&written, &frequencies, rate, ctx)?;
            let peak = written_peak / attenuation;
            let peak_gain_db = if peak == 0.0 {
                -200.0
            } else {
                20.0 * peak.log10()
            };
            files.push((
                prefix.join(&wav),
                wav_bytes(&written, rate)
                    .map_err(|error| FiltersError::Invalid(format!("{stem}: {error}")))?,
            ));
            files.push((prefix.join(&csv), csv_text.into_bytes()));
            routes.push(ConvolutionRoute {
                input: path.input.clone(),
                output: path.output.clone(),
                wav,
                csv,
                peak_gain_db,
                delay_ms: path.delay_ms,
            });
            if let Some(progress) = &progress {
                progress.advance(1);
            }
        }
        if let Some(progress) = &progress {
            let encoded = u64::try_from(rendered.paths.len())
                .expect("the resident rendered-path list length fits in u64");
            progress.advance(pairs.saturating_sub(encoded));
        }
        if prefix.as_os_str().is_empty() {
            let guide = convolution_guide(
                rate,
                rendered.length,
                headroom_db,
                &routes,
                &options.extra_rates,
            );
            files.push((PathBuf::from(CONVOLUTION_GUIDE), guide.into_bytes()));
        }
        let routing = ConvolutionRouting {
            schema: 1,
            sample_rate: rate,
            length: rendered.length,
            format: "f32",
            headroom_db,
            inputs: &rendered.inputs,
            outputs: &rendered.outputs,
            paths: routes,
        };
        files.push((
            prefix.join("secs2r_reaper.lua"),
            convolution_reaper(&routing, design_name).into_bytes(),
        ));
        let entry = prefix.join("routing.json");
        let mut routing_bytes = serde_json::to_vec_pretty(&routing)
            .map_err(|error| FiltersError::Invalid(format!("routing.json: {error}")))?;
        routing_bytes.push(b'\n');
        files.push((entry, routing_bytes));
    }
    Ok(PreparedConvolution { files })
}

/// Export convolution bundles at the main and additional output rates, each
/// rate folder with its own REAPER script named after `design_name`.
pub fn export_convolution_named_with_options(
    run: &FilterRun<'_>,
    folder: &Path,
    options: &Options,
    design_name: Option<&str>,
) -> Result<Vec<PathBuf>, FiltersError> {
    prepare_convolution_named_with_options(
        run,
        options,
        design_name,
        &secs_compute::Context::serial(),
    )?
    .install(folder)
}

fn finite(name: &str, value: f64) -> Result<(), FiltersError> {
    guard::finite(name, value).map_err(|_| FiltersError::Invalid(format!("non-finite {name}")))
}

/// A delay the writers emit: finite and not negative, by the export graph's
/// rule ([`is_negative_delay`], #92 TD-94).
fn emitted_delay(name: &str, channel: &str, ms: f64) -> Result<(), FiltersError> {
    if ms.is_finite() && !is_negative_delay(ms) {
        Ok(())
    } else {
        Err(FiltersError::Invalid(format!(
            "{name} of {channel:?} must be finite and not negative, got {ms} ms"
        )))
    }
}
/// Plans may be built by hand or revived from a cache, so the writers check
/// every delay again before their first file. A plan from
/// [`ExportGraph::build`] always passes.
fn validate_plan_delays(plan: &FilterPlan) -> Result<(), FiltersError> {
    plan.check_structure()?;
    let channels = plan
        .input_ops
        .iter()
        .chain(&plan.main_ops)
        .chain(&plan.send_ops)
        .map(|(role, ops)| (Cow::Borrowed(role.as_str()), ops.as_slice()))
        .chain(std::iter::once((
            Cow::Borrowed("LFE"),
            plan.lfe_ops.as_slice(),
        )))
        .chain(
            plan.subs
                .iter()
                .map(|(role, feed)| (Cow::Borrowed(role.as_str()), feed.ops.as_slice())),
        )
        .chain(plan.mimo.iter().map(|path| {
            (
                Cow::Owned(format!("{}->{}", path.input, path.support)),
                path.ops.as_slice(),
            )
        }));
    for (channel, ops) in channels {
        for op in ops {
            if let Op::Delay { ms, .. } = op {
                emitted_delay("delay", &channel, *ms)?;
            }
        }
    }
    Ok(())
}
/// A run's mode names the export files.
fn identifier(name: &str, value: &str) -> Result<(), FiltersError> {
    guard::identifier(name, value, b"")
        .map_err(|_| FiltersError::Invalid(format!("unsafe {name} {value:?}")))
}

/// The text and Equalizer APO formats take roles as plain names: letters and
/// digits only, stricter than the export graph's rule (`_` and `-`), which
/// the CamillaDSP writer shares.
fn plain_roles(chain: &SignalChain, mimo: Option<&MimoPaths>) -> Result<(), FiltersError> {
    for main in &chain.mains {
        identifier("main role", &main.role)?;
    }
    for sub in &chain.subs {
        identifier("sub role", &sub.role)?;
    }
    for path in mimo.into_iter().flat_map(|mimo| &mimo.paths) {
        identifier("MIMO input", &path.input)?;
        identifier("MIMO support", &path.support)?;
    }
    Ok(())
}
fn validate_run(run: &FilterRun<'_>) -> Result<(), FiltersError> {
    identifier("mode", run.mode)?;
    plain_roles(run.chain, run.mimo)?;
    finite("latency_ms", run.latency_ms)?;
    guard::no_line_breaks("note", run.note)
        .map_err(|_| FiltersError::Invalid(format!("unsafe note {:?}", run.note)))?;
    if run.label.contains(['\0', '/', '\\']) {
        return Err(FiltersError::Invalid(format!(
            "unsafe label {:?}",
            run.label
        )));
    }
    if run.stamp.contains(['\0', '\n', '\r']) {
        return Err(FiltersError::Invalid(format!(
            "unsafe stamp {:?}",
            run.stamp
        )));
    }
    Ok(())
}

#[cfg(test)]
mod generation_entry_tests {
    #[test]
    fn generation_entry_round_trips_and_rejects_a_foreign_line() {
        let entry = super::generation_entry("design-2");
        assert_eq!(entry, "Include: design-2\\config.txt\r\n");
        assert_eq!(
            super::generation_from_entry(entry.as_bytes()),
            Some("design-2")
        );
        assert_eq!(
            super::generation_from_entry(b"Include: design-2\\foreign.txt\r\n"),
            None
        );
        assert_eq!(
            super::generation_from_entry(b"Include: ..\\config.txt\r\n"),
            None
        );
    }

    #[test]
    fn graph_errors_keep_their_variants_td225() {
        let error = super::FiltersError::from(secs_graph::GraphError::NonFinite("x".into()));
        assert!(matches!(
            error,
            super::FiltersError::Graph(secs_graph::GraphError::NonFinite(ref field)) if field == "x"
        ));
        for error in [
            secs_graph::GraphError::NonAscii("name".into()),
            secs_graph::GraphError::NonFinite("value".into()),
            secs_graph::GraphError::Invalid("structure".into()),
        ] {
            let expected = error.to_string();
            assert_eq!(super::FiltersError::from(error).to_string(), expected);
        }
    }

    #[test]
    fn convolution_guide_formats_exact_ties_like_python_td226() {
        let route = super::ConvolutionRoute {
            input: "L".into(),
            output: "L".into(),
            wav: "L_to_L.wav".into(),
            csv: "L_to_L.csv".into(),
            peak_gain_db: 2.25,
            delay_ms: 1.2345,
        };
        let guide = super::convolution_guide(48_000, 4096, 2.25, &[route], &[]);
        assert!(guide.contains("모든 파일에 2.2 dB 감쇠"));
        assert!(guide.contains("L → L | L_to_L.wav | +2.2 dB | 1.234 ms"));
    }
}

#[cfg(test)]
mod device_channel_tests {
    use super::*;
    use secs_types::chain::{BandType, MainChannel, SignalChain, SubChannel};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP: AtomicU64 = AtomicU64::new(0);

    fn plan(inputs: &[&str], outputs: &[&str]) -> FilterPlan {
        let mains = inputs
            .iter()
            .copied()
            .filter(|role| *role != "LFE")
            .map(str::to_owned)
            .collect::<Vec<_>>();
        FilterPlan {
            inputs: inputs.iter().map(|role| (*role).to_owned()).collect(),
            outputs: outputs.iter().map(|role| (*role).to_owned()).collect(),
            pre_ops: Vec::new(),
            input_ops: mains
                .iter()
                .map(|role| (role.clone(), Vec::new()))
                .collect(),
            main_ops: mains
                .iter()
                .map(|role| (role.clone(), Vec::new()))
                .collect(),
            send_ops: Vec::new(),
            lfe_ops: Vec::new(),
            subs: Vec::new(),
            mimo: Vec::new(),
        }
    }

    fn numbered(outputs: &[&str]) -> ChannelNumbers {
        outputs
            .iter()
            .enumerate()
            .map(|(index, role)| ((*role).to_owned(), index + 1))
            .collect()
    }

    fn input_number(channels: &DeviceChannels, role: &str) -> usize {
        channels
            .inputs
            .iter()
            .find(|(candidate, _)| candidate == role)
            .unwrap()
            .1
    }

    type LayoutCase = (
        &'static [&'static str],
        &'static [&'static str],
        &'static str,
        &'static [(&'static str, usize)],
    );

    #[test]
    fn standard_speaker_plans_choose_windows_layouts_and_input_numbers() {
        let cases: &[LayoutCase] = &[
            (&["L", "R"], &["L", "R"], "stereo", &[("L", 1), ("R", 2)]),
            (
                &["L", "R", "LFE"],
                &["L", "R", "SW1"],
                "5.1",
                &[("L", 1), ("R", 2), ("LFE", 4)],
            ),
            (
                &["L", "R", "LFE"],
                &["L", "R", "SW1", "SW2"],
                "5.1",
                &[("L", 1), ("R", 2), ("LFE", 4)],
            ),
            (
                &["L", "R", "C"],
                &["L", "R", "C"],
                "5.1",
                &[("L", 1), ("R", 2), ("C", 3)],
            ),
            (
                &["L", "R", "Ls", "Rs"],
                &["L", "R", "Ls", "Rs"],
                "quadraphonic",
                &[("L", 1), ("R", 2), ("Ls", 3), ("Rs", 4)],
            ),
            (
                &["L", "R", "Ls", "Rs", "LFE"],
                &["L", "R", "SW1", "Ls", "Rs"],
                "5.1",
                &[("L", 1), ("R", 2), ("LFE", 4), ("Ls", 5), ("Rs", 6)],
            ),
            (
                &["L", "R", "C", "Ls", "Rs", "LFE"],
                &["L", "R", "C", "SW1", "Ls", "Rs"],
                "5.1",
                &[("C", 3), ("LFE", 4), ("Ls", 5), ("Rs", 6)],
            ),
            (
                &["L", "R", "C", "Lb", "Rb", "Ls", "Rs", "LFE"],
                &["L", "R", "C", "SW1", "Lb", "Rb", "Ls", "Rs"],
                "7.1",
                &[("LFE", 4), ("Lb", 5), ("Rb", 6), ("Ls", 7), ("Rs", 8)],
            ),
            (
                &[
                    "L", "R", "C", "Lb", "Rb", "Ls", "Rs", "Tfl", "Tfr", "Tbl", "Tbr", "LFE",
                ],
                &[
                    "L", "R", "C", "SW1", "Lb", "Rb", "Ls", "Rs", "Tfl", "Tfr", "Tbl", "Tbr",
                ],
                "7.1.4",
                &[
                    ("LFE", 4),
                    ("Tfl", 9),
                    ("Tfr", 10),
                    ("Tbl", 11),
                    ("Tbr", 12),
                ],
            ),
        ];
        for (inputs, outputs, name, expected) in cases {
            let plan = plan(inputs, outputs);
            let channels = device_channels(&plan, &numbered(outputs)).unwrap().unwrap();
            assert_eq!(channels.layout.name_en, *name);
            for &(role, number) in *expected {
                assert_eq!(input_number(&channels, role), number, "{name} {role}");
            }
        }
    }

    #[test]
    fn two_two_uses_lfe_four_and_system_stage_sub_outputs() {
        let plan = plan(&["L", "R", "LFE"], &["L", "R", "SW1", "SW2"]);
        let outputs = vec![
            ("L".into(), 1),
            ("R".into(), 2),
            ("SW1".into(), 3),
            ("SW2".into(), 4),
        ];
        let channels = device_channels(&plan, &outputs).unwrap().unwrap();
        assert_eq!(channels.layout.name_en, "5.1");
        assert_eq!(
            channels.inputs,
            vec![("L".into(), 1), ("R".into(), 2), ("LFE".into(), 4)]
        );
        assert_eq!(channels.outputs, outputs);

        let moved = vec![
            ("L".into(), 1),
            ("R".into(), 2),
            ("SW1".into(), 5),
            ("SW2".into(), 4),
        ];
        let channels = device_channels(&plan, &moved).unwrap().unwrap();
        assert_eq!(channels.layout.name_en, "5.1");
        assert_eq!(channels.outputs, moved);
    }

    #[test]
    fn invalid_or_unrepresentable_output_tables_request_the_fallback() {
        let two_two = plan(&["L", "R", "LFE"], &["L", "R", "SW1", "SW2"]);
        for outputs in [
            vec![],
            vec![("L".into(), 1), ("R".into(), 2), ("SW1".into(), 3)],
            vec![
                ("L".into(), 1),
                ("R".into(), 2),
                ("SW1".into(), 0),
                ("SW2".into(), 4),
            ],
            vec![
                ("L".into(), 1),
                ("R".into(), 2),
                ("SW1".into(), 2),
                ("SW2".into(), 4),
            ],
            vec![
                ("L".into(), 1),
                ("R".into(), 2),
                ("SW1".into(), 257),
                ("SW2".into(), 4),
            ],
            vec![
                ("L".into(), 1),
                ("R".into(), 2),
                ("SW1".into(), 3),
                ("SW2".into(), 13),
            ],
        ] {
            assert_eq!(device_channels(&two_two, &outputs).unwrap(), None);
        }

        let roles = [
            "L", "R", "C", "LFE", "Lb", "Rb", "Ls", "Rs", "Lw", "Rw", "Tfl", "Tfr", "Tml", "Tmr",
            "Tbl", "Tbr",
        ];
        let plan = plan(&roles, &roles);
        assert_eq!(device_channels(&plan, &numbered(&roles)).unwrap(), None);
    }

    fn two_two_chain() -> SignalChain {
        let mains = ["L", "R"]
            .into_iter()
            .map(|role| MainChannel {
                role: role.into(),
                input_peq: Vec::new(),
                fir: vec![1.0],
                gain_db: 0.0,
                polarity: None,
                delay_ms: 0.0,
                xo_hz: Some(80.0),
                top_peq: Vec::new(),
                align_delay_ms: 0.0,
            })
            .collect();
        let subs = ["SW1", "SW2"]
            .into_iter()
            .map(|role| SubChannel {
                role: role.into(),
                gain_db: 0.0,
                delay_ms: 0.0,
                polarity: 1,
                allpass: Vec::new(),
                hp_hz: 0.0,
                hp_type: BandType::Lr24,
                lp_hz: 0.0,
                lp_type: BandType::Lr24,
                peq: Vec::new(),
                mode: "auto".into(),
            })
            .collect();
        SignalChain {
            sample_rate: SAMPLE_RATE,
            mains,
            subs,
            sub_bus_peq: Vec::new(),
            main_extra_ms: 0.0,
            lift_ms: 0.0,
            latency_ms: 0.0,
            input_hp_hz: None,
        }
    }

    #[test]
    fn two_two_export_names_the_layout_and_uses_separate_input_and_output_channels() {
        let root = std::env::temp_dir().join(format!(
            "secs-filters-device-channels-{}-{}",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let chain = two_two_chain();
        let run = FilterRun {
            chain: &chain,
            mimo: None,
            mode: "mixed",
            note: "test",
            label: "test",
            latency_ms: 0.0,
            rc_pieces: &[],
            stamp: "2026-11-09 00:00",
        };
        let outputs = vec![
            ("L".into(), 1),
            ("R".into(), 2),
            ("SW1".into(), 3),
            ("SW2".into(), 4),
        ];
        let installed =
            export_eqapo_observed_with_channels(&run, &root, &Options::default(), Some(&outputs))
                .unwrap();
        assert!(!installed.files.is_empty());
        let config = std::fs::read_to_string(root.join("config.txt")).unwrap();
        assert!(config.contains("Eval: inLFE = 4"));
        assert!(config.contains("Eval: outSW1 = 3"));
        assert!(config.contains("Eval: outSW2 = 4"));
        assert!(config.contains(
            "# Device format: 48000 Hz (the FIR wav files are 48 kHz). Speaker setup: 5.1."
        ));
        assert!(config.contains(
            "# Default channel numbers (1 = first channel of the device): inputs follow the Windows 5.1 speaker setup, outputs the outputs set in the SECS system step."
        ));
        let guide = std::fs::read(root.join(EQAPO_GUIDE)).unwrap();
        let guide = std::str::from_utf8(guide.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap()).unwrap();
        assert!(guide.contains(
            "2. 윈도우 소리 설정에서 그 장치의 형식을 48000 Hz로, 스피커 구성을 5.1로 맞추십시오."
        ));
        assert!(guide.contains(
            "■ 채널 번호(장치 채널, 1부터. 입력은 윈도우 5.1 배치의 채널, 출력은 SECS 시스템 단계에서 정한 출력)"
        ));
        assert!(guide.contains("   역할    입력        출력"));
        for row in [
            format!("   {:<6} {:>4} {:<5} {:>4} {}", "L", 1, "FL", 1, "FL"),
            format!("   {:<6} {:>4} {:<5} {:>4} {}", "R", 2, "FR", 2, "FR"),
            format!("   {:<6} {:>4} {:<5} {:>4} {}", "LFE", 4, "LFE", "-", ""),
            format!("   {:<6} {:>4} {:<5} {:>4} {}", "SW1", "-", "", 3, "FC"),
            format!("   {:<6} {:>4} {:<5} {:>4} {}", "SW2", "-", "", 4, "LFE"),
        ] {
            let row = row.trim_end();
            assert!(
                guide.lines().any(|line| line == row),
                "missing guide row {row:?}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod optimization_tests;
#[cfg(test)]
mod reaper_tests;
