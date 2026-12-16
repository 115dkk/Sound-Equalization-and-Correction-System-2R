//! Time-domain rendering of complete export-plan input-to-output paths.

use crate::{FiltersError, SECTION_Q};
use secs_compute::Context;
use secs_dsp::iir::{Biquad, Tdf2, rbj_allpass, rbj_band, rbj_peaking};
use secs_dsp::rate::{DESIGN_RATE, delay_samples, is_output_rate, taps_at};
use secs_graph::emit::guard::find_ops;
use secs_graph::{FilterPlan, FirView, Op};
use std::sync::Arc;

const FLOOR_RATIO: f64 = 1e-6;
const MIN_LENGTH: usize = 4096;
const TAIL_GUARD: usize = 4096;

/// One complete, reachable input-to-output impulse response.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedPath {
    /// Input role.
    pub input: String,
    /// Output role.
    pub output: String,
    /// Complete f64 impulse response at `RenderedPaths::rate`.
    pub response: Vec<f64>,
    /// Sum of the plan's delay operations along the route that arrives first
    /// (a pair fed by several routes, such as a bass-managed sub that is also
    /// a MIMO support, reports its earliest one).
    pub delay_ms: f64,
}

/// Every non-zero path of a filter plan, in input order and then output order.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedPaths {
    /// Sample rate of all responses, in hertz.
    pub rate: u32,
    /// Plan input roles in their original order.
    pub inputs: Vec<String>,
    /// Plan output roles in their original order.
    pub outputs: Vec<String>,
    /// Reachable, non-zero paths.
    pub paths: Vec<RenderedPath>,
    /// Shared response length.
    pub length: usize,
}

fn checked_biquad(section: Biquad) -> Result<Biquad, FiltersError> {
    if section.is_finite() {
        Ok(section)
    } else {
        Err(FiltersError::Invalid(
            "invalid RBJ biquad coefficients".into(),
        ))
    }
}

#[derive(Debug)]
struct Route {
    fir: Arc<[f64]>,
    gain: f64,
    delay_samples: usize,
    delay_ms: f64,
    biquads: Vec<Biquad>,
}

impl Route {
    fn from_parts_cancellable(
        parts: &[&[Op]],
        route_gain: f64,
        pair: (&str, &str),
        max_len: usize,
        rate: u32,
        firs: &mut Vec<(String, Arc<[f64]>)>,
        ctx: &Context,
    ) -> Result<Self, FiltersError> {
        let (input, output) = pair;
        let mut route = Self {
            fir: Arc::from([1.0]),
            gain: route_gain,
            delay_samples: 0,
            delay_ms: 0.0,
            biquads: Vec::new(),
        };
        let mut has_fir = false;
        for op in parts.iter().flat_map(|ops| ops.iter()) {
            ctx.cancel().check()?;
            match op {
                Op::Peq {
                    frequency,
                    q,
                    gain_db,
                    ..
                } => route.biquads.push(checked_biquad(rbj_peaking(
                    f64::from(rate),
                    *frequency,
                    *q,
                    *gain_db,
                ))?),
                Op::Fir { name, taps, .. } => {
                    let taps = materialized_fir(firs, name, FirView::Full(taps), rate)?;
                    route.fir = chained_fir(
                        has_fir.then_some(&route.fir),
                        taps,
                        max_len,
                        (input, output),
                        ctx,
                    )?;
                    has_fir = true;
                }
                Op::FirLowRate {
                    name,
                    taps_low,
                    fs_low,
                    ..
                } => {
                    let taps =
                        materialized_fir(firs, name, FirView::LowRate(taps_low, *fs_low), rate)?;
                    route.fir = chained_fir(
                        has_fir.then_some(&route.fir),
                        taps,
                        max_len,
                        (input, output),
                        ctx,
                    )?;
                    has_fir = true;
                }
                Op::Gain { db, .. } => route.gain *= 10_f64.powf(db / 20.0),
                Op::Invert { .. } => route.gain = -route.gain,
                Op::Hp {
                    frequency, kind, ..
                }
                | Op::Lp {
                    frequency, kind, ..
                } => {
                    let high_pass = matches!(op, Op::Hp { .. });
                    let values = SECTION_Q
                        .iter()
                        .find(|(name, _)| *name == kind.name())
                        .expect("known band type")
                        .1;
                    for &q in values {
                        route.biquads.push(checked_biquad(rbj_band(
                            f64::from(rate),
                            *frequency,
                            q,
                            high_pass,
                        ))?);
                    }
                }
                Op::Ap { frequency, q, .. } => route.biquads.push(checked_biquad(rbj_allpass(
                    f64::from(rate),
                    *frequency,
                    *q,
                ))?),
                Op::Delay { ms, .. } => {
                    let samples = delay_samples(*ms, rate);
                    if samples < 0 {
                        return Err(FiltersError::Invalid(format!(
                            "negative delay on {input} -> {output}"
                        )));
                    }
                    route.delay_samples = route
                        .delay_samples
                        .checked_add(samples as usize)
                        .ok_or_else(|| {
                            FiltersError::Invalid(format!(
                                "delay on {input} -> {output} exceeds max_len {max_len}"
                            ))
                        })?;
                    route.delay_ms += *ms;
                }
            }
        }
        if !route.gain.is_finite()
            || !route.delay_ms.is_finite()
            || route.fir.iter().any(|sample| !sample.is_finite())
        {
            return Err(FiltersError::Invalid(format!(
                "non-finite rendered path {input} -> {output}"
            )));
        }
        let end = route
            .delay_samples
            .checked_add(route.fir.len())
            .ok_or_else(|| {
                FiltersError::Invalid(format!(
                    "path {input} -> {output} exceeds max_len {max_len}"
                ))
            })?;
        if end > max_len {
            return Err(FiltersError::Invalid(format!(
                "path {input} -> {output} exceeds max_len {max_len}"
            )));
        }
        Ok(route)
    }

