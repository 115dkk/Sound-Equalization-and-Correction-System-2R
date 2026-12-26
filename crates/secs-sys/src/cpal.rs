// Ported from Impulcifer-pip313 impulcifer-audio-io/src/cpal_backend.rs, commit cac2217.
// MIT; Copyright (c) 2018- Jaakko Pasanen, 2024- 115dkk, 2025- LionLion123, SDC.
// See ../THIRD_PARTY_LICENSES.txt and docs/THIRD_PARTY.md.
//! CPAL transport for macOS and Linux. Windows measures through WASAPI only
//! (ADR 0005); this module and its `cpal` dependency are not built there.
//!
//! ShareMode is ignored by CPAL, but retained as request/report metadata.
//! The requested rate must be natively supported. Streams use the device's
//! smallest supported channel count that can carry the request, map requested
//! channels to the first device channels, and do not resample. Device ids are
//! names, scoped by host_api; duplicate names within one host are therefore
//! inherently ambiguous in the shared Endpoint contract.
//!
//! CPAL has no drain API. Completion waits two full final callback periods after
//! the callback that consumes the last sample (one for that buffer, one extra).
//! The period is max(buffer frames / rate, observed callback interval). This is
//! a heuristic, not proof of DAC delivery. See DrainDiagnostics for measurements.

use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use secs_audio::{
    AudioBackend, AudioError, CancelToken, CaptureRead, Direction, Endpoint, InputSession,
    OutputSession, PlaybackReport, ProbeResult, ShareMode, StreamSpec,
};

use crate::channels::{
    device_fits, frame_aligned, is_frame_aligned, narrow_frames, validate_spec, widen_frames,
};
use crate::{STALL, collect_endpoints};

const POLL: Duration = Duration::from_millis(5);
const PACKET_SAMPLES: usize = 1024;
const QUEUE_PACKETS: usize = 256;
#[cfg(any(target_os = "macos", test))]
const TIMESTAMP_TOLERANCE_FLOOR_NS: u64 = 2_000_000;

#[cfg(any(target_os = "macos", test))]
fn timestamp_has_gap(
    previous_ns: u64,
    previous_frames: usize,
    sample_rate: u32,
    current_ns: u64,
) -> bool {
    if sample_rate == 0 {
        return true;
    }
    let previous_duration_ns = ((previous_frames as u128 * 1_000_000_000) / u128::from(sample_rate))
        .min(u128::from(u64::MAX)) as u64;
    let expected_ns = previous_ns.saturating_add(previous_duration_ns);
    let tolerance_ns = TIMESTAMP_TOLERANCE_FLOOR_NS.max(previous_duration_ns / 2);
    current_ns.abs_diff(expected_ns) > tolerance_ns
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CpalBackend;

fn backend_error(e: impl std::fmt::Display) -> AudioError {
    AudioError::Backend(format!("CPAL: {e}"))
}

// The name cpal's Display writes. Display itself fails when the device is gone,
// and to_string would panic then.
fn device_name(
    description: Result<cpal::DeviceDescription, cpal::Error>,
) -> Result<String, AudioError> {
    description
        .map(|d| d.name().to_owned())
        .map_err(backend_error)
}

fn find_device(endpoint: &Endpoint) -> Result<cpal::Device, AudioError> {
    for id in cpal::available_hosts() {
        if id.name() != endpoint.host_api {
            continue;
        }
        let host = cpal::host_from_id(id).map_err(backend_error)?;
        for device in host.devices().map_err(backend_error)? {
            if device_name(device.description()).is_ok_and(|name| name == endpoint.id) {
                return Ok(device);
            }
        }
    }
    Err(AudioError::DeviceNotFound(format!(
        "{} / {}",
        endpoint.host_api, endpoint.id
    )))
}

fn ranges(
    device: &cpal::Device,
    direction: Direction,
) -> Result<Vec<cpal::SupportedStreamConfigRange>, AudioError> {
    match direction {
        Direction::Input => device
            .supported_input_configs()
            .map(|x| x.collect())
            .map_err(backend_error),
        Direction::Output => device
            .supported_output_configs()
            .map(|x| x.collect())
            .map_err(backend_error),
    }
}

fn pcm(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::I8
            | SampleFormat::I16
            | SampleFormat::I24
            | SampleFormat::I32
            | SampleFormat::I64
            | SampleFormat::U8
            | SampleFormat::U16
            | SampleFormat::U24
            | SampleFormat::U32
            | SampleFormat::U64
            | SampleFormat::F32
            | SampleFormat::F64
    )
}

fn choose_config(
    supported: &[cpal::SupportedStreamConfigRange],
    spec: StreamSpec,
) -> Option<cpal::SupportedStreamConfig> {
    supported
        .iter()
        .filter(|range| {
            range.channels() >= spec.channels
                && range.min_sample_rate() <= spec.sample_rate
                && spec.sample_rate <= range.max_sample_rate()
                && pcm(range.sample_format())
        })
        // Exact channel counts come first, followed by the narrowest wider
        // transport. Prefer float only among otherwise equal choices.
        .min_by_key(|range| (range.channels(), range.sample_format() != SampleFormat::F32))
        .copied()
        .map(|range| range.with_sample_rate(spec.sample_rate))
}

fn select_config(
    device: &cpal::Device,
    direction: Direction,
    spec: StreamSpec,
) -> Result<cpal::SupportedStreamConfig, AudioError> {
    validate_spec(spec)?;
    choose_config(&ranges(device, direction)?, spec).ok_or_else(|| {
        AudioError::UnsupportedFormat(format!(
            "native {:?} {} Hz with at least {} channels unavailable",
            direction, spec.sample_rate, spec.channels
        ))
    })
}

