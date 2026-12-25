//! Public API runner, event sink, and production dependencies.

use crate::args::ComputeChoice;
use crate::commands::print_json;
use secs_api::{Engine, Error, call_and_wait};
use secs_service::{Deps, EventSink, LocalTime};
use secs_types::ipc::*;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const JOB_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug)]
pub(crate) struct PrintEvents {
    quiet: bool,
}
impl PrintEvents {
    pub(crate) fn new(quiet: bool) -> Self {
        Self { quiet }
    }
}
impl EventSink for PrintEvents {
    fn send(&self, event: JobEvent) {
        if !self.quiet {
            print_json(&serde_json::json!({"event": event}));
        }
    }
}

pub(crate) struct Runner {
    pub(crate) engine: Engine,
    pub(crate) ok: bool,
}
impl Runner {
    pub(crate) fn call(&mut self, request: Request) -> Option<Response> {
        if !self.ok {
            return None;
        }
        let completed = match call_and_wait(&self.engine, request, JOB_TIMEOUT) {
            Ok(completed) => completed,
            Err(error) => {
                self.fail(error);
                return None;
            }
        };
        let response = completed.response;
        if let Some(event) = completed.finished {
            if matches!(response, Response::ProjectSave(_)) {
                if !self.finish_side_mdat(event) {
                    return None;
                }
            } else {
                return self.finish_job(event).then_some(response);
            }
        }
        print_json(&serde_json::json!({"reply": Envelope::Ok(Box::new(response.clone()))}));
        Some(response)
    }

    pub(crate) fn fail(&mut self, error: Error) {
        self.ok = false;
        match error {
            Error::Api(error) => {
                print_json(&serde_json::json!({"reply": {"ok": false, "error": error.raw}}));
            }
            error => {
                print_json(&serde_json::json!({"reply": {
                    "ok": false,
                    "error": secs_api::WireError::from(&error),
                }}));
            }
        }
    }

    fn finish_side_mdat(&mut self, event: JobEvent) -> bool {
        let JobEvent::Finished {
            status,
            result,
            error,
            ..
        } = event
        else {
            unreachable!("event subscription waits for a finished event")
        };
        if status == JobStatus::Succeeded {
            // The notes say what the save left undone, such as a kept foreign mdat (F25);
            // with --quiet no event line carries them.
            if let Some(JobResult::Export(export)) = result.as_deref()
                && !export.notes.is_empty()
            {
                print_json(&serde_json::json!({"reply": {
                    "ok": true,
                    "data": result,
                }}));
            }
            return true;
        }
        self.ok = false;
        print_json(&serde_json::json!({"reply": {
            "ok": false,
            "error": error.unwrap_or_else(|| IpcError::new(
                ErrorCode::Internal,
                format!("side mdat job ended with {status:?}"),
            )),
        }}));
        false
    }

    fn finish_job(&mut self, event: JobEvent) -> bool {
        let JobEvent::Finished {
            status,
            result,
            error,
            ..
        } = event
        else {
            unreachable!("public API waits for a finished event")
        };
        if status == JobStatus::Succeeded {
            // The job succeeded in restoring the old design; the requested one is not active.
            let rolled_back = match result.as_deref() {
                Some(JobResult::Apply(ApplyResult {
                    outcome: ApplyOutcome::RolledBack { error },
                    ..
                })) => Some(error),
                _ => None,
            };
            if let Some(error) = rolled_back {
                self.ok = false;
                print_json(&serde_json::json!({"reply": {
                    "ok": false,
                    "error": error,
                    "data": result,
                }}));
                return false;
            }
            print_json(&serde_json::json!({"reply": {
                "ok": true,
                "data": result,
            }}));
            true
        } else {
            self.ok = false;
            print_json(&serde_json::json!({"reply": {
                "ok": false,
                "error": error.unwrap_or_else(|| IpcError::new(
                    ErrorCode::Internal,
                    format!("job ended with {status:?}"),
                )),
            }}));
            false
        }
    }