    fn render_cancellable(&self, length: usize, ctx: &Context) -> Result<Vec<f64>, FiltersError> {
        ctx.cancel().check()?;
        let mut response = vec![0.0; length];
        let available = length
            .saturating_sub(self.delay_samples)
            .min(self.fir.len());
        for (output, input) in response[self.delay_samples..self.delay_samples + available]
            .iter_mut()
            .zip(&self.fir[..available])
        {
            *output = input * self.gain;
        }
        for &biquad in &self.biquads {
            let mut filter = Tdf2::new(biquad);
            for (index, sample) in response.iter_mut().enumerate() {
                if index.is_multiple_of(4096) {
                    ctx.cancel().check()?;
                }
                *sample = filter.process(*sample);
            }
        }
        if response.iter().any(|sample| !sample.is_finite()) {
            return Err(FiltersError::Invalid(
                "non-finite sample while rendering an RBJ cascade".into(),
            ));
        }
        Ok(response)
    }
}

/// Chain one more FIR onto a route: the first FIR is shared as is, later ones
/// convolve with it. The first FIR used to pass through an identity
/// convolution, which refused taps longer than `max_len`; keep that refusal
/// so a long FIR errors instead of being cut to the render length.
fn chained_fir(
    current: Option<&Arc<[f64]>>,
    taps: Arc<[f64]>,
    max_len: usize,
    pair: (&str, &str),
    ctx: &Context,
) -> Result<Arc<[f64]>, FiltersError> {
    let (input, output) = pair;
    match current {
        Some(current) => Ok(convolve(current, &taps, max_len, input, output, ctx)?.into()),
        None if taps.len() > max_len => Err(FiltersError::Invalid(format!(
            "path {input} -> {output} exceeds max_len {max_len}"
        ))),
        None => Ok(taps),
    }
}

fn materialized_fir(
    firs: &mut Vec<(String, Arc<[f64]>)>,
    name: &str,
    view: FirView<'_>,
    rate: u32,
) -> Result<Arc<[f64]>, FiltersError> {
    if let Some((_, taps)) = firs.iter().find(|(cached, _)| cached == name) {
        return Ok(Arc::clone(taps));
    }
    let taps: Arc<[f64]> = view.materialize_at(rate)?.into();
    firs.push((name.to_owned(), Arc::clone(&taps)));
    Ok(taps)
}

fn convolve(
    left: &[f64],
    right: &[f64],
    max_len: usize,
    input: &str,
    output: &str,
    ctx: &Context,
) -> Result<Vec<f64>, FiltersError> {
    if left.is_empty() || right.is_empty() {
        return Ok(Vec::new());
    }
    let length = left
        .len()
        .checked_add(right.len())
        .and_then(|value| value.checked_sub(1))
        .ok_or_else(|| {
            FiltersError::Invalid(format!(
                "path {input} -> {output} exceeds max_len {max_len}"
            ))
        })?;
    if length > max_len {
        return Err(FiltersError::Invalid(format!(
            "path {input} -> {output} exceeds max_len {max_len}"
        )));
    }
    let mut result = vec![0.0; length];
    for (left_index, &left_value) in left.iter().enumerate() {
        ctx.cancel().check()?;
        for (right_index, &right_value) in right.iter().enumerate() {
            result[left_index + right_index] += left_value * right_value;
        }
    }
    Ok(result)
}

