#![forbid(unsafe_code)]

mod support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use secs_service::{Deps, EventSink, NoEvents, Service};
use secs_types::ipc::*;
use support::Events;

static NEXT: AtomicU64 = AtomicU64::new(0);

impl Events {
    fn wait_meters(&self, job: JobId, count: usize, timeout: Duration) {
        self.wait_until(timeout, |events| {
            events
                .iter()
                .filter(|event| matches!(event, JobEvent::Meter { job: id, .. } if *id == job))
                .count()
                >= count
        });
    }

    fn wait_play_end(&self, job: JobId, role: &str, outcome: &str, timeout: Duration) {
        self.wait_until(timeout, |events| {
            events.iter().any(|event| {
                matches!(event, JobEvent::Log { job: id, code, params }
                    if *id == job
                        && code == "level_play_end"
                        && params.get("role").is_some_and(|value| value == role)
                        && params.get("outcome").is_some_and(|value| value == outcome))
            })
        });
    }
}

fn root() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "secs-monitor-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

fn call(service: &Service, request: Request, events: Arc<dyn EventSink>) -> Response {
    match service.call(request, events) {
        Envelope::Ok(response) => *response,
        Envelope::Err(error) => panic!("{error:?}"),
    }
}

fn configure(service: &Service, path: &std::path::Path, method: &str) {
    call(
        service,
        Request::ProjectNew(ProjectNewParams {
            path: path.to_string_lossy().into_owned(),
            preset: "2.0".into(),
            sub_count: 0,
            sample: false,
            tutorial: false,
        }),
        Arc::new(NoEvents),
    );
    call(
        service,
        Request::MeasureConfigure(MeasureConfigureParams {
            method: method.into(),
            ..Default::default()
        }),
        Arc::new(NoEvents),
    );
}

fn configure_mock(service: &Service, path: &std::path::Path) {
    configure(service, path, "mock");
}

#[derive(Debug, Default)]
struct NativeAudioState {
    history: Vec<&'static str>,
    active_inputs_during_play: Vec<usize>,
    active_inputs: usize,
    failed_plays_remaining: usize,
    muted: bool,
}

#[derive(Clone, Debug, Default)]
struct NativeAudio {
    state: Arc<Mutex<NativeAudioState>>,
}

impl NativeAudio {
    fn failing_first_play() -> Self {
        let audio = Self::default();
        audio.state.lock().unwrap().failed_plays_remaining = 1;
        audio
    }

    fn endpoint() -> secs_audio::Endpoint {
        secs_audio::Endpoint {
            id: "native-fake".into(),
            name: "native-fake".into(),
            host_api: "fake".into(),
            max_input_channels: 1,
            max_output_channels: 2,
            default_samplerate: 48_000.0,
            is_default_input: true,
            is_default_output: true,
        }
    }
}

impl secs_audio::AudioBackend for NativeAudio {
    fn name(&self) -> &'static str {
        "native-monitor-fake"
    }

    fn enumerate(&self) -> Result<Vec<secs_audio::Endpoint>, secs_audio::AudioError> {
        Ok(vec![Self::endpoint()])
    }

    fn probe(
        &self,
        _endpoint: &secs_audio::Endpoint,
        _direction: secs_audio::Direction,
        spec: secs_audio::StreamSpec,
        mode: secs_audio::ShareMode,
    ) -> Result<secs_audio::ProbeResult, secs_audio::AudioError> {
        Ok(secs_audio::ProbeResult {
            supported: true,
            mode,
            native_sample_rate: spec.sample_rate,
            native_channels: spec.channels,
            detail: String::new(),
        })
    }

    fn open_output(
        &self,
        _endpoint: &secs_audio::Endpoint,
        spec: secs_audio::StreamSpec,
        mode: secs_audio::ShareMode,
    ) -> Result<Box<dyn secs_audio::OutputSession>, secs_audio::AudioError> {
        self.state.lock().unwrap().history.push("output open");
        Ok(Box::new(NativeOutput {
            state: self.state.clone(),
            spec,
            mode,
        }))
    }

    fn open_input(
        &self,
        _endpoint: &secs_audio::Endpoint,
        spec: secs_audio::StreamSpec,
        _mode: secs_audio::ShareMode,
    ) -> Result<Box<dyn secs_audio::InputSession>, secs_audio::AudioError> {
        self.state.lock().unwrap().history.push("input open");
        Ok(Box::new(NativeInput {
            state: self.state.clone(),
            spec,
            started: false,
        }))
    }
}

struct NativeInput {
    state: Arc<Mutex<NativeAudioState>>,
    spec: secs_audio::StreamSpec,
    started: bool,
}

impl secs_audio::InputSession for NativeInput {
    fn start(&mut self) -> Result<(), secs_audio::AudioError> {
        self.started = true;
        let mut state = self.state.lock().unwrap();
        state.active_inputs += 1;
        state.history.push("input start");
        Ok(())
    }

