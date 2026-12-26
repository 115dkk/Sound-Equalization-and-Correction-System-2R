//! Compute policy injection and cache identity, independent of host hardware.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use secs_compute::CancelToken;
use secs_engine::{AccelerationError, AccelerationSelection, RidgeBackend, ShiftedSystem};
use secs_types::compute::{
    ComputeBackend, ComputePreference, ComputeReason, ComputeReport, ComputeStatus,
};
use secs_types::ipc::{ErrorCode, IpcError, Notice};
use serde::{Deserialize, Serialize};

use crate::Service;

fn device_failed(report: &ComputeReport) -> bool {
    report.fallbacks > 0 && report.reason == Some(ComputeReason::DeviceFailure)
}

fn reason_param(reason: ComputeReason) -> String {
    serde_json::to_value(reason)
        .expect("compute reason serializes")
        .as_str()
        .expect("compute reason is a string")
        .to_owned()
}

/// What a run says when it recomputed inputs on the CPU: how many, and why.
/// `None` when the run used the device it was given throughout.
pub(crate) fn fallback_notice(report: &ComputeReport) -> Option<Notice> {
    (report.fallbacks > 0).then(|| Notice {
        code: "compute_fallback".into(),
        params: [("count".into(), report.fallbacks.to_string())]
            .into_iter()
            .chain(
                report
                    .reason
                    .map(|reason| ("reason".into(), reason_param(reason))),
            )
            .collect(),
    })
}

/// Shared with running jobs, never restored from the project's results.
#[derive(Debug, Clone, Default)]
pub(crate) struct GpuFailure(Arc<AtomicBool>);

impl GpuFailure {
    pub(crate) fn record_run(&self, report: &ComputeReport) {
        if device_failed(report) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    fn observe<T>(&self, result: Result<T, AccelerationError>) -> Result<T, AccelerationError> {
        if let Err(AccelerationError::Failed {
            reason: ComputeReason::DeviceFailure,
            ..
        }) = &result
        {
            self.0.store(true, Ordering::Relaxed);
        }
        result
    }

    fn apply(&self, selection: &mut AccelerationSelection) {
        if !self.0.load(Ordering::Relaxed) {
            return;
        }
        // The GPU stays unavailable under every preference, so the screen
        // keeps the GPU choice off after the user moves to CPU.
        selection.status.gpu_available = false;
        if selection.status.preference != ComputePreference::Cpu {
            selection.status.selected = ComputeBackend::Cpu;
            selection.status.reason = ComputeReason::DeviceFailure;
            selection.backend = None;
        }
    }
}

/// Records a device failure where the device reports it. A run's report exists
/// only once the CPU has redone the work, and a job cancelled before that would
/// hand the lost device to the next run (ADR 0008, audit #266 TD-344).
#[derive(Debug)]
struct WatchedBackend {
    device: Arc<dyn RidgeBackend>,
    failure: GpuFailure,
}

impl RidgeBackend for WatchedBackend {
    fn factor<'a>(
        &'a self,
        ata: &'a [f64],
        atb: &'a [f64],
        cancel: &CancelToken,
    ) -> Result<Box<dyn ShiftedSystem + 'a>, AccelerationError> {
        let system = self.failure.observe(self.device.factor(ata, atb, cancel))?;
        Ok(Box::new(WatchedSystem {
            system,
            failure: &self.failure,
        }))
    }

    fn minimum_dimension(&self) -> usize {
        self.device.minimum_dimension()
    }
}

struct WatchedSystem<'a> {
    system: Box<dyn ShiftedSystem + 'a>,
    failure: &'a GpuFailure,
}