// All branches use CPAL/dasp's native equilibrium and numeric conversions.
macro_rules! with_sample_type {
    ($format:expr, $function:ident $(, $arg:expr)*) => {
        match $format {
            SampleFormat::I8 => $function::<i8>($($arg),*),
            SampleFormat::I16 => $function::<i16>($($arg),*),
            SampleFormat::I24 => $function::<cpal::I24>($($arg),*),
            SampleFormat::I32 => $function::<i32>($($arg),*),
            SampleFormat::I64 => $function::<i64>($($arg),*),
            SampleFormat::U8 => $function::<u8>($($arg),*),
            SampleFormat::U16 => $function::<u16>($($arg),*),
            SampleFormat::U24 => $function::<cpal::U24>($($arg),*),
            SampleFormat::U32 => $function::<u32>($($arg),*),
            SampleFormat::U64 => $function::<u64>($($arg),*),
            SampleFormat::F32 => $function::<f32>($($arg),*),
            SampleFormat::F64 => $function::<f64>($($arg),*),
            _ => Err(AudioError::UnsupportedFormat("non-PCM transport".into())),
        }
    };
}

impl CpalBackend {
    pub fn new() -> Self {
        Self
    }

    pub fn open_output_session(
        &self,
        endpoint: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<CpalOutputSession, AudioError> {
        let device = find_device(endpoint)?;
        let config = select_config(&device, Direction::Output, spec)?;
        Ok(CpalOutputSession {
            device,
            config,
            spec,
            mode,
            diagnostics: None,
            _not_send: PhantomData,
        })
    }
}

impl AudioBackend for CpalBackend {
    fn name(&self) -> &'static str {
        "cpal"
    }

    fn enumerate(&self) -> Result<Vec<Endpoint>, AudioError> {
        let mut read = Vec::new();
        for id in cpal::available_hosts() {
            // Headless Linux CI commonly exposes ALSA without a sound card. Treat
            // an unavailable host as an empty host so enumeration remains a query,
            // not a request to open hardware.
            let Ok(host) = cpal::host_from_id(id) else {
                continue;
            };
            let default_input = host
                .default_input_device()
                .and_then(|d| device_name(d.description()).ok());
            let default_output = host
                .default_output_device()
                .and_then(|d| device_name(d.description()).ok());
            let Ok(devices) = host.devices() else {
                continue;
            };
            for device in devices {
                // Unsupported directions legitimately have no default/ranges.
                let inputs = device
                    .supported_input_configs()
                    .map(|r| r.collect::<Vec<_>>())
                    .unwrap_or_default();
                let outputs = device
                    .supported_output_configs()
                    .map(|r| r.collect::<Vec<_>>())
                    .unwrap_or_default();
                let max_input = inputs.iter().map(|r| r.channels()).max().unwrap_or(0);
                let max_output = outputs.iter().map(|r| r.channels()).max().unwrap_or(0);
                if max_input == 0 && max_output == 0 {
                    continue;
                }
                let default = device
                    .default_output_config()
                    .or_else(|_| device.default_input_config())
                    .map_err(backend_error);
                let name = match device_name(device.description()) {
                    Ok(name) => name,
                    Err(error) => {
                        read.push(Err(error));
                        continue;
                    }
                };
                read.push(default.map(|default| Endpoint {
                    id: name.clone(),
                    name: name.clone(),
                    host_api: id.name().into(),
                    max_input_channels: max_input,
                    max_output_channels: max_output,
                    default_samplerate: f64::from(default.sample_rate()),
                    is_default_input: max_input > 0 && default_input.as_ref() == Some(&name),
                    is_default_output: max_output > 0 && default_output.as_ref() == Some(&name),
                }));
            }
        }
        collect_endpoints(read)
    }

