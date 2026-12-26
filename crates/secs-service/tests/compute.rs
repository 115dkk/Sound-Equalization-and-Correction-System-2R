#![forbid(unsafe_code)]

mod support;

use secs_engine::{AccelerationSelection, CpuRidgeBackend, RidgeBackend};
use secs_service::{Deps, NoEvents, Service};
use secs_types::{compute::*, ipc::*};
use std::{collections::BTreeMap, fs, sync::Arc};

fn call(service: &Service, request: Request) -> Response {
    match service.call(request, Arc::new(NoEvents)) {
        Envelope::Ok(response) => *response,
        Envelope::Err(error) => panic!("{error:?}"),
    }
}

fn status(service: &Service) -> ComputeStatus {
    let Response::ComputeStatus(status) = call(service, Request::ComputeStatus) else {
        panic!()
    };
    status
}

/// The `compute_fallback` logs one job sent before it finished.
fn fallback_logs(events: &support::Events, id: JobId) -> Vec<BTreeMap<String, String>> {
    support::lock(&events.values)
        .iter()
        .take_while(|event| !matches!(event, JobEvent::Finished { job, .. } if *job == id))
        .filter_map(|event| match event {
            JobEvent::Log { job, code, params } if *job == id && code == "compute_fallback" => {
                Some(params.clone())
            }
            _ => None,
        })
        .collect()
}

fn fake_gpu(preference: ComputePreference) -> AccelerationSelection {
    let device = GpuDeviceInfo {
        id: 0,
        name: "Test discrete GPU".into(),
        compute_major: 7,
        compute_minor: 5,
        multiprocessors: 48,
        memory_bytes: 8 << 30,
        integrated: false,
        supported: true,
        recommended: true,
        reason: ComputeReason::Recommended,
    };
    let gpu = preference != ComputePreference::Cpu;
    AccelerationSelection {
        status: ComputeStatus {
            preference,
            selected: if gpu {
                ComputeBackend::Cuda
            } else {
                ComputeBackend::Cpu
            },
            reason: match preference {
                ComputePreference::Auto => ComputeReason::Recommended,
                ComputePreference::Cpu => ComputeReason::UserCpu,
                ComputePreference::Gpu => ComputeReason::UserGpu,
            },
            gpu_available: true,
            device: Some(device.clone()),
            devices: vec![device],
        },
        backend: gpu.then(|| Arc::new(CpuRidgeBackend) as Arc<dyn RidgeBackend>),
    }
}

/// A service whose GPU fails at the first system it factors.
fn service_with_failing_gpu() -> Service {
    Service::new(Deps {
        acceleration: Arc::new(|preference| {
            let mut selection = fake_gpu(preference);
            if selection.backend.is_some() {
                selection.backend = Some(Arc::new(support::FakeRidge {
                    fail: true,
                    cpu: CpuRidgeBackend,
                }));
            }
            selection
        }),
        ..Default::default()
    })
}