    fn read_into(
        &mut self,
        dst: &mut [f32],
        cancel: &secs_audio::CancelToken,
    ) -> Result<secs_audio::CaptureRead, secs_audio::AudioError> {
        if cancel.is_cancelled() {
            return Err(secs_audio::AudioError::Cancelled);
        }
        let muted = self.state.lock().unwrap().muted;
        dst.fill(if muted { 0.0 } else { 0.1 });
        std::thread::sleep(Duration::from_millis(2));
        Ok(secs_audio::CaptureRead {
            frames: dst.len() / usize::from(self.spec.channels),
            discontinuity: false,
            silent: false,
        })
    }

    fn stop(&mut self) -> Result<(), secs_audio::AudioError> {
        let mut state = self.state.lock().unwrap();
        if self.started {
            state.active_inputs -= 1;
            self.started = false;
        }
        state.history.push("input stop");
        Ok(())
    }
}

struct NativeOutput {
    state: Arc<Mutex<NativeAudioState>>,
    spec: secs_audio::StreamSpec,
    mode: secs_audio::ShareMode,
}

impl secs_audio::OutputSession for NativeOutput {
    fn play_to_completion(
        &mut self,
        data: &[f32],
        cancel: &secs_audio::CancelToken,
    ) -> Result<secs_audio::PlaybackReport, secs_audio::AudioError> {
        if cancel.is_cancelled() {
            return Err(secs_audio::AudioError::Cancelled);
        }
        let mut state = self.state.lock().unwrap();
        let active_inputs = state.active_inputs;
        state.active_inputs_during_play.push(active_inputs);
        state.history.push("output play");
        let fail = state.failed_plays_remaining > 0;
        state.failed_plays_remaining = state.failed_plays_remaining.saturating_sub(1);
        drop(state);
        if fail {
            return Err(secs_audio::AudioError::Backend(
                "injected level play failure".into(),
            ));
        }
        let frames = (data.len() / usize::from(self.spec.channels)) as u64;
        Ok(secs_audio::PlaybackReport {
            frames_submitted: frames,
            frames_drained: frames,
            mode: self.mode,
            underruns: 0,
            cancelled: false,
        })
    }
}