#[derive(Debug)]
struct PairRoutes {
    input: String,
    output: String,
    routes: Vec<Route>,
}

fn collect_routes(
    plan: &FilterPlan,
    max_len: usize,
    rate: u32,
    ctx: &Context,
) -> Result<Vec<PairRoutes>, FiltersError> {
    let mut pairs = plan
        .inputs
        .iter()
        .flat_map(|input| {
            plan.outputs.iter().map(move |output| PairRoutes {
                input: input.clone(),
                output: output.clone(),
                routes: Vec::new(),
            })
        })
        .collect::<Vec<_>>();
    let output_count = plan.outputs.len();
    let mut firs = Vec::new();
    let mut add = |input_index: usize,
                   output: &str,
                   parts: &[&[Op]],
                   gain: f64|
     -> Result<(), FiltersError> {
        let output_index = plan
            .outputs
            .iter()
            .position(|candidate| candidate == output)
            .ok_or_else(|| FiltersError::Invalid(format!("missing plan output {output}")))?;
        let pair = &mut pairs[input_index * output_count + output_index];
        pair.routes.push(Route::from_parts_cancellable(
            parts,
            gain,
            (&pair.input, &pair.output),
            max_len,
            rate,
            &mut firs,
            ctx,
        )?);
        Ok(())
    };

    for (input_index, input) in plan.inputs.iter().enumerate() {
        ctx.cancel().check()?;
        if input == "LFE" {
            for (output, feed) in &plan.subs {
                if feed.sources.iter().any(|source| source == input) {
                    add(
                        input_index,
                        output,
                        &[&plan.lfe_ops, &feed.ops],
                        f64::from(feed.polarity) * 10_f64.powf(feed.gain_db / 20.0),
                    )?;
                }
            }
        } else {
            let input_ops = find_ops(&plan.input_ops, input)
                .ok_or_else(|| FiltersError::Invalid(format!("unknown input {input}")))?;
            let main_ops = find_ops(&plan.main_ops, input)
                .ok_or_else(|| FiltersError::Invalid(format!("missing main path {input}")))?;
            add(input_index, input, &[input_ops, main_ops], 1.0)?;
            if let Some(send_ops) = find_ops(&plan.send_ops, input) {
                for (output, feed) in &plan.subs {
                    if feed.sources.iter().any(|source| source == input) {
                        add(
                            input_index,
                            output,
                            &[input_ops, send_ops, &feed.ops],
                            f64::from(feed.polarity) * 10_f64.powf(feed.gain_db / 20.0),
                        )?;
                    }
                }
            }
        }
        for feed in plan.mimo.iter().filter(|feed| feed.input == *input) {
            add(input_index, &feed.support, &[&feed.ops], 1.0)?;
        }
    }
    pairs.retain(|pair| !pair.routes.is_empty());
    Ok(pairs)
}

/// Render every reachable input-to-output path at 48 kHz.
///
/// Operations use the same digital RBJ sections and 48 kHz FIR materialization
/// as the configuration writers. Responses are trimmed together at -120 dB of
/// the largest sample, then rounded up to a power of two with a 4096-sample
/// minimum. `max_len` is a hard bound on both finite operations and IIR tails.
pub fn render_paths(plan: &FilterPlan, max_len: usize) -> Result<RenderedPaths, FiltersError> {
    render_paths_at(plan, max_len, DESIGN_RATE)
}

/// Render at an output rate, rebuilding FIRs and RBJ sections and rounding
/// delays at that rate. The length bound is specified in 48 kHz samples.
/// Minimum length and tail guard retain their duration; the final response
/// length is rounded up to a power of two, within the scaled bound.
pub fn render_paths_at(
    plan: &FilterPlan,
    max_len_48k: usize,
    rate: u32,
) -> Result<RenderedPaths, FiltersError> {
    render_paths_at_cancellable(plan, max_len_48k, rate, &Context::serial())
}

/// Render at an output rate while checking cooperative cancellation during
/// route construction, convolution, and sample rendering.
pub fn render_paths_at_cancellable(
    plan: &FilterPlan,
    max_len_48k: usize,
    rate: u32,
    ctx: &Context,
) -> Result<RenderedPaths, FiltersError> {
    render_paths_at_cancellable_reported(plan, max_len_48k, rate, ctx, &|| {})
}

