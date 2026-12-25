use crate::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

/// Caller owns sample data, synthesis, resampling and any one-position sample
/// restriction. Called for each role/position; no source path is discovered here.
pub trait IrSource: Send + Sync {
    fn impulse_response(
        &self,
        role: &str,
        pos: u32,
        sample_rate: u32,
    ) -> Result<ImpulseResponse, RewError>;
    fn snr_db(&self, _role: &str, _pos: u32) -> Option<f64> {
        None
    }
}
#[derive(Debug, Clone)]
pub struct FakeOptions {
    pub delay: Duration,
    pub sample_rate: u32,
    pub running: bool,
    pub api_enabled: bool,
    pub blocking: bool,
    pub sweep_length: String,
    pub version: String,
    pub pro: bool,
    pub level_interval: Duration,
    pub measure_level_dbfs: f64,
    pub cal_file: String,
    pub driver: String,
    pub output_devices: Vec<DeviceInfo>,
    pub input_devices: Vec<DeviceInfo>,
    pub current_audio: CurrentAudio,
}
fn device(id: &str, name: &str, channels: usize, kind: &str) -> DeviceInfo {
    DeviceInfo {
        id: id.into(),
        name: name.into(),
        channels,
        kind: kind.into(),
        extra: json!({}),
    }
}
impl Default for FakeOptions {
    fn default() -> Self {
        Self {
            delay: Duration::from_millis(50),
            sample_rate: 48000,
            running: true,
            api_enabled: true,
            blocking: true,
            sweep_length: "256k".into(),
            version: "5.40 beta 135 (demo)".into(),
            pro: true,
            level_interval: Duration::from_millis(20),
            measure_level_dbfs: -20.0,
            cal_file: String::new(),
            driver: "ASIO".into(),
            output_devices: vec![
                device("fake-out-0", "Demo ASIO 16ch", 16, "output"),
                device("fake-out-1", "Demo Speakers (2ch)", 2, "output"),
            ],
            input_devices: vec![
                device("fake-in-0", "Demo USB Mic", 1, "input"),
                device("fake-in-1", "Demo Interface In", 8, "input"),
            ],
            current_audio: CurrentAudio {
                input_device: Some("Demo USB Mic".into()),
                output_device: Some("Demo Speakers (2ch)".into()),
                input: Some("1: Demo In 1".into()),
            },
        }
    }
}
#[derive(Debug, Default)]
struct Generator {
    running: bool,
    level_db: f64,
}
pub struct FakeRew<S: IrSource> {
    source: S,
    pub options: FakeOptions,
    by_uuid: BTreeMap<String, ImpulseResponse>,
    counter: u64,
    generator: Arc<Mutex<Generator>>,
    level_stop: CancelToken,
    level_thread: Option<JoinHandle<()>>,
    pub calls: Vec<(String, Value)>,
}
impl<S: IrSource> std::fmt::Debug for FakeRew<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeRew")
            .field("options", &self.options)
            .field("measurements", &self.by_uuid.len())
            .finish_non_exhaustive()
    }
}
impl<S: IrSource> FakeRew<S> {
    pub fn new(source: S) -> Self {
        Self::with_options(source, FakeOptions::default())
    }
    pub fn with_options(source: S, options: FakeOptions) -> Self {
        Self {
            source,
            options,
            by_uuid: BTreeMap::new(),
            counter: 0,
            generator: Arc::new(Mutex::new(Generator::default())),
            level_stop: CancelToken::default(),
            level_thread: None,
            calls: vec![],
        }
    }
    pub fn info(&self) -> InfoSnapshot {
        if !self.is_running() {
            return InfoSnapshot {
                running: self.options.running,
                ..Default::default()
            };
        }
        InfoSnapshot {
            running: true,
            reachable: true,
            version: self.version(),
            driver: Some(self.options.driver.clone()),
            pro: Some(self.options.pro),
            blocking: Some(self.options.blocking),
            input_calibration_file: self.input_calibration_file(),
            input_devices: Some(self.options.input_devices.clone()),
            output_devices: Some(self.options.output_devices.clone()),
            input_channel_names: Some(self.input_channel_names()),
            sample_rate: Some(f64::from(self.options.sample_rate)),
            sweep: Some(SweepSnapshot {
                start_hz: Some(20.0),
                end_hz: Some(20000.0),
                length: Some(self.options.sweep_length.clone()),
            }),
            level_dbfs: self.measure_level_dbfs(),
        }
    }
    pub fn is_running(&self) -> bool {
        self.options.running && self.options.api_enabled
    }
    pub fn version(&self) -> Option<String> {
        self.is_running().then(|| self.options.version.clone())
    }
    pub fn is_pro(&self) -> bool {
        self.is_running() && self.options.pro
    }
    pub fn set_running(&mut self, value: bool) {
        self.options.running = value;
    }
    pub fn measure_level_dbfs(&self) -> Option<f64> {
        self.is_running().then_some(self.options.measure_level_dbfs)
    }
    pub fn input_calibration_file(&self) -> Option<String> {
        self.is_running().then(|| self.options.cal_file.clone())
    }
    pub fn driver(&self) -> String {
        self.options.driver.clone()
    }
    pub fn set_driver(&mut self, name: &str) {
        self.calls
            .push(("set_driver".into(), json!({"driver":name})));
        self.options.driver = name.into();
    }
    pub fn current_device(&self, kind: &str) -> Option<String> {
        match kind {
            "input" => self.options.current_audio.input_device.clone(),
            "output" => self.options.current_audio.output_device.clone(),
            _ => None,
        }
    }
    pub fn set_device(&mut self, kind: &str, name: &str) {
        self.calls
            .push(("set_device".into(), json!({"kind":kind,"device":name})));
        match kind {
            "input" => self.options.current_audio.input_device = Some(name.into()),
            "output" => self.options.current_audio.output_device = Some(name.into()),
            _ => {}
        }
    }
    pub fn output_devices(&self) -> Vec<DeviceInfo> {
        self.options.output_devices.clone()
    }
    pub fn input_devices(&self) -> Vec<DeviceInfo> {
        self.options.input_devices.clone()
    }
    pub fn current_audio(&self) -> CurrentAudio {
        self.options.current_audio.clone()
    }
    pub fn output_channel_names(&self) -> Vec<String> {
        (1..=self
            .options
            .output_devices
            .iter()
            .map(|d| d.channels)
            .max()
            .unwrap_or(2))
            .map(|n| format!("{n}: Demo Out {n}"))
            .collect()
    }
    pub fn input_channel_names(&self) -> Vec<String> {
        (1..=self
            .options
            .input_devices
            .iter()
            .map(|d| d.channels)
            .max()
            .unwrap_or(1))
            .map(|n| format!("{n}: Demo In {n}"))
            .collect()
    }
    pub fn generator_running(&self) -> bool {
        self.generator.lock().unwrap().running
    }
    pub fn level_running(&self) -> bool {
        self.level_thread.is_some()
    }
    pub fn start(&mut self, callback: LevelCallback) {
        self.stop();
        self.level_stop = CancelToken::default();
        let stop = self.level_stop.clone();
        let generator = self.generator.clone();
        let interval = self.options.level_interval.max(Duration::from_millis(1));
        self.calls.push(("level_start".into(), json!({})));
        self.level_thread = Some(thread::spawn(move || {
            let mut tick = 0_u64;
            while !stop.is_cancelled() {
                let level = {
                    let g = generator.lock().unwrap();
                    level_sample(g.running, g.level_db, tick)
                };
                emit(&Some(callback.clone()), level);
                tick += 1;
                if stop.wait(interval) {
                    break;
                }
            }
        }));
    }
    pub fn stop(&mut self) {
        self.level_stop.cancel();
        if let Some(t) = self.level_thread.take() {
            let _ = t.join();
        }
    }
    pub fn play_pink(&mut self, role: &str, output: u32, level_db: f64) {
        self.prepare_pink(role, output, level_db);
        self.start_generator();
    }
    pub(crate) fn start_generator(&mut self) {
        self.generator.lock().unwrap().running = true;
    }
    pub(crate) fn prepare_pink(&mut self, role: &str, output: u32, level_db: f64) {
        self.generator.lock().unwrap().level_db = level_db;
        self.calls.push((
            "play_pink".into(),
            json!({"role":role,"output":output,"level_db":level_db}),
        ));
    }
    pub fn stop_generator(&mut self) {
        self.generator.lock().unwrap().running = false;
        self.calls.push(("stop_generator".into(), json!({})));
    }
    pub fn ir_for(
        &self,
        role: &str,
        pos: u32,
        sample_rate: Option<u32>,
    ) -> Result<ImpulseResponse, RewError> {
        self.source.impulse_response(
            role,
            pos,
            sample_rate
                .filter(|r| *r > 0)
                .unwrap_or(self.options.sample_rate),
        )
    }
    pub fn get_ir(&self, uuid: &str) -> Result<(Vec<f32>, u32), RewError> {
        let ir = self
            .by_uuid
            .get(uuid)
            .ok_or_else(|| RewError::schema("uuid", "unknown measurement"))?;
        Ok((ir.ir.clone(), ir.sample_rate))
    }
    pub fn impulse_response(&self, uuid: &str) -> Result<ImpulseResponse, RewError> {
        self.by_uuid
            .get(uuid)
            .cloned()
            .ok_or_else(|| RewError::schema("uuid", "unknown measurement"))
    }
    pub fn measurements(&self) -> Vec<Value> {
        self.by_uuid
            .iter()
            .map(|(u, ir)| json!({"uuid":u,"sampleRate":ir.sample_rate,"samples":ir.ir.len()}))
            .collect()
    }
    pub fn configure(&mut self, plan: &MeasurementPlan) -> Result<(), RewError> {
        self.calls.push((
            "configure".into(),
            json!({"sample_rate":plan.sample_rate,"roles":plan.roles}),
        ));
        if !self.options.pro {
            return Err(RewError::ProRequired {
                status: 403,
                path: "/measure/sweep/configuration".into(),
            });
        }
        Ok(())
    }
    pub fn run_position(
        &mut self,
        plan: &MeasurementPlan,
        pos: u32,
        on_progress: Option<ProgressCallback>,
        cancel: &CancelToken,
    ) -> Result<Vec<MeasurementResult>, RewError> {
        self.configure(plan)?;
        self.calls
            .push(("run_position".into(), json!({"pos":pos,"roles":plan.roles})));
        let mut results = vec![];
        for role in &plan.roles {
            if cancel.is_cancelled() {
                emit(
                    &on_progress,
                    progress(role, pos, "cancelled", 0.0, "측정을 취소했습니다"),
                );
                break;
            }
            emit(
                &on_progress,
                progress(
                    role,
                    pos,
                    "sweep",
                    0.0,
                    &format!("{role} 스윕 재생 중 (위치 {pos})"),
                ),
            );
            for step in 1..=5 {
                if cancel.wait(self.options.delay / 5) {
                    break;
                }
                emit(
                    &on_progress,
                    progress(
                        role,
                        pos,
                        "running",
                        90.0 * f64::from(step) / 5.0,
                        &format!("{role} 스윕 {step}/5"),
                    ),
                );
            }
            if cancel.is_cancelled() {
                emit(
                    &on_progress,
                    progress(role, pos, "cancelled", 0.0, "측정을 취소했습니다"),
                );
                break;
            }
            emit(
                &on_progress,
                progress(
                    role,
                    pos,
                    "process",
                    90.0,
                    &format!("{role} 임펄스 응답 계산"),
                ),
            );
            let ir = self.ir_for(role, pos, Some(plan.sample_rate))?;
            self.counter += 1;
            let uuid = format!("fake-{}-P{pos}-{:04}", role.replace(':', "_"), self.counter);
            self.by_uuid.insert(uuid.clone(), ir.clone());
            results.push(MeasurementResult {
                role: role.clone(),
                pos,
                uuid: Some(uuid),
                ir: ir.ir,
                sample_rate: ir.sample_rate,
                name: plan.name_for(role, pos),
                spl_db: Some(75.0 + 0.25 * f64::from(plan.output_for(role))),
                t0_s: ir.t0_s,
                spl_offset_db: None,
                snr_db: self.source.snr_db(role, pos),
            });
            emit(
                &on_progress,
                progress(role, pos, "done", 100.0, &format!("{role} 완료")),
            );
        }
        Ok(results)
    }
    pub fn close(&mut self) {
        self.stop();
        self.stop_generator();
    }
}
impl<S: IrSource> Drop for FakeRew<S> {
    fn drop(&mut self) {
        self.close();
    }
}
fn level_sample(running: bool, level_db: f64, tick: u64) -> Level {
    let dbfs = if running {
        level_db + 2.0 + 1.2 * (tick as f64 * 0.9).sin()
    } else {
        -62.0 + 1.5 * (tick as f64 * 0.7).sin()
    };
    Level {
        input_dbfs: dbfs,
        peak_dbfs: dbfs + 3.0,
        spl_db: running.then_some(75.0 + dbfs - level_db),
        clip: dbfs > -1.0,
    }
}
pub fn fake_plan(roles: &[&str], positions: &[u32]) -> MeasurementPlan {
    MeasurementPlan {
        roles: roles.iter().map(|s| (*s).into()).collect(),
        outputs: roles
            .iter()
            .enumerate()
            .map(|(i, r)| ((*r).into(), (i + 1) as u32))
            .collect(),
        positions: positions.to_vec(),
        output_device: "Demo ASIO 16ch".into(),
        input_device: "Demo USB Mic".into(),
        ..MeasurementPlan::default()
    }
}
