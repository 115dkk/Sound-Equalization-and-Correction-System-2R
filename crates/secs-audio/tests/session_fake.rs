// Ported from Impulcifer-pip313 crates/impulcifer-audio-io/tests/session_fake.rs, cac2217.
// MIT; original copyright and license in ../THIRD_PARTY_LICENSES.txt.
#![forbid(unsafe_code)]

use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use secs_audio::audio::*;
use secs_audio::level::{
    LevelInput, LevelOutput, LevelSignal, analyse_level, level_check_streaming,
};
use secs_audio::measurement::{MeasurementPlan, RoleOutput, measure_position};
use secs_audio::policy::{
    open_input_with_policy, open_output_with_policy, open_output_with_preference,
};
use secs_audio::session::{PlaybackBuffer, SessionEvent, SessionRequest, play_and_record};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Fault {
    #[default]
    None,
    Unsupported,
    Missing,
    InputOpen,
    OutputOpen,
    Start,
    Read,
    Stop,
    Play,
    ReadPanic,
    PlayPanic,
    OpenPanic,
    Count,
    Report,
    Underrun,
    NonFinite,
}

#[derive(Default)]
struct State {
    history: Vec<&'static str>,
    attempts: Vec<(Direction, ShareMode)>,
    submitted: Vec<f32>,
    owners: Vec<ThreadId>,
    output_active: bool,
    live_reports: usize,
}

#[derive(Default)]
struct Fake {
    state: Arc<Mutex<State>>,
    fault: Fault,
    duration: Duration,
    wait_for_live_reports: usize,
    open_hook: Option<Arc<dyn Fn(Direction) + Send + Sync + std::panic::RefUnwindSafe>>,
}

struct Affinity {
    owner: ThreadId,
    _not_send: PhantomData<Rc<()>>,
}
impl Affinity {
    fn new() -> Self {
        Self {
            owner: thread::current().id(),
            _not_send: PhantomData,
        }
    }
    fn check(&self) {
        assert_eq!(self.owner, thread::current().id());
    }
}
impl Drop for Affinity {
    fn drop(&mut self) {
        self.check();
    }
}

