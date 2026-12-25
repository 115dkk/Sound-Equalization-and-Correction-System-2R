use super::*;
use crate::{Deps, lock};
use secs_project::{MeasurementPlan, MeasurementResult};
use std::sync::{Arc as SyncArc, Mutex};

/// The service's one link to REW: it builds clients on the configured
/// transport and keeps what REW said about the Pro license.
#[derive(Clone)]
pub(crate) struct RewLink {
    transport: SyncArc<dyn Fn() -> Box<dyn secs_rew::Transport> + Send + Sync>,
    license: SyncArc<Mutex<Option<bool>>>,
}

impl std::fmt::Debug for RewLink {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RewLink")
            .field("transport", &"factory")
            .field("license", &self.license())
            .finish()
    }
}

impl RewLink {
    pub(crate) fn new(deps: &Deps) -> Self {
        Self {
            transport: deps.rew_transport.clone(),
            license: SyncArc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn client(&self) -> secs_rew::RewClient<Box<dyn secs_rew::Transport>> {
        secs_rew::RewClient::new((self.transport)())
    }

    /// Records what an error says about the license (ProRequired → not Pro).
    pub(crate) fn observe(&self, error: &secs_rew::RewError) {
        if matches!(error, secs_rew::RewError::ProRequired { .. }) {
            *lock(&self.license) = Some(false);
        }
    }

    pub(crate) fn license(&self) -> Option<bool> {
        *lock(&self.license)
    }

    pub(crate) fn confirm_license(&self) {
        *lock(&self.license) = Some(true);
    }

    pub(crate) fn forget_license(&self) {
        *lock(&self.license) = None;
    }
}

/// Accepts `RewClient<T>` in production and `FakeRew<S>` in device-free tests.
pub struct RewMeasurer<R> {
    pub client: R,
    unix_ms: SyncArc<dyn Fn() -> i64 + Send + Sync>,
    link: Option<RewLink>,
    notices: Vec<secs_types::ipc::Notice>,
}
impl<R: std::fmt::Debug> std::fmt::Debug for RewMeasurer<R> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RewMeasurer")
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}
impl<R> RewMeasurer<R> {
    pub fn new(client: R, unix_ms: SyncArc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            client,
            unix_ms,
            link: None,
            notices: Vec::new(),
        }
    }

    pub(crate) fn linked(
        client: R,
        unix_ms: SyncArc<dyn Fn() -> i64 + Send + Sync>,
        link: RewLink,
    ) -> Self {
        Self {
            client,
            unix_ms,
            link: Some(link),
            notices: Vec::new(),
        }
    }

    fn observe<T>(&self, result: Result<T, MeasureError>) -> Result<T, MeasureError> {
        if let Err(MeasureError::Rew(error)) = &result
            && let Some(link) = &self.link
        {
            link.observe(error);
        }
        result
    }

    fn measurement_result(
        &mut self,
        plan: &MeasurementPlan,
        result: secs_rew::MeasurementResult,
        calibration: Option<&secs_mdat::CalFile>,
        output_device: &str,
        input_device: &str,
    ) -> MeasurementResult {
        let output_channel = format!("out {}", plan.output_for(&result.role));
        let source_info = self.source_info(
            calibration,
            output_device,
            input_device,
            &output_channel,
            &result.role,
            result.pos,
        );
        MeasurementResult {
            role: result.role,
            pos: i64::from(result.pos),
            ir: result.ir,
            sample_rate: result.sample_rate,
            t0_s: result.t0_s,
            spl_db: result.spl_db,
            spl_offset_db: result.spl_offset_db,
            snr_db: result.snr_db,
            uuid: result.uuid,
            source: None,
            source_info,
        }
    }

    fn source_info(
        &mut self,
        calibration: Option<&secs_mdat::CalFile>,
        output_device: &str,
        input_device: &str,
        output_channel: &str,
        role: &str,
        position: u32,
    ) -> Option<secs_mdat::SourceInfo> {
        match secs_mdat::from_rew_measurement(
            calibration,
            output_device,
            input_device,
            output_channel,
            (self.unix_ms)(),
        ) {
            Ok(Some(info)) => Some(info),
            Ok(None) => {
                self.notices.push(secs_types::ipc::Notice {
                    code: "measurement_source_missing".into(),
                    params: [
                        ("role".into(), role.to_owned()),
                        ("position".into(), position.to_string()),
                        (
                            "detail".into(),
                            "measurement source has no device or calibration data".into(),
                        ),
                    ]
                    .into(),
                });
                None
            }
            Err(error) => {
                self.notices.push(secs_types::ipc::Notice {
                    code: "measurement_source_missing".into(),
                    params: [
                        ("role".into(), role.to_owned()),
                        ("position".into(), position.to_string()),
                        ("detail".into(), error.to_string()),
                    ]
                    .into(),
                });
                None
            }
        }
    }
}