    fn probe(
        &self,
        endpoint: &Endpoint,
        direction: Direction,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<ProbeResult, AudioError> {
        let device = find_device(endpoint)?;
        let (supported, native_sample_rate, native_channels, detail) =
            match select_config(&device, direction, spec) {
                Ok(config) => {
                    let detail = if config.channels() > spec.channels {
                        format!(
                            "device has {} channels; using the first {}; CPAL ignores ShareMode",
                            config.channels(),
                            spec.channels
                        )
                    } else {
                        "native tuple; CPAL ignores ShareMode".into()
                    };
                    (true, config.sample_rate(), config.channels(), detail)
                }
                Err(AudioError::UnsupportedFormat(detail)) => {
                    (false, spec.sample_rate, spec.channels, detail)
                }
                Err(e) => return Err(e),
            };
        Ok(ProbeResult {
            supported,
            mode,
            native_sample_rate,
            native_channels,
            detail,
        })
    }

    fn open_output(
        &self,
        endpoint: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<Box<dyn OutputSession>, AudioError> {
        Ok(Box::new(self.open_output_session(endpoint, spec, mode)?))
    }

    fn open_input(
        &self,
        endpoint: &Endpoint,
        spec: StreamSpec,
        _mode: ShareMode,
    ) -> Result<Box<dyn InputSession>, AudioError> {
        validate_spec(spec)?;
        if usize::from(spec.channels) > PACKET_SAMPLES {
            return Err(AudioError::UnsupportedFormat(
                "capture channel count exceeds packet capacity".into(),
            ));
        }
        let device = find_device(endpoint)?;
        let config = select_config(&device, Direction::Input, spec)?;
        let state = Arc::new(CallbackState::new());
        let (tx, rx) = mpsc::sync_channel(QUEUE_PACKETS);
        let stream = with_sample_type!(
            config.sample_format(),
            build_input,
            &device,
            config.config(),
            tx,
            state.clone(),
            spec
        )?;
        Ok(Box::new(CpalInputSession {
            stream: Some(stream),
            spec,
            rx,
            state,
            pending: None,
            pending_offset: 0,
            started: false,
            _not_send: PhantomData,
        }))
    }
}

struct CallbackState {
    epoch: Instant,
    failed: AtomicBool,
    error_kind: AtomicUsize,
    #[cfg(not(target_os = "macos"))]
    xruns: AtomicUsize,
    discontinuity: AtomicBool,
    armed_ns: AtomicU64,
    last_callback_ns: AtomicU64,
    cursor: AtomicUsize,
    final_ns: AtomicU64,
    final_period_ns: AtomicU64,
    #[cfg(target_os = "macos")]
    overload_notices: AtomicUsize,
    #[cfg(any(target_os = "macos", test))]
    timestamp_gaps: AtomicUsize,
    #[cfg(any(target_os = "macos", test))]
    timestamp_initialized: AtomicBool,
    #[cfg(any(target_os = "macos", test))]
    previous_timestamp_ns: AtomicU64,
    #[cfg(any(target_os = "macos", test))]
    previous_timestamp_frames: AtomicUsize,
}

impl CallbackState {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            failed: AtomicBool::new(false),
            error_kind: AtomicUsize::new(0),
            #[cfg(not(target_os = "macos"))]
            xruns: AtomicUsize::new(0),
            discontinuity: AtomicBool::new(false),
            armed_ns: AtomicU64::new(0),
            last_callback_ns: AtomicU64::new(0),
            cursor: AtomicUsize::new(0),
            final_ns: AtomicU64::new(0),
            final_period_ns: AtomicU64::new(0),
            #[cfg(target_os = "macos")]
            overload_notices: AtomicUsize::new(0),
            #[cfg(any(target_os = "macos", test))]
            timestamp_gaps: AtomicUsize::new(0),
            #[cfg(any(target_os = "macos", test))]
            timestamp_initialized: AtomicBool::new(false),
            #[cfg(any(target_os = "macos", test))]
            previous_timestamp_ns: AtomicU64::new(0),
            #[cfg(any(target_os = "macos", test))]
            previous_timestamp_frames: AtomicUsize::new(0),
        }
    }
    fn stream_error(&self, error: cpal::Error) {
        if error.kind() == cpal::ErrorKind::Xrun {
            #[cfg(target_os = "macos")]
            self.overload_notices.fetch_add(1, Ordering::Relaxed);
            #[cfg(not(target_os = "macos"))]
            {
                self.xruns.fetch_add(1, Ordering::Relaxed);
                self.discontinuity.store(true, Ordering::Release);
            }
            return;
        }
        // Keep error callbacks allocation-free; format the diagnostic on caller.
        let kind = match error.kind() {
            cpal::ErrorKind::RealtimeDenied => 2,
            cpal::ErrorKind::DeviceChanged => 3,
            cpal::ErrorKind::StreamInvalidated => 4,
            cpal::ErrorKind::DeviceNotAvailable => 5,
            _ => 6,
        };
        self.error_kind.store(kind, Ordering::Relaxed);
        self.failed.store(true, Ordering::Release);
    }
    fn failure(&self) -> AudioError {
        let kind = match self.error_kind.load(Ordering::Relaxed) {
            1 => "Xrun",
            2 => "RealtimeDenied",
            3 => "DeviceChanged",
            4 => "StreamInvalidated",
            5 => "DeviceNotAvailable",
            6 => "other backend error",
            _ => "invalid callback data or disconnected queue",
        };
        backend_error(format!("asynchronous stream error: {kind}"))
    }
    fn now_ns(&self) -> u64 {
        (self.epoch.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64).saturating_add(1)
    }
    #[cfg(any(target_os = "macos", test))]
    fn record_timestamp(&self, current_ns: u64, frames: usize, sample_rate: u32) {
        let previous_ns = self
            .previous_timestamp_ns
            .swap(current_ns, Ordering::AcqRel);
        let previous_frames = self
            .previous_timestamp_frames
            .swap(frames, Ordering::AcqRel);
        if self.timestamp_initialized.swap(true, Ordering::AcqRel)
            && timestamp_has_gap(previous_ns, previous_frames, sample_rate, current_ns)
        {
            self.timestamp_gaps.fetch_add(1, Ordering::Relaxed);
            self.discontinuity.store(true, Ordering::Release);
        }
    }
    #[cfg(target_os = "macos")]
    fn print_diagnostics(&self, stream: &str) {
        let overloads = self.overload_notices.load(Ordering::Relaxed);
        let gaps = self.timestamp_gaps.load(Ordering::Relaxed);
        if overloads > 0 || gaps > 0 {
            eprintln!(
                "secs-sys cpal: {stream} stream: {overloads} overload notices, {gaps} timestamp gaps"
            );
        }
    }
    /// Starts the stream and counts silence from there: opening and starting
    /// one can take longer than [`STALL`] (a Bluetooth output). Both sessions
    /// start their stream here, so neither can leave the count out. Kept apart
    /// from `last_callback_ns`, whose 0 tells `render` that no callback has
    /// given it a period yet.
    fn start(&self, play: impl FnOnce() -> Result<(), cpal::Error>) -> Result<(), AudioError> {
        play().map_err(backend_error)?;
        self.armed_ns.store(self.now_ns(), Ordering::Release);
        Ok(())
    }
    fn check(&self, cancel: &CancelToken) -> Result<(), AudioError> {
        if cancel.is_cancelled() {
            return Err(AudioError::Cancelled);
        }
        if self.failed.load(Ordering::Acquire) {
            return Err(self.failure());
        }
        let last = self
            .last_callback_ns
            .load(Ordering::Acquire)
            .max(self.armed_ns.load(Ordering::Acquire));
        if self.now_ns().saturating_sub(last) > STALL.as_nanos() as u64 {
            return Err(backend_error("audio callbacks stalled for two seconds"));
        }
        Ok(())
    }
}

