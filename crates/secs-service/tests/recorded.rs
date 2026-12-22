#![forbid(unsafe_code)]
//! Records deterministic service answers for the screen mock (ADR 0014).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;

use secs_engine::AccelerationSelection;
use secs_service::{Deps, EventSink, LocalTime, NoEvents, Service};
use secs_types::calibration::{Mode, RcBand, RcHiBasis};
use secs_types::chain::BandType;
use secs_types::compute::{ComputePreference, ComputeReason, ComputeStatus};
use secs_types::ipc::*;
use secs_types::settings_edit::{
    BandTypeChoice, SettingEdit, SubBand, SubLayout, SubModeChoice, SubPatch,
};
use serde_json::{Value, json};

static TEMP: AtomicU64 = AtomicU64::new(0);

/// A clock no recorded response may show (`2001-02-03 04:05:06`).
const NOW: LocalTime = LocalTime {
    year: 2001,
    month: 2,
    day: 3,
    hour: 4,
    minute: 5,
    second: 6,
};

/// Every configuration preset `config_apply_preset` accepts.
const CONFIG_PRESETS: [&str; 11] = [
    "2.0", "2.1", "2.2", "4.0", "4.1", "4.2", "5.1", "7.1", "7.1.4", "9.1.6", "custom",
];

fn modes() -> [Mode; 4] {
    let all = [Mode::Zero, Mode::Mixed, Mode::Linear, Mode::Ultra];
    for mode in all {
        match mode {
            Mode::Zero | Mode::Mixed | Mode::Linear | Mode::Ultra => {}
        }
    }
    all
}

#[derive(Debug)]
struct JobEvents(mpsc::Sender<JobEvent>);

impl EventSink for JobEvents {
    fn send(&self, event: JobEvent) {
        let _ = self.0.send(event);
    }
}

/// A service with a freshly created project in its own temporary folder.
struct Fresh {
    service: Service,
    root: PathBuf,
}

impl Fresh {
    fn new() -> Self {
        Self::create("2.0", 0, false)
    }

