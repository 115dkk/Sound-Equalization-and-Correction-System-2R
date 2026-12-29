use std::path::Path;
use std::sync::Arc;

use secs_types::ipc::{Envelope, ErrorCode, IpcError, Request, Response};

use crate::{EventSink, Service, lock};

// Dispatch is synchronous. Carry the precondition through every session
// acquisition, including handlers which drop the lock for file I/O. Workers
// already have a ProjectTicket taken under this check. Nested calls restore
// the caller's condition on return or unwind.
thread_local! {
    static EXPECTED: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

struct Condition(Option<u64>);

impl Drop for Condition {
    fn drop(&mut self) {
        EXPECTED.set(self.0);
    }
}

pub(crate) fn check_generation(current: Option<u64>) -> Result<(), crate::ServiceError> {
    if EXPECTED
        .get()
        .is_some_and(|expected| current != Some(expected))
    {
        return Err(crate::ServiceError::ProjectNotOpen);
    }
    Ok(())
}

fn stale() -> IpcError {
    IpcError::new(
        ErrorCode::StaleInputs,
        "the open project changed before this write",
    )
}

pub(crate) fn dispatch(
    service: &Service,
    request: Request,
    events: Arc<dyn EventSink>,
) -> Envelope {
    let (expected, request) = match request {
        Request::ForProject(generation, inner) => (Some(generation), *inner),
        plain => (None, plain),
    };
    let replacing = matches!(request, Request::ProjectOpen(_) | Request::ProjectNew(_));
    let _condition = Condition(EXPECTED.replace(if replacing { None } else { expected }));
    // Replacements may start with no project and return a new identity. Check
    // the predecessor while holding the very lock used to install its successor.
    let replace = || {
        let session = lock(&service.session);
        if let Some(expected) = expected {
            let current = session
                .info()
                .ok()
                .and_then(|info| info.generation)
                .unwrap_or(0);
            if current != expected {
                return Err(stale());
            }
        }
        lock(&service.scanned_file).take();
        Ok(session)
    };
    let response = match request {
        Request::ForProject(..) => Err(IpcError::new(
            ErrorCode::InvalidRequest,
            "nested project condition",
        )),
        Request::Bootstrap => Ok(Response::Bootstrap(service.bootstrap())),
        Request::ComputeStatus => Ok(Response::ComputeStatus(service.acceleration().status)),
        Request::ProjectNew(params) => replace().and_then(|mut session| {
            session
                .create(
                    params.path.into(),
                    &params.preset,
                    params.sub_count,
                    params.sample,
                    params.tutorial,
                    &service.deps.app_data_path,
                )
                .map(Response::ProjectNew)
                .map_err(IpcError::from)
        }),
        Request::ProjectOpen(params) => replace().and_then(|mut session| {
            session
                .open(params.path.into())
                .map(Response::ProjectOpen)
                .map_err(IpcError::from)
        }),
        Request::ProjectSave(params) => service
            .project_save(params, events)
            .map(Response::ProjectSave),
        Request::ProjectInfo => lock(&service.session)
            .info()
            .map(Response::ProjectInfo)
            .map_err(IpcError::from),
        Request::SampleLoad(params) => service
            .start_sample_load(params, events)
            .map(Response::SampleLoad),
        Request::JobCancel(params) => service.jobs.cancel(params.job).map(Response::JobCancel),
        Request::Jobs => Ok(Response::Jobs(service.jobs.snapshots())),
        Request::Calibrate(params) => service
            .start_calibration(params, events)
            .map(Response::Calibrate),
        Request::RecommendXo(params) => service
            .start_xo(params.unwrap_or_default().background, events)
            .map(Response::RecommendXo),
        Request::Mimo(params) => service.start_mimo(params, events).map(Response::Mimo),
        Request::Results => service.results().map(Response::Results),
        Request::Export(params) => service
            .plan_export(params, crate::export_plan::ExportPurpose::Export)
            .and_then(|plan| {
                service.start_export(plan, events, |result| {
                    Ok(secs_types::ipc::JobResult::Export(result.into_ipc()))
                })
            })
            .map(Response::Export),
        Request::MeasureMethods => Ok(Response::MeasureMethods(service.measure_methods())),
        Request::MeasureConfigure(params) => service
            .measure_configure(params)
            .map(Response::MeasureConfigure),
        Request::MeasureConfigGet => service.measure_config_get().map(Response::MeasureConfigGet),
        Request::MeasurementRecords => service
            .measurement_records()
            .map(Response::MeasurementRecords),
        Request::MicCalibrationGet => service
            .mic_calibration_get()
            .map(Response::MicCalibrationGet),
        Request::MicCalibrationSet(params) => service
            .mic_calibration_set(params)
            .map(Response::MicCalibrationSet),
        Request::MicCalibrationClear => service
            .mic_calibration_clear()
            .map(Response::MicCalibrationClear),
        Request::MicCalibrationAttach => service
            .mic_calibration_attach()
            .map(Response::MicCalibrationAttach),
        Request::LevelsGet => service.levels_get().map(Response::LevelsGet),
        Request::LevelsFillDefaults => service
            .levels_fill_defaults()
            .map(Response::LevelsFillDefaults),
        Request::LevelStop => service.level_stop().map(Response::LevelStop),
        Request::MeasurePosition(params) => service
            .start_measure(params, events)
            .map(Response::MeasurePosition),
        Request::PositionClear(params) => {
            service.position_clear(params).map(Response::PositionClear)
        }
        Request::Undo(params) => service.undo(params).map(Response::Undo),
        Request::RewLaunch => service.rew_launch().map(Response::RewLaunch),
        Request::MdatScan(params) => service.mdat_scan(params).map(Response::MdatScan),
        Request::MdatImport(params) => service.start_mdat(params, events).map(Response::MdatImport),
        Request::ConfigGet => service.config_get().map(Response::ConfigGet),
        Request::ConfigApplyPreset(params) => service
            .config_apply_preset(params)
            .map(Response::ConfigApplyPreset),
        Request::ConfigSetSubCount(params) => service
            .config_set_sub_count(params)
            .map(Response::ConfigSetSubCount),
        Request::ConfigSetSpeaker(params) => service
            .config_set_speaker(params)
            .map(Response::ConfigSetSpeaker),
        Request::ConfigAddSpeaker => service.config_add_speaker().map(Response::ConfigAddSpeaker),
        Request::ConfigRemoveSpeaker(params) => service
            .config_remove_speaker(params)
            .map(Response::ConfigRemoveSpeaker),
        Request::ConfigRenumber => service.config_renumber().map(Response::ConfigRenumber),
        Request::ConfigValidate => service.config_validate().map(Response::ConfigValidate),
        Request::PatchSheetCsv(params) => {
            service.patch_sheet_csv(params).map(Response::PatchSheetCsv)
        }
        Request::DspGet => service.dsp_get().map(Response::DspGet),
        Request::DspSet(params) => service.dsp_set(params).map(Response::DspSet),
        Request::LayoutGet => service.layout_get().map(Response::LayoutGet),
        Request::LayoutSet(params) => service.layout_set(params).map(Response::LayoutSet),
        Request::PositionEstimate => service.position_estimate().map(Response::PositionEstimate),
        Request::TargetGet => service.target_get().map(Response::TargetGet),
        Request::TargetSetPoints(params) => service
            .target_set_points(params)
            .map(Response::TargetSetPoints),
        Request::TargetApplyPreset(params) => service
            .target_apply_preset(params)
            .map(Response::TargetApplyPreset),
        Request::TargetSave(params) => service.target_save(params).map(Response::TargetSave),
        Request::TargetLoad(params) => service.target_load(params).map(Response::TargetLoad),
        Request::CalibrationSettingsGet => service
            .calibration_settings_get()
            .map(Response::CalibrationSettingsGet),
        Request::CalibrationSettingsSet(params) => service
            .calibration_settings_set(params)
            .map(Response::CalibrationSettingsSet),
        Request::CalibrationSettingsEdit(params) => service
            .calibration_settings_edit(params)
            .map(Response::CalibrationSettingsEdit),
        Request::SubWarnings => service.sub_warnings().map(Response::SubWarnings),
        Request::RewInfo => Ok(Response::RewInfo(service.rew_info())),
        Request::RewDriverSet(params) => service.rew_driver_set(params).map(Response::RewDriverSet),
        Request::ModeSpec(params) => Ok(Response::ModeSpec(service.mode_spec(params))),
        Request::AppSettingsGet => Ok(Response::AppSettingsGet(service.app_settings_get())),
        Request::AppSettingsSet(params) => service
            .app_settings_set(params)
            .map(Response::AppSettingsSet),
        Request::ApplyStatus => Ok(Response::ApplyStatus(service.apply_status())),
        Request::ApplyCamilla(params) => service
            .start_apply_camilla(params, events)
            .map(Response::ApplyCamilla),
        Request::ApplyEqapo => service.start_apply_eqapo(events).map(Response::ApplyEqapo),
        Request::RevertEqapo => service.revert_eqapo().map(Response::RevertEqapo),
        Request::ApplySettingsSet(settings) => service
            .apply_settings_set(settings)
            .map(Response::ApplySettingsSet),
        Request::HostInstall => service.host_install().map(Response::HostInstall),
        Request::HostUninstall => service.host_uninstall().map(Response::HostUninstall),
        Request::HostStopManaging => service.host_stop_managing().map(Response::HostStopManaging),
        Request::UpdateStatus => Ok(Response::UpdateStatus(
            service.update_status(service.deps.updates.status()),
        )),
        Request::UpdateCheck => service
            .deps
            .updates
            .check()
            .map(|status| Response::UpdateCheck(service.update_status(status))),
        Request::UpdateDownload => service
            .deps
            .updates
            .download()
            .map(|status| Response::UpdateDownload(service.update_status(status))),
        Request::UpdateRestart => service.deps.updates.restart().map(Response::UpdateRestart),
        Request::UpdateNoticeDismiss => Ok(Response::UpdateNoticeDismiss(
            service.update_status(service.deps.updates.dismiss_notice()),
        )),
        Request::UpdateOpenRelease(params) => service
            .open_release_page(&params.version)
            .map(Response::UpdateOpenRelease),
        Request::LocalApiStatus => service
            .deps
            .host
            .local_api_status()
            .map(Response::LocalApiStatus),
        Request::LocalApiTokenRegenerate => service
            .deps
            .host
            .local_api_regenerate_token()
            .map(Response::LocalApiTokenRegenerate),
        Request::MeasurementCurves(params) => service
            .measurement_curves(params)
            .map(Response::MeasurementCurves),
        Request::ResultCurves(params) => service.result_curves(params).map(Response::ResultCurves),
        Request::ResultLines => service.result_lines().map(Response::ResultLines),
        Request::SubTakeValues => service.sub_take_values().map(Response::SubTakeValues),
        Request::DialogOpenProject => service
            .deps
            .host
            .dialog_open_project()
            .map(Response::DialogOpenProject),
        Request::DialogSaveProject(params) => service
            .deps
            .host
            .dialog_save_project(&params.suggested)
            .map(Response::DialogSaveProject),
        Request::DialogPickMdat => service
            .deps
            .host
            .dialog_pick_mdat()
            .map(Response::DialogPickMdat),
        Request::DialogPickFolder(params) => service
            .deps
            .host
            .dialog_pick_folder(params.start.as_deref().map(Path::new))
            .map(Response::DialogPickFolder),
        Request::DialogSaveFile(params) => service
            .deps
            .host
            .dialog_save_file(params.kind, &params.suggested)
            .map(Response::DialogSaveFile),
        Request::DialogOpenFile(params) => service
            .deps
            .host
            .dialog_open_file(params.kind)
            .map(Response::DialogOpenFile),
        Request::OpenFolder(params) => {
            let path = Path::new(&params.path);
            std::fs::create_dir_all(path)
                .map_err(|error| IpcError::new(ErrorCode::ProjectIo, error.to_string()))
                .and_then(|()| service.deps.host.open_folder(path))
                .map(Response::OpenFolder)
        }
        Request::OpenGpuHelp => service.deps.host.open_gpu_help().map(Response::OpenGpuHelp),
        Request::LevelMonitorStart(params) => service
            .start_level_monitor(params, events)
            .map(Response::LevelMonitorStart),
        Request::LevelMonitorStop => service.stop_level_monitor().map(Response::LevelMonitorStop),
        Request::LevelPlay(params) => service.level_play(params).map(Response::LevelPlay),
        Request::StatusWatchStart => service
            .start_status_watch(events)
            .map(Response::StatusWatchStart),
        Request::StatusWatchStop => service.stop_status_watch().map(Response::StatusWatchStop),
        Request::ExportFolderGet => service.export_folder_get().map(Response::ExportFolderGet),
        Request::ExportFolderSet(params) => service
            .export_folder_set(params)
            .map(Response::ExportFolderSet),
    };
    match response {
        Ok(response) => Envelope::Ok(Box::new(response)),
        Err(error) if expected.is_some() && error.code == ErrorCode::ProjectNotOpen => {
            Envelope::Err(stale())
        }
        Err(error) => Envelope::Err(error),
    }
}