impl<R: secs_rew::MeasurementEnvironment> RewMeasurer<R> {
    fn input_calibration(&mut self) -> Option<secs_mdat::CalFile> {
        let path = self
            .client
            .input_calibration_file()
            .ok()
            .flatten()
            .filter(|path| !path.is_empty())?;
        let text = match read_calibration(&path) {
            Ok(text) => Some(text),
            Err((code, detail)) => {
                self.notices.push(secs_types::ipc::Notice {
                    code: code.into(),
                    params: [("path".into(), path.clone()), ("detail".into(), detail)].into(),
                });
                None
            }
        };
        Some(secs_mdat::CalFile { path, text })
    }
}

impl<R: secs_rew::DeviceLister> RewMeasurer<R> {
    fn measurement_devices(&mut self, plan: &MeasurementPlan) -> (String, String) {
        let current_audio = self.client.current_audio();
        let output_devices = self.client.output_devices();
        let input_devices = self.client.input_devices();
        let fallback = |stored: &str, devices: &[secs_rew::DeviceInfo]| {
            if devices
                .iter()
                .any(|device| device.id == stored || device.name == stored)
            {
                stored.to_owned()
            } else {
                String::new()
            }
        };
        let output_device = current_audio
            .output_device
            .unwrap_or_else(|| fallback(&plan.output_device, &output_devices));
        let input_device = current_audio
            .input_device
            .unwrap_or_else(|| fallback(&plan.input_device, &input_devices));
        (output_device, input_device)
    }
}

fn rew_progress(progress: Option<&JobContext>) -> Option<secs_rew::ProgressCallback> {
    progress.cloned().map(|context| {
        SyncArc::new(move |progress: secs_rew::Progress| {
            report(
                &context,
                Progress {
                    role: progress.role,
                    pos: i64::from(progress.pos),
                    phase: progress.phase,
                    percent: progress.percent,
                },
            );
        }) as secs_rew::ProgressCallback
    })
}

fn read_calibration(path: &str) -> Result<Vec<u8>, (&'static str, String)> {
    let limit = crate::fs::CALIBRATION_FILE_LIMIT;
    secs_project::read_bounded(path.as_ref(), limit, "calibration").map_err(|error| match error {
        secs_project::ProjectError::Io(error) => {
            ("measurement_calibration_unreadable", error.to_string())
        }
        _ => (
            "measurement_calibration_too_large",
            "calibration file exceeds 4 MiB".into(),
        ),
    })
}

struct RecordedRole {
    result: Result<Option<secs_rew::MeasurementResult>, MeasureError>,
    subscribe_error: Option<String>,
    cancel_error: Option<String>,
}

trait RoleRecorder {
    fn configure_position(
        &mut self,
        plan: &secs_rew::MeasurementPlan,
    ) -> Result<(), secs_rew::RewError>;

    fn record_role(
        &mut self,
        plan: &secs_rew::MeasurementPlan,
        role: &str,
        pos: u32,
        progress: Option<secs_rew::ProgressCallback>,
        current_role: SyncArc<Mutex<Option<String>>>,
        cancel: &secs_rew::CancelToken,
    ) -> RecordedRole;
}

impl RoleRecorder for secs_rew::RewClient<Box<dyn secs_rew::Transport>> {
    fn configure_position(
        &mut self,
        plan: &secs_rew::MeasurementPlan,
    ) -> Result<(), secs_rew::RewError> {
        self.configure(plan)
    }

    fn record_role(
        &mut self,
        plan: &secs_rew::MeasurementPlan,
        role: &str,
        pos: u32,
        progress: Option<secs_rew::ProgressCallback>,
        current_role: SyncArc<Mutex<Option<String>>>,
        cancel: &secs_rew::CancelToken,
    ) -> RecordedRole {
        let secs_rew::RoleOutcome {
            result,
            subscribe_error,
            cancel_error,
        } = secs_rew::RewClient::record_role(
            self,
            plan,
            role,
            pos,
            progress,
            &current_role,
            cancel,
        );
        RecordedRole {
            result: result.map_err(|source| match subscribe_error.clone() {
                Some(subscribe_error) => MeasureError::RewAfterSubscribeFailure {
                    source,
                    subscribe_error,
                },
                None => MeasureError::Rew(source),
            }),
            subscribe_error,
            cancel_error,
        }
    }
}

impl<S: secs_rew::IrSource> RoleRecorder for secs_rew::FakeRew<S> {
    fn configure_position(
        &mut self,
        _plan: &secs_rew::MeasurementPlan,
    ) -> Result<(), secs_rew::RewError> {
        Ok(())
    }

    fn record_role(
        &mut self,
        plan: &secs_rew::MeasurementPlan,
        role: &str,
        pos: u32,
        progress: Option<secs_rew::ProgressCallback>,
        current_role: SyncArc<Mutex<Option<String>>>,
        cancel: &secs_rew::CancelToken,
    ) -> RecordedRole {
        let mut single = plan.clone();
        single.roles = vec![role.to_owned()];
        *lock(&current_role) = Some(role.to_owned());
        let result = self.run_position(&single, pos, progress, cancel);
        *lock(&current_role) = None;
        RecordedRole {
            result: result
                .map(|results| results.into_iter().next())
                .map_err(MeasureError::Rew),
            subscribe_error: None,
            cancel_error: None,
        }
    }
}

