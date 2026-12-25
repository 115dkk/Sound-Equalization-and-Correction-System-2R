//! Capability views corresponding to upstream `rewapi/interfaces.py`.
use crate::*;

pub trait RewStatus {
    fn is_running(&mut self) -> bool;
    fn version(&mut self) -> Option<String>;
}
pub trait DeviceLister {
    fn output_devices(&mut self) -> Vec<DeviceInfo>;
    fn input_devices(&mut self) -> Vec<DeviceInfo>;
    fn current_audio(&mut self) -> CurrentAudio;
}
pub trait LevelMonitor {
    fn start(&mut self, on_level: LevelCallback) -> Result<(), RewError>;
    fn stop(&mut self);
    fn prepare_pink(&mut self, role: &str, output: u32, level_db: f64) -> Result<(), RewError>;
    fn start_generator(&mut self) -> Result<(), RewError>;
    fn stop_generator(&mut self) -> Result<(), RewError>;
}
pub trait MeasurementEnvironment {
    fn input_calibration_file(&mut self) -> Result<Option<String>, RewError>;
}
pub trait Measurer {
    /// Cancel returns completed channels; the terminal progress phase is cancelled.
    fn run_position(
        &mut self,
        plan: &MeasurementPlan,
        pos: u32,
        on_progress: Option<ProgressCallback>,
        cancel: &CancelToken,
    ) -> Result<Vec<MeasurementResult>, RewError>;
}
pub trait IRProvider {
    fn get_ir(&mut self, uuid: &str) -> Result<(Vec<f32>, u32), RewError>;
}

impl<T: Transport> RewStatus for RewClient<T> {
    fn is_running(&mut self) -> bool {
        RewClient::is_running(self)
    }
    fn version(&mut self) -> Option<String> {
        RewClient::version(self)
    }
}
impl<T: Transport> DeviceLister for RewClient<T> {
    fn output_devices(&mut self) -> Vec<DeviceInfo> {
        RewClient::output_devices(self)
    }
    fn input_devices(&mut self) -> Vec<DeviceInfo> {
        RewClient::input_devices(self)
    }
    fn current_audio(&mut self) -> CurrentAudio {
        RewClient::current_audio(self)
    }
}
impl<T: Transport> LevelMonitor for RewClient<T> {
    fn start(&mut self, on_level: LevelCallback) -> Result<(), RewError> {
        RewClient::start(self, on_level)
    }
    fn stop(&mut self) {
        RewClient::stop(self);
    }
    fn prepare_pink(&mut self, role: &str, output: u32, level_db: f64) -> Result<(), RewError> {
        RewClient::prepare_pink(self, role, output, level_db)
    }
    fn start_generator(&mut self) -> Result<(), RewError> {
        RewClient::start_generator(self)
    }
    fn stop_generator(&mut self) -> Result<(), RewError> {
        RewClient::stop_generator(self)
    }
}
impl<T: Transport> MeasurementEnvironment for RewClient<T> {
    fn input_calibration_file(&mut self) -> Result<Option<String>, RewError> {
        Ok(RewClient::input_calibration_file(self))
    }
}
impl<T: Transport> Measurer for RewClient<T> {
    fn run_position(
        &mut self,
        plan: &MeasurementPlan,
        pos: u32,
        on_progress: Option<ProgressCallback>,
        cancel: &CancelToken,
    ) -> Result<Vec<MeasurementResult>, RewError> {
        RewClient::run_position(self, plan, pos, on_progress, cancel)
    }
}
impl<T: Transport> IRProvider for RewClient<T> {
    fn get_ir(&mut self, uuid: &str) -> Result<(Vec<f32>, u32), RewError> {
        RewClient::get_ir(self, uuid)
    }
}
impl<S: IrSource> RewStatus for FakeRew<S> {
    fn is_running(&mut self) -> bool {
        FakeRew::is_running(self)
    }
    fn version(&mut self) -> Option<String> {
        FakeRew::version(self)
    }
}
impl<S: IrSource> DeviceLister for FakeRew<S> {
    fn output_devices(&mut self) -> Vec<DeviceInfo> {
        FakeRew::output_devices(self)
    }
    fn input_devices(&mut self) -> Vec<DeviceInfo> {
        FakeRew::input_devices(self)
    }
    fn current_audio(&mut self) -> CurrentAudio {
        FakeRew::current_audio(self)
    }
}
impl<S: IrSource> LevelMonitor for FakeRew<S> {
    fn start(&mut self, on_level: LevelCallback) -> Result<(), RewError> {
        FakeRew::start(self, on_level);
        Ok(())
    }
    fn stop(&mut self) {
        FakeRew::stop(self);
    }
    fn prepare_pink(&mut self, role: &str, output: u32, level_db: f64) -> Result<(), RewError> {
        FakeRew::prepare_pink(self, role, output, level_db);
        Ok(())
    }
    fn start_generator(&mut self) -> Result<(), RewError> {
        FakeRew::start_generator(self);
        Ok(())
    }
    fn stop_generator(&mut self) -> Result<(), RewError> {
        FakeRew::stop_generator(self);
        Ok(())
    }
}
impl<S: IrSource> MeasurementEnvironment for FakeRew<S> {
    fn input_calibration_file(&mut self) -> Result<Option<String>, RewError> {
        Ok(FakeRew::input_calibration_file(self))
    }
}
impl<S: IrSource> Measurer for FakeRew<S> {
    fn run_position(
        &mut self,
        plan: &MeasurementPlan,
        pos: u32,
        on_progress: Option<ProgressCallback>,
        cancel: &CancelToken,
    ) -> Result<Vec<MeasurementResult>, RewError> {
        FakeRew::run_position(self, plan, pos, on_progress, cancel)
    }
}
impl<S: IrSource> IRProvider for FakeRew<S> {
    fn get_ir(&mut self, uuid: &str) -> Result<(Vec<f32>, u32), RewError> {
        FakeRew::get_ir(self, uuid)
    }
}