impl ShiftedSystem for WatchedSystem<'_> {
    fn solve(&mut self, lambda: f64, cancel: &CancelToken) -> Result<Vec<f64>, AccelerationError> {
        self.failure.observe(self.system.solve(lambda, cancel))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ComputeIdentity {
    preference: ComputePreference,
    backend: ComputeBackend,
    device: Option<(u32, String)>,
    #[serde(skip)]
    device_failure: bool,
}

impl ComputeIdentity {
    pub(crate) fn matches_cached_run(
        &self,
        original: &Self,
        summary: &secs_types::ipc::MimoSummary,
        paths: Option<&secs_types::chain::MimoPaths>,
    ) -> bool {
        let report = &summary.compute;
        // Previously an explicit CPU selection overwrote IirReference with
        // UserCpu. A FIR run could also report UserCpu, so check the paths.
        let legacy_iir = report.reason == Some(ComputeReason::UserCpu)
            && report.backend == ComputeBackend::Cpu
            && summary.kind == "iir"
            && paths.is_some_and(|paths| paths.paths.iter().all(|path| !path.filter.is_fir()));
        legacy_iir || self.matches_run(original, report)
    }

    pub(crate) fn matches_run(&self, original: &Self, report: &ComputeReport) -> bool {
        // IIR uses the CPU reference regardless of the selected device.
        if report.reason == Some(ComputeReason::IirReference) {
            return true;
        }
        // Losing the GPU must not immediately invalidate the run that fell back.
        // Keep the original selection in the cache for the next app launch.
        self.preference == original.preference
            && ((self.backend == original.backend && self.device == original.device)
                || (self.device_failure
                    && self.backend == ComputeBackend::Cpu
                    && original.backend == ComputeBackend::Cuda
                    && device_failed(report)))
    }
}

// Caches written before acceleration always contain CPU calculations.
impl Default for ComputeIdentity {
    fn default() -> Self {
        Self {
            preference: ComputePreference::Cpu,
            backend: ComputeBackend::Cpu,
            device: None,
            device_failure: false,
        }
    }
}

impl From<&ComputeStatus> for ComputeIdentity {
    fn from(status: &ComputeStatus) -> Self {
        Self {
            preference: status.preference,
            backend: status.selected,
            device_failure: status.reason == ComputeReason::DeviceFailure,
            device: (status.selected == ComputeBackend::Cuda)
                .then(|| {
                    status
                        .device
                        .as_ref()
                        .map(|device| (device.id, device.name.clone()))
                })
                .flatten(),
        }
    }
}

pub(crate) fn cpu_selection(preference: ComputePreference) -> AccelerationSelection {
    AccelerationSelection {
        status: ComputeStatus {
            preference,
            reason: if preference == ComputePreference::Cpu {
                ComputeReason::UserCpu
            } else {
                ComputeReason::NoDevice
            },
            ..Default::default()
        },
        backend: None,
    }
}

impl Service {
    pub(crate) fn acceleration(&self) -> AccelerationSelection {
        let preference = self
            .deps
            .compute_override
            .unwrap_or_else(|| self.app_settings.compute());
        let mut selection = (self.deps.acceleration)(preference);
        self.gpu_failure.apply(&mut selection);
        selection
    }

    /// The selection for a MIMO run. Only FIR supports can use the GPU, so an
    /// unavailable GPU refuses the run only when `fir` is set: IIR supports
    /// are computed on the CPU whatever the preference says, and the screen
    /// hides the device selector for them.
    pub(crate) fn require_acceleration(
        &self,
        fir: bool,
    ) -> Result<AccelerationSelection, IpcError> {
        let mut selection = self.acceleration();
        if fir
            && selection.status.preference == ComputePreference::Gpu
            && (!selection.status.gpu_available || selection.backend.is_none())
        {
            return Err(IpcError::new(
                ErrorCode::ComputeUnavailable,
                "no supported GPU is available",
            )
            .with_param("reason", reason_param(selection.status.reason)));
        }
        selection.backend = selection.backend.map(|device| {
            Arc::new(WatchedBackend {
                device,
                failure: self.gpu_failure.clone(),
            }) as Arc<dyn RidgeBackend>
        });
        Ok(selection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_device_failure_with_fallback_disables_the_injected_backend() {
        let mut service = Service::new(crate::Deps {
            acceleration: Arc::new(|preference| AccelerationSelection {
                status: ComputeStatus {
                    preference,
                    selected: ComputeBackend::Cuda,
                    gpu_available: true,
                    reason: ComputeReason::Recommended,
                    ..Default::default()
                },
                backend: Some(Arc::new(secs_engine::CpuRidgeBackend)),
            }),
            ..Default::default()
        });
        for (fallbacks, reason) in [
            (1, Some(ComputeReason::InsufficientMemory)),
            (0, Some(ComputeReason::SmallProblem)),
            (0, Some(ComputeReason::IirReference)),
            (0, Some(ComputeReason::DeviceFailure)),
            (0, None),
        ] {
            service.gpu_failure.record_run(&ComputeReport {
                fallbacks,
                reason,
                ..Default::default()
            });
            assert!(service.acceleration().backend.is_some());
        }
        let report = ComputeReport {
            fallbacks: 1,
            reason: Some(ComputeReason::DeviceFailure),
            ..Default::default()
        };
        let original = ComputeIdentity::from(&service.acceleration().status);
        service.gpu_failure.record_run(&report);
        let selection = service.require_acceleration(true).unwrap();
        assert!(selection.backend.is_none());
        assert_eq!(selection.status.selected, ComputeBackend::Cpu);
        assert_eq!(selection.status.reason, ComputeReason::DeviceFailure);
        assert!(!selection.status.gpu_available);
        let current = ComputeIdentity::from(&selection.status);
        assert!(current.matches_run(&original, &report));
        assert!(!current.matches_run(&original, &ComputeReport::default()));

        service.deps.compute_override = Some(ComputePreference::Gpu);
        let error = service.require_acceleration(true).unwrap_err();
        assert_eq!(error.code, ErrorCode::ComputeUnavailable);
        assert_eq!(error.params["reason"], "device_failure");
        // IIR supports never use the GPU, so the same preference does not refuse them.
        assert!(
            service
                .require_acceleration(false)
                .unwrap()
                .backend
                .is_none()
        );
    }

    /// The status each preference gets once the GPU has failed, for the
    /// screen's mock (ADR 0052, audit #266 TD-282). The status before that is
    /// the device policy's answer (secs-gpu), not the service's.
    #[test]
    fn statuses_after_a_gpu_failure_are_recorded_for_every_preference() {
        let records: Vec<_> = [
            ComputePreference::Auto,
            ComputePreference::Cpu,
            ComputePreference::Gpu,
        ]
        .into_iter()
        .map(|preference| {
            let service = Service::new(crate::Deps {
                acceleration: Arc::new(|preference| {
                    let cpu = preference == ComputePreference::Cpu;
                    AccelerationSelection {
                        status: ComputeStatus {
                            preference,
                            selected: if cpu {
                                ComputeBackend::Cpu
                            } else {
                                ComputeBackend::Cuda
                            },
                            reason: match preference {
                                ComputePreference::Auto => ComputeReason::Recommended,
                                ComputePreference::Cpu => ComputeReason::UserCpu,
                                ComputePreference::Gpu => ComputeReason::UserGpu,
                            },
                            gpu_available: true,
                            ..Default::default()
                        },
                        backend: (!cpu).then(|| {
                            Arc::new(secs_engine::CpuRidgeBackend) as Arc<dyn secs_engine::RidgeBackend>
                        }),
                    }
                }),
                compute_override: Some(preference),
                ..Default::default()
            });
            service.gpu_failure.record_run(&ComputeReport {
                fallbacks: 1,
                reason: Some(ComputeReason::DeviceFailure),
                ..Default::default()
            });
            let status = service.acceleration().status;
            serde_json::json!({
                "params": { "preference": preference, "gpu_failed": true },
                "data": { "selected": status.selected, "reason": status.reason, "gpu_available": status.gpu_available },
            })
        })
        .collect();
        crate::recorded_answers::check("compute_status", &serde_json::json!(records));
    }

    #[test]
    fn a_watched_backend_keeps_the_size_below_which_auto_uses_the_cpu() {
        #[derive(Debug)]
        struct Large;
        impl RidgeBackend for Large {
            fn factor<'a>(
                &'a self,
                _: &'a [f64],
                _: &'a [f64],
                _: &CancelToken,
            ) -> Result<Box<dyn ShiftedSystem + 'a>, AccelerationError> {
                unreachable!()
            }
            fn minimum_dimension(&self) -> usize {
                1024
            }
        }
        let service = Service::new(crate::Deps {
            acceleration: Arc::new(|preference| AccelerationSelection {
                backend: Some(Arc::new(Large)),
                ..cpu_selection(preference)
            }),
            ..Default::default()
        });
        let backend = service.require_acceleration(true).unwrap().backend.unwrap();
        assert_eq!(backend.minimum_dimension(), 1024);
    }

    #[test]
    fn an_iir_result_does_not_depend_on_the_device_choice() {
        let original = ComputeIdentity {
            preference: ComputePreference::Auto,
            backend: ComputeBackend::Cuda,
            ..Default::default()
        };
        let current = ComputeIdentity::default();
        let mut report = ComputeReport::default();
        for reason in [
            None,
            Some(ComputeReason::UserGpu),
            Some(ComputeReason::IirReference),
        ] {
            report.reason = reason;
            assert_eq!(
                current.matches_run(&original, &report),
                reason == Some(ComputeReason::IirReference),
                "{reason:?}"
            );
        }
    }

    #[test]
    fn cache_identity_tracks_policy_and_device_but_not_availability_of_unused_devices() {
        let cpu = cpu_selection(ComputePreference::Cpu).status;
        assert_eq!(ComputeIdentity::from(&cpu), ComputeIdentity::default());
        let auto = cpu_selection(ComputePreference::Auto).status;
        assert_ne!(ComputeIdentity::from(&auto), ComputeIdentity::from(&cpu));
        let mut selected = auto.clone();
        selected.selected = ComputeBackend::Cuda;
        assert_ne!(
            ComputeIdentity::from(&auto),
            ComputeIdentity::from(&selected)
        );
        selected.device = Some(secs_types::compute::GpuDeviceInfo {
            id: 0,
            name: "GPU A".into(),
            compute_major: 7,
            compute_minor: 5,
            multiprocessors: 48,
            memory_bytes: 8 << 30,
            integrated: false,
            supported: true,
            recommended: true,
            reason: ComputeReason::Recommended,
        });
        let first_device = ComputeIdentity::from(&selected);
        selected.device.as_mut().unwrap().id = 1;
        assert_ne!(first_device, ComputeIdentity::from(&selected));
        selected.device.as_mut().unwrap().id = 0;
        selected.device.as_mut().unwrap().name = "GPU B".into();
        assert_ne!(first_device, ComputeIdentity::from(&selected));
        let mut cpu_with_gpu = cpu.clone();
        cpu_with_gpu.gpu_available = true;
        assert_eq!(
            ComputeIdentity::from(&cpu),
            ComputeIdentity::from(&cpu_with_gpu)
        );
    }
}