#[test]
fn native_monitor_meters_while_idle_and_closes_it_before_a_play() {
    let root = root();
    let audio = NativeAudio::default();
    let injected = audio.clone();
    let service = Service::new(Deps {
        audio_backend: Arc::new(move || Box::new(injected.clone())),
        ..Default::default()
    });
    configure(&service, &root.join("room.secs"), "native");
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    events.wait_meters(started.job, 5, Duration::from_secs(2));
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "done", Duration::from_secs(10));
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(2)),
        JobStatus::Cancelled
    );

    let state = audio.state.lock().unwrap();
    let idle_stop = state
        .history
        .iter()
        .position(|entry| *entry == "input stop")
        .unwrap();
    let output_open = state
        .history
        .iter()
        .position(|entry| *entry == "output open")
        .unwrap();
    assert!(idle_stop < output_open, "{:?}", state.history);
    assert_eq!(state.active_inputs_during_play, [1]);
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_level_monitor_survives_a_failed_play() {
    let root = root();
    let audio = NativeAudio::failing_first_play();
    let injected = audio.clone();
    let service = Service::new(Deps {
        audio_backend: Arc::new(move || Box::new(injected.clone())),
        ..Default::default()
    });
    configure(&service, &root.join("room.secs"), "native");
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    events.wait_meters(started.job, 1, Duration::from_secs(2));

    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "failed", Duration::from_secs(5));
    let values = events.values.lock().unwrap();
    assert!(values.iter().any(|event| {
        matches!(event, JobEvent::Log { job, code, params }
            if *job == started.job
                && code == "level_play_end"
                && params.get("role").is_some_and(|role| role == "L")
                && params.get("error_code").is_some_and(|code| code == "device_unavailable")
                && params.get("detail").is_some_and(|detail| detail.contains("injected level play failure")))
    }));
    assert!(
        !values
            .iter()
            .any(|event| matches!(event, JobEvent::Finished { job, .. } if *job == started.job))
    );
    drop(values);
    let Response::LevelsGet(levels) = call(&service, Request::LevelsGet, Arc::new(NoEvents)) else {
        panic!()
    };
    assert!(!levels.levels.contains_key("L"));

    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "R".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "R", "done", Duration::from_secs(10));
    let Response::LevelsGet(levels) = call(&service, Request::LevelsGet, Arc::new(NoEvents)) else {
        panic!()
    };
    assert_eq!(levels.levels.get("R"), Some(&-20.0));
    assert!(!levels.levels.contains_key("L"));

    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(2)),
        JobStatus::Cancelled
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn mock_monitor_emits_stores_excludes_and_stops() {
    let root = root();
    let project = root.join("room.secs");
    let service = Service::new(Default::default());
    configure_mock(&service, &project);
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams {
            role: Some("L".into()),
        }),
        events.clone(),
    ) else {
        panic!()
    };
    let busy = service.call(
        Request::MeasurePosition(MeasurePositionParams { position: 1 }),
        Arc::new(NoEvents),
    );
    assert!(matches!(
        busy,
        Envelope::Err(IpcError {
            code: ErrorCode::JobBusy,
            ..
        })
    ));
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "done", Duration::from_secs(10));
    let values = events.values.lock().unwrap();
    let last_meter = values
        .iter()
        .rposition(|event| matches!(event, JobEvent::Meter { job, .. } if *job == started.job))
        .unwrap();
    let ended = values
        .iter()
        .position(|event| {
            matches!(event, JobEvent::Log { job, code, params }
            if *job == started.job && code == "level_play_end"
                && params.get("role").is_some_and(|value| value == "L")
                && params.get("outcome").is_some_and(|value| value == "done"))
        })
        .unwrap();
    assert!(last_meter < ended, "{values:?}");
    drop(values);
    let Response::LevelsGet(levels) = call(&service, Request::LevelsGet, Arc::new(NoEvents)) else {
        panic!()
    };
    assert!(levels.levels.contains_key("L"));
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(1)),
        JobStatus::Cancelled
    );
    call(
        &service,
        Request::ProjectSave(ProjectSaveParams { path: None }),
        Arc::new(NoEvents),
    );
    let text = fs::read_to_string(&project).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(saved["levels"]["L"].as_f64().is_some(), "{text}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn monitor_started_in_another_project_does_not_store_late_level() {
    let root = root();
    let first = root.join("first.secs");
    let second = root.join("second.secs");
    let service = Service::new(Default::default());
    configure_mock(&service, &first);
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_meters(started.job, 1, Duration::from_secs(1));
    configure_mock(&service, &second);
    call(
        &service,
        Request::ProjectSave(ProjectSaveParams::default()),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "done", Duration::from_secs(10));
    let Response::LevelsGet(levels) = call(&service, Request::LevelsGet, Arc::new(NoEvents)) else {
        panic!()
    };
    assert!(levels.levels.is_empty());
    assert!(levels.spl.is_empty());
    let Response::ProjectInfo(info) = call(&service, Request::ProjectInfo, Arc::new(NoEvents))
    else {
        panic!()
    };
    assert!(!info.dirty);
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(1)),
        JobStatus::Cancelled
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn level_stop_stops_only_the_play_and_keeps_the_monitor() {
    let root = root();
    let service = Service::new(Default::default());
    configure_mock(&service, &root.join("room.secs"));
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    std::thread::sleep(Duration::from_millis(50));
    call(&service, Request::LevelStop, Arc::new(NoEvents));
    call(&service, Request::LevelStop, Arc::new(NoEvents));
    events.wait_play_end(started.job, "L", "stopped", Duration::from_secs(1));
    assert!(
        !events.values.lock().unwrap().iter().any(|event| {
            matches!(event, JobEvent::Finished { job, .. } if *job == started.job)
        })
    );
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "R".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_meters(started.job, 1, Duration::from_secs(5));
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(1)),
        JobStatus::Cancelled
    );
    assert!(matches!(
        service.call(Request::LevelStop, Arc::new(NoEvents)),
        Envelope::Ok(response) if *response == Response::LevelStop(())
    ));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_new_level_play_stops_the_active_burst() {
    let root = root();
    let service = Service::new(Default::default());
    configure_mock(&service, &root.join("room.secs"));
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_meters(started.job, 1, Duration::from_secs(1));
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "R".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "stopped", Duration::from_secs(1));
    events.wait_play_end(started.job, "R", "done", Duration::from_secs(10));
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(1)),
        JobStatus::Cancelled
    );
    fs::remove_dir_all(root).unwrap();
}

#[derive(Debug, Clone, Default)]
struct RecordingRew {
    calls: Arc<Mutex<Vec<secs_rew::Request>>>,
}

impl RecordingRew {
    fn calls(&self) -> Vec<secs_rew::Request> {
        self.calls.lock().unwrap().clone()
    }
}

impl secs_rew::Transport for RecordingRew {
    fn request(
        &self,
        request: &secs_rew::Request,
    ) -> Result<secs_rew::Response, secs_rew::RewError> {
        self.calls.lock().unwrap().push(request.clone());
        let body = match request.path.as_str() {
            "/audio/driver" => serde_json::json!({"driver":"Java"}),
            "/audio/java/output-channels" => serde_json::json!(["L", "R"]),
            _ => serde_json::json!({"message":"ok"}),
        };
        Ok(secs_rew::Response::ok(body))
    }
}