pub(crate) fn render_paths_at_cancellable_reported(
    plan: &FilterPlan,
    max_len_48k: usize,
    rate: u32,
    ctx: &Context,
    pair_rendered: &dyn Fn(),
) -> Result<RenderedPaths, FiltersError> {
    plan.check_structure()?;
    if !is_output_rate(rate) {
        return Err(FiltersError::Invalid(
            "unsupported output sample rate".into(),
        ));
    }
    let max_len = taps_at(max_len_48k, rate);
    let min_length = taps_at(MIN_LENGTH, rate);
    let tail_guard = taps_at(TAIL_GUARD, rate);
    if max_len_48k < MIN_LENGTH {
        return Err(FiltersError::Invalid(format!(
            "max_len {max_len} is below the minimum {MIN_LENGTH}"
        )));
    }
    let pair_count = plan
        .inputs
        .len()
        .checked_mul(plan.outputs.len())
        .expect("the resident input/output pair count fits in usize");
    let pairs = collect_routes(plan, max_len, rate, ctx)?;
    let missing_pairs = pair_count
        .checked_sub(pairs.len())
        .expect("reachable pairs are a subset of all input/output pairs");
    let finite_end = pairs
        .iter()
        .flat_map(|pair| &pair.routes)
        .map(|route| route.delay_samples + route.fir.len())
        .max()
        .unwrap_or(1);
    let mut candidate = min_length.max(finite_end.next_power_of_two()).min(max_len);
    let mut first_pass = true;

    loop {
        let mut rendered = Vec::with_capacity(pairs.len());
        let mut peak = 0.0_f64;
        for (pair_index, pair) in pairs.iter().enumerate() {
            ctx.cancel().check()?;
            let mut response = vec![0.0; candidate];
            for route in &pair.routes {
                for (sum, value) in response
                    .iter_mut()
                    .zip(route.render_cancellable(candidate, ctx)?)
                {
                    *sum += value;
                }
            }
            let pair_peak = response
                .iter()
                .fold(0.0_f64, |largest, sample| largest.max(sample.abs()));
            if pair_peak != 0.0 {
                peak = peak.max(pair_peak);
                rendered.push((pair_index, response));
            }
            if first_pass {
                pair_rendered();
            }
        }
        if first_pass {
            for _ in 0..missing_pairs {
                pair_rendered();
            }
        }
        first_pass = false;
        if peak == 0.0 {
            return Ok(RenderedPaths {
                rate,
                inputs: plan.inputs.clone(),
                outputs: plan.outputs.clone(),
                paths: Vec::new(),
                length: min_length,
            });
        }
        let threshold = peak * FLOOR_RATIO;
        let last_by_pair = rendered
            .iter()
            .map(|(pair_index, response)| {
                (
                    *pair_index,
                    response.iter().rposition(|sample| sample.abs() > threshold),
                )
            })
            .collect::<Vec<_>>();
        let (pair_index, last) = last_by_pair
            .iter()
            .filter_map(|(pair_index, last)| last.map(|last| (*pair_index, last)))
            .max_by_key(|(_, last)| *last)
            .expect("non-zero peak has a path");
        let unguarded = last_by_pair
            .iter()
            .find(|(pair_index, last)| {
                last.is_some()
                    && pairs[*pair_index]
                        .routes
                        .iter()
                        .any(|route| !route.biquads.is_empty())
                    && candidate.saturating_sub(last.unwrap() + 1) < tail_guard
            })
            .map(|(pair_index, _)| *pair_index);
        if let Some(unguarded) = unguarded {
            if candidate == max_len {
                let pair = &pairs[unguarded];
                return Err(FiltersError::Invalid(format!(
                    "path {} -> {} exceeds max_len {max_len}",
                    pair.input, pair.output
                )));
            }
            candidate = candidate.saturating_mul(2).min(max_len);
            continue;
        }
        let length = min_length.max((last + 1).next_power_of_two());
        if length > max_len {
            let pair = &pairs[pair_index];
            return Err(FiltersError::Invalid(format!(
                "path {} -> {} exceeds max_len {max_len}",
                pair.input, pair.output
            )));
        }
        let mut paths = Vec::new();
        for (pair_index, mut response) in rendered {
            let pair = &pairs[pair_index];
            response.truncate(length);
            paths.push(RenderedPath {
                input: pair.input.clone(),
                output: pair.output.clone(),
                response,
                delay_ms: pair
                    .routes
                    .iter()
                    .map(|route| route.delay_ms)
                    .fold(f64::INFINITY, f64::min),
            });
        }
        return Ok(RenderedPaths {
            rate,
            inputs: plan.inputs.clone(),
            outputs: plan.outputs.clone(),
            paths,
            length,
        });
    }
}