#[test]
fn supported_gpu_defaults_to_auto_and_explicit_cpu_survives_reload() {
    let root = std::env::temp_dir().join(format!("secs-compute-settings-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("settings.json");
    let deps = Deps {
        acceleration: Arc::new(fake_gpu),
        app_settings_path: Some(path.clone()),
        ..Deps::default()
    };
    let service = Service::new(deps.clone());
    assert_eq!(status(&service).preference, ComputePreference::Auto);
    assert_eq!(status(&service).selected, ComputeBackend::Cuda);
    call(
        &service,
        Request::AppSettingsSet(AppSettingsParams {
            settings: AppSettings {
                compute: ComputePreference::Cpu,
                ..Default::default()
            },
        }),
    );
    let saved = fs::read(&path).unwrap();
    let reopened = Service::new(deps.clone());
    assert_eq!(status(&reopened).selected, ComputeBackend::Cpu);
    assert_eq!(status(&reopened).reason, ComputeReason::UserCpu);
    let overridden = Service::new(Deps {
        compute_override: Some(ComputePreference::Gpu),
        ..deps
    });
    assert_eq!(status(&overridden).selected, ComputeBackend::Cuda);
    assert_eq!(status(&overridden).preference, ComputePreference::Gpu);
    let Response::AppSettingsGet(settings) = call(&overridden, Request::AppSettingsGet) else {
        panic!()
    };
    assert_eq!(settings.compute, ComputePreference::Cpu);
    assert_eq!(saved, fs::read(&path).unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unsupported_auto_is_normal_cpu_and_explicit_gpu_has_typed_error() {
    for reason in [
        ComputeReason::Integrated,
        ComputeReason::Legacy,
        ComputeReason::RuntimeUnavailable,
        ComputeReason::NoDevice,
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
            ..Deps::default()
        });
        assert_eq!(status(&service).selected, ComputeBackend::Cpu);
        assert_eq!(status(&service).reason, reason);
        call(
            &service,
            Request::AppSettingsSet(AppSettingsParams {
                settings: AppSettings {
                    compute: ComputePreference::Gpu,
                    ..Default::default()
                },
            }),
        );
        for request in [
            Request::Mimo(MimoParams::default()),
            Request::Calibrate(CalibrateParams {
                mimo: true,
                ..Default::default()
            }),
        ] {
            let Envelope::Err(error) = service.call(request, Arc::new(NoEvents)) else {
                panic!()
            };
            assert_eq!(error.code, ErrorCode::ComputeUnavailable);
            assert_eq!(
                error.params["reason"],
                serde_json::to_value(reason).unwrap().as_str().unwrap()
            );
        }
    }
}

#[test]
fn explicit_gpu_without_a_gpu_refuses_fir_supports_only() {
    let root = support::temp_root("gpu-iir");
    fs::create_dir_all(&root).unwrap();
    let (path, mut settings) = support::write_case(&root, "room_dba");
    settings.mimo_on = true;
    let service = Service::new(Deps {
        acceleration: Arc::new(|preference| AccelerationSelection {
            status: ComputeStatus {
                preference,
                reason: ComputeReason::NoDevice,
                ..Default::default()
            },
            backend: None,
        }),
        compute_override: Some(ComputePreference::Gpu),
        ..Deps::default()
    });
    support::open(&service, &path);
    let code = |fir| {
        let mut settings = settings.clone();
        settings.mimo_fir = fir;
        let request = Request::Mimo(MimoParams {
            settings: Some(settings),
        });
        let Envelope::Err(error) = service.call(request, Arc::new(NoEvents)) else {
            panic!()
        };
        error.code
    };
    assert_eq!(code(true), ErrorCode::ComputeUnavailable);
    // IIR supports run on the CPU, so the request gets past the device check
    // and stops at the next precondition: no calibration has run yet.
    assert_eq!(code(false), ErrorCode::EngineInput);
    settings.mimo_fir = false;
    settings.mimo_max_supports = 1;
    support::calibrate_and_run_mimo(&service, &settings);
    assert_eq!(
        support::read_results(&service).mimo.unwrap().compute.reason,
        Some(ComputeReason::IirReference)
    );
    drop(service);
    fs::remove_dir_all(root).unwrap();
}

/// A fallback is reported once its result is stored (audit #266 TD-330): the
/// run below falls back and is then refused at the commit, so nothing says it.
#[test]
fn a_fallen_back_mimo_run_refused_at_the_commit_reports_no_fallback() {
    let root = support::temp_root("gpu-failure-refused");
    fs::create_dir_all(&root).unwrap();
    let (path, mut settings) = support::write_case(&root, "room_dba");
    settings.mimo_on = true;
    settings.mimo_fir = true;
    settings.mimo_max_supports = 1;
    let service = service_with_failing_gpu();
    support::open(&service, &path);
    let calibration = Arc::new(support::Events::default());
    let id = support::start_calibration(&service, calibration.clone(), settings.clone());
    support::finished_result(calibration.wait(id, std::time::Duration::from_secs(120)));
    // Only the run below reaches the GPU.
    assert_eq!(status(&service).selected, ComputeBackend::Cuda);

    let events = Arc::new(support::PausedProgress::default());
    let Response::Mimo(started) = support::call_ok(
        &service,
        Request::Mimo(MimoParams {
            settings: Some(settings),
        }),
        events.clone(),
    ) else {
        panic!()
    };
    events.wait_until_paused();
    let other = root.join("other.secs");
    support::MeasurementStore::new(&other, support::Project::default())
        .save()
        .unwrap();
    support::open(&service, &other);
    events.release();
    let finished = events
        .events
        .wait(started.job, std::time::Duration::from_secs(120));
    assert!(
        matches!(finished, JobEvent::Finished { status: JobStatus::Failed, error: Some(ref error), .. } if error.code == ErrorCode::StaleInputs),
        "{finished:?}"
    );
    assert_eq!(status(&service).reason, ComputeReason::DeviceFailure);
    assert!(fallback_logs(&events.events, started.job).is_empty());
    drop(service);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn calibration_gpu_failure_survives_project_and_preference_changes() {
    let root = support::temp_root("gpu-failure");
    fs::create_dir_all(&root).unwrap();
    let (path, mut settings) = support::write_case(&root, "room_dba");
    settings.mimo_on = true;
    settings.mimo_fir = true;
    settings.mimo_max_supports = 1;
    let service = service_with_failing_gpu();
    support::open(&service, &path);
    let events = Arc::new(support::Events::default());
    let Response::Calibrate(started) = support::call_ok(
        &service,
        Request::Calibrate(CalibrateParams {
            settings: Some(settings),
            mimo: true,
            ..Default::default()
        }),
        events.clone(),
    ) else {
        panic!()
    };
    support::finished_result(events.wait(started.job, std::time::Duration::from_secs(120)));
    let result = support::read_results(&service).mimo.unwrap();
    assert!(result.compute.fallbacks > 0);
    assert_eq!(result.compute.reason, Some(ComputeReason::DeviceFailure));
    assert!(!result.stale);
    // The job itself says that it fell back (audit #266 TD-330), before it finishes.
    assert_eq!(
        fallback_logs(&events, started.job),
        [BTreeMap::from([
            ("count".into(), result.compute.fallbacks.to_string()),
            ("reason".into(), "device_failure".into()),
        ])]
    );
    let disabled = ComputeStatus {
        selected: ComputeBackend::Cpu,
        reason: ComputeReason::DeviceFailure,
        gpu_available: false,
        ..fake_gpu(ComputePreference::Auto).status
    };
    assert_eq!(status(&service), disabled);

    let Response::Mimo(next) = support::call_ok(
        &service,
        Request::Mimo(MimoParams::default()),
        events.clone(),
    ) else {
        panic!()
    };
    support::finished_result(events.wait(next.job, std::time::Duration::from_secs(120)));
    // This run used no GPU, so it has nothing to report.
    assert!(fallback_logs(&events, next.job).is_empty());
    let next = support::read_results(&service).mimo.unwrap();
    assert!(!next.stale);
    assert_eq!(next.compute.backend, ComputeBackend::Cpu);
    assert_eq!(next.compute.fallbacks, 0);

    let other = root.join("other.secs");
    support::MeasurementStore::new(&other, support::Project::default())
        .save()
        .unwrap();
    support::open(&service, &other);
    assert!(support::read_results(&service).mimo.is_none());
    assert_eq!(status(&service), disabled);
    let set_preference = |compute| {
        call(
            &service,
            Request::AppSettingsSet(AppSettingsParams {
                settings: AppSettings {
                    compute,
                    ..Default::default()
                },
            }),
        );
    };
    set_preference(ComputePreference::Cpu);
    let mut cpu = fake_gpu(ComputePreference::Cpu).status;
    assert_eq!(cpu.reason, ComputeReason::UserCpu);
    cpu.gpu_available = false;
    assert_eq!(status(&service), cpu);
    set_preference(ComputePreference::Gpu);
    assert_eq!(status(&service).reason, ComputeReason::DeviceFailure);
    let Envelope::Err(error) =
        service.call(Request::Mimo(MimoParams::default()), Arc::new(NoEvents))
    else {
        panic!()
    };
    assert_eq!(error.code, ErrorCode::ComputeUnavailable);
    assert_eq!(error.params["reason"], "device_failure");
    set_preference(ComputePreference::Auto);
    support::open(&service, &path);
    assert_eq!(status(&service), disabled);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_service_is_cpu_only_and_does_not_probe_the_host() {
    let service = Service::new(Deps::default());
    assert_eq!(status(&service), ComputeStatus::default());
}

/// A device that is lost at its second solve, while the user cancels the job.
#[derive(Debug)]
struct LostWhileCancelling {
    cpu: CpuRidgeBackend,
    solves: std::sync::atomic::AtomicUsize,
}

struct LostSystem<'a> {
    cpu: Box<dyn secs_engine::ShiftedSystem + 'a>,
    solves: &'a std::sync::atomic::AtomicUsize,
}

impl RidgeBackend for LostWhileCancelling {
    fn factor<'a>(
        &'a self,
        ata: &'a [f64],
        atb: &'a [f64],
        cancel: &secs_compute::CancelToken,
    ) -> Result<Box<dyn secs_engine::ShiftedSystem + 'a>, secs_engine::AccelerationError> {
        Ok(Box::new(LostSystem {
            cpu: self.cpu.factor(ata, atb, cancel)?,
            solves: &self.solves,
        }))
    }
}

impl secs_engine::ShiftedSystem for LostSystem<'_> {
    fn solve(
        &mut self,
        lambda: f64,
        cancel: &secs_compute::CancelToken,
    ) -> Result<Vec<f64>, secs_engine::AccelerationError> {
        if self
            .solves
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            == 0
        {
            return self.cpu.solve(lambda, cancel);
        }
        cancel.cancel();
        Err(secs_engine::AccelerationError::failed(
            ComputeReason::DeviceFailure,
            "injected device loss",
        ))
    }
}