#[test]
fn rew_device_setup_reserves_the_group_and_releases_it_on_error() {
    struct PauseSwitch {
        arrived: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    #[derive(Clone)]
    struct PausedSwitchRew {
        recording: RecordingRew,
        pause: Arc<Mutex<Option<PauseSwitch>>>,
    }

    impl secs_rew::Transport for PausedSwitchRew {
        fn request(
            &self,
            request: &secs_rew::Request,
        ) -> Result<secs_rew::Response, secs_rew::RewError> {
            let response = self.recording.request(request)?;
            let body = match request.path.as_str() {
                "/audio/java/output-devices" => serde_json::json!(["X", "Y"]),
                "/audio/java/output-device" => {
                    if request.body.is_some() {
                        let pause = self.pause.lock().unwrap().take();
                        if let Some(PauseSwitch { arrived, release }) = pause {
                            arrived.send(()).unwrap();
                            release.recv_timeout(Duration::from_secs(5)).unwrap();
                            return Err(secs_rew::RewError::Connection {
                                path: request.path.clone(),
                                message: "injected switch failure".into(),
                            });
                        }
                    }
                    serde_json::json!("Y")
                }
                _ => return Ok(response),
            };
            Ok(secs_rew::Response::ok(body))
        }
    }

    let root = root();
    let transport = PausedSwitchRew {
        recording: RecordingRew::default(),
        pause: Default::default(),
    };
    let injected = transport.clone();
    let service = Service::new(Deps {
        rew_transport: Arc::new(move || Box::new(injected.clone())),
        ..Default::default()
    });
    configure(&service, &root.join("room.secs"), "rew");
    call(
        &service,
        Request::MeasureConfigure(MeasureConfigureParams {
            method: "rew".into(),
            output_device: Some("X".into()),
            ..Default::default()
        }),
        Arc::new(NoEvents),
    );

    let (arrived_tx, arrived_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *transport.pause.lock().unwrap() = Some(PauseSwitch {
        arrived: arrived_tx,
        release: release_rx,
    });
    let events = Arc::new(Events::default());
    let start = || Request::LevelMonitorStart(Default::default());
    let (first, competing, untouched) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| service.call(start(), events.clone()));
        arrived_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let before = transport.recording.calls().len();
        let competing = service.call(start(), Arc::new(NoEvents));
        let untouched = transport.recording.calls().len() == before;
        release_tx.send(()).unwrap();
        (worker.join().unwrap(), competing, untouched)
    });

    assert!(matches!(
        competing,
        Envelope::Err(IpcError {
            code: ErrorCode::JobBusy,
            ..
        })
    ));
    assert!(untouched, "rejected monitor made REW requests");
    assert!(matches!(first, Envelope::Err(error)
            if error.code == ErrorCode::RewUnreachable
                && error.detail.contains("injected switch failure")));
    assert!(events.values.lock().unwrap().is_empty());
    let Response::LevelMonitorStart(started) = call(&service, start(), events.clone()) else {
        panic!()
    };
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(2)),
        JobStatus::Cancelled
    );
    fs::remove_dir_all(root).unwrap();
}

#[derive(Debug, Clone, Default)]
struct FailingRew {
    calls: Arc<Mutex<Vec<secs_rew::Request>>>,
    failed_play: Arc<AtomicBool>,
}

impl secs_rew::Transport for FailingRew {
    fn request(
        &self,
        request: &secs_rew::Request,
    ) -> Result<secs_rew::Response, secs_rew::RewError> {
        self.calls.lock().unwrap().push(request.clone());
        if request.path == "/generator/command"
            && request
                .body
                .as_ref()
                .is_some_and(|body| body["command"] == "Play")
            && !self.failed_play.swap(true, Ordering::SeqCst)
        {
            return Err(secs_rew::RewError::Connection {
                path: request.path.clone(),
                message: "injected failure after play".into(),
            });
        }
        Ok(secs_rew::Response::ok(serde_json::json!({"message":"ok"})))
    }
}

