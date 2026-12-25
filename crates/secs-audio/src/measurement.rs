//! One duplex session per position, with a repeated sweep to compare clocks. Channels are one-based.
use crate::audio::*;
use crate::estimator::{SweepEstimator, sweep_length_samples};
use crate::session::{
    PlaybackBuffer, SessionEvent, SessionRequest, check_recording, play_and_record,
};
use crate::sim_room::Noise;
use crate::{check_cancel, invalid};
use secs_dsp::fft;

pub const LOW_SNR_DB: f64 = 20.0;
/// The engine's short analysis window. A direct sound that leaves less than this
/// before the slot ends was recorded too late to use.
const SHORTEST_RESPONSE_SECONDS: f64 = 0.5;
/// Receivers and converters mute while they lock to a new stream. REW's help puts
/// 2 to 3 seconds of dither before a sweep "to allow playback devices to lock to
/// the source" (Signal Generator page); the noise baseline before them adds 0.25 s.
const DEVICE_LOCK_SECONDS: f64 = 2.0;
/// Just below the largest 16-bit sample.
const FULL_SCALE: f64 = 0.999;

#[derive(Clone, Debug)]
pub struct RoleOutput {
    pub role: String,
    pub channel: u16,
}

#[derive(Clone, Debug)]
pub struct MeasurementPlan {
    pub output: Endpoint,
    pub input: Endpoint,
    pub roles: Vec<RoleOutput>,
    pub input_channel: u16,
    /// A wired copy of the first role's output; it must contain that sweep.
    pub loopback_input_channel: Option<u16>,
    pub sample_rate: u32,
    pub sweep_length: String,
    pub start_frequency: f64,
    pub end_frequency: f64,
    pub level_dbfs: f64,
    pub share: SharePreference,
    pub window: MeasurementWindow,
}