/// Timing from the latest successful playback, relative to stream construction.
#[derive(Clone, Copy, Debug)]
pub struct DrainDiagnostics {
    pub final_callback_at: Duration,
    pub final_callback_period: Duration,
    pub waited_after_final: Duration,
}

#[derive(Debug)]
pub struct CpalOutputSession {
    device: cpal::Device,
    config: cpal::SupportedStreamConfig,
    spec: StreamSpec,
    mode: ShareMode,
    diagnostics: Option<DrainDiagnostics>,
    _not_send: PhantomData<Rc<()>>,
}

impl CpalOutputSession {
    pub fn drain_diagnostics(&self) -> Option<DrainDiagnostics> {
        self.diagnostics
    }
}

// This helper only copies/converts samples and updates atomics. The source Arc
// remains owned by the caller until after the stream is dropped.
fn render<T: Sample + FromSample<f32>>(
    dst: &mut [T],
    source: &[f32],
    state: &CallbackState,
    spec: StreamSpec,
    device_channels: u16,
    _callback: Option<&cpal::OutputCallbackInfo>,
) {
    let now = state.now_ns();
    let previous = state.last_callback_ns.swap(now, Ordering::AcqRel);
    dst.fill(T::EQUILIBRIUM);

    if !is_frame_aligned(dst.len(), device_channels)
        || !is_frame_aligned(source.len(), spec.channels)
        || !device_fits(spec.channels, device_channels)
    {
        state.failed.store(true, Ordering::Release);
        return;
    }
    let source_channels = usize::from(spec.channels);
    let device_width = usize::from(device_channels);

    #[cfg(target_os = "macos")]
    if let Some(callback) = _callback {
        let playback_ns = callback
            .timestamp()
            .playback
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        state.record_timestamp(playback_ns, dst.len() / device_width, spec.sample_rate);
    }

    let cursor = state.cursor.load(Ordering::Relaxed);
    let source_len = source.len();
    let Some(source) = source.get(cursor..) else {
        state.failed.store(true, Ordering::Release);
        return;
    };
    let remaining_frames = source.len() / source_channels;
    let count_frames = (dst.len() / device_width).min(remaining_frames);
    let count = count_frames * source_channels;
    let target_count = count_frames * device_width;
    if widen_frames(
        &source[..count],
        &mut dst[..target_count],
        spec.channels,
        device_channels,
        T::EQUILIBRIUM,
        |sample| T::from_sample(sample.clamp(-1.0, 1.0)),
    )
    .is_err()
    {
        state.failed.store(true, Ordering::Release);
        return;
    }
    if cursor < source_len && cursor + count == source_len {
        let nominal = Duration::from_secs_f64(
            (dst.len() / device_width) as f64 / f64::from(spec.sample_rate),
        );
        let observed = if previous == 0 {
            0
        } else {
            now.saturating_sub(previous)
        };
        state
            .final_period_ns
            .store((nominal.as_nanos() as u64).max(observed), Ordering::Relaxed);
        state.final_ns.store(now, Ordering::Release);
    }
    state.cursor.store(cursor + count, Ordering::Release);
}

fn build_output<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    source: Arc<[f32]>,
    state: Arc<CallbackState>,
    spec: StreamSpec,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let errors = state.clone();
    let device_channels = config.channels;
    device
        .build_output_stream(
            config,
            move |dst: &mut [T], callback| {
                render(dst, &source, &state, spec, device_channels, Some(callback));
            },
            move |error| errors.stream_error(error),
            Some(STALL),
        )
        .map_err(backend_error)
}