#[test]
fn rew_level_monitor_survives_a_failed_play_td265() {
    let root = root();
    let transport = FailingRew::default();
    let injected = transport.clone();
    let service = Service::new(Deps {
        rew_transport: Arc::new(move || Box::new(injected.clone())),
        ..Default::default()
    });
    configure(&service, &root.join("room.secs"), "rew");
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "failed", Duration::from_secs(2));
    assert!(events.values.lock().unwrap().iter().any(|event| {
        matches!(event, JobEvent::Log { job, code, params }
        if *job == started.job
            && code == "level_play_end"
            && params.get("role").is_some_and(|role| role == "L")
            && params.get("error_code").is_some_and(|code| {
                // the wire spelling, as the envelope writes it
                !code.is_empty() && code.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            }))
    }));
    assert!(
        !events
            .values
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, JobEvent::Finished { job, .. } if *job == started.job))
    );

    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "R".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while transport
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|request| {
            request.path == "/generator/command"
                && request
                    .body
                    .as_ref()
                    .is_some_and(|body| body["command"] == "Play")
        })
        .count()
        < 2
    {
        assert!(Instant::now() < deadline, "second REW play did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !events
            .values
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, JobEvent::Finished { job, .. } if *job == started.job))
    );

    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(2)),
        JobStatus::Cancelled
    );
    let calls = transport.calls.lock().unwrap();
    assert!(calls.iter().any(|call| {
        call.path == "/generator/command"
            && call
                .body
                .as_ref()
                .is_some_and(|body| body["command"] == "Stop")
    }));
    assert!(
        calls
            .iter()
            .any(|call| call.path == "/input-levels/unsubscribe")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rew_level_monitor_survives_a_role_with_no_output() {
    let root = root();
    let transport = RecordingRew::default();
    let injected = transport.clone();
    let service = Service::new(Deps {
        rew_transport: Arc::new(move || Box::new(injected.clone())),
        ..Default::default()
    });
    configure(&service, &root.join("room.secs"), "rew");
    let Response::ConfigSetSpeaker(config) = call(
        &service,
        Request::ConfigSetSpeaker(ConfigSetSpeakerParams {
            index: 0,
            role: None,
            size: None,
            band_index: Some(0),
            out: Some(0),
            pol: None,
        }),
        Arc::new(NoEvents),
    ) else {
        panic!()
    };
    assert_eq!(config.speakers[0].role, "L");
    assert_eq!(config.speakers[0].bands[0].out, 0);

    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "failed", Duration::from_secs(2));
    let values = events.values.lock().unwrap();
    assert!(values.iter().any(|event| {
        matches!(event, JobEvent::Log { job, code, params }
            if *job == started.job
                && code == "level_play_end"
                && params.get("role").is_some_and(|role| role == "L")
                && params.get("error_code").is_some_and(|code| code == "measurement_input")
                && params.get("detail").is_some_and(|detail| detail == "role has no output"))
    }));
    assert!(
        !values
            .iter()
            .any(|event| matches!(event, JobEvent::Finished { job, .. } if *job == started.job))
    );
    drop(values);

    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "R".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "R", "done", Duration::from_secs(4));
    assert!(
        !events
            .values
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, JobEvent::Finished { job, .. } if *job == started.job))
    );

    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(2)),
        JobStatus::Cancelled
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rew_level_play_ends_once_after_its_duration() {
    let root = root();
    let transport = RecordingRew::default();
    let injected = transport.clone();
    let service = Service::new(Deps {
        rew_transport: Arc::new(move || Box::new(injected.clone())),
        ..Default::default()
    });
    configure(&service, &root.join("room.secs"), "rew");
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "done", Duration::from_secs(4));
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(1)),
        JobStatus::Cancelled
    );
    let calls = transport.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.path == "/generator/command"
                && call
                    .body
                    .as_ref()
                    .is_some_and(|body| body["command"] == "Play"))
            .count(),
        1
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.path == "/generator/command"
                && call
                    .body
                    .as_ref()
                    .is_some_and(|body| body["command"] == "Stop"))
            .count(),
        2
    );
    fs::remove_dir_all(root).unwrap();
}

#[derive(Clone, Default)]
struct StubbornStopRew {
    recording: RecordingRew,
    playing: Arc<AtomicBool>,
    refusals: Arc<AtomicU64>,
    observe_refusal: Arc<Mutex<Option<mpsc::Sender<()>>>>,
}

impl secs_rew::Transport for StubbornStopRew {
    fn request(
        &self,
        request: &secs_rew::Request,
    ) -> Result<secs_rew::Response, secs_rew::RewError> {
        let response = self.recording.request(request)?;
        if request.path == "/generator/command" {
            if request.body.as_ref().unwrap()["command"] == "Play" {
                self.playing.store(true, Ordering::SeqCst);
            } else if self
                .refusals
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                if let Some(observer) = self.observe_refusal.lock().unwrap().take() {
                    let _ = observer.send(());
                }
                return Err(secs_rew::RewError::Connection {
                    path: request.path.clone(),
                    message: "stop refused".into(),
                });
            } else {
                self.playing.store(false, Ordering::SeqCst);
            }
        }
        Ok(response)
    }
}

/// The process list, with or without REW on it.
struct RewProcess(bool);

impl secs_rew::launch::ProcessProbe for RewProcess {
    fn process_names(&self) -> Result<Vec<String>, secs_rew::RewError> {
        Ok(self
            .0
            .then(|| "roomeqwizard.exe".to_owned())
            .into_iter()
            .collect())
    }
}