#[test]
fn a_gpu_failure_is_remembered_when_the_cpu_retry_is_cancelled() {
    // audit #266 TD-344: the run's report exists only after the CPU has
    // redone the work, so a cancelled job used to leave the GPU selected.
    let root = support::temp_root("gpu-failure-cancelled");
    fs::create_dir_all(&root).unwrap();
    let (path, mut settings) = support::write_case(&root, "room_dba");
    settings.mimo_on = true;
    settings.mimo_fir = true;
    settings.mimo_max_supports = 1;
    let service = Service::new(Deps {
        acceleration: Arc::new(|preference| {
            let mut selection = fake_gpu(preference);
            if selection.backend.is_some() {
                selection.backend = Some(Arc::new(LostWhileCancelling {
                    cpu: CpuRidgeBackend,
                    solves: Default::default(),
                }));
            }
            selection
        }),
        ..Default::default()
    });
    support::open(&service, &path);
    let events = Arc::new(support::Events::default());
    let Response::Calibrate(started) = support::call_ok(
        &service,
        Request::Calibrate(CalibrateParams {
            settings: Some(settings),
            mimo: true,
            ..Default::default()
        }),
        events.clone(),
    ) else {
        panic!()
    };
    let finished = events.wait(started.job, std::time::Duration::from_secs(120));
    assert!(matches!(
        finished,
        JobEvent::Finished {
            status: JobStatus::Cancelled,
            ..
        }
    ));
    assert!(support::read_results(&service).mimo.is_none());
    let status = status(&service);
    assert!(!status.gpu_available);
    assert_eq!(status.reason, ComputeReason::DeviceFailure);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cpu_iir_stays_current_after_switching_preference() {
    let root = support::temp_root("cpu-iir-switch-pref");
    fs::create_dir_all(&root).unwrap();
    let (path, mut settings) = support::write_case(&root, "room_dba");
    settings.mimo_on = true;
    settings.mimo_fir = false;
    settings.mimo_max_supports = 1;
    let service = Service::new(Deps {
        acceleration: Arc::new(fake_gpu),
        ..Default::default()
    });
    support::open(&service, &path);
    let set_pref = |compute| {
        call(
            &service,
            Request::AppSettingsSet(AppSettingsParams {
                settings: AppSettings {
                    compute,
                    ..Default::default()
                },
            }),
        );
    };
    set_pref(ComputePreference::Cpu);
    let events = Arc::new(support::Events::default());
    let Response::Calibrate(started) = support::call_ok(
        &service,
        Request::Calibrate(CalibrateParams {
            settings: Some(settings),
            mimo: true,
            ..Default::default()
        }),
        events.clone(),
    ) else {
        panic!()
    };
    let finished = events.wait(started.job, std::time::Duration::from_secs(120));
    assert!(matches!(
        finished,
        JobEvent::Finished {
            status: JobStatus::Succeeded,
            ..
        }
    ));
    let initial = support::read_results(&service);
    let initial_mimo = initial.mimo.expect("initial IIR MIMO result");
    assert!(!initial_mimo.stale);
    assert_eq!(
        initial_mimo.compute.reason,
        Some(ComputeReason::IirReference)
    );
    for preference in [ComputePreference::Auto, ComputePreference::Gpu] {
        set_pref(preference);
        let after = support::read_results(&service);
        let mimo = after.mimo.expect("IIR MIMO result after preference switch");
        assert!(
            !mimo.stale,
            "IIR MIMO became stale after switching from Cpu to {preference:?}"
        );
        assert_eq!(
            after.mimo_export, initial.mimo_export,
            "IIR MIMO export decision changed after switching from Cpu to {preference:?}"
        );
    }
    fs::remove_dir_all(root).unwrap();
}