impl OutputSession for CpalOutputSession {
    fn play_to_completion(
        &mut self,
        interleaved: &[f32],
        cancel: &CancelToken,
    ) -> Result<PlaybackReport, AudioError> {
        frame_aligned(interleaved.len(), self.spec.channels)?;
        self.diagnostics = None;
        if cancel.is_cancelled() {
            return Err(AudioError::Cancelled);
        }
        if !interleaved.iter().all(|s| s.is_finite()) {
            return Err(AudioError::UnsupportedFormat("nonfinite playback".into()));
        }
        let frames = (interleaved.len() / usize::from(self.spec.channels)) as u64;
        if interleaved.is_empty() {
            return Ok(PlaybackReport {
                frames_submitted: 0,
                frames_drained: 0,
                mode: self.mode,
                underruns: 0,
                cancelled: false,
            });
        }
        let source: Arc<[f32]> = interleaved.into();
        let state = Arc::new(CallbackState::new());
        let stream = with_sample_type!(
            self.config.sample_format(),
            build_output,
            &self.device,
            self.config.config(),
            source.clone(),
            state.clone(),
            self.spec
        )?;
        state.start(|| stream.play())?;
        let result = (|| {
            loop {
                state.check(cancel)?;
                let final_ns = state.final_ns.load(Ordering::Acquire);
                let period = state.final_period_ns.load(Ordering::Relaxed);
                if state.cursor.load(Ordering::Acquire) == source.len()
                    && final_ns > 0
                    && state.now_ns().saturating_sub(final_ns) >= period.saturating_mul(2)
                {
                    self.diagnostics = Some(DrainDiagnostics {
                        final_callback_at: Duration::from_nanos(final_ns),
                        final_callback_period: Duration::from_nanos(period),
                        waited_after_final: Duration::from_nanos(
                            state.now_ns().saturating_sub(final_ns),
                        ),
                    });
                    return Ok(());
                }
                std::thread::sleep(POLL);
            }
        })();
        // Drop is the portable stop operation (pause is unsupported by some hosts).
        drop(stream);
        #[cfg(target_os = "macos")]
        state.print_diagnostics("output");
        result?;
        #[cfg(target_os = "macos")]
        let underruns = state.timestamp_gaps.load(Ordering::Relaxed);
        #[cfg(not(target_os = "macos"))]
        let underruns = state.xruns.load(Ordering::Relaxed);
        Ok(PlaybackReport {
            frames_submitted: frames,
            frames_drained: frames,
            mode: self.mode,
            underruns: underruns.min(u32::MAX as usize) as u32,
            cancelled: false,
        })
    }
}

#[derive(Clone, Copy)]
struct Packet {
    samples: [f32; PACKET_SAMPLES],
    len: usize,
    silent: bool,
}

fn capture<T: Sample>(
    source: &[T],
    tx: &mpsc::SyncSender<Packet>,
    state: &CallbackState,
    device_channels: u16,
    kept_channels: u16,
    _sample_rate: u32,
    _callback: Option<&cpal::InputCallbackInfo>,
) where
    f32: FromSample<T>,
{
    state
        .last_callback_ns
        .store(state.now_ns(), Ordering::Release);
    if usize::from(kept_channels) > PACKET_SAMPLES
        || !is_frame_aligned(source.len(), device_channels)
        || !device_fits(kept_channels, device_channels)
    {
        state.failed.store(true, Ordering::Release);
        return;
    }
    let device_width = usize::from(device_channels);
    let kept_width = usize::from(kept_channels);
    #[cfg(target_os = "macos")]
    if let Some(callback) = _callback {
        let capture_ns = callback
            .timestamp()
            .capture
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        state.record_timestamp(capture_ns, source.len() / device_width, _sample_rate);
    }
    // Drop whole frames on overflow: otherwise e.g. three-channel packets would
    // shift the channel positions in subsequent packets. Fixed Copy packets do
    // not allocate, destroy heap storage, or use blocking send in the callback.
    let packet_frames = PACKET_SAMPLES / kept_width;
    let source_samples_per_packet = packet_frames * device_width;
    for chunk in source.chunks(source_samples_per_packet) {
        let frames = chunk.len() / device_width;
        let mut packet = Packet {
            samples: [0.0; PACKET_SAMPLES],
            len: frames * kept_width,
            silent: true,
        };
        let target = &mut packet.samples[..packet.len];
        if narrow_frames(
            chunk,
            target,
            device_channels,
            kept_channels,
            f32::from_sample,
        )
        .is_err()
        {
            state.failed.store(true, Ordering::Release);
            return;
        }
        packet.silent = target.iter().all(|sample| *sample == 0.0);
        match tx.try_send(packet) {
            Ok(()) => (),
            Err(mpsc::TrySendError::Full(_)) => {
                state.discontinuity.store(true, Ordering::Release);
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                state.failed.store(true, Ordering::Release);
                return;
            }
        }
    }
}

fn build_input<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tx: mpsc::SyncSender<Packet>,
    state: Arc<CallbackState>,
    spec: StreamSpec,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let errors = state.clone();
    let device_channels = config.channels;
    let kept_channels = spec.channels;
    device
        .build_input_stream(
            config,
            move |src: &[T], callback| {
                capture(
                    src,
                    &tx,
                    &state,
                    device_channels,
                    kept_channels,
                    spec.sample_rate,
                    Some(callback),
                );
            },
            move |error| errors.stream_error(error),
            Some(STALL),
        )
        .map_err(backend_error)
}

struct CpalInputSession {
    stream: Option<cpal::Stream>,
    spec: StreamSpec,
    rx: mpsc::Receiver<Packet>,
    state: Arc<CallbackState>,
    pending: Option<Packet>,
    pending_offset: usize,
    started: bool,
    _not_send: PhantomData<Rc<()>>,
}

impl InputSession for CpalInputSession {
    fn start(&mut self) -> Result<(), AudioError> {
        if !self.started {
            let stream = self
                .stream
                .as_ref()
                .ok_or_else(|| backend_error("input already stopped"))?;
            self.state.start(|| stream.play())?;
            self.started = true;
        }
        Ok(())
    }