impl Fake {
    fn attempt(&self, direction: Direction, mode: ShareMode) -> Result<(), AudioError> {
        self.state.lock().unwrap().attempts.push((direction, mode));
        if let Some(hook) = &self.open_hook {
            hook(direction);
        }
        if self.fault == Fault::Unsupported && mode == ShareMode::Exclusive {
            return Err(AudioError::UnsupportedFormat("exclusive".into()));
        }
        if self.fault == Fault::Missing {
            return Err(AudioError::DeviceNotFound("missing".into()));
        }
        if self.fault == Fault::OpenPanic {
            panic!("open panic");
        }
        if (direction == Direction::Input && self.fault == Fault::InputOpen)
            || (direction == Direction::Output && self.fault == Fault::OutputOpen)
        {
            return Err(AudioError::Backend(format!("{direction:?} open")));
        }
        self.state
            .lock()
            .unwrap()
            .owners
            .push(thread::current().id());
        Ok(())
    }
}
impl AudioBackend for Fake {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn enumerate(&self) -> Result<Vec<Endpoint>, AudioError> {
        Ok(vec![endpoint()])
    }
    fn probe(
        &self,
        _: &Endpoint,
        _: Direction,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<ProbeResult, AudioError> {
        Ok(ProbeResult {
            supported: true,
            mode,
            native_sample_rate: spec.sample_rate,
            native_channels: spec.channels,
            detail: String::new(),
        })
    }
    fn open_output(
        &self,
        _: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<Box<dyn OutputSession>, AudioError> {
        self.attempt(Direction::Output, mode)?;
        self.state.lock().unwrap().history.push("output open");
        Ok(Box::new(Output {
            state: self.state.clone(),
            fault: self.fault,
            spec,
            mode,
            duration: self.duration,
            wait_for_live_reports: self.wait_for_live_reports,
            affinity: Affinity::new(),
        }))
    }
    fn open_input(
        &self,
        _: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<Box<dyn InputSession>, AudioError> {
        self.attempt(Direction::Input, mode)?;
        Ok(Box::new(Input {
            state: self.state.clone(),
            fault: self.fault,
            spec,
            cursor: 0,
            wait_for_output: self.wait_for_live_reports > 0,
            affinity: Affinity::new(),
        }))
    }
}

struct Output {
    state: Arc<Mutex<State>>,
    fault: Fault,
    spec: StreamSpec,
    mode: ShareMode,
    duration: Duration,
    wait_for_live_reports: usize,
    affinity: Affinity,
}
impl Drop for Output {
    fn drop(&mut self) {
        self.affinity.check();
        self.state.lock().unwrap().history.push("output drop");
    }
}
impl OutputSession for Output {
    fn play_to_completion(
        &mut self,
        data: &[f32],
        cancel: &CancelToken,
    ) -> Result<PlaybackReport, AudioError> {
        self.affinity.check();
        self.state.lock().unwrap().history.push("output play");
        self.state.lock().unwrap().submitted = data.to_vec();
        if self.fault == Fault::PlayPanic {
            panic!("play panic");
        }
        if self.fault == Fault::Play {
            return Err(AudioError::Backend("play".into()));
        }
        self.state.lock().unwrap().output_active = true;
        let start = Instant::now();
        while start.elapsed() < self.duration {
            if cancel.is_cancelled() {
                let mut state = self.state.lock().unwrap();
                state.output_active = false;
                state.history.push("output cancelled");
                return Err(AudioError::Cancelled);
            }
            if self.wait_for_live_reports > 0
                && self.state.lock().unwrap().live_reports >= self.wait_for_live_reports
            {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        let mut state = self.state.lock().unwrap();
        state.output_active = false;
        state.history.push("output drained");
        let frames = (data.len() / usize::from(self.spec.channels)) as u64;
        Ok(PlaybackReport {
            frames_submitted: frames,
            frames_drained: if self.fault == Fault::Report {
                0
            } else {
                frames
            },
            mode: self.mode,
            underruns: u32::from(self.fault == Fault::Underrun),
            cancelled: false,
        })
    }
}

struct Input {
    state: Arc<Mutex<State>>,
    fault: Fault,
    spec: StreamSpec,
    cursor: usize,
    wait_for_output: bool,
    affinity: Affinity,
}
impl Drop for Input {
    fn drop(&mut self) {
        self.affinity.check();
        self.state.lock().unwrap().history.push("input drop");
    }
}
impl InputSession for Input {
    fn start(&mut self) -> Result<(), AudioError> {
        self.affinity.check();
        if self.fault == Fault::Start {
            return Err(AudioError::Backend("start".into()));
        }
        self.state.lock().unwrap().history.push("input start");
        Ok(())
    }
    fn read_into(
        &mut self,
        dst: &mut [f32],
        cancel: &CancelToken,
    ) -> Result<CaptureRead, AudioError> {
        self.affinity.check();
        if self.fault == Fault::ReadPanic {
            panic!("read panic");
        }
        if self.fault == Fault::Read {
            return Err(AudioError::Backend("read".into()));
        }
        if self.fault == Fault::Count {
            return Ok(CaptureRead {
                frames: dst.len() + 1,
                silent: false,
                discontinuity: false,
            });
        }
        if cancel.is_cancelled() {
            return Err(AudioError::Cancelled);
        }
        if self.wait_for_output {
            while !self.state.lock().unwrap().output_active {
                if cancel.is_cancelled() {
                    return Err(AudioError::Cancelled);
                }
                thread::sleep(Duration::from_millis(1));
            }
            self.wait_for_output = false;
        }
        // Partial chunks, with a known three-frame delay and per-channel signal.
        let channels = usize::from(self.spec.channels);
        let frames = (dst.len() / channels).min(7);
        for frame in 0..frames {
            for channel in 0..channels {
                dst[frame * channels + channel] = if self.cursor + frame < 3 {
                    0.0
                } else {
                    (self.cursor + frame - 3) as f32 + channel as f32 / 10.0
                };
            }
        }
        if self.fault == Fault::NonFinite && !dst.is_empty() {
            dst[0] = f32::NAN;
        }
        let silent = self.cursor == 0;
        self.cursor += frames;
        thread::sleep(Duration::from_millis(1));
        Ok(CaptureRead {
            frames,
            silent,
            discontinuity: self.cursor == 7,
        })
    }
    fn stop(&mut self) -> Result<(), AudioError> {
        self.affinity.check();
        self.state.lock().unwrap().history.push("input stop");
        if self.fault == Fault::Stop {
            Err(AudioError::Backend("stop".into()))
        } else {
            Ok(())
        }
    }
}

fn endpoint() -> Endpoint {
    Endpoint {
        id: "fake".into(),
        name: "fake".into(),
        host_api: "fake".into(),
        max_input_channels: 2,
        max_output_channels: 2,
        default_samplerate: 1000.0,
        is_default_input: true,
        is_default_output: true,
    }
}
fn request() -> SessionRequest {
    SessionRequest::new(
        endpoint(),
        endpoint(),
        PlaybackBuffer {
            sample_rate: 1000,
            channels: 2,
            interleaved: (0..40).map(|x| x as f32 / 40.0).collect(),
        },
        2,
    )
}

#[test]
fn fixed_share_preference_never_falls_back() {
    let fake = Fake {
        fault: Fault::Unsupported,
        ..Fake::default()
    };
    let spec = StreamSpec {
        sample_rate: 1000,
        channels: 2,
    };

    let (_, mode) = open_output_with_preference(&fake, &endpoint(), spec, SharePreference::Auto)
        .expect("auto falls back to shared");
    assert_eq!(mode, ShareMode::SharedAutoConvert);
    assert_eq!(
        fake.state.lock().unwrap().attempts,
        [
            (Direction::Output, ShareMode::Exclusive),
            (Direction::Output, ShareMode::SharedAutoConvert),
        ]
    );

    fake.state.lock().unwrap().attempts.clear();
    assert!(matches!(
        open_output_with_preference(&fake, &endpoint(), spec, SharePreference::Exclusive),
        Err(AudioError::UnsupportedFormat(reason)) if reason == "exclusive"
    ));
    assert_eq!(
        fake.state.lock().unwrap().attempts,
        [(Direction::Output, ShareMode::Exclusive)]
    );

    fake.state.lock().unwrap().attempts.clear();
    let (_, mode) = open_output_with_preference(&fake, &endpoint(), spec, SharePreference::Shared)
        .expect("fixed shared opens once");
    assert_eq!(mode, ShareMode::SharedAutoConvert);
    assert_eq!(
        fake.state.lock().unwrap().attempts,
        [(Direction::Output, ShareMode::SharedAutoConvert)]
    );
}

#[test]
fn session_request_carries_the_share_preference() {
    for (preference, expected) in [
        (SharePreference::Auto, ShareMode::Exclusive),
        (SharePreference::Exclusive, ShareMode::Exclusive),
        (SharePreference::Shared, ShareMode::SharedAutoConvert),
    ] {
        let fake = Fake::default();
        let mut req = request();
        req.share = preference;
        let recording = play_and_record(&fake, req, &CancelToken::new(), &mut |_| {}).unwrap();
        assert_eq!(recording.output_mode, expected);
        assert_eq!(recording.input_mode, expected);
    }

    let fake = Fake {
        fault: Fault::Unsupported,
        ..Fake::default()
    };
    let mut req = request();
    req.share = SharePreference::Exclusive;
    assert!(matches!(
        play_and_record(&fake, req, &CancelToken::new(), &mut |_| {}),
        Err(AudioError::UnsupportedFormat(reason)) if reason == "exclusive"
    ));
}

fn measurement_plan() -> MeasurementPlan {
    let mut plan = MeasurementPlan::new(
        endpoint(),
        endpoint(),
        vec![RoleOutput {
            role: "L".into(),
            channel: 1,
        }],
    );
    plan.sample_rate = 1_000;
    plan.sweep_length = "64k".into();
    plan.start_frequency = 20.0;
    plan.end_frequency = 450.0;
    plan.window.gap_seconds = 0.05;
    plan.window.noise_seconds = 0.1;
    plan.window.pre_roll_seconds = 0.01;
    plan.window.post_onset_seconds = 2.0;
    plan.window.max_latency_seconds = 0.01;
    plan
}

fn level_io() -> (LevelOutput, LevelInput) {
    (
        LevelOutput {
            endpoint: endpoint(),
            channel: 1,
            sample_rate: 1_000,
            signal: LevelSignal::Pink,
            share: SharePreference::Auto,
        },
        LevelInput {
            endpoint: endpoint(),
            channel: 1,
            calibration: None,
            spl_reference: None,
        },
    )
}

#[test]
fn measurement_rejects_recording_issues_in_priority_order() {
    for (fault, expected) in [
        (Fault::None, RecordingIssue::Gap),
        (Fault::Underrun, RecordingIssue::Gap),
        (Fault::NonFinite, RecordingIssue::Gap),
    ] {
        let error = measure_position(
            &Fake {
                fault,
                ..Fake::default()
            },
            &measurement_plan(),
            1,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(
            matches!(error, AudioError::Recording { issue, .. } if issue == expected),
            "{fault:?}: {error:?}"
        );
    }

    let error = measure_position(
        &NoGapFake(Fake {
            fault: Fault::Underrun,
            ..Fake::default()
        }),
        &measurement_plan(),
        1,
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(
        error,
        AudioError::Recording {
            issue: RecordingIssue::Underrun,
            ..
        }
    ));

    let error = measure_position(
        &NoGapFake(Fake {
            fault: Fault::NonFinite,
            ..Fake::default()
        }),
        &measurement_plan(),
        1,
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(
        error,
        AudioError::Recording {
            issue: RecordingIssue::NonFinite,
            ..
        }
    ));
}

#[derive(Default)]
struct NoGapFake(Fake);
impl AudioBackend for NoGapFake {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn enumerate(&self) -> Result<Vec<Endpoint>, AudioError> {
        self.0.enumerate()
    }
    fn probe(
        &self,
        endpoint: &Endpoint,
        direction: Direction,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<ProbeResult, AudioError> {
        self.0.probe(endpoint, direction, spec, mode)
    }
    fn open_output(
        &self,
        endpoint: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<Box<dyn OutputSession>, AudioError> {
        self.0.open_output(endpoint, spec, mode)
    }
    fn open_input(
        &self,
        _endpoint: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<Box<dyn InputSession>, AudioError> {
        self.0.attempt(Direction::Input, mode)?;
        Ok(Box::new(NoGapInput(Input {
            state: self.0.state.clone(),
            fault: self.0.fault,
            spec,
            cursor: 0,
            wait_for_output: self.0.wait_for_live_reports > 0,
            affinity: Affinity::new(),
        })))
    }
}
struct NoGapInput(Input);
impl InputSession for NoGapInput {
    fn start(&mut self) -> Result<(), AudioError> {
        self.0.start()
    }
    fn read_into(
        &mut self,
        dst: &mut [f32],
        cancel: &CancelToken,
    ) -> Result<CaptureRead, AudioError> {
        let mut read = self.0.read_into(dst, cancel)?;
        read.discontinuity = false;
        Ok(read)
    }
    fn stop(&mut self) -> Result<(), AudioError> {
        self.0.stop()
    }
}

#[derive(Default)]
struct WindowBoundaryFake(Fake);
impl AudioBackend for WindowBoundaryFake {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn enumerate(&self) -> Result<Vec<Endpoint>, AudioError> {
        self.0.enumerate()
    }
    fn probe(
        &self,
        endpoint: &Endpoint,
        direction: Direction,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<ProbeResult, AudioError> {
        self.0.probe(endpoint, direction, spec, mode)
    }
    fn open_output(
        &self,
        endpoint: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<Box<dyn OutputSession>, AudioError> {
        self.0.open_output(endpoint, spec, mode)
    }
    fn open_input(
        &self,
        _endpoint: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<Box<dyn InputSession>, AudioError> {
        self.0.attempt(Direction::Input, mode)?;
        Ok(Box::new(WindowBoundaryInput {
            spec,
            cursor: 0,
            read_index: 0,
            affinity: Affinity::new(),
        }))
    }
}

struct WindowBoundaryInput {
    spec: StreamSpec,
    cursor: usize,
    read_index: usize,
    affinity: Affinity,
}
impl InputSession for WindowBoundaryInput {
    fn start(&mut self) -> Result<(), AudioError> {
        self.affinity.check();
        Ok(())
    }
    fn read_into(
        &mut self,
        dst: &mut [f32],
        _cancel: &CancelToken,
    ) -> Result<CaptureRead, AudioError> {
        self.affinity.check();
        let channels = usize::from(self.spec.channels);
        let frames = [4, 8, 8][self.read_index].min(dst.len() / channels);
        for frame in 0..frames {
            for channel in 0..channels {
                dst[frame * channels + channel] =
                    (self.cursor + frame) as f32 + channel as f32 / 10.0;
            }
        }
        let discontinuity = self.read_index == 1;
        self.cursor += frames;
        self.read_index += 1;
        Ok(CaptureRead {
            frames,
            discontinuity,
            silent: false,
        })
    }
    fn stop(&mut self) -> Result<(), AudioError> {
        self.affinity.check();
        Ok(())
    }
}

#[test]
fn level_check_rejects_each_recording_issue() {
    let (output, input) = level_io();
    for (fault, expected) in [
        (Fault::None, RecordingIssue::Gap),
        (Fault::Underrun, RecordingIssue::Gap),
        (Fault::NonFinite, RecordingIssue::Gap),
    ] {
        let error = level_check_streaming(
            &Fake {
                fault,
                ..Fake::default()
            },
            &output,
            &input,
            -20.0,
            0.05,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, AudioError::Recording { issue, .. } if issue == expected));
    }
    for (fault, expected) in [
        (Fault::Underrun, RecordingIssue::Underrun),
        (Fault::NonFinite, RecordingIssue::NonFinite),
    ] {
        let error = level_check_streaming(
            &NoGapFake(Fake {
                fault,
                ..Fake::default()
            }),
            &output,
            &input,
            -20.0,
            0.05,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, AudioError::Recording { issue, .. } if issue == expected));
    }
}

#[test]
fn level_check_reports_while_output_is_active_and_preserves_the_report() {
    let (output, input) = level_io();
    let seconds: f64 = 0.2;
    let required = (seconds * 10.0).floor() as usize;
    let fake = NoGapFake(Fake {
        duration: Duration::from_secs(2),
        wait_for_live_reports: required,
        ..Fake::default()
    });
    let mut reports = Vec::new();
    let measured = level_check_streaming(
        &fake,
        &output,
        &input,
        -20.0,
        seconds,
        &CancelToken::new(),
        &mut |report| {
            let mut state = fake.0.state.lock().unwrap();
            if state.output_active {
                state.live_reports += 1;
            }
            reports.push(report);
        },
    )
    .unwrap();

    assert!(reports.len() >= required);
    assert!(fake.0.state.lock().unwrap().live_reports >= required);
    let burst_frames = (seconds * f64::from(output.sample_rate)).round() as usize;
    let capture_frames = burst_frames + output.sample_rate as usize;
    let expected_samples = (capture_frames - burst_frames..capture_frames)
        .map(|frame| if frame < 3 { 0.0 } else { (frame - 3) as f64 })
        .collect::<Vec<_>>();
    let expected = analyse_level(&expected_samples, output.sample_rate, None, None).unwrap();
    assert_eq!(measured, expected);
}

#[test]
fn level_check_returns_an_input_window_analysis_error() {
    let (output, mut input) = level_io();
    input.spl_reference = Some(secs_audio::SplReference {
        offset_db: f64::NAN,
    });
    let error = level_check_streaming(
        &NoGapFake(Fake::default()),
        &output,
        &input,
        -20.0,
        0.1,
        &CancelToken::new(),
        &mut |_| panic!("an invalid window must not be reported"),
    )
    .unwrap_err();
    assert!(
        matches!(error, AudioError::UnsupportedFormat(reason) if reason == "invalid SPL offset")
    );
}

#[test]
fn session_starts_input_before_output() {
    let fake = Fake::default();
    let request = request();
    let expected = request.playback.interleaved.clone();
    play_and_record(&fake, request, &CancelToken::new(), &mut |_| {}).unwrap();
    let state = fake.state.lock().unwrap();
    let position = |s| state.history.iter().position(|x| *x == s).unwrap();
    assert!(position("input start") < position("output play"));
    assert!(position("output drained") < position("input stop"));
    assert_eq!(state.submitted, expected);
    assert_eq!(state.owners.len(), 2);
    assert_ne!(state.owners[0], state.owners[1]);
    assert!(state.owners.iter().all(|id| *id != thread::current().id()));
}

#[test]
fn session_reports_events_in_order() {
    let fake = Fake {
        duration: Duration::from_millis(240),
        ..Fake::default()
    };
    let mut events = Vec::new();
    play_and_record(&fake, request(), &CancelToken::new(), &mut |e| {
        events.push((Instant::now(), e))
    })
    .unwrap();
    assert!(matches!(events[0].1, SessionEvent::InputReady { .. }));
    assert!(matches!(events[1].1, SessionEvent::OutputStarted { .. }));
    assert!(matches!(
        events[events.len() - 2].1,
        SessionEvent::OutputDrained(_)
    ));
    assert!(matches!(
        events[events.len() - 1].1,
        SessionEvent::InputStopped { .. }
    ));
    let progress: Vec<_> = events
        .iter()
        .filter(|(_, e)| matches!(e, SessionEvent::Progress { .. }))
        .collect();
    assert!(!progress.is_empty());
    for pair in progress.windows(2) {
        assert!(pair[1].0.duration_since(pair[0].0) >= Duration::from_millis(100));
    }
}

#[test]
fn session_without_a_meter_sends_no_input_windows() {
    let mut req = request();
    assert_eq!(req.meter_channel, None);
    req.tail_seconds = 0.3;
    let mut events = Vec::new();
    play_and_record(&Fake::default(), req, &CancelToken::new(), &mut |event| {
        events.push(event)
    })
    .unwrap();
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, SessionEvent::InputWindow { .. }))
    );
}

#[test]
fn session_meter_drops_only_window_containing_discontinuity() {
    let mut request = SessionRequest::new(
        endpoint(),
        endpoint(),
        PlaybackBuffer {
            sample_rate: 100,
            channels: 1,
            interleaved: vec![0.0; 20],
        },
        1,
    );
    request.meter_channel = Some(1);
    let mut windows = Vec::new();
    play_and_record(
        &WindowBoundaryFake::default(),
        request,
        &CancelToken::new(),
        &mut |event| {
            if let SessionEvent::InputWindow { samples } = event {
                windows.push(samples);
            }
        },
    )
    .unwrap();

    assert_eq!(
        windows,
        vec![(10..20).map(|sample| sample as f32).collect::<Vec<_>>()]
    );
}

#[test]
fn session_meter_sends_selected_channel_and_drops_bad_windows() {
    let mut req = request();
    req.tail_seconds = 0.28;
    req.meter_channel = Some(2);
    let mut events = Vec::new();
    play_and_record(&Fake::default(), req, &CancelToken::new(), &mut |event| {
        events.push(event)
    })
    .unwrap();

    let windows = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::InputWindow { samples } => Some(samples),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(windows.len(), 2);
    assert!(windows.iter().all(|window| window.len() == 100));
    assert_eq!(windows[0][0], 97.1_f32);
    assert_eq!(windows[1][0], 197.1_f32);
    let stopped = events
        .iter()
        .position(|event| matches!(event, SessionEvent::InputStopped { .. }))
        .unwrap();
    assert!(
        events[..stopped]
            .iter()
            .any(|event| matches!(event, SessionEvent::InputWindow { .. }))
    );

    let mut req = request();
    req.tail_seconds = 0.28;
    req.meter_channel = Some(1);
    let mut windows = 0;
    play_and_record(
        &Fake {
            fault: Fault::NonFinite,
            ..Fake::default()
        },
        req,
        &CancelToken::new(),
        &mut |event| windows += usize::from(matches!(event, SessionEvent::InputWindow { .. })),
    )
    .unwrap();
    assert_eq!(windows, 0);
}

#[test]
fn session_captures_playback_length_plus_tail() {
    let mut req = request();
    assert_eq!(req.tail_seconds, 0.0);
    req.tail_seconds = 0.010;
    let recording =
        play_and_record(&Fake::default(), req, &CancelToken::new(), &mut |_| {}).unwrap();
    assert_eq!(recording.sample_rate, 1000);
    assert_eq!(recording.channels, 2);
    assert_eq!(recording.capture.frames, 30);
    assert_eq!(recording.interleaved.len(), 60);
    assert_eq!(&recording.interleaved[..6], &[0.0; 6]);
    for frame in 3..30 {
        assert_eq!(recording.interleaved[frame * 2], (frame - 3) as f32);
        assert_eq!(
            recording.interleaved[frame * 2 + 1],
            (frame - 3) as f32 + 0.1
        );
    }
    assert!(recording.capture.discontinuity && recording.capture.silent);
    assert_eq!(recording.playback.frames_drained, 20);
}

#[test]
fn session_cancel_stops_both_sides() {
    // Playback that would run for seconds, so that a cancel which really
    // stops both sides returns long before the fake drains. The budget is
    // generous on purpose: a loaded 2-core Windows runner has taken more
    // than 500 ms just to wake the input thread and join the workers, and
    // the test is about not waiting for playback, not about scheduling.
    let fake = Fake {
        duration: Duration::from_secs(8),
        ..Fake::default()
    };
    let token = CancelToken::new();
    // Time the cancel itself: opening both sides and the first progress event
    // come before it, and a loaded runner can spend most of a second there.
    let mut cancelled_at = None;
    let result = play_and_record(&fake, request(), &token, &mut |event| {
        if matches!(event, SessionEvent::Progress { .. }) && cancelled_at.is_none() {
            cancelled_at = Some(Instant::now());
            token.cancel();
        }
    });
    assert!(matches!(result, Err(AudioError::Cancelled)));
    let cancelled_at = cancelled_at.expect("a progress event before the 8 s playback ends");
    assert!(cancelled_at.elapsed() < Duration::from_secs(3));
    let state = fake.state.lock().unwrap();
    assert!(state.history.contains(&"input stop"));
    assert!(state.history.contains(&"output cancelled"));
    assert!(state.history.contains(&"input drop") && state.history.contains(&"output drop"));
}

#[test]
fn session_propagates_input_open_error() {
    let fake = Fake {
        fault: Fault::InputOpen,
        ..Fake::default()
    };
    let result = play_and_record(&fake, request(), &CancelToken::new(), &mut |_| {});
    assert!(matches!(result, Err(AudioError::Backend(s)) if s == "Input open"));
    let state = fake.state.lock().unwrap();
    assert!(!state.history.contains(&"output play"));
    if state.history.contains(&"output open") {
        assert!(state.history.contains(&"output drop"));
    }
}

#[test]
fn policy_falls_back_to_shared_on_unsupported_format() {
    let fake = Fake {
        fault: Fault::Unsupported,
        ..Fake::default()
    };
    let spec = StreamSpec {
        sample_rate: 1000,
        channels: 2,
    };
    assert_eq!(
        open_output_with_policy(&fake, &endpoint(), spec).unwrap().1,
        ShareMode::SharedAutoConvert
    );
    assert_eq!(
        open_input_with_policy(&fake, &endpoint(), spec).unwrap().1,
        ShareMode::SharedAutoConvert
    );
    assert_eq!(
        fake.state.lock().unwrap().attempts,
        [
            (Direction::Output, ShareMode::Exclusive),
            (Direction::Output, ShareMode::SharedAutoConvert),
            (Direction::Input, ShareMode::Exclusive),
            (Direction::Input, ShareMode::SharedAutoConvert)
        ]
    );
}

#[test]
fn policy_does_not_retry_on_other_errors() {
    for fault in [Fault::Missing, Fault::InputOpen, Fault::OutputOpen] {
        let fake = Fake {
            fault,
            ..Fake::default()
        };
        let spec = StreamSpec {
            sample_rate: 1000,
            channels: 2,
        };
        let output = open_output_with_policy(&fake, &endpoint(), spec);
        let input = open_input_with_policy(&fake, &endpoint(), spec);
        if fault != Fault::InputOpen {
            assert!(output.is_err());
        }
        if fault != Fault::OutputOpen {
            assert!(input.is_err());
        }
        assert_eq!(fake.state.lock().unwrap().attempts.len(), 2);
        assert!(
            fake.state
                .lock()
                .unwrap()
                .attempts
                .iter()
                .all(|(_, mode)| *mode == ShareMode::Exclusive)
        );
    }
}

#[test]
fn session_errors_and_panics_stop_input_and_join_workers() {
    for fault in [
        Fault::OutputOpen,
        Fault::Start,
        Fault::Read,
        Fault::Stop,
        Fault::Play,
        Fault::ReadPanic,
        Fault::PlayPanic,
        Fault::Count,
        Fault::Report,
    ] {
        let fake = Fake {
            fault,
            ..Fake::default()
        };
        let result = play_and_record(&fake, request(), &CancelToken::new(), &mut |_| {});
        assert!(
            matches!(result, Err(AudioError::Backend(_))),
            "{fault:?}: {result:?}"
        );
        let state = fake.state.lock().unwrap();
        // Output initialization can fail before input starts opening. Every
        // input that did open must still stop and drop on its owning worker.
        if state.history.contains(&"input drop") {
            assert!(state.history.contains(&"input stop"), "{fault:?}");
        } else {
            assert_eq!(fault, Fault::OutputOpen);
        }
        if fault == Fault::Read {
            assert!(matches!(result, Err(AudioError::Backend(s)) if s == "read"));
        }
    }
    let fake = Fake {
        fault: Fault::OpenPanic,
        ..Fake::default()
    };
    assert!(matches!(
        play_and_record(&fake, request(), &CancelToken::new(), &mut |_| {}),
        Err(AudioError::Backend(_))
    ));
}

#[test]
fn session_validation_precedes_device_open() {
    let fake = Fake::default();
    let mut invalids = Vec::new();
    for tail in [-1.0, f64::NAN, f64::INFINITY, f64::MAX, usize::MAX as f64] {
        let mut req = request();
        req.tail_seconds = tail;
        invalids.push(req);
    }
    let mut req = request();
    req.playback.sample_rate = 0;
    invalids.push(req);
    let mut req = request();
    req.playback.channels = 0;
    invalids.push(req);
    let mut req = request();
    req.input_channels = 0;
    invalids.push(req);
    let mut req = request();
    req.input_channels = 3;
    invalids.push(req);
    let mut req = request();
    req.meter_channel = Some(0);
    invalids.push(req);
    let mut req = request();
    req.meter_channel = Some(3);
    invalids.push(req);
    let mut req = request();
    req.playback.channels = 3;
    invalids.push(req);
    let mut req = request();
    req.playback.interleaved.pop();
    invalids.push(req);
    let mut req = request();
    req.playback.interleaved[0] = f32::NAN;
    invalids.push(req);
    for req in invalids {
        assert!(matches!(
            play_and_record(&fake, req, &CancelToken::new(), &mut |_| {}),
            Err(AudioError::UnsupportedFormat(_))
        ));
    }
    assert!(fake.state.lock().unwrap().attempts.is_empty());
    let cancel = CancelToken::new();
    cancel.cancel();
    assert!(matches!(
        play_and_record(&fake, request(), &cancel, &mut |_| {}),
        Err(AudioError::Cancelled)
    ));
}

#[test]
fn session_event_panic_cancels_and_joins() {
    let fake = Fake {
        duration: Duration::from_secs(1),
        ..Fake::default()
    };
    let result = std::panic::catch_unwind(|| {
        play_and_record(&fake, request(), &CancelToken::new(), &mut |e| {
            if matches!(e, SessionEvent::OutputStarted { .. }) {
                panic!("observer panic");
            }
        })
    });
    assert!(result.is_err());
    let state = fake.state.lock().unwrap();
    assert!(state.history.contains(&"input stop"));
    assert!(state.history.contains(&"input drop") && state.history.contains(&"output drop"));
}

#[test]
fn concurrent_initialization_handshake_and_cleanup() {
    use std::sync::{Condvar, mpsc};
    for scenario in 0..4 {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (entered_tx, entered_rx) = mpsc::channel();
        let token = CancelToken::new();
        let fake = Fake {
            open_hook: Some(Arc::new({
                let gate = gate.clone();
                move |direction| {
                    entered_tx.send(direction).unwrap();
                    let (lock, cv) = &*gate;
                    let mut released = lock.lock().unwrap();
                    while !*released {
                        released = cv.wait(released).unwrap();
                    }
                    drop(released);
                    if scenario == 3 && direction == Direction::Output {
                        panic!("controlled output initialization panic");
                    }
                }
            })),
            fault: if scenario == 1 {
                Fault::InputOpen
            } else {
                Fault::None
            },
            ..Fake::default()
        };
        thread::scope(|scope| {
            let worker = scope.spawn(|| play_and_record(&fake, request(), &token, &mut |_| {}));
            // Both must enter open before either is permitted to finish it.
            // Timeout is only a deadlock watchdog, not a performance threshold;
            // always release the gate before asserting, even on regression.
            let first = entered_rx.recv_timeout(Duration::from_secs(5));
            let second = entered_rx.recv_timeout(Duration::from_secs(5));
            if scenario == 2 {
                token.cancel();
            }
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
            let result = worker.join().unwrap();
            assert!(first.is_ok() && second.is_ok(), "opens did not overlap");
            assert_ne!(first.unwrap(), second.unwrap());
            assert_eq!(result.is_ok(), scenario == 0);
            if scenario == 2 {
                assert!(matches!(result, Err(AudioError::Cancelled)));
            }
        });
        let state = fake.state.lock().unwrap();
        if scenario != 3 {
            assert!(
                state.history.contains(&"output drop"),
                "scenario {scenario}"
            );
        }
        if scenario != 1 {
            assert!(state.history.contains(&"input stop"));
            assert!(state.history.contains(&"input drop"));
        }
        if scenario == 1 || scenario == 3 {
            assert!(!state.history.contains(&"output play"));
        }
    }
}

#[test]
fn session_zero_length_still_orders_start_drain_stop() {
    let mut req = request();
    req.playback.interleaved.clear();
    let mut events = Vec::new();
    let recording = play_and_record(&Fake::default(), req, &CancelToken::new(), &mut |e| {
        events.push(e)
    })
    .unwrap();
    assert_eq!(recording.capture.frames, 0);
    assert_eq!(events.len(), 4);
    assert!(matches!(events[2], SessionEvent::OutputDrained(_)));
    assert!(matches!(
        events[3],
        SessionEvent::InputStopped { frames: 0 }
    ));
}
