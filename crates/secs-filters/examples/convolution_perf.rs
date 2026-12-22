//! Times the convolution export of a 13-input MIMO design (audit #266 TD-361).
//!
//! ```sh
//! cargo run -p secs-filters --release --example convolution_perf -- <threads> [extra rate]...
//! ```
#![forbid(unsafe_code)]
use secs_compute::{CancelToken, Context, MemoryBudget, NoProgress};
use secs_filters::{CONVOLUTION_MAX_LEN, FilterRun, Options};
use secs_graph::{ExportGraph, LfeChoice};
use secs_types::chain::{
    BandType, MainChannel, MimoFilter, MimoPath, MimoPaths, SignalChain, SubChannel,
};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;
use std::time::Instant;

const MAINS: [&str; 13] = [
    "L", "R", "C", "Ls", "Rs", "Lb", "Rb", "Lw", "Rw", "Tfl", "Tfr", "Tbl", "Tbr",
];
const SUBS: [&str; 4] = ["SW1", "SW2", "SW3", "SW4"];

/// Decaying taps: the times depend on lengths, not on the values.
fn taps(count: usize, scale: f64) -> Vec<f64> {
    (0..count)
        .map(|index| scale * (-(index as f64) * 8.0 / count as f64).exp() * (index as f64).cos())
        .collect()
}

/// What a 9.x.4 room exports in low-latency mode with the settings of a new
/// project: 13 mains with a 2,048-tap RC FIR, four subs, and four FIR supports
/// per input (8,000 taps at 48 kHz), two of them subs and two other mains.
fn design() -> (SignalChain, MimoPaths) {
    let peq = |count: usize| {
        (0..count)
            .map(|band| (30.0 * 1.5_f64.powi(band as i32), 3.0, -2.0))
            .collect::<Vec<_>>()
    };
    let chain = SignalChain {
        sample_rate: secs_graph::SAMPLE_RATE,
        mains: MAINS
            .iter()
            .map(|role| MainChannel {
                role: (*role).into(),
                input_peq: peq(12),
                fir: taps(2_048, 0.5),
                gain_db: -1.0,
                polarity: None,
                delay_ms: 3.0,
                xo_hz: Some(80.0),
                top_peq: peq(4),
                align_delay_ms: 0.0,
            })
            .collect(),
        subs: SUBS
            .iter()
            .map(|role| SubChannel {
                role: (*role).into(),
                gain_db: -3.0,
                delay_ms: 5.0,
                polarity: 1,
                allpass: vec![(60.0, 1.0)],
                hp_hz: 20.0,
                hp_type: BandType::Lr24,
                lp_hz: 0.0,
                lp_type: BandType::Lr24,
                peq: peq(3),
                mode: "auto".into(),
            })
            .collect(),
        sub_bus_peq: peq(8),
        main_extra_ms: 0.0,
        lift_ms: 10.0,
        latency_ms: 10.0,
    };
    let paths = MAINS
        .iter()
        .enumerate()
        .flat_map(|(input, role)| {
            let subs = (0..2).map(move |step| SUBS[(input + step) % SUBS.len()]);
            let mains = (1..=2).map(move |step| MAINS[(input + step) % MAINS.len()]);
            subs.chain(mains).map(|support| MimoPath {
                input: (*role).into(),
                support: support.into(),
                filter: MimoFilter::FirLowRate {
                    taps_low: taps(100, 0.05),
                    fs_low: 600.0,
                },
                low_hz: 30.0,
                delay_ms: 10.0,
            })
        })
        .collect();
    (
        chain,
        MimoPaths {
            fsiso: 150.0,
            paths,
        },
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let threads = args.next().map_or(1, |value| value.parse().unwrap());
    let options = Options {
        extra_rates: args.map(|value| value.parse().unwrap()).collect(),
        ..Options::default()
    };
    let context = Context::new(
        threads,
        MemoryBudget::new(u64::MAX),
        Arc::new(NoProgress),
        CancelToken::new(),
    );
    let (chain, mimo) = design();
    let graph = ExportGraph::build(&chain, Some(&mimo), LfeChoice::DOLBY).unwrap();

    let start = Instant::now();
    let headroom = secs_graph::headroom_db_half_db(graph.plan()).unwrap();
    println!(
        "headroom only: {:.2} s, {headroom:.1} dB",
        start.elapsed().as_secs_f64()
    );

    let start = Instant::now();
    let rendered = secs_filters::render_paths_at_cancellable(
        graph.plan(),
        CONVOLUTION_MAX_LEN,
        options.output_rate,
        &context,
    )
    .unwrap();
    println!(
        "render only, 48 kHz: {:.2} s, {} pairs of {} samples",
        start.elapsed().as_secs_f64(),
        rendered.paths.len(),
        rendered.length
    );

    let run = FilterRun {
        mode: "mixed",
        note: "",
        label: "perf",
        latency_ms: chain.latency_ms,
        rc_pieces: &[],
        stamp: "2026-12-22 00:00",
    };
    let start = Instant::now();
    let bundle = secs_filters::prepare_convolution(&graph, &run, &options, None, &context).unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    let mut hash = DefaultHasher::new();
    bundle.files().hash(&mut hash);
    println!(
        "whole export, {threads} thread(s), extra rates {:?}: {elapsed:.2} s, {} files, hash {:016x}",
        options.extra_rates,
        bundle.files().len(),
        hash.finish()
    );
}