    fn create(preset: &str, sub_count: u8, sample: bool) -> Self {
        let root = std::env::temp_dir().join(format!(
            "secs-service-recorded-{}-{}",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let service = Service::new(Deps {
            clock: Arc::new(|| NOW),
            unix_ms: Arc::new(|| 981_173_106_000),
            memory: Arc::new(secs_compute::FixedMemory(2 * 1024 * 1024 * 1024)),
            ..Deps::default()
        });
        let fresh = Self { service, root };
        fresh.call(Request::ProjectNew(ProjectNewParams {
            path: fresh
                .root
                .join("recorded.secs")
                .to_string_lossy()
                .into_owned(),
            preset: preset.into(),
            sub_count,
            sample,
            tutorial: false,
        }));
        fresh
    }

    fn call(&self, request: Request) -> Response {
        match self.service.call(request, Arc::new(NoEvents)) {
            Envelope::Ok(response) => *response,
            Envelope::Err(error) => panic!("request failed: {error:?}"),
        }
    }

    fn run_job(&self, request: Request) -> JobResult {
        self.job_outcome(request).expect("recorded job succeeds")
    }

    fn job_outcome(&self, request: Request) -> Result<JobResult, IpcError> {
        let (sender, receiver) = mpsc::channel();
        let response = match self.service.call(request, Arc::new(JobEvents(sender))) {
            Envelope::Ok(response) => *response,
            Envelope::Err(error) => return Err(error),
        };
        let job = match response {
            Response::SampleLoad(started)
            | Response::Calibrate(started)
            | Response::Mimo(started)
            | Response::Export(started)
            | Response::RecommendXo(started)
            | Response::MeasurePosition(started)
            | Response::MdatImport(started)
            | Response::ApplyCamilla(started)
            | Response::ApplyEqapo(started) => started.job,
            response => panic!("request did not start a job: {response:?}"),
        };
        loop {
            match receiver.recv_timeout(Duration::from_secs(120)).unwrap() {
                JobEvent::Finished {
                    job: finished,
                    status: JobStatus::Succeeded,
                    result: Some(result),
                    ..
                } if finished == job => return Ok(*result),
                JobEvent::Finished {
                    job: finished,
                    error: Some(error),
                    ..
                } if finished == job => return Err(error),
                _ => {}
            }
        }
    }

    /// The response's `data`, checked for the temporary folder and the clock.
    fn data(&self, request: Request) -> Value {
        let data = serde_json::to_value(self.call(request)).unwrap()["data"].clone();
        self.check_portable(&data);
        data
    }

    fn check_portable(&self, data: &Value) {
        let text = data.to_string();
        let root = serde_json::to_string(&self.root.to_string_lossy()).unwrap();
        assert!(
            !text.contains(root.trim_matches('"')),
            "a recorded response carries a machine path: {text}"
        );
        for stamp in [NOW.date(), NOW.stamp(), "981173106".to_owned()] {
            assert!(
                !text.contains(&stamp),
                "a recorded response carries the time: {text}"
            );
        }
    }

    /// One recorded entry: the request's params and the response's data.
    fn entry(&self, request: Request) -> Value {
        let params = serde_json::to_value(&request).unwrap()["params"].clone();
        json!({ "params": params, "data": self.data(request) })
    }

    fn envelope_entry(&self, request: Request) -> Value {
        let params = serde_json::to_value(&request).unwrap()["params"].clone();
        let data = serde_json::to_value(self.service.call(request, Arc::new(NoEvents))).unwrap();
        self.check_portable(&data);
        json!({ "params": params, "data": data })
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn recorded_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/secs2r/ui/src/ipc/recorded")
}

/// Compares (or with `SECS_RECORD=1` writes) one recorded file.
fn check(name: &str, entries: Vec<Value>) -> Option<String> {
    let path = recorded_dir().join(format!("{name}.json"));
    let actual = Value::Array(entries);
    if std::env::var("SECS_RECORD").as_deref() == Ok("1") {
        fs::create_dir_all(recorded_dir()).unwrap();
        let text = serde_json::to_string_pretty(&actual).unwrap() + "\n";
        fs::write(&path, text).unwrap();
        return None;
    }
    let expected = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    (expected.as_ref() != Some(&actual)).then(|| {
        format!(
            "{} differs from what the service answers; run `SECS_RECORD=1 cargo test -p secs-service --test recorded` and commit the result",
            path.display()
        )
    })
}

fn mode_spec() -> Vec<Value> {
    let fresh = Fresh::new();
    let Value::Number(ultra_ms) = fresh.data(Request::CalibrationSettingsGet)["ultra_ms"].clone()
    else {
        panic!("calibration settings carry ultra_ms")
    };
    let ultra_ms = ultra_ms.as_f64();
    let mut entries = Vec::new();
    for mode in modes() {
        let request = |mimo_fir| {
            Request::ModeSpec(ModeSpecParams {
                mode,
                ultra_ms,
                mimo_fir: Some(mimo_fir),
            })
        };
        let iir = fresh.entry(request(false));
        let fir = fresh.entry(request(true));
        let differs = iir["data"] != fir["data"];
        entries.push(iir);
        if differs {
            entries.push(fir);
        }
    }
    entries
}

fn apply_address() -> Vec<Value> {
    let fresh = Fresh::new();
    [
        ":1234",
        "host:0",
        "host:no",
        "a:b:1",
        " 127.0.0.1:1234",
        "",
        "bad",
        "localhost",
        "localhost:",
        "localhost:0",
        "localhost:65536",
        "ws://localhost:1234",
        " localhost:1234",
        "localhost:1234 ",
        "::1:1234",
        "[::1]",
        "[::1]:no",
        "host name:1234",
    ]
    .into_iter()
    .map(|address| {
        fresh.envelope_entry(Request::ApplySettingsSet(ApplySettings {
            camilla: CamillaApply {
                address: address.into(),
                ..Default::default()
            },
            ..Default::default()
        }))
    })
    .collect()
}

fn config_apply_preset() -> Vec<Value> {
    CONFIG_PRESETS
        .into_iter()
        .map(|preset| {
            Fresh::new().entry(Request::ConfigApplyPreset(ConfigPresetParams {
                preset: preset.into(),
                confirm: false,
            }))
        })
        .collect()
}

fn target_apply_preset() -> Vec<Value> {
    let Response::TargetGet(target) = Fresh::new().call(Request::TargetGet) else {
        panic!("target_get answers a target")
    };
    target
        .presets
        .into_iter()
        .map(|(preset, _)| {
            Fresh::new().entry(Request::TargetApplyPreset(TargetPresetParams { preset }))
        })
        .collect()
}

/// The recorded entries of one method.
type Entries = fn() -> Vec<Value>;

fn calibration_settings_get() -> Vec<Value> {
    vec![Fresh::new().entry(Request::CalibrationSettingsGet)]
}

fn valid_edits() -> Vec<SettingEdit> {
    vec![
        SettingEdit::Mode { mode: Mode::Linear },
        SettingEdit::SampleRatePolicy {
            policy: secs_types::calibration::SampleRatePolicy::Resample,
        },
        SettingEdit::UltraMs { ms: 120.0 },
        SettingEdit::LowLimit {
            value: secs_types::calibration::LowLimit::Auto,
        },
        SettingEdit::LowLimit {
            value: secs_types::calibration::LowLimit::Off,
        },
        SettingEdit::LfAlign { on: true },
        SettingEdit::ModeDecay { on: true },
        SettingEdit::HfPhase { on: true },
        SettingEdit::DipLimit { on: true },
        SettingEdit::MainDelayOff { on: true },
        SettingEdit::LowLimit {
            value: secs_types::calibration::LowLimit::Manual { hz: 30.0 },
        },
        SettingEdit::RcHi { hz: Some(500.0) },
        SettingEdit::RcHiBasis {
            basis: RcHiBasis::Lenient,
        },
        SettingEdit::RcHiTransition { factor: 2 },
        SettingEdit::RcBands {
            bands: vec![RcBand {
                lo_hz: 1_000.0,
                hi_hz: 2_000.0,
            }],
        },
        SettingEdit::RoomVolume { m3: 60.0 },
        SettingEdit::RoomDims {
            dims: [5.0, 4.0, 3.0],
        },
        SettingEdit::BoostMax { db: 6.0 },
        SettingEdit::Xo {
            group: "프론트".into(),
            hz: 80.0,
        },
        SettingEdit::XoRecInclude { on: false },
        SettingEdit::XoPeq {
            on: Some(true),
            lo: Some(40.0),
            hi: Some(160.0),
        },
        SettingEdit::Infra {
            role: Some("SW1".into()),
            hz: 25.0,
            typ: BandType::Lr24,
            subs: vec!["SW1".into(), "SW2".into(), "SW3".into()],
        },
        SettingEdit::InfraBoost { db: 12.0 },
        SettingEdit::SubMode {
            role: "SW1".into(),
            mode: SubModeChoice::Fixed,
        },
        SettingEdit::SubLayout {
            bundle: "A".into(),
            layout: SubLayout::Values,
        },
        SettingEdit::RearTrim {
            bundle: "A".into(),
            ms: 2.0,
        },
        SettingEdit::Sub {
            role: "SW1".into(),
            patch: SubPatch {
                gain_db: Some(-3.0),
                ..Default::default()
            },
        },
        SettingEdit::SubBandType {
            role: "SW1".into(),
            band: SubBand::Hp,
            typ: BandTypeChoice::Band(BandType::Lr24),
        },
        SettingEdit::MainDelay { ms: 4.0 },
        SettingEdit::MimoOn { on: true },
        SettingEdit::Fsiso { hz: 120.0 },
        SettingEdit::MimoLow { hz: Some(30.0) },
        SettingEdit::MimoMax { count: 2.0 },
        SettingEdit::MimoMax { count: 2.5 },
        SettingEdit::MimoMax { count: 3.5 },
        SettingEdit::RcHi { hz: None },
        SettingEdit::MimoLow { hz: None },
        SettingEdit::MimoFir { on: false },
        SettingEdit::MimoEarly { ms: 30.0 },
        SettingEdit::MimoSeatGuard { on: true },
        SettingEdit::AnalyticDerivatives {
            peq: Some(true),
            mimo_iir: Some(true),
        },
    ]
}

fn invalid_edits() -> Vec<SettingEdit> {
    vec![
        SettingEdit::UltraMs { ms: 1_000.0 },
        SettingEdit::LowLimit {
            value: secs_types::calibration::LowLimit::Manual { hz: 1.0 },
        },
        SettingEdit::RcHi { hz: Some(50_000.0) },
        SettingEdit::RcHiTransition { factor: 3 },
        SettingEdit::RcBands {
            bands: vec![RcBand {
                lo_hz: 2_000.0,
                hi_hz: 1_000.0,
            }],
        },
        SettingEdit::RoomVolume { m3: 1_000_000.0 },
        SettingEdit::RoomDims {
            dims: [200.0, 200.0, 200.0],
        },
        SettingEdit::BoostMax { db: 100.0 },
        SettingEdit::Xo {
            group: "프론트".into(),
            hz: 1_000.0,
        },
        SettingEdit::XoPeq {
            on: None,
            lo: Some(-100.0),
            hi: Some(2_000.0),
        },
        SettingEdit::Infra {
            role: Some("SW1".into()),
            hz: 1_000.0,
            typ: BandType::Lr24,
            subs: vec!["SW1".into(), "SW2".into(), "SW3".into()],
        },
        SettingEdit::InfraBoost { db: 100.0 },
        SettingEdit::RearTrim {
            bundle: "A".into(),
            ms: 100.0,
        },
        SettingEdit::Sub {
            role: "SW1".into(),
            patch: SubPatch {
                gain_db: Some(1_000.0),
                delay_ms: Some(1_000.0),
                hp_hz: Some(1_000.0),
                lp_hz: Some(1_000.0),
                ..Default::default()
            },
        },
        SettingEdit::MainDelay { ms: 1_000.0 },
        SettingEdit::Fsiso { hz: 1_000.0 },
        SettingEdit::MimoLow { hz: Some(1_000.0) },
        SettingEdit::MimoMax { count: 100.0 },
        SettingEdit::MimoEarly { ms: 1_000.0 },
    ]
}

fn calibration_settings_edit() -> Vec<Value> {
    // Enumerated values come from the declaration, so another boolean or enum
    // needs no matching arm in the recorder or the mock's wiring tests.
    let declared = secs_types::rules::SCALAR_EDITS.iter().flat_map(|rule| {
        use secs_types::rules::ScalarEditValue;
        let values: Vec<Value> = match rule.value {
            ScalarEditValue::Boolean => vec![json!(false), json!(true)],
            ScalarEditValue::Enum { values } => values.iter().map(|v| json!(v)).collect(),
            ScalarEditValue::NumberEnum { values } => values.iter().map(|v| json!(v)).collect(),
            _ => Vec::new(),
        };
        values.into_iter().map(move |value| {
            serde_json::from_value::<SettingEdit>(
                json!({ "kind": rule.kind, (rule.payload): value }),
            )
            .unwrap()
        })
    });
    valid_edits()
        .into_iter()
        .chain(invalid_edits())
        .chain(declared)
        .map(|edit| {
            Fresh::create("7.1.4", 3, true).envelope_entry(Request::CalibrationSettingsEdit(
                CalibrationSettingsEditParams { edit },
            ))
        })
        .collect()
}

fn result_cases() -> Vec<(&'static str, Vec<SettingEdit>)> {
    vec![
        ("default", vec![]),
        (
            "strict",
            vec![SettingEdit::RcHiBasis {
                basis: RcHiBasis::Strict,
            }],
        ),
        (
            "lenient",
            vec![SettingEdit::RcHiBasis {
                basis: RcHiBasis::Lenient,
            }],
        ),
        (
            "agreement",
            vec![SettingEdit::RcHiBasis {
                basis: RcHiBasis::Agreement,
            }],
        ),
        (
            "transition_1",
            vec![SettingEdit::RcHiTransition { factor: 1 }],
        ),
        (
            "transition_2",
            vec![SettingEdit::RcHiTransition { factor: 2 }],
        ),
        (
            "transition_4",
            vec![SettingEdit::RcHiTransition { factor: 4 }],
        ),
        ("manual", vec![SettingEdit::RcHi { hz: Some(500.0) }]),
        ("no_volume", vec![SettingEdit::RoomVolume { m3: 0.0 }]),
        (
            "low_limit_manual",
            vec![SettingEdit::LowLimit {
                value: secs_types::calibration::LowLimit::Manual { hz: 25.0 },
            }],
        ),
        (
            "low_limit_auto",
            vec![SettingEdit::LowLimit {
                value: secs_types::calibration::LowLimit::Auto,
            }],
        ),
        (
            "extra_bands",
            vec![SettingEdit::RcBands {
                bands: vec![
                    RcBand {
                        lo_hz: 1_000.0,
                        hi_hz: 2_000.0,
                    },
                    RcBand {
                        lo_hz: 15_000.0,
                        hi_hz: 20_000.0,
                    },
                ],
            }],
        ),
    ]
}

static RECORDED_RESULTS: OnceLock<(Vec<Value>, Vec<Value>)> = OnceLock::new();

fn recorded_results() -> &'static (Vec<Value>, Vec<Value>) {
    RECORDED_RESULTS.get_or_init(|| {
        let mut summaries = Vec::new();
        let mut lines = Vec::new();
        for (case, edits) in result_cases() {
            let fresh = Fresh::create("2.0", 0, true);
            fresh.run_job(Request::SampleLoad(SampleLoadParams { positions: Some(9) }));
            for edit in &edits {
                fresh.call(Request::CalibrationSettingsEdit(CalibrationSettingsEditParams { edit: edit.clone() }));
            }
            let input = fresh.data(Request::CalibrationSettingsGet);
            fresh.run_job(Request::Calibrate(CalibrateParams::default()));
            let Response::CalibrationSettingsGet(settings) =
                fresh.call(Request::CalibrationSettingsGet)
            else {
                unreachable!()
            };
            let params = json!({ "case": case, "settings": input, "edits": edits, "engine_key": settings.engine_key() });
            summaries.push(json!({ "params": params, "data": fresh.data(Request::Results) }));
            lines.push(json!({ "params": params, "data": fresh.data(Request::ResultLines) }));
        }
        (summaries, lines)
    })
}

fn results() -> Vec<Value> {
    recorded_results().0.clone()
}

fn result_lines() -> Vec<Value> {
    recorded_results().1.clone()
}

fn relative(path: &str, root: &Path) -> String {
    Path::new(path)
        .strip_prefix(root)
        .unwrap_or_else(|_| Path::new(path))
        .to_string_lossy()
        .replace('\\', "/")
}

fn export() -> Vec<Value> {
    let fresh = Fresh::create("2.0", 0, false);
    fresh.run_job(Request::SampleLoad(SampleLoadParams { positions: Some(9) }));
    fresh.run_job(Request::Calibrate(CalibrateParams::default()));
    [
        ExportKind::CamillaDsp,
        ExportKind::BeforeAfterMdat,
        ExportKind::StagedMdat,
        ExportKind::FilterText,
        ExportKind::EqualizerApo,
        ExportKind::Convolution,
    ]
    .into_iter()
    .map(|kind| {
        let folder = fresh.root.join(format!("export-{kind:?}"));
        let JobResult::Export(mut result) = fresh.run_job(Request::Export(ExportParams {
            kind,
            folder: folder.to_string_lossy().into_owned(),
            mdat_scope: (kind == ExportKind::BeforeAfterMdat).then_some(MdatScope::All),
            design_name: None,
            camilla_devices: None,
            extra_rates: Vec::new(),
        })) else {
            panic!("export job returns export data")
        };
        result.files = result
            .files
            .iter()
            .map(|file| relative(file, &folder))
            .collect();
        result.folder = folder.file_name().unwrap().to_string_lossy().into_owned();
        let data = serde_json::to_value(result).unwrap();
        fresh.check_portable(&data);
        json!({
            "params": { "kind": serde_json::to_value(kind).unwrap(), "design_name": null, "extra_rates": [] },
            "data": data,
        })
    })
    .collect()
}

fn recommend_xo() -> Vec<Value> {
    let fresh = Fresh::create("2.0", 0, true);
    fresh.run_job(Request::SampleLoad(SampleLoadParams { positions: Some(9) }));
    let input = fresh.data(Request::CalibrationSettingsGet);
    let result = fresh.run_job(Request::RecommendXo(None));
    let settings = fresh.data(Request::CalibrationSettingsGet);
    vec![
        json!({ "params": { "settings": input }, "data": { "result": result, "settings": settings } }),
    ]
}

/// The level the service fills in for each role that has none, every role put in
/// turn on the first speaker.
fn levels_fill_defaults() -> Vec<Value> {
    let fresh = Fresh::new();
    let mut last = Value::Null;
    for role in secs_types::role::ROLES {
        fresh.call(Request::ConfigSetSpeaker(ConfigSetSpeakerParams {
            index: 0,
            role: Some(role.into()),
            size: None,
            band_index: None,
            out: None,
            pol: None,
        }));
        last = fresh.data(Request::LevelsFillDefaults);
    }
    vec![json!({ "params": null, "data": last })]
}

/// How long one position takes, for the timing references, the repetitions, the
/// sweep, the start delay and the number of speakers the estimate reads.
fn position_estimate() -> Vec<Value> {
    [
        (false, "acoustic", 1, 262_144, "끄기", 9),
        (false, "acoustic", 4, 65_536, "5 초", 13),
        (false, "loopback", 1, 262_144, "끄기", 9),
        (false, "loopback", 4, 131_072, "10 초", 1),
        (false, "none", 8, 262_144, "15 초", 17),
        (true, "acoustic", 2, 262_144, "끄기", 9),
        (true, "loopback", 2, 262_144, "5 초", 9),
    ]
    .into_iter()
    .map(
        |(sample, timing, repetitions, sweep_length, start_delay, count)| {
            let fresh = Fresh::create("2.0", 0, sample);
            let configure = MeasureConfigureParams {
                method: "mock".into(),
                timing: Some(timing.into()),
                repetitions: Some(repetitions),
                sweep_length: Some(sweep_length),
                ..Default::default()
            };
            let layout = LayoutSetParams {
                count: Some(count),
                start_delay: Some(start_delay.into()),
                timing: None,
                confirm: false,
            };
            fresh.call(Request::MeasureConfigure(configure.clone()));
            fresh.call(Request::LayoutSet(layout.clone()));
            json!({
                "params": { "sample": sample, "configure": configure, "layout": layout },
                "data": fresh.data(Request::PositionEstimate),
            })
        },
    )
    .collect()
}

/// Ordered selectors for recorded refusals. The mock matches state, not predicates
/// for the service's validation. Unrecorded states can use failure injection.
fn mimo_refusals() -> Vec<Value> {
    let mut entries = Vec::new();
    let request = || Request::Mimo(MimoParams { settings: None });
    let record = |fresh: &Fresh, params: Value, request| {
        let Envelope::Err(error) = fresh.service.call(request, Arc::new(NoEvents)) else {
            panic!("the prerequisite case must refuse before starting a job")
        };
        json!({ "params": params, "data": error })
    };
    // An explicit GPU that cannot run comes before every other reason, an open
    // project included: without one the request counts as FIR.
    for reason in [
        ComputeReason::NoDevice,
        ComputeReason::RuntimeUnavailable,
        ComputeReason::UnsupportedPlatform,
        ComputeReason::Integrated,
        ComputeReason::Legacy,
        ComputeReason::InsufficientMemory,
        ComputeReason::DeviceFailure,
    ] {
        let service = Service::new(Deps {
            acceleration: Arc::new(move |preference| AccelerationSelection {
                status: ComputeStatus {
                    preference,
                    reason,
                    ..Default::default()
                },
                backend: None,
            }),
            compute_override: Some(ComputePreference::Gpu),
            ..Deps::default()
        });
        let Envelope::Err(error) = service.call(request(), Arc::new(NoEvents)) else {
            panic!("an explicit GPU that is not available refuses FIR supports")
        };
        assert_eq!(error.code, ErrorCode::ComputeUnavailable);
        entries.push(json!({
            "params": { "fir": true, "preference": ComputePreference::Gpu, "gpu_available": false, "reason": reason },
            "data": error,
        }));
    }
    let fresh = Fresh::new();
    entries.push(record(&fresh, json!({ "enabled": false }), request()));
    fresh.call(Request::CalibrationSettingsEdit(
        CalibrationSettingsEditParams {
            edit: SettingEdit::MimoOn { on: true },
        },
    ));
    for positions in 0..secs_types::rules::MIMO_MIN_POSITIONS {
        if positions > 0 {
            fresh.run_job(Request::SampleLoad(SampleLoadParams {
                positions: (positions > 1).then(|| u32::try_from(positions).unwrap()),
            }));
        }
        entries.push(record(&fresh, json!({ "positions": positions }), request()));
    }
    fresh.run_job(Request::SampleLoad(SampleLoadParams { positions: Some(3) }));
    entries.push(record(&fresh, json!({ "live": false }), request()));
    fresh.run_job(Request::Calibrate(CalibrateParams::default()));
    let Response::CalibrationSettingsGet(mut settings) =
        fresh.call(Request::CalibrationSettingsGet)
    else {
        unreachable!()
    };
    settings.boost_max_db = 4.0;
    entries.push(record(
        &fresh,
        json!({ "stale": false, "matches": false }),
        Request::Mimo(MimoParams {
            settings: Some(settings),
        }),
    ));
    fresh.call(Request::TargetApplyPreset(TargetPresetParams {
        preset: "flat".into(),
    }));
    entries.insert(
        entries.len() - 1,
        record(&fresh, json!({ "stale": true }), request()),
    );
    entries
}

fn calibration_refusals() -> Vec<Value> {
    (1..secs_types::rules::AGREEMENT_MIN_POSITIONS).map(|positions| {
        let fresh = Fresh::new();
        fresh.run_job(Request::SampleLoad(SampleLoadParams { positions: (positions > 1).then(|| u32::try_from(positions).unwrap()) }));
        fresh.call(Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
            edit: SettingEdit::RcHiBasis { basis: RcHiBasis::Agreement },
        }));
        let error = fresh.job_outcome(Request::Calibrate(CalibrateParams::default())).unwrap_err();
        json!({ "params": { "rc_hi": null, "rc_hi_basis": "agreement", "positions": positions }, "data": error })
    }).collect()
}

