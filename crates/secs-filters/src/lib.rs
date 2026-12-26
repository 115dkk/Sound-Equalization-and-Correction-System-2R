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

mod convolution;
mod eqapo;
pub mod playback;
pub mod render;
mod text;

pub use convolution::{CONVOLUTION_GUIDE, CONVOLUTION_MAX_LEN, prepare_convolution};
pub use eqapo::{
    ChannelNumbers, DeviceChannels, DeviceLayout, EQAPO_GUIDE, device_channels, eqapo_config,
    eqapo_filters, eqapo_guide, generation_entry, generation_from_entry, prepare_eqapo,
    windows_channels, windows_name,
};
pub use render::{
    RenderedPath, RenderedPaths, render_paths, render_paths_at, render_paths_at_cancellable,
};

pub use text::{filter_text, prepare_filter_text};

use secs_dsp::Complex64;
use secs_graph::emit::guard;
use secs_graph::emit::pyfmt::round_ndigits;
use secs_graph::{ExportGraph, GraphError, LFE_GAIN_DB, LFE_LP_HZ, LfeChoice, SAMPLE_RATE};
pub use secs_graph::{FilterPlan, MimoFeed, Op, SubFeed};
use secs_types::chain::{MimoPaths, SignalChain};
use secs_types::ipc::ExportBlock;

/// Band-filter family and the Q values of its second-order sections.
#[allow(clippy::approx_constant)] // Upstream deliberately rounds these Q values to five decimals.
pub const SECTION_Q: [(&str, &[f64]); 5] = [
    ("LR12", &[0.5]),
    ("LR24", &[0.70711, 0.70711]),
    ("LR48", &[0.5412, 1.30656, 0.5412, 1.30656]),
    ("BW12", &[0.70711]),
    ("BW24", &[0.5412, 1.30656]),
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

/// The names and numbers upstream's calibration-level filter export wrappers
/// write beside the filters. The design itself is the [`ExportGraph`].
#[derive(Debug, Clone, Copy)]
pub struct FilterRun<'a> {
    /// Mode name (`secs_graph::emit::note::mode_name`).
    pub mode: &'a str,
    /// Equalizer APO's ASCII header note (`secs_graph::emit::note::eqapo_note`).
    pub note: &'a str,
    /// Human-facing mode label.
    pub label: &'a str,
    /// Total filter latency.
    pub latency_ms: f64,
    /// RC note fragments (`secs_export::rc_pieces`, `rc_pieces_from_values`).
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
    /// This format cannot write the design, the run's own values or the
    /// options. Found before any filesystem change.
    #[error("invalid filter export: {0}")]
    Invalid(String),
    /// The design cannot be exported, or a hand-built [`FilterPlan`] breaks a
    /// rule every writer relies on, such as a negative delay.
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

// Both text formats use two decimal places for Hz, but differ for Q.
const HZ_PLACES: usize = 2;

fn check_text_precision(plan: &FilterPlan, rate: u32, q_places: usize) -> Result<(), GraphError> {
    plan.check_emitted_filters(
        rate,
        |_, hz, _| round_ndigits(hz, HZ_PLACES as i32),
        |q| round_ndigits(q, q_places as i32),
    )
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

fn format_rate_khz(rate: u32) -> String {
    if rate.is_multiple_of(1000) {
        (rate / 1000).to_string()
    } else {
        format!("{:.1}", f64::from(rate) / 1000.0)
    }
}

type FirNames = Vec<(String, String)>;

type ExportFiles = Vec<(String, Vec<u8>)>;

fn fir_files(
    plan: &FilterPlan,
    prefix: &str,
    output_rate: u32,
    ctx: &secs_compute::Context,
) -> Result<(FirNames, ExportFiles), FiltersError> {
    let files = secs_graph::emit::fir_files(plan, prefix, output_rate, ctx)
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

fn finite(name: &str, value: f64) -> Result<(), FiltersError> {
    guard::finite(name, value).map_err(|_| FiltersError::Invalid(format!("non-finite {name}")))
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

fn validate_run(run: &FilterRun<'_>, graph: &ExportGraph) -> Result<(), FiltersError> {
    identifier("mode", run.mode)?;
    plain_roles(graph.chain(), graph.mimo())?;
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
mod error_tests {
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
}