#[derive(Clone, Copy, Debug)]
pub struct MeasurementWindow {
    /// Requested decay gap; extended to preserve the complete IR window.
    pub gap_seconds: f64,
    /// 10 ms retains the engine's 2 ms pre-onset window and filter pre-ringing.
    pub pre_roll_seconds: f64,
    /// 2 s is the engine's long decay-analysis window, without a tail taper.
    pub post_onset_seconds: f64,
    /// Widens the decay gap for device start skew and room propagation. The direct
    /// sound is searched in the whole gap, so a slower device is still found.
    pub max_latency_seconds: f64,
    /// Independent, silent baseline before any sweep (not a previous room tail).
    pub noise_seconds: f64,
}
impl Default for MeasurementWindow {
    fn default() -> Self {
        Self {
            gap_seconds: 1.5,
            pre_roll_seconds: 0.01,
            post_onset_seconds: 2.0,
            max_latency_seconds: 0.5,
            noise_seconds: 0.25,
        }
    }
}
impl MeasurementPlan {
    pub fn new(output: Endpoint, input: Endpoint, roles: Vec<RoleOutput>) -> Self {
        Self {
            output,
            input,
            roles,
            input_channel: 1,
            loopback_input_channel: None,
            sample_rate: 48_000,
            sweep_length: "256k".into(),
            start_frequency: 20.0,
            end_frequency: 20_000.0,
            level_dbfs: -20.0,
            share: SharePreference::Auto,
            window: MeasurementWindow::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct MeasuredRole {
    pub role: String,
    pub position: u32,
    pub sample_rate: u32,
    pub ir: Vec<f32>,
    /// First sample relative to that role's sweep start in seconds, corrected
    /// for reliable clock drift. A constant start offset cancels between roles.
    pub t0: f64,
    /// Direct 10 ms IR energy / expected deconvolved baseline-noise energy.
    pub snr_db: f64,
    /// Microphone samples at full scale in this role's slot. The clipped part of
    /// the sweep reads too low, although the SNR rises.
    pub clipped_samples: usize,
}

#[derive(Clone, Debug)]
pub struct PositionMeasurement {
    pub roles: Vec<MeasuredRole>,
    pub latency_samples: Option<usize>,
    /// Relative capture clock rate, absent for a single role or an unreliable reference.
    pub clock_skew_ppm: Option<f64>,
}

#[derive(Debug)]
pub struct SweepSequence {
    pub playback: PlaybackBuffer,
    pub sweep_starts: Vec<usize>,
    pub stride: usize,
    /// Length of the silent noise baseline that opens the sequence.
    pub baseline_frames: usize,
}

/// 512 MiB of interleaved f32 playback.
pub const MAX_PLAYBACK_SAMPLES: usize = 134_217_728;

/// Frames before the first sweep: the noise baseline, then the time to lock.
fn lead_frames(rate: f64, window: MeasurementWindow) -> usize {
    ((DEVICE_LOCK_SECONDS + window.noise_seconds) * rate).round() as usize
}

/// Playback frames: baseline, device lock, sweeps with their decay gaps and, for
/// several roles, the repeated sweep.
pub fn sequence_frames(
    sample_rate: u32,
    window: MeasurementWindow,
    sweep_samples: usize,
    roles: usize,
) -> Option<usize> {
    let rate = f64::from(sample_rate);
    let slots = roles.checked_add(usize::from(roles > 1))?;
    lead_frames(rate, window)
        .checked_add(slot_frames(rate, window, sweep_samples)?.checked_mul(slots)?)
}

/// Whether the sweeps of a position stay within 512 MiB of interleaved samples on
/// `channels` outputs. The lead-in and the repeated sweep come on top, so that
/// they refuse no plan that fits without them.
pub fn sequence_fits(
    sample_rate: u32,
    window: MeasurementWindow,
    sweep_samples: usize,
    roles: usize,
    channels: u16,
) -> bool {
    slot_frames(f64::from(sample_rate), window, sweep_samples)
        .and_then(|frames| {
            frames
                .checked_mul(roles)?
                .checked_mul(usize::from(channels))
        })
        .is_some_and(|samples| samples <= MAX_PLAYBACK_SAMPLES)
}

/// One sweep and its decay gap.
fn slot_frames(rate: f64, window: MeasurementWindow, sweep_samples: usize) -> Option<usize> {
    let gap = (window.gap_seconds.max(
        window.post_onset_seconds + window.max_latency_seconds + 2.0 * window.pre_roll_seconds,
    ) * rate)
        .ceil() as usize;
    sweep_samples.checked_add(gap)
}

/// Impulcifer's leading silence + ordered sweeps + silence, with dither before the
/// first sweep, adapted to explicit
/// channel routing. The gap is at least post-onset + latency + two pre-rolls,
/// so the next role cannot leak into the retained long window.
pub fn sweep_sequence(
    plan: &MeasurementPlan,
    estimator: &SweepEstimator,
) -> Result<SweepSequence, AudioError> {
    let w = plan.window;
    let rate = f64::from(plan.sample_rate);
    if plan.sample_rate != estimator.fs
        || plan.roles.is_empty()
        || plan.roles.len() > 64
        || plan.input_channel == 0
        || plan.input_channel > plan.input.max_input_channels
        || plan
            .loopback_input_channel
            .is_some_and(|c| c == 0 || c > plan.input.max_input_channels || c == plan.input_channel)
        || [
            w.gap_seconds,
            w.pre_roll_seconds,
            w.post_onset_seconds,
            w.max_latency_seconds,
            w.noise_seconds,
        ]
        .iter()
        .any(|x| !x.is_finite() || *x <= 0.0 || *x > 30.0)
        || w.post_onset_seconds < 2.0
        || w.pre_roll_seconds >= w.noise_seconds
        || w.noise_seconds - w.pre_roll_seconds < 0.05
        || w.max_latency_seconds * rate < 1.0
        || w.pre_roll_seconds * rate < 1.0
        || plan
            .input_channel
            .max(plan.loopback_input_channel.unwrap_or(1))
            > 64
    {
        return Err(invalid("invalid measurement channels or window"));
    }
    for (i, role) in plan.roles.iter().enumerate() {
        if role.role.is_empty()
            || role.channel == 0
            || role.channel > plan.output.max_output_channels
            || plan.roles[..i].iter().any(|r| r.role == role.role)
        {
            return Err(invalid("empty/duplicate role or invalid output channel"));
        }
    }
    let channels = plan.roles.iter().map(|r| r.channel).max().unwrap();
    let lead = lead_frames(rate, w);
    let baseline_frames = (w.noise_seconds * rate).round() as usize;
    let slots = plan.roles.len() + usize::from(plan.roles.len() > 1);
    let frames = sequence_frames(
        plan.sample_rate,
        w,
        estimator.test_signal.len(),
        plan.roles.len(),
    )
    .ok_or_else(|| invalid("sequence size overflow"))?;
    let stride = (frames - lead) / slots;
    let count = frames
        .checked_mul(usize::from(channels))
        .ok_or_else(|| invalid("sequence size overflow"))?;
    // Bounded up front, before opening hardware.
    if !sequence_fits(
        plan.sample_rate,
        w,
        estimator.test_signal.len(),
        plan.roles.len(),
        channels,
    ) {
        return Err(invalid("measurement sequence exceeds 512 MiB"));
    }
    let mut interleaved = vec![0.0; count];
    // 16-bit triangular dither, 2 LSB peak to peak as in REW: some converters mute
    // digital silence. The baseline before it stays silent and measures the room alone.
    let mut noise = Noise::new(1);
    for frame in interleaved
        .chunks_exact_mut(usize::from(channels))
        .take(lead)
        .skip(baseline_frames)
    {
        for role in &plan.roles {
            let uniform = (noise.sample() + noise.sample()) / 12_f64.sqrt();
            frame[usize::from(role.channel - 1)] = (uniform / 32_768.0) as f32;
        }
    }
    let mut sweep_starts = Vec::with_capacity(slots);
    for (i, role) in plan.roles.iter().cycle().take(slots).enumerate() {
        let start = lead + stride * i;
        sweep_starts.push(start);
        for (j, &x) in estimator.test_signal.iter().enumerate() {
            interleaved[(start + j) * usize::from(channels) + usize::from(role.channel - 1)] =
                x as f32;
        }
    }
    Ok(SweepSequence {
        playback: PlaybackBuffer {
            sample_rate: plan.sample_rate,
            channels,
            interleaved,
        },
        sweep_starts,
        stride,
        baseline_frames,
    })
}

/// Largest clock difference taken for a real one. Audio crystals stay within about
/// 100 ppm each, so a larger lag means that something else moved.
const MAX_CLOCK_SKEW: f64 = 250e-6;
/// Three standard errors of the lag may reach 20 us: 0.6 degrees at 80 Hz and a
/// twelfth of the engine's 0.25 ms delay grid.
const MAX_LAG_ERROR_SECONDS: f64 = 20e-6;
/// Sweep and repeat must explain 81 % of each other's energy.
const MIN_MATCH: f64 = 0.9;
/// Half width of the band-limited interpolation between samples.
const TAPS: usize = 16;

fn largest_lag(elapsed: usize) -> usize {
    (elapsed as f64 * MAX_CLOCK_SKEW).ceil() as usize + 1
}

/// Hann-windowed sinc weights that read `fraction` of a sample after `values[TAPS]`.
fn interpolate(values: &[f64], fraction: f64) -> f64 {
    values
        .iter()
        .enumerate()
        .map(|(i, value)| {
            let x = std::f64::consts::PI * (i as f64 - TAPS as f64 - fraction);
            let sinc = if x == 0.0 { 1.0 } else { x.sin() / x };
            let width = x / (TAPS + 1) as f64;
            value * sinc * (0.5 + 0.5 * width.cos())
        })
        .sum()
}

/// Capture clock rate relative to the playback clock, minus one, from the first
/// sweep and its repeat `elapsed` frames later. Both cross the same speaker, room
/// and devices, so reverberation and latency cancel and only the clocks can move
/// the repeat. `first` is the direct sound; `repeat` starts `largest_lag + TAPS`
/// frames earlier on its own sweep and ends as much later. `None` when the two do
/// not match or the lag is less certain than `MAX_LAG_ERROR_SECONDS`.
fn clock_skew(first: &[f64], repeat: &[f64], elapsed: usize, rate: f64, noise: f64) -> Option<f64> {
    let energy = |v: &[f64]| v.iter().map(|x| x * x).sum::<f64>();
    let reach = largest_lag(elapsed) + TAPS;
    let count = first.len();
    let first_energy = energy(first);
    let audible = noise * count as f64 * 10_f64.powf(LOW_SNR_DB / 10.0);
    if repeat.len() != count + 2 * reach || first_energy <= audible || first_energy == 0.0 {
        return None;
    }
    let products: Vec<f64> = repeat
        .windows(count)
        .map(|y| first.iter().zip(y).map(|(a, b)| a * b).sum())
        .collect();
    let matched = |lag: usize| {
        let y = energy(&repeat[lag..lag + count]);
        if y <= audible {
            0.0
        } else {
            products[lag] / (first_energy * y).sqrt()
        }
    };
    let best = (TAPS..products.len() - TAPS)
        .map(|lag| (lag, matched(lag)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    // The products are as band-limited as the response, so they can be read
    // between samples. A match judged at whole samples would lose up to 26 %.
    let (_, fraction) = (-32..=32)
        .map(|step| {
            let fraction = f64::from(step) / 32.0;
            let around = &products[best - TAPS..=best + TAPS];
            (interpolate(around, fraction), fraction)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let aligned: Vec<f64> = (best..best + count)
        .map(|i| interpolate(&repeat[i - TAPS..=i + TAPS], fraction))
        .collect();
    let product: f64 = first.iter().zip(&aligned).map(|(a, b)| a * b).sum();
    if product < MIN_MATCH * (first_energy * energy(&aligned)).sqrt() {
        return None;
    }
    // What the repeat does not share with the first sweep (noise, a moving
    // microphone) shifts the best lag as far as it resembles the slope of the
    // response. Weight its spectrum by the slope's to get that standard error.
    let gain = product / first_energy;
    let points = (2 * count).next_power_of_two();
    let mut slope = vec![0.0; points];
    let mut residual = vec![0.0; points];
    for i in 1..count - 1 {
        slope[i] = gain * (first[i + 1] - first[i - 1]) / 2.0;
        residual[i] = aligned[i] - gain * first[i];
    }
    let projected: f64 = fft::rfft(&slope)
        .iter()
        .zip(fft::rfft(&residual))
        .map(|(s, r)| 2.0 * s.norm_sqr() * r.norm_sqr())
        .sum::<f64>()
        / (points * count) as f64;
    let error = 3.0 * projected.sqrt() / energy(&slope);
    let lag = best as f64 - reach as f64 + fraction;
    if !(error <= MAX_LAG_ERROR_SECONDS * rate && lag.abs() <= elapsed as f64 * MAX_CLOCK_SKEW) {
        return None;
    }
    // One clock, or a difference below the resolution: keep the times as recorded.
    Some(if lag.abs() < error.max(0.5) {
        0.0
    } else {
        lag / elapsed as f64
    })
}

pub fn measure_position(
    backend: &dyn AudioBackend,
    plan: &MeasurementPlan,
    position: u32,
    cancel: &CancelToken,
    on_event: &mut dyn FnMut(SessionEvent),
) -> Result<PositionMeasurement, AudioError> {
    check_cancel(cancel)?;
    if position == 0 {
        return Err(invalid("position must be positive"));
    }
    let estimator = SweepEstimator::new(
        plan.sample_rate,
        plan.start_frequency,
        plan.end_frequency,
        sweep_length_samples(&plan.sweep_length)?,
        plan.level_dbfs,
        0.005,
    )?;
    check_cancel(cancel)?;
    let sequence = sweep_sequence(plan, &estimator)?;
    let input_channels = plan
        .input_channel
        .max(plan.loopback_input_channel.unwrap_or(1));
    let mut request = SessionRequest::new(
        plan.output.clone(),
        plan.input.clone(),
        sequence.playback,
        input_channels,
    );
    request.share = plan.share;
    let recording = play_and_record(backend, request, cancel, on_event)?;
    check_cancel(cancel)?;
    check_recording(&recording)?;
    let channels = usize::from(input_channels);
    let channel_range = |channel: u16, start: usize, end: usize| -> Vec<f64> {
        recording.interleaved[start * channels..end * channels]
            .chunks_exact(channels)
            .map(|frame| f64::from(frame[usize::from(channel - 1)]))
            .collect()
    };
    let rate = f64::from(plan.sample_rate);
    let pre = (plan.window.pre_roll_seconds * rate).round() as usize;
    let post = (plan.window.post_onset_seconds * rate).ceil() as usize;
    // Sweeps that start later in their slot than this leave no usable response.
    let latest = sequence.stride
        - estimator.test_signal.len()
        - (SHORTEST_RESPONSE_SECONDS * rate).ceil() as usize;
    let silent = || AudioError::Recording {
        issue: RecordingIssue::Silent,
        detail: "the microphone channel holds only zeros".into(),
    };
    if recording
        .interleaved
        .iter()
        .skip(usize::from(plan.input_channel - 1))
        .step_by(channels)
        .all(|x| *x == 0.0)
    {
        return Err(silent());
    }
    let baseline_end = sequence.baseline_frames.saturating_sub(pre);
    let baseline = channel_range(plan.input_channel, 0, baseline_end);
    let noise_power = power(&baseline);
    let mut skew: Option<f64> = None;
    let mut latency_samples = None;
    let mut roles = Vec::new();
    for (index, role) in plan.roles.iter().enumerate() {
        check_cancel(cancel)?;
        // The slot follows the capture clock, so drift cannot eat its pre-roll.
        let elapsed = sequence.sweep_starts[index] - sequence.sweep_starts[0];
        let drift = skew.unwrap_or(0.0) * elapsed as f64;
        let start =
            (sequence.sweep_starts[index] - pre).saturating_add_signed(drift.round() as isize);
        let end = start + sequence.stride;
        if let Some(loopback_channel) = plan.loopback_input_channel
            && index == 0
        {
            let loopback = channel_range(loopback_channel, start, end);
            let ir = estimator.estimate(&loopback)?;
            let peak = peak_index(&ir[..latest]);
            if ir[peak].abs() < 1e-8 || peak < pre {
                return Err(invalid("missing loopback reference"));
            }
            latency_samples = Some(peak - pre);
        }
        let mic = channel_range(plan.input_channel, start, end);
        let (ir, raw) = estimator.estimate_with_noise_and_raw(&mic, noise_power, true)?;
        let raw = raw.expect("raw estimate was requested");
        check_cancel(cancel)?;
        let search = &ir[..latest];
        let peak = peak_index(search);
        if search[peak].abs() < 1e-12 {
            return Err(silent());
        }
        let onset = (0..=peak)
            .find(|&i| ir[i].abs() >= ir[peak].abs() * 0.1)
            .unwrap_or(peak);
        let crop_start = onset as isize - pre as isize;
        let cropped: Vec<f32> = (0..pre + post)
            .map(|i| {
                let j = crop_start + i as isize;
                if j < 0 {
                    0.0
                } else {
                    ir.get(j as usize).copied().unwrap_or(0.0) as f32
                }
            })
            .collect();
        // SNR is measured on the Farina IR before colour flattening: stationary
        // white baseline noise has variance sigma² * sum(inverse²). This avoids
        // spuriously treating the inverse's processing gain as microphone gain.
        let noise_ir_power =
            noise_power * estimator.inverse_filter.iter().map(|x| x * x).sum::<f64>();
        let raw_origin = estimator.test_signal.len() - 1;
        let direct = |start: usize| {
            let end = (start + (rate * 0.01).round() as usize).min(raw.len());
            let power = power(&raw[start..end]) - noise_ir_power;
            10.0 * (power.max(f64::MIN_POSITIVE) / noise_ir_power).log10()
        };
        let direct_start = raw_origin + peak_index(&raw[raw_origin..raw_origin + latest]);
        let snr_db = direct(direct_start);
        // Only a clear response counts as late: noise peaks anywhere in the slot.
        let anywhere = raw_origin + peak_index(&raw[raw_origin..raw_origin + sequence.stride]);
        if anywhere >= raw_origin + latest && direct(anywhere) >= LOW_SNR_DB {
            return Err(AudioError::Recording {
                issue: RecordingIssue::Late,
                detail: format!(
                    "{} was heard {:.2} s after its sweep was played",
                    role.role,
                    (anywhere - raw_origin - pre) as f64 / rate
                ),
            });
        }
        if index == 0 && plan.roles.len() > 1 {
            let elapsed = sequence.sweep_starts[plan.roles.len()] - sequence.sweep_starts[0];
            let reach = largest_lag(elapsed) + TAPS;
            let from = start + elapsed - reach;
            let repeat = channel_range(plan.input_channel, from, from + sequence.stride);
            let repeat = estimator.estimate_raw(&repeat);
            // 10 ms on both sides of the direct sound.
            let around = (rate * 0.01).round() as usize;
            let (a, b) = (direct_start - around, direct_start + around);
            skew = repeat
                .get(a..b + 2 * reach)
                .and_then(|repeat| clock_skew(&raw[a..b], repeat, elapsed, rate, noise_ir_power));
        }
        let t0 = (crop_start - pre as isize - latency_samples.unwrap_or(0) as isize) as f64 / rate
            - (drift - drift.round()) / rate;
        roles.push(MeasuredRole {
            role: role.role.clone(),
            position,
            sample_rate: plan.sample_rate,
            ir: cropped,
            t0,
            snr_db,
            clipped_samples: mic.iter().filter(|x| x.abs() >= FULL_SCALE).count(),
        });
    }
    check_cancel(cancel)?;
    Ok(PositionMeasurement {
        roles,
        latency_samples,
        clock_skew_ppm: skew.map(|s| s * 1e6),
    })
}

pub(crate) fn power(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.iter().map(|x| x * x).sum::<f64>() / samples.len() as f64
}
pub(crate) fn peak_index(samples: &[f64]) -> usize {
    samples
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
        .map_or(0, |(i, _)| i)
}