fn dsp_set() -> Vec<Value> {
    let Response::DspGet(initial) = Fresh::new().call(Request::DspGet) else {
        unreachable!()
    };
    let mut entries = Vec::new();
    for preset in initial.presets {
        let fresh = Fresh::new();
        let request = || {
            Request::DspSet(DspSetParams {
                preset: Some(preset.key.clone()),
                fields: None,
            })
        };
        entries.push(json!({ "params": { "preset": preset.key }, "data": fresh.data(request()) }));
    }
    entries
}

/// All changed-field sets, answered by the real DSP editor. The payload numbers
/// are specimens; arbitrary UI edits retain their sent values, not a second validator.
fn dsp_edits() -> Vec<Value> {
    let Response::DspGet(initial) = Fresh::new().call(Request::DspGet) else {
        unreachable!()
    };
    let mut entries = Vec::new();
    for preset in initial.presets {
        let fresh = Fresh::new();
        let select = || {
            Request::DspSet(DspSetParams {
                preset: Some(preset.key.clone()),
                fields: None,
            })
        };
        fresh.call(select());
        fresh.call(Request::CalibrationSettingsEdit(
            CalibrationSettingsEditParams {
                edit: SettingEdit::Mode { mode: Mode::Zero },
            },
        ));
        fresh.run_job(Request::SampleLoad(SampleLoadParams { positions: None }));
        fresh.run_job(Request::Calibrate(CalibrateParams::default()));
        let before = serde_json::to_value(&preset.fields).unwrap();
        let keys: Vec<_> = before.as_object().unwrap().keys().cloned().collect();
        for mask in 0..(1 << keys.len()) {
            fresh.call(select());
            let mut fields = before.clone();
            let mut changes = Vec::new();
            for (index, key) in keys.iter().enumerate() {
                if mask & (1 << index) == 0 {
                    continue;
                }
                changes.push(key.clone());
                fields[key] = match key.as_str() {
                    "output_rate" => json!("auto"),
                    "output_rate_editable" => json!(!before[key].as_bool().unwrap()),
                    _ => json!(before[key].as_i64().unwrap() + 1),
                };
            }
            let answer = fresh.envelope_entry(Request::DspSet(DspSetParams {
                preset: None,
                fields: Some(serde_json::from_value(fields).unwrap()),
            }));
            let stale = fresh.data(Request::Results)["calibration"]["stale"].clone();
            entries.push(json!({ "params": { "profile": preset.key, "changes": changes }, "data": { "answer": answer["data"], "stale": stale } }));
        }
    }
    entries
}