fn play_on_rew(
    transport: impl secs_rew::Transport + Clone + 'static,
    process: RewProcess,
) -> (PathBuf, Service, Arc<Events>, JobId) {
    let root = root();
    let service = Service::new(Deps {
        rew_transport: Arc::new(move || Box::new(transport.clone())),
        process: Arc::new(process),
        ..Default::default()
    });
    configure(&service, &root.join("room.secs"), "rew");
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(Default::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    (root, service, events, started.job)
}

fn wait_playing(transport: &StubbornStopRew, expected: bool) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while transport.playing.load(Ordering::SeqCst) != expected {
        assert!(Instant::now() < deadline, "expected playing = {expected}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn rew_level_play_ends_only_after_rew_took_the_stop() {
    for outcome in ["stopped", "done"] {
        let transport = StubbornStopRew::default();
        transport.refusals.store(1, Ordering::SeqCst);
        let (root, service, events, job) = play_on_rew(transport.clone(), RewProcess(true));
        wait_playing(&transport, true);
        if outcome == "stopped" {
            call(&service, Request::LevelStop, Arc::new(NoEvents));
        }
        events.wait_play_end(job, "L", outcome, Duration::from_secs(5));
        assert!(
            !transport.playing.load(Ordering::SeqCst),
            "REW still playing after {outcome}"
        );
        call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
        events.wait_finished(job, Duration::from_secs(1));
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_stop_rew_never_takes_fails_the_play_and_is_sent_again() {
    for cleanup in [false, true] {
        let transport = StubbornStopRew::default();
        transport.refusals.store(u64::MAX, Ordering::SeqCst);
        let (root, service, events, job) = play_on_rew(transport.clone(), RewProcess(true));
        wait_playing(&transport, true);
        call(
            &service,
            if cleanup {
                Request::LevelMonitorStop
            } else {
                Request::LevelStop
            },
            Arc::new(NoEvents),
        );
        events.wait_until(Duration::from_secs(4), |events| {
            events
                .iter()
                .any(|event| matches!(event, JobEvent::Log {code, ..} if code == "level_play_end"))
        });
        {
            let values = events.values.lock().unwrap();
            let Some(JobEvent::Log { params, .. }) = values.iter().find(
                |event| matches!(event, JobEvent::Log {code, ..} if code == "level_play_end"),
            ) else {
                panic!()
            };
            assert_eq!(params["outcome"], "failed");
            assert_eq!(params["reason"], "stop");
        }
        if !cleanup {
            // The next play must not wait for that Stop without an answer.
            call(
                &service,
                Request::LevelPlay(LevelPlayParams {
                    role: "R".into(),
                    master_dbfs: -30.0,
                }),
                Arc::new(NoEvents),
            );
            events.wait_play_end(job, "R", "failed", Duration::from_secs(1));
            call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
        }
        let (retry_tx, retry_rx) = mpsc::channel();
        *transport.observe_refusal.lock().unwrap() = Some(retry_tx);
        let retried = retry_rx.recv_timeout(Duration::from_secs(2));

        let busy = service.call(
            Request::LevelMonitorStart(Default::default()),
            Arc::new(NoEvents),
        );
        let playing = transport.playing.load(Ordering::SeqCst);
        transport.refusals.store(0, Ordering::SeqCst);
        assert!(retried.is_ok(), "Stop retry ended after the failure notice");
        assert!(matches!(
            busy,
            Envelope::Err(IpcError {
                code: ErrorCode::JobBusy,
                ..
            })
        ));
        assert!(playing, "the injected REW has yet to acknowledge Stop");

        assert_eq!(
            events.wait_finished(job, Duration::from_secs(2)),
            JobStatus::Cancelled
        );
        assert!(!transport.playing.load(Ordering::SeqCst));
        assert_eq!(
            transport
                .recording
                .calls()
                .iter()
                .filter(|request| {
                    request.path == "/generator/command"
                        && request
                            .body
                            .as_ref()
                            .is_some_and(|body| body["command"] == "Play")
                })
                .count(),
            1,
            "a replacement started with Stop unacknowledged",
        );
        assert_eq!(events.values.lock().unwrap().iter().filter(|event| matches!(event, JobEvent::Log {code, params, ..} if code == "level_play_end" && params["role"] == "L")).count(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_rew_that_was_closed_does_not_keep_the_devices_busy() {
    /// Answers until `path` is asked for the first time, then never again.
    #[derive(Clone)]
    struct ClosingRew {
        recording: RecordingRew,
        path: &'static str,
        closed: Arc<AtomicBool>,
    }
    impl secs_rew::Transport for ClosingRew {
        fn request(
            &self,
            request: &secs_rew::Request,
        ) -> Result<secs_rew::Response, secs_rew::RewError> {
            if request.path == self.path {
                self.closed.store(true, Ordering::SeqCst);
            }
            if self.closed.load(Ordering::SeqCst) {
                return Err(secs_rew::RewError::Connection {
                    path: request.path.clone(),
                    message: "connection refused".into(),
                });
            }
            self.recording.request(request)
        }
    }
    // A play that failed before its Play command owes no Stop, whatever still
    // runs; one that was playing does until REW is gone.
    for (path, running, limit) in [
        ("/generator/level", true, 1),
        ("/generator/command", false, 4),
    ] {
        let (root, service, events, job) = play_on_rew(
            ClosingRew {
                recording: RecordingRew::default(),
                path,
                closed: Arc::default(),
            },
            RewProcess(running),
        );
        events.wait_play_end(job, "L", "failed", Duration::from_secs(4));
        call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
        assert_eq!(
            events.wait_finished(job, Duration::from_secs(limit)),
            JobStatus::Cancelled,
            "{path}"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn rew_level_stop_during_setup_never_plays() {
    #[derive(Clone)]
    struct PausedRew {
        recording: RecordingRew,
        arrived: std::sync::mpsc::Sender<()>,
        release: Arc<Mutex<std::sync::mpsc::Receiver<()>>>,
    }
    impl secs_rew::Transport for PausedRew {
        fn request(
            &self,
            request: &secs_rew::Request,
        ) -> Result<secs_rew::Response, secs_rew::RewError> {
            if request.path == "/generator/level" {
                self.arrived.send(()).unwrap();
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
            }
            self.recording.request(request)
        }
    }
    for cancel_job in [false, true] {
        let (arrived, wait) = std::sync::mpsc::channel();
        let (release, paused) = std::sync::mpsc::channel();
        let recording = RecordingRew::default();
        let (root, service, events, job) = play_on_rew(
            PausedRew {
                recording: recording.clone(),
                arrived,
                release: Arc::new(Mutex::new(paused)),
            },
            RewProcess(true),
        );
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        call(
            &service,
            if cancel_job {
                Request::JobCancel(JobCancelParams { job })
            } else {
                Request::LevelStop
            },
            Arc::new(NoEvents),
        );
        release.send(()).unwrap();
        events.wait_play_end(job, "L", "stopped", Duration::from_secs(2));
        if !cancel_job {
            call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
        }
        assert_eq!(
            events.wait_finished(job, Duration::from_secs(1)),
            JobStatus::Cancelled
        );
        assert_eq!(
            recording
                .calls()
                .iter()
                .filter(|r| r.path == "/generator/command"
                    && r.body == Some(serde_json::json!({"command":"Play"})))
                .count(),
            0,
            "Play after cancellation"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn rew_level_stop_stops_generator_but_keeps_subscription_alive() {
    let root = root();
    let transport = RecordingRew::default();
    let injected = transport.clone();
    let service = Service::new(Deps {
        rew_transport: Arc::new(move || Box::new(injected.clone())),
        ..Default::default()
    });
    configure(&service, &root.join("room.secs"), "rew");
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while transport
        .calls()
        .iter()
        .filter(|call| {
            call.path == "/generator/command"
                && call
                    .body
                    .as_ref()
                    .is_some_and(|body| body["command"] == "Play")
        })
        .count()
        < 1
    {
        assert!(Instant::now() < deadline, "REW generator did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    call(&service, Request::LevelStop, Arc::new(NoEvents));
    events.wait_play_end(started.job, "L", "stopped", Duration::from_secs(1));
    let deadline = Instant::now() + Duration::from_secs(1);
    while transport
        .calls()
        .iter()
        .filter(|call| {
            call.path == "/generator/command"
                && call
                    .body
                    .as_ref()
                    .is_some_and(|body| body["command"] == "Stop")
        })
        .count()
        < 1
    {
        assert!(
            Instant::now() < deadline,
            "REW generator did not stop promptly"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !events.values.lock().unwrap().iter().any(|event| {
            matches!(event, JobEvent::Finished { job, .. } if *job == started.job)
        })
    );
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(1)),
        JobStatus::Cancelled
    );
    let calls = transport.calls();
    let unsubscribe = calls
        .iter()
        .position(|call| call.path == "/input-levels/unsubscribe")
        .unwrap();
    let first_stop = calls
        .iter()
        .position(|call| {
            call.path == "/generator/command"
                && call
                    .body
                    .as_ref()
                    .is_some_and(|body| body["command"] == "Stop")
        })
        .unwrap();
    assert!(first_stop < unsubscribe);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn levels_methods_fill_only_missing_defaults() {
    let root = root();
    let service = Service::new(Default::default());
    configure_mock(&service, &root.join("room.secs"));
    let Response::LevelsGet(empty) = call(&service, Request::LevelsGet, Arc::new(NoEvents)) else {
        panic!()
    };
    assert!(empty.levels.is_empty());
    let Response::LevelsFillDefaults(defaults) =
        call(&service, Request::LevelsFillDefaults, Arc::new(NoEvents))
    else {
        panic!()
    };
    assert_eq!(defaults.levels.len(), 2);
    assert!(defaults.levels.contains_key("L") && defaults.levels.contains_key("R"));
    assert_eq!(
        call(&service, Request::LevelsFillDefaults, Arc::new(NoEvents)),
        Response::LevelsFillDefaults(defaults)
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn job_cancel_alone_stops_a_playing_level_monitor() {
    let root = root();
    let service = Service::new(Default::default());
    configure_mock(&service, &root.join("room.secs"));
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_meters(started.job, 1, Duration::from_secs(1));
    call(
        &service,
        Request::JobCancel(JobCancelParams { job: started.job }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "stopped", Duration::from_secs(1));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(1)),
        JobStatus::Cancelled
    );
    fs::remove_dir_all(root).unwrap();
}

fn failed_error(events: &Events, job: JobId) -> IpcError {
    assert_eq!(
        events.wait_finished(job, Duration::from_secs(10)),
        JobStatus::Failed
    );
    events
        .values
        .lock()
        .unwrap()
        .iter()
        .find_map(|event| match event {
            JobEvent::Finished {
                job: id,
                error: Some(error),
                ..
            } if *id == job => Some(error.clone()),
            _ => None,
        })
        .unwrap()
}

fn monitor_error(service: &Service, role: &str, play: bool) -> IpcError {
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    if play {
        call(
            service,
            Request::LevelPlay(LevelPlayParams {
                role: role.into(),
                master_dbfs: -30.0,
            }),
            Arc::new(NoEvents),
        );
    }
    failed_error(&events, started.job)
}

#[test]
fn monitor_errors_are_classified() {
    let mock_root = root();
    let service = Service::new(Default::default());
    configure_mock(&service, &mock_root.join("room.secs"));
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "Nope".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "Nope", "failed", Duration::from_secs(2));
    let values = events.values.lock().unwrap();
    assert!(values.iter().any(|event| {
        matches!(event, JobEvent::Log { job, code, params }
            if *job == started.job
                && code == "level_play_end"
                && params.get("role").is_some_and(|role| role == "Nope")
                && params.get("error_code").is_some_and(|code| code == "measurement_input"))
    }));
    assert!(
        !values
            .iter()
            .any(|event| matches!(event, JobEvent::Finished { job, .. } if *job == started.job))
    );
    drop(values);
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(1)),
        JobStatus::Cancelled
    );
    fs::remove_dir_all(mock_root).unwrap();

    // The native null backend fails in the continuous input meter, not one play.
    let native_root = root();
    let service = Service::new(Default::default());
    configure(&service, &native_root.join("room.secs"), "native");
    let got = monitor_error(&service, "L", false);
    assert_eq!(
        (got.code, got.retryable),
        (ErrorCode::DeviceUnavailable, true),
        "native: {got:?}"
    );
    fs::remove_dir_all(native_root).unwrap();
}

#[test]
fn jobs_lists_a_running_job_and_then_its_end() {
    let root = root();
    let service = Service::new(Default::default());
    configure_mock(&service, &root.join("room.secs"));
    let events = Arc::new(Events::default());
    let Response::LevelMonitorStart(started) = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    let snapshot = |service: &Service| {
        let Response::Jobs(jobs) = call(service, Request::Jobs, Arc::new(NoEvents)) else {
            panic!()
        };
        jobs.into_iter()
            .find(|job| job.job == started.job)
            .expect("the started job is listed")
    };
    let running = snapshot(&service);
    assert_eq!(running.kind, JobKind::LevelMonitor);
    assert_eq!(running.status, JobStatus::Running);
    assert!(running.cancellable);
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    assert_eq!(
        events.wait_finished(started.job, Duration::from_secs(5)),
        JobStatus::Cancelled
    );
    let ended = snapshot(&service);
    assert_eq!(ended.status, JobStatus::Cancelled);
    assert!(!ended.cancellable);
    fs::remove_dir_all(root).unwrap();
}

/// A muted device, or a packet WASAPI flags silent, gives exact zeros, whose
/// level is minus infinity. JSON writes that as `null`, which no reader of the
/// event takes for a number (audit #266 TD-275).
#[test]
fn a_silent_microphone_reads_the_meter_floor_td275() {
    let root = root();
    let path = root.join("room.secs");
    let audio = NativeAudio::default();
    audio.state.lock().unwrap().muted = true;
    let service = Service::new(Deps {
        audio_backend: Arc::new(move || Box::new(audio.clone())),
        ..Default::default()
    });
    configure(&service, &path, "native");
    // With its sensitivity the monitor also gives an SPL.
    let calibration = root.join("mic.txt");
    fs::write(&calibration, "Sensitivity -20 dBFS\n20 0.0\n20000 0.0\n").unwrap();
    call(
        &service,
        Request::MicCalibrationSet(MicCalibrationSetParams {
            path: calibration.to_string_lossy().into_owned(),
        }),
        Arc::new(NoEvents),
    );
    let events = Arc::new(Events::default());
    let started = call(
        &service,
        Request::LevelMonitorStart(LevelMonitorStartParams::default()),
        events.clone(),
    );
    let Response::LevelMonitorStart(started) = started else {
        panic!("level_monitor_start has one response variant")
    };
    events.wait_meters(started.job, 2, Duration::from_secs(5));
    call(
        &service,
        Request::LevelPlay(LevelPlayParams {
            role: "L".into(),
            master_dbfs: -30.0,
        }),
        Arc::new(NoEvents),
    );
    events.wait_play_end(started.job, "L", "done", Duration::from_secs(10));
    call(&service, Request::LevelMonitorStop, Arc::new(NoEvents));
    events.wait_finished(started.job, Duration::from_secs(5));

    for event in events.values.lock().unwrap().iter() {
        let sent = serde_json::to_string(event).unwrap();
        assert_eq!(&serde_json::from_str::<JobEvent>(&sent).unwrap(), event);
        if let JobEvent::Meter {
            rms_dbfs,
            peak_dbfs,
            spl_db,
            ..
        } = event
        {
            assert_eq!((*rms_dbfs, *peak_dbfs, *spl_db), (-120.0, -120.0, None));
        }
    }
    let levels = || {
        let Response::LevelsGet(levels) = call(&service, Request::LevelsGet, Arc::new(NoEvents))
        else {
            panic!("levels_get has one response variant")
        };
        levels.levels
    };
    assert_eq!(levels(), [("L".to_owned(), -120.0)].into());

    // An older version stored the level as it was. It reads as no level.
    call(
        &service,
        Request::ProjectSave(ProjectSaveParams::default()),
        Arc::new(NoEvents),
    );
    service.shutdown(Duration::from_secs(10));
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.contains("-120.0") && !saved.contains("Infinity"));
    fs::write(&path, saved.replace("-120.0", "-Infinity")).unwrap();
    call(
        &service,
        Request::ProjectOpen(ProjectPathParams {
            path: path.to_string_lossy().into_owned(),
        }),
        Arc::new(NoEvents),
    );
    assert!(levels().is_empty(), "{:?}", levels());
    fs::remove_dir_all(root).unwrap();
}