    fn read_into(
        &mut self,
        dst: &mut [f32],
        cancel: &CancelToken,
    ) -> Result<CaptureRead, AudioError> {
        frame_aligned(dst.len(), self.spec.channels)?;
        if !self.started {
            return Err(backend_error("input not started"));
        }
        let mut written = 0;
        let mut silent = false;
        self.state.check(cancel)?;
        while written < dst.len() {
            self.state.check(cancel)?;
            if self.pending.is_none() {
                match self.rx.recv_timeout(POLL) {
                    Ok(packet) => {
                        self.pending = Some(packet);
                        self.pending_offset = 0;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(backend_error("input callback disconnected"));
                    }
                }
            }
            if let Some(packet) = &self.pending {
                let count = (packet.len - self.pending_offset).min(dst.len() - written);
                dst[written..written + count].copy_from_slice(
                    &packet.samples[self.pending_offset..self.pending_offset + count],
                );
                silent |= packet.silent;
                self.pending_offset += count;
                written += count;
                if self.pending_offset == packet.len {
                    self.pending = None;
                }
            }
        }
        Ok(CaptureRead {
            frames: written / usize::from(self.spec.channels),
            silent,
            discontinuity: self.state.discontinuity.swap(false, Ordering::AcqRel),
        })
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        // Consuming the stream is portable; some hosts do not implement pause.
        // Stop is terminal and idempotent. Destruction remains on this worker.
        let stream = self.stream.take();
        #[cfg(target_os = "macos")]
        let stopped = stream.is_some();
        drop(stream);
        self.started = false;
        #[cfg(target_os = "macos")]
        if stopped {
            self.state.print_diagnostics("input");
        }
        if self.state.failed.load(Ordering::Acquire) {
            return Err(self.state.failure());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_name_read_leaves_the_other_devices_selectable() {
        let gone = Err(cpal::Error::new(cpal::ErrorKind::DeviceNotAvailable));
        let good = Ok(cpal::DeviceDescriptionBuilder::new("DAC").build());
        let read = [gone, good].map(|description| {
            device_name(description).map(|name| Endpoint {
                id: name.clone(),
                name,
                host_api: "test".into(),
                max_input_channels: 0,
                max_output_channels: 2,
                default_samplerate: 48_000.0,
                is_default_input: false,
                is_default_output: true,
            })
        });
        assert!(matches!(&read[0], Err(AudioError::Backend(_))));
        let endpoints = collect_endpoints(read).unwrap();
        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints[0].name, "DAC");
    }

    fn config_range(
        channels: u16,
        min_sample_rate: u32,
        max_sample_rate: u32,
        sample_format: SampleFormat,
    ) -> cpal::SupportedStreamConfigRange {
        cpal::SupportedStreamConfigRange::new(
            channels,
            min_sample_rate,
            max_sample_rate,
            cpal::SupportedBufferSize::Unknown,
            sample_format,
        )
    }

    fn stream_spec(sample_rate: u32, channels: u16) -> StreamSpec {
        StreamSpec {
            sample_rate,
            channels,
        }
    }

    #[test]
    fn timestamp_gap_accepts_exact_continuation() {
        assert!(!timestamp_has_gap(
            1_000_000_000,
            480,
            48_000,
            1_010_000_000
        ));
    }

    #[test]
    fn timestamp_gap_accepts_small_jitter() {
        assert!(!timestamp_has_gap(
            1_000_000_000,
            480,
            48_000,
            1_014_999_999
        ));
        assert!(!timestamp_has_gap(
            1_000_000_000,
            480,
            48_000,
            1_005_000_001
        ));
    }

    #[test]
    fn timestamp_gap_rejects_late_and_early_jumps() {
        assert!(timestamp_has_gap(1_000_000_000, 480, 48_000, 1_015_000_001));
        assert!(timestamp_has_gap(1_000_000_000, 480, 48_000, 1_004_999_999));
    }

    #[test]
    fn timestamp_gap_tolerance_has_two_millisecond_floor() {
        assert!(!timestamp_has_gap(1_000_000_000, 48, 48_000, 1_003_000_000));
        assert!(timestamp_has_gap(1_000_000_000, 48, 48_000, 1_003_000_001));
    }

    #[test]
    fn first_timestamp_only_sets_the_baseline() {
        let state = CallbackState::new();
        state.record_timestamp(9_000_000_000, 480, 48_000);
        assert_eq!(state.timestamp_gaps.load(Ordering::Relaxed), 0);
        assert!(!state.discontinuity.load(Ordering::Acquire));
        state.record_timestamp(9_010_000_000, 480, 48_000);
        assert_eq!(state.timestamp_gaps.load(Ordering::Relaxed), 0);
        assert!(!state.discontinuity.load(Ordering::Acquire));
    }

    #[test]
    fn config_choice_prefers_exact_channels_before_wider_float() {
        let supported = [
            config_range(4, 44100, 96000, SampleFormat::F32),
            config_range(2, 44100, 96000, SampleFormat::I16),
        ];
        let chosen = choose_config(&supported, stream_spec(48000, 2)).unwrap();
        assert_eq!(chosen.channels(), 2);
        assert_eq!(chosen.sample_format(), SampleFormat::I16);
    }

    #[test]
    fn config_choice_uses_the_fewest_wider_channels() {
        let supported = [
            config_range(8, 44100, 96000, SampleFormat::F32),
            config_range(4, 44100, 96000, SampleFormat::I16),
        ];
        let chosen = choose_config(&supported, stream_spec(48000, 2)).unwrap();
        assert_eq!(chosen.channels(), 4);
    }

    #[test]
    fn config_choice_rejects_narrow_channels_and_rates_outside_the_range() {
        assert!(
            choose_config(
                &[config_range(1, 44100, 96000, SampleFormat::F32)],
                stream_spec(48000, 2),
            )
            .is_none()
        );
        assert!(
            choose_config(
                &[config_range(2, 44100, 44100, SampleFormat::F32)],
                stream_spec(48000, 2),
            )
            .is_none()
        );
    }

    #[test]
    fn config_choice_prefers_f32_among_equal_channel_counts() {
        let supported = [
            config_range(2, 44100, 96000, SampleFormat::I16),
            config_range(2, 44100, 96000, SampleFormat::F32),
        ];
        let chosen = choose_config(&supported, stream_spec(48000, 2)).unwrap();
        assert_eq!(chosen.sample_format(), SampleFormat::F32);
    }

    #[test]
    fn callback_output_maps_one_channel_to_two_and_completes() {
        let state = CallbackState::new();
        let mut dst = [1.0; 6];
        let spec = stream_spec(1000, 1);
        render(&mut dst, &[0.25, -0.25], &state, spec, 2, None);
        assert_eq!(dst, [0.25, 0.0, -0.25, 0.0, 0.0, 0.0]);
        assert_eq!(state.cursor.load(Ordering::Acquire), 2);
        assert_eq!(state.final_period_ns.load(Ordering::Acquire), 3_000_000);
        let final_ns = state.final_ns.load(Ordering::Acquire);
        assert!(final_ns > 0);
        render(&mut dst, &[0.25, -0.25], &state, spec, 2, None);
        assert_eq!(dst, [0.0; 6]);
        assert_eq!(state.final_ns.load(Ordering::Acquire), final_ns);
    }

    #[test]
    fn callback_output_maps_two_channels_to_eight_and_completes() {
        let state = CallbackState::new();
        let mut dst = [1.0; 16];
        render(
            &mut dst,
            &[0.25, -0.25, 0.5, -0.5],
            &state,
            stream_spec(1000, 2),
            8,
            None,
        );
        assert_eq!(
            dst,
            [
                0.25, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            ]
        );
        assert_eq!(state.cursor.load(Ordering::Acquire), 4);
        assert_eq!(state.final_period_ns.load(Ordering::Acquire), 2_000_000);
        assert!(state.final_ns.load(Ordering::Acquire) > 0);
    }

    #[test]
    fn callback_output_keeps_three_channels_and_completes() {
        let state = CallbackState::new();
        let mut dst = [1.0; 9];
        render(
            &mut dst,
            &[0.25, -0.25, 0.5],
            &state,
            stream_spec(1000, 3),
            3,
            None,
        );
        assert_eq!(dst, [0.25, -0.25, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(state.cursor.load(Ordering::Acquire), 3);
        assert_eq!(state.final_period_ns.load(Ordering::Acquire), 3_000_000);
        assert!(state.final_ns.load(Ordering::Acquire) > 0);
    }

    #[test]
    fn callback_capture_is_bounded_and_reports_overflow() {
        let state = CallbackState::new();
        let (tx, rx) = mpsc::sync_channel(1);
        capture(
            &[0_i16; PACKET_SAMPLES + 7],
            &tx,
            &state,
            1,
            1,
            48_000,
            None,
        );
        let packet = rx.try_recv().unwrap();
        assert_eq!(packet.len, PACKET_SAMPLES);
        assert!(packet.silent);
        assert!(state.discontinuity.load(Ordering::Acquire));
        assert!(rx.try_recv().is_err());
        drop(rx);
        capture(&[1_i16], &tx, &state, 1, 1, 48_000, None);
        assert!(state.failed.load(Ordering::Acquire));
    }

    #[test]
    fn callback_capture_keeps_the_first_channel_of_stereo_frames() {
        let state = CallbackState::new();
        let (tx, rx) = mpsc::sync_channel(1);
        capture(
            &[0.25_f32, 0.75, -0.5, 1.0],
            &tx,
            &state,
            2,
            1,
            48_000,
            None,
        );
        let packet = rx.recv().unwrap();
        assert_eq!(packet.len, 2);
        assert_eq!(&packet.samples[..2], &[0.25, -0.5]);
    }

    #[test]
    fn callback_capture_accepts_a_device_frame_wider_than_packet_storage() {
        let state = CallbackState::new();
        let (tx, rx) = mpsc::sync_channel(1);
        let mut source = vec![0.0_f32; PACKET_SAMPLES + 1];
        source[0] = 0.25;
        capture(
            &source,
            &tx,
            &state,
            u16::try_from(PACKET_SAMPLES + 1).unwrap(),
            1,
            48_000,
            None,
        );
        let packet = rx.recv().unwrap();
        assert_eq!(packet.len, 1);
        assert_eq!(packet.samples[0], 0.25);
        assert!(!state.failed.load(Ordering::Acquire));
    }

    #[test]
    fn callback_capture_maps_eight_to_three_across_packet_boundaries() {
        let state = CallbackState::new();
        let (tx, rx) = mpsc::sync_channel(2);
        let mut source = Vec::new();
        for frame in 0..343 {
            source.extend([
                frame as f32,
                frame as f32 + 0.25,
                frame as f32 + 0.5,
                -1.0,
                -2.0,
                -3.0,
                -4.0,
                -5.0,
            ]);
        }
        capture(&source, &tx, &state, 8, 3, 48_000, None);
        let first = rx.recv().unwrap();
        let second = rx.recv().unwrap();
        assert_eq!(first.len, 1023);
        assert_eq!(&first.samples[..3], &[0.0, 0.25, 0.5]);
        assert_eq!(&first.samples[1020..1023], &[340.0, 340.25, 340.5]);
        assert_eq!(second.len, 6);
        assert_eq!(
            &second.samples[..6],
            &[341.0, 341.25, 341.5, 342.0, 342.25, 342.5]
        );
        assert!(!state.discontinuity.load(Ordering::Acquire));
    }

    #[test]
    fn callback_native_sample_conversion() {
        let state = CallbackState::new();
        let mut dst = [0_u16; 4];
        render(
            &mut dst,
            &[-1.0, 0.0, 0.5],
            &state,
            StreamSpec {
                sample_rate: 48000,
                channels: 1,
            },
            1,
            None,
        );
        assert_eq!(dst, [0, 32768, 49152, 32768]);
        let (tx, rx) = mpsc::sync_channel(1);
        capture(&dst, &tx, &state, 1, 1, 48_000, None);
        assert_eq!(&rx.recv().unwrap().samples[..4], &[-1.0, 0.0, 0.5, 0.0]);
    }

    #[test]
    fn callback_overflow_drops_whole_mapped_frames() {
        let state = CallbackState::new();
        let (tx, rx) = mpsc::sync_channel(1);
        let samples: Vec<f32> = (0..343)
            .flat_map(|frame| [0.0, 0.25, 0.5, frame as f32, -1.0, -2.0, -3.0, -4.0])
            .collect();
        capture(&samples, &tx, &state, 8, 3, 48_000, None);
        let packet = rx.recv().unwrap();
        assert_eq!(packet.len, 1023);
        assert!(state.discontinuity.load(Ordering::Acquire));
        capture(&samples[..16], &tx, &state, 8, 3, 48_000, None);
        assert_eq!(
            &rx.recv().unwrap().samples[..6],
            &[0.0, 0.25, 0.5, 0.0, 0.25, 0.5]
        );
    }

    #[test]
    fn capture_pending_partial_reads_flags_and_lifecycle() {
        let state = Arc::new(CallbackState::new());
        let (tx, rx) = mpsc::sync_channel(2);
        let mut session = CpalInputSession {
            stream: None,
            spec: StreamSpec {
                sample_rate: 48000,
                channels: 2,
            },
            rx,
            state: state.clone(),
            pending: None,
            pending_offset: 0,
            started: true,
            _not_send: PhantomData,
        };
        capture(&[0.0_f32; 6], &tx, &state, 2, 2, 48_000, None);
        capture(&[0.25_f32, 0.5], &tx, &state, 2, 2, 48_000, None);
        state.discontinuity.store(true, Ordering::Release);
        let cancel = CancelToken::new();
        let mut first = [1.0; 4];
        let report = session.read_into(&mut first, &cancel).unwrap();
        assert_eq!(report.frames, 2);
        assert!(report.silent && report.discontinuity);
        assert_eq!(first, [0.0; 4]);
        let mut second = [1.0; 4];
        let report = session.read_into(&mut second, &cancel).unwrap();
        assert_eq!(second, [0.0, 0.0, 0.25, 0.5]);
        assert!(report.silent);
        assert!(!report.discontinuity);
        assert!(session.read_into(&mut [0.0; 3], &cancel).is_err());
        cancel.cancel();
        assert!(matches!(
            session.read_into(&mut first, &cancel),
            Err(AudioError::Cancelled)
        ));
        session.stop().unwrap();
        session.stop().unwrap();
        assert!(session.start().is_err());
        assert!(session.read_into(&mut first, &CancelToken::new()).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn callback_xrun_is_only_an_overload_notice_on_macos() {
        let state = CallbackState::new();
        state.stream_error(cpal::ErrorKind::Xrun.into());
        state.check(&CancelToken::new()).unwrap();
        assert_eq!(state.overload_notices.load(Ordering::Relaxed), 1);
        assert_eq!(state.timestamp_gaps.load(Ordering::Relaxed), 0);
        assert!(!state.discontinuity.load(Ordering::Acquire));
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    #[test]
    fn callback_xrun_records_discontinuity_on_other_hosts() {
        let state = CallbackState::new();
        state.stream_error(cpal::ErrorKind::Xrun.into());
        state.check(&CancelToken::new()).unwrap();
        assert_eq!(state.xruns.load(Ordering::Relaxed), 1);
        assert!(state.discontinuity.load(Ordering::Acquire));
        state.stream_error(cpal::ErrorKind::StreamInvalidated.into());
        assert!(matches!(
            state.check(&CancelToken::new()),
            Err(AudioError::Backend(_))
        ));
    }

    #[test]
    fn time_spent_opening_a_stream_is_not_a_stall_td387() {
        let mut state = CallbackState::new();
        state.epoch -= STALL + POLL;
        let played = std::cell::Cell::new(false);
        state
            .start(|| {
                played.set(true);
                Ok(())
            })
            .unwrap();
        assert!(played.get());
        state.check(&CancelToken::new()).unwrap();

        // From there on, silence counts.
        state.epoch -= STALL + POLL;
        assert!(state.check(&CancelToken::new()).is_err());
    }

    #[test]
    fn a_late_first_callback_does_not_lengthen_the_drain_wait_td387() {
        let mut state = CallbackState::new();
        state.start(|| Ok(())).unwrap();
        state.epoch -= STALL;
        let mut dst = [0.0_f32; 3];
        render(&mut dst, &[0.25], &state, stream_spec(1000, 1), 1, None);
        assert_eq!(state.final_period_ns.load(Ordering::Acquire), 3_000_000);
    }

    #[test]
    fn callback_failure_and_stall_are_errors() {
        let state = CallbackState::new();
        state.failed.store(true, Ordering::Release);
        assert!(matches!(
            state.check(&CancelToken::new()),
            Err(AudioError::Backend(_))
        ));
        let mut state = CallbackState::new();
        state.epoch = Instant::now() - STALL - POLL;
        assert!(matches!(
            state.check(&CancelToken::new()),
            Err(AudioError::Backend(_))
        ));
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(state.check(&cancel), Err(AudioError::Cancelled)));
    }
}