#[test]
fn responses_match_the_recorded_copies() {
    let cases: [(&str, Entries); 16] = [
        ("mode_spec", mode_spec),
        ("apply_address", apply_address),
        ("config_apply_preset", config_apply_preset),
        ("target_apply_preset", target_apply_preset),
        ("calibration_settings_get", calibration_settings_get),
        ("calibration_settings_edit", calibration_settings_edit),
        ("results", results),
        ("result_lines", result_lines),
        ("export", export),
        ("recommend_xo", recommend_xo),
        ("levels_fill_defaults", levels_fill_defaults),
        ("position_estimate", position_estimate),
        ("mimo_refusals", mimo_refusals),
        ("calibration_refusals", calibration_refusals),
        ("dsp_set", dsp_set),
        ("dsp_edits", dsp_edits),
    ];
    let failures: Vec<String> = cases
        .into_iter()
        .filter_map(|(name, entries)| {
            eprintln!("recording {name}");
            let entries = entries();
            if PLATFORM_RESULTS.contains(&name) && !cfg!(windows) {
                eprintln!(
                    "SKIP {name}: recorded on Windows; calibration results differ by platform"
                );
                return None;
            }
            check(name, entries)
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Calibration summaries and their note lines depend on the platform's libm: the last
/// bits steer the engine's differential-evolution choices, so glibc gives other values
/// and even other notes than Windows (PR #189). These copies are recorded on Windows,
/// where the screen's mock replays them, and compared only there (ADR 0052).
const PLATFORM_RESULTS: [&str; 3] = ["results", "result_lines", "recommend_xo"];
