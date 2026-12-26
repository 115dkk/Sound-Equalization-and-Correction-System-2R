//! Equalizer APO configuration: channel tables, filter body, `config.txt` and guide.

use crate::{
    FilterPlan, FilterRun, FiltersError, HZ_PLACES, MimoFeed, Op, Options, SECTION_Q,
    check_text_precision, ensure_safe_component, fir_files, format_rate_khz, utf8_bom,
    validate_options, validate_run,
};
use secs_graph::emit::pyfmt::format_fixed;
use secs_graph::files::PreparedBundle;
use secs_graph::{ExportGraph, SAMPLE_RATE};
use secs_types::chain::BandType;
use secs_types::ipc::{ExportKind, filter_export_block};
use std::path::PathBuf;

/// Equalizer APO application guide filename.
pub const EQAPO_GUIDE: &str = "EqAPO 적용 방법.txt";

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

const Q_PLACES: usize = 4;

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
                format_fixed(*frequency, HZ_PLACES, false),
                format_fixed(*gain_db, 2, false),
                format_fixed(*q, Q_PLACES, false)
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
                        format_fixed(*frequency, HZ_PLACES, false),
                        format_fixed(*q, Q_PLACES, false)
                    ));
                }
            }
            Op::Ap { frequency, q, .. } => lines.push(format!(
                "Filter: ON AP Fc {} Hz Q {}",
                format_fixed(*frequency, HZ_PLACES, false),
                format_fixed(*q, Q_PLACES, false)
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

// Only identical physical filters commute with the support sum. Graphs
// satisfy this by construction, but writers also accept hand-built plans.
fn shared_fixed(plan: &FilterPlan, role: &str, ops: &[Op]) -> Vec<Op> {
    let filters = ops
        .iter()
        .filter(|op| op.is_fixed())
        .cloned()
        .collect::<Vec<_>>();
    if plan
        .mimo
        .iter()
        .filter(|path| path.support == role)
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
    check_text_precision(plan, SAMPLE_RATE, Q_PLACES)?;
    eqapo_body(plan, firs, note)
}

fn eqapo_body(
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
        .map(|(role, ops)| (role.as_str(), shared_fixed(plan, role, ops)))
        .collect::<Vec<_>>();
    lines.extend([String::new(), "# 3) main output paths".into()]);
    for ((role, ops), (_, hoisted)) in plan.main_ops.iter().zip(&main_fixed) {
        let channel = virtual_channel("main", role);
        let body = eqapo_ops(
            ops.iter().filter(|op| hoisted.is_empty() || !op.is_fixed()),
            &channel,
            firs,
        )?;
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

    let fixed: Vec<Vec<Op>> = plan
        .subs
        .iter()
        .map(|(role, feed)| shared_fixed(plan, role, &feed.ops))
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

#[allow(clippy::too_many_arguments)]
fn prepare_eqapo_at(
    plan: &FilterPlan,
    name: &str,
    mode_label: &str,
    note: &str,
    latency_ms: Option<f64>,
    output_rate: u32,
    device: Option<&DeviceChannels>,
    ctx: &secs_compute::Context,
) -> Result<PreparedBundle, FiltersError> {
    let safe = ensure_safe_component(name)?;
    ctx.cancel().check()?;
    let (firs, wavs) = fir_files(plan, &format!("{safe}_"), output_rate, ctx)?;
    let body = eqapo_body(plan, &firs, note)?.into_bytes();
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
    ctx.cancel().check()?;
    let body_relative = PathBuf::from(&safe).join(format!("{safe}.txt"));
    let guide_relative = PathBuf::from(EQAPO_GUIDE);
    let entry = PathBuf::from("config.txt");
    let mut files = wavs
        .iter()
        .map(|(filename, bytes)| (PathBuf::from(&safe).join(filename), bytes.clone()))
        .collect::<Vec<_>>();
    files.extend([
        (body_relative.clone(), body),
        (guide_relative.clone(), guide),
        (entry.clone(), config),
    ]);
    let mut reported = vec![entry.clone(), body_relative, guide_relative];
    reported.extend(
        wavs.into_iter()
            .map(|(name, _)| PathBuf::from(&safe).join(name)),
    );
    Ok(PreparedBundle::new(files, entry, reported))
}

/// Prepares a complete Equalizer APO bundle in memory.
pub fn prepare_eqapo(
    graph: &ExportGraph,
    run: &FilterRun<'_>,
    options: &Options,
    outputs: Option<&[(String, usize)]>,
    ctx: &secs_compute::Context,
) -> Result<PreparedBundle, FiltersError> {
    validate_options(options, false)?;
    check_text_precision(graph.plan(), options.output_rate, Q_PLACES)?;
    if let Some(block) = filter_export_block(
        ExportKind::EqualizerApo,
        !graph.chain().subs.is_empty(),
        graph.mimo().is_some(),
    ) {
        return Err(FiltersError::Scope(block));
    }
    validate_run(run, graph)?;
    let device = outputs
        .map(|outputs| device_channels(graph.plan(), outputs))
        .transpose()?
        .flatten();
    prepare_eqapo_at(
        graph.plan(),
        &format!("secs_{}", run.mode),
        run.label,
        run.note,
        Some(run.latency_ms),
        options.output_rate,
        device.as_ref(),
        ctx,
    )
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
}

#[cfg(test)]
mod device_channel_tests {
    use super::*;
    use secs_graph::LfeChoice;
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
        let graph = ExportGraph::build(&chain, None, LfeChoice::DOLBY).unwrap();
        let prepared = prepare_eqapo(
            &graph,
            &run,
            &Options::default(),
            Some(&outputs),
            &secs_compute::Context::serial(),
        )
        .unwrap();
        let installed = secs_graph::files::install_bundle(
            &root,
            prepared,
            &secs_compute::Context::serial(),
            &|_, _| Ok(()),
        )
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
#[path = "optimization_tests.rs"]
mod optimization_tests;