    pub(crate) fn open(&mut self, path: &Path) {
        self.call(Request::ProjectOpen(ProjectPathParams {
            path: path.to_string_lossy().into_owned(),
        }));
    }

    pub(crate) fn save(&mut self) {
        self.call(Request::ProjectSave(ProjectSaveParams::default()));
    }

    pub(crate) fn configure_mock(&mut self) {
        self.call(Request::MeasureConfigure(MeasureConfigureParams {
            method: "mock".into(),
            ..Default::default()
        }));
    }

    pub(crate) fn calibrate(
        &mut self,
        settings: Option<secs_types::calibration::CalibrationSettings>,
        mimo: bool,
    ) {
        self.call(Request::Calibrate(CalibrateParams {
            settings,
            mimo,
            ..Default::default()
        }));
    }

    pub(crate) fn export(
        &mut self,
        kind: ExportKind,
        folder: &Path,
        mdat_scope: Option<MdatScope>,
        design_name: Option<String>,
        camilla_devices: Option<CamillaDevices>,
        extra_rates: Vec<u32>,
    ) {
        self.call(Request::Export(ExportParams {
            kind,
            folder: absolute_folder(folder),
            mdat_scope,
            design_name,
            camilla_devices,
            extra_rates,
        }));
    }
}

/// The service refuses relative export folders (audit #186 TD-211), so the CLI resolves a
/// relative `--out` against its own working folder, which is what a shell user means by it.
/// A path `std::path::absolute` cannot resolve goes as given and the service names the field.
fn absolute_folder(folder: &Path) -> String {
    std::path::absolute(folder)
        .unwrap_or_else(|_| folder.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn deps(deterministic: bool, compute: Option<ComputeChoice>) -> Deps {
    let mut deps = secs_sys::embed::native_deps(secs_sys::embed::NativeEmbedding {
        app_version: env!("CARGO_PKG_VERSION").into(),
        app_data_path: secs_sys::embed::app_data_folder().unwrap_or_else(|| {
            std::env::current_dir()
                .unwrap_or_else(|_| std::env::temp_dir())
                .join(".secs2r")
        }),
        shell: None,
    });
    deps.acceleration = Arc::new(secs_gpu::select);
    deps.compute_override = compute.map(Into::into);
    if deterministic {
        let mut next = 1_u128;
        deps.uuid = Arc::new(Mutex::new(Box::new(move || {
            let value = next;
            next = next.wrapping_add(1);
            Ok(value)
        })));
        deterministic_clock(&mut deps);
    }
    deps
}

pub(crate) fn deterministic_clock(deps: &mut Deps) {
    set_clock(
        deps,
        Arc::new(|| LocalTime {
            year: 2024,
            month: 1,
            day: 2,
            hour: 3,
            minute: 4,
            second: 5,
        }),
        Arc::new(|| 0),
        // 2024-01-02 03:04:05 UTC, the same instant as the fixed clock above.
        Arc::new(|| 1_704_164_645_000),
    );
}

pub(crate) fn set_clock(
    deps: &mut Deps,
    clock: Arc<dyn Fn() -> LocalTime + Send + Sync>,
    clock_offset_seconds: Arc<dyn Fn() -> i32 + Send + Sync>,
    unix_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
) {
    deps.clock = clock;
    deps.clock_offset_seconds = clock_offset_seconds;
    deps.unix_ms = unix_ms;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applied_generations_do_not_depend_on_the_working_folder() {
        let folder = deps(true, None).app_data_path;
        assert!(folder.is_absolute(), "{}", folder.display());
        assert!(
            !folder.starts_with(std::env::current_dir().unwrap()),
            "{}",
            folder.display()
        );
        let app: serde_json::Value =
            serde_json::from_str(include_str!("../../secs2r/tauri.conf.json")).unwrap();
        assert!(folder.ends_with(app["identifier"].as_str().unwrap()));
    }
}