impl<R> Measurer for RewMeasurer<R>
where
    R: secs_rew::RewStatus
        + secs_rew::DeviceLister
        + secs_rew::LevelMonitor
        + secs_rew::MeasurementEnvironment
        + secs_rew::Measurer
        + RoleRecorder
        + Send,
{
    fn commit_boundary(&self) -> CommitBoundary {
        CommitBoundary::Role
    }

    fn devices(&mut self) -> Result<Vec<Device>, MeasureError> {
        let mut out = self
            .client
            .output_devices()
            .into_iter()
            .map(|d| Device {
                id: d.id,
                name: d.name,
                input_channels: 0,
                output_channels: d.channels,
            })
            .collect::<Vec<_>>();
        out.extend(self.client.input_devices().into_iter().map(|d| Device {
            id: d.id,
            name: d.name,
            input_channels: d.channels,
            output_channels: 0,
        }));
        Ok(out)
    }
    fn status(&mut self) -> Result<Status, MeasureError> {
        Ok(Status {
            available: self.client.is_running(),
            version: self.client.version(),
            pro: None,
        })
    }
    fn take_notices(&mut self) -> Vec<secs_types::ipc::Notice> {
        std::mem::take(&mut self.notices)
    }
    fn measure_recording(
        &mut self,
        plan: &MeasurementPlan,
        pos: i64,
        progress: Option<&JobContext>,
        cancel: &CancelToken,
        record: &mut dyn FnMut(MeasurementResult) -> Result<(), MeasureError>,
    ) -> Result<(), MeasureError> {
        let measured = (|| {
            let (output_device, input_device) = self.measurement_devices(plan);
            let progress = rew_progress(progress);
            let rew_plan = to_rew_plan(plan)?;
            let position = positive(pos, "position")?;
            self.client.configure_position(&rew_plan)?;
            let mut calibration_loaded = false;
            let mut calibration = None;
            let current_role = SyncArc::new(Mutex::new(None));
            for role in &plan.roles {
                let recorded = self.client.record_role(
                    &rew_plan,
                    role,
                    position,
                    progress.clone(),
                    current_role.clone(),
                    &cancel.rew,
                );
                // Said before a failed role returns, and also when the job ends
                // as cancelled: the sweep may still be playing.
                if let Some(detail) = recorded.cancel_error {
                    self.notices.push(secs_types::ipc::Notice {
                        code: "measurement_cancel_failed".into(),
                        params: [("role".into(), role.clone()), ("detail".into(), detail)].into(),
                    });
                }
                let result = recorded.result?;
                if let Some(detail) = recorded.subscribe_error {
                    self.notices.push(secs_types::ipc::Notice {
                        code: "measurement_subscribe_failed".into(),
                        params: [("role".into(), role.clone()), ("detail".into(), detail)].into(),
                    });
                }
                let Some(result) = result else {
                    break;
                };
                if !calibration_loaded {
                    calibration = self.input_calibration();
                    calibration_loaded = true;
                }
                record(self.measurement_result(
                    plan,
                    result,
                    calibration.as_ref(),
                    &output_device,
                    &input_device,
                ))?;
            }
            Ok(())
        })();
        self.observe(measured)
    }
    fn measure_position(
        &mut self,
        plan: &MeasurementPlan,
        pos: i64,
        progress: Option<&JobContext>,
        cancel: &CancelToken,
    ) -> Result<Vec<MeasurementResult>, MeasureError> {
        let result = (|| {
            let (output_device, input_device) = self.measurement_devices(plan);
            let progress = rew_progress(progress);
            // This result-only path ignores progress subscription failures and
            // a Cancel that REW did not take.
            let results = self.client.run_position(
                &to_rew_plan(plan)?,
                positive(pos, "position")?,
                progress,
                &cancel.rew,
            )?;
            let cal = self.input_calibration();
            Ok(results
                .into_iter()
                .map(|result| {
                    self.measurement_result(
                        plan,
                        result,
                        cal.as_ref(),
                        &output_device,
                        &input_device,
                    )
                })
                .collect())
        })();
        self.observe(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rew_commits_each_role_as_it_arrives() {
        let measurer = RewMeasurer::new(
            secs_rew::FakeRew::new(super::super::sample::SampleSource),
            SyncArc::new(|| 0),
        );
        assert_eq!(measurer.commit_boundary(), CommitBoundary::Role);
    }

    #[test]
    fn link_observes_only_pro_required() {
        let link = RewLink::new(&Deps::default());
        link.observe(&secs_rew::RewError::Connection {
            path: "/version".into(),
            message: "offline".into(),
        });
        assert_eq!(link.license(), None);

        link.observe(&secs_rew::RewError::ProRequired {
            status: 403,
            path: "/measure/command".into(),
        });
        assert_eq!(link.license(), Some(false));

        link.observe(&secs_rew::RewError::Schema {
            path: "/version".into(),
            message: "bad response".into(),
        });
        assert_eq!(link.license(), Some(false));
    }
}
