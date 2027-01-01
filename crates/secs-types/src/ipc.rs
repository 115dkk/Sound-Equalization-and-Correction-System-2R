//! IPC between the screen and the service.
//!
//! The screen sends a [`Request`] as `{"method": "...", "params": {...}}` and
//! always receives an envelope: `{"ok": true, "data": Response}` or
//! `{"ok": false, "error": IpcError}`. The service never throws across this
//! seam. Long jobs report progress through the event sink supplied with the call.
//!
//! Errors carry a code and parameters, not prose: the screen turns them into
//! a sentence in the current language and keeps `detail` (the raw text) for
//! the details view and the log.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::calibration::{CalibrationSettings, Mode};
use crate::compute::{ComputePreference, ComputeReport, ComputeStatus};
use crate::local_api::MethodAccess;
use crate::notes::Note;
use crate::rules::HostLogEvent;
pub use crate::settings_edit::CalibrationSettingsEditParams;

/// A call from the screen, the local API or an embedding program. On the wire it
/// is `{"method": "project_open", "params": {"path": "room.secs"}}`: the method
/// is the variant in snake_case, and `params` is left out when it has none.
///
/// Requests about a project fail with `project_not_open` while none is open, and
/// those that write its files with `project_io` when that fails.
/// Requests that start a job answer with its [`JobStarted`] at once, or with
/// `job_busy` while another job of its group runs
/// ([`crate::rules::JOB_GROUPS`]). What goes wrong later is in the `error` of
/// the job's `finished` event: `stale_inputs`, for example, when another project
/// was opened before the job could store its result. The local API refuses
/// requests that open a window or start a program with `ui_only`
/// ([`Request::access`]).
// The method names come from the variant names in one place: serde and strum
// both rename them to snake_case, and `method_names_match_the_wire` checks that
// the two agree.
#[derive(
    Debug, Clone, PartialEq, Serialize, Deserialize, TS, strum::VariantNames, strum::IntoStaticStr,
)]
#[serde(
    remote = "Self",
    tag = "method",
    content = "params",
    rename_all = "snake_case"
)]
#[strum(serialize_all = "snake_case")]
#[ts(export)]
pub enum Request {
    /// Version, the upstream release this build is ported from, and the
    /// platform. The first call the screen makes.
    Bootstrap,
    /// Creates a project from a speaker preset, saves it at `path` and opens it.
    /// The project that was open closes, with its unsaved changes. `sample` takes
    /// the layout of the sample room instead of the preset. `tutorial` does so too
    /// and saves nothing at `path`: such a project cannot be saved or exported.
    /// An unknown preset fails with `project_io`.
    ProjectNew(ProjectNewParams),
    /// Opens a `.secs` file. The project that was open closes, with its unsaved
    /// changes; when the file cannot be read it stays open. Results saved beside
    /// the file are restored, so [`Request::Results`] can answer without a new
    /// calculation. Fails with `project_io` or `permission_denied`.
    ProjectOpen(ProjectPathParams),
    /// Saves the open project; a `path` saves it there and continues with that
    /// file. The answer comes when the project file is written. The measurements
    /// follow in the job [`ProjectSaved::side_mdat_job`], which writes them beside
    /// the project as a REW mdat and ends with [`JobResult::Export`]. A tutorial
    /// session fails with `tutorial_blocked`.
    ProjectSave(ProjectSaveParams),
    /// Returns the open project's path, layout, measured positions and whether it
    /// has unsaved changes.
    ProjectInfo,
    /// Replaces the project's measurements with those of a sample room, so that
    /// everything after measuring can be tried without a microphone. The job ends
    /// with [`JobResult::Measurement`]. A refused `positions` fails with
    /// `measurement_input`.
    SampleLoad(SampleLoadParams),
    /// Computes the correction from the project's measurements. The job ends with
    /// the marker [`JobResult::Calibration`]; read the result with
    /// [`Request::Results`]. It fails with `engine_input` when no main speaker has
    /// been measured. With `mimo`, and without `subs_only`, it goes on to MIMO.
    /// That needs `mimo_on` in the settings and three measured positions
    /// (`engine_input` at once). When it designs FIR supports and
    /// [`AppSettings::compute`] demands a GPU, it also needs one that works
    /// (`compute_unavailable` at once, with a `params.reason`). `rc_hi`,
    /// `low_limit`, `rc_hi_transition`, `mimo_early_ms` and active subwoofer filter
    /// frequencies fail with `invalid_request` and the setting's name in
    /// `params.field` when out of range. For `rc_bands`, calculation overrides
    /// discard invalid intervals, sort by lower then upper frequency and keep
    /// the first four (ADR 0024). Other numeric settings are
    /// moved to the nearest end of their range, and a `room_volume_m3` at or below
    /// the lower end counts as not set. [`Request::CalibrationSettingsSet`] answers
    /// with the values it stored.
    Calibrate(CalibrateParams),
    /// Scores the crossover candidates of each speaker group and stores the best
    /// ones in the project's settings. The job ends with [`JobResult::Xo`], the
    /// only place that has the scores. It fails with `engine_input` when no main
    /// speaker has been measured or the project has no subwoofer.
    #[ts(untagged)]
    RecommendXo(#[ts(as = "RecommendXoRequest")] Option<RecommendXoParams>),
    /// Computes the MIMO support paths on top of the calibration. The job ends
    /// with the marker [`JobResult::Mimo`]; read the result with
    /// [`Request::Results`]. It needs `mimo_on` in the settings, three measured
    /// positions and a calibration computed since the project was opened
    /// (`engine_input`), and that calibration must still match the project
    /// (`stale_inputs`). It fails with `compute_unavailable` as
    /// [`Request::Calibrate`] does.
    Mimo(MimoParams),
    /// Returns the summaries of the latest calibration and MIMO, whether they still
    /// match the project, and which exports they allow. A summary is `null` until
    /// there is a result.
    Results,
    /// Writes one bundle for a DSP or REW. The job ends with
    /// [`JobResult::Export`]: the files, their folder and sample rate. It needs a
    /// calibration (`engine_input`), except for a REW mdat of the measurements
    /// alone. `export_scope` names in `params.reason` the [`ExportBlock`] that
    /// keeps this kind from carrying the result. A folder that is not absolute, or
    /// an option of another kind, fails with `invalid_request` and a
    /// `params.reason`, and a tutorial session with `tutorial_blocked`. In the job,
    /// a bundle that cannot be written fails with `export_failed`.
    Export(ExportParams),
    /// Asks a job to stop and returns its state. The job ends as `cancelled` at
    /// its next check; one that has ended or is storing its result is left alone.
    /// An unknown number fails with `job_not_found`.
    JobCancel(JobCancelParams),
    /// Returns every running job and the last ones that ended
    /// ([`crate::rules::JOB_HISTORY_MAX`]), with progress or error. It needs no
    /// project. Results are not kept: they are in the `finished` event or in
    /// [`Request::Results`].
    Jobs,
    /// Returns the measurement methods that work now, the audio devices and the
    /// state of REW. It asks the devices and REW each time.
    MeasureMethods,
    /// Stores how [`Request::MeasurePosition`] measures: the method, devices,
    /// channels and sweep. A field left out keeps its value. A refused one fails
    /// with `measurement_input` and its name in `params.field`. REW's devices
    /// cannot change while a measurement runs (`job_busy`).
    MeasureConfigure(MeasureConfigureParams),
    /// Returns the measurement settings stored in the open project.
    MeasureConfigGet,
    /// Returns one recording-status entry per arranged position.
    MeasurementRecords,
    /// Returns the project's microphone calibration and attachment counts.
    MicCalibrationGet,
    /// Reads, validates and stores a microphone calibration file in the project.
    MicCalibrationSet(MicCalibrationSetParams),
    /// Removes the project's selected microphone calibration file.
    MicCalibrationClear,
    /// Attaches the selected file to sweep measurements that have no mic curve.
    MicCalibrationAttach,
    /// Returns stored per-role level and SPL values.
    LevelsGet,
    /// Fills only missing per-role level values with upstream defaults.
    LevelsFillDefaults,
    /// Stops the current 2.5-second level burst without stopping its monitor.
    LevelStop,
    /// Measures every speaker at one position with the stored method, after the
    /// project's start delay. This plays sweeps through the speakers. The job ends
    /// with [`JobResult::Measurement`]. A position outside the layout or a method
    /// that cannot measure fails with `measurement_input`; in the job, devices fail
    /// with `device_unavailable`, `recording_failed` or `share_mode_refused`, and
    /// REW with `rew_unreachable`, `rew_pro_required` or `rew_failed`.
    MeasurePosition(MeasurePositionParams),
    /// Removes the measurements of one position and saves the project. The answer
    /// has a token for [`Request::Undo`]. A position without measurements fails
    /// with `invalid_request`.
    PositionClear(PositionClearParams),
    /// Takes back one change that answered with an undo token. A token works once,
    /// and not after the position has been measured again (`invalid_request`).
    Undo(UndoParams),
    /// Starts REW if it is not running, and answers before REW can be used:
    /// [`Request::MeasureMethods`] tells when it can. Fails with `rew_failed` and a
    /// `params.reason`.
    RewLaunch,
    /// Lists the measurements in a REW `.mdat` or a Dirac Live `.liveproject`, with
    /// a suggested role and position for each. It changes nothing, needs no
    /// project, and answers when the whole file has been read. A file that
    /// cannot be read or is of another kind fails with `measurement_input`.
    MdatScan(MdatScanParams),
    /// Imports measurements of such a file into the project, by the roles and
    /// positions the caller assigns. The job ends with [`JobResult::MdatImport`],
    /// or fails with `measurement_input` when the file or an assignment is refused.
    MdatImport(MdatImportParams),
    /// Returns the editable speaker configuration.
    ConfigGet,
    /// Replaces the speaker configuration with a built-in preset.
    ConfigApplyPreset(ConfigPresetParams),
    /// Changes the number of configured subwoofers.
    ConfigSetSubCount(ConfigSubCountParams),
    /// Changes one speaker or one of its bands.
    ConfigSetSpeaker(ConfigSetSpeakerParams),
    /// Adds the first unused upstream speaker role.
    ConfigAddSpeaker,
    /// Removes one configured speaker.
    ConfigRemoveSpeaker(ConfigIndexParams),
    /// Renumbers outputs in configuration order.
    ConfigRenumber,
    /// Returns structured configuration validation notices.
    ConfigValidate,
    /// Writes the upstream patch-sheet CSV.
    PatchSheetCsv(PathParams),
    /// Returns the editable DSP profile.
    DspGet,
    /// Applies a DSP preset or manual fields.
    DspSet(DspSetParams),
    /// Returns measurement arrangement and timing options.
    LayoutGet,
    /// Changes measurement arrangement or timing options.
    LayoutSet(LayoutSetParams),
    /// Returns the current per-position and total estimate.
    PositionEstimate,
    /// Returns the target curve and presets.
    TargetGet,
    /// Replaces target control points.
    TargetSetPoints(TargetPointsParams),
    /// Applies a built-in target preset.
    TargetApplyPreset(TargetPresetParams),
    /// Saves the target curve as upstream JSON.
    TargetSave(PathParams),
    /// Loads the target curve from upstream JSON.
    TargetLoad(PathParams),
    /// Returns calibration settings stored in the project.
    CalibrationSettingsGet,
    /// Stores calibration settings in the project. Rejects more than four
    /// `rc_bands` or any band outside `20 <= lo < hi <= 20000` Hz with
    /// `invalid_request` and `params.field = "rc_bands"`.
    CalibrationSettingsSet(CalibrationSettingsParams),
    /// Applies one upstream calibration-screen edit and stores the settings.
    /// An `rc_bands` edit has the same limits as [`Request::CalibrationSettingsSet`]
    /// and returns `invalid_request` with reason `rc_band_count` or `rc_band_range`.
    CalibrationSettingsEdit(CalibrationSettingsEditParams),
    /// Filter warnings from current settings (gain warnings require a run).
    SubWarnings,
    /// Optional REW facts read through the injected transport.
    RewInfo,
    /// Changes REW's audio driver and returns refreshed REW facts.
    RewDriverSet(RewDriverSetParams),
    /// Returns numeric capabilities for one calibration mode.
    ModeSpec(ModeSpecParams),
    /// Returns application-local settings.
    AppSettingsGet,
    /// Stores application-local settings.
    AppSettingsSet(AppSettingsParams),
    /// Reads CamillaDSP and Equalizer APO application state.
    ApplyStatus,
    /// Exports and applies the current design to CamillaDSP.
    ApplyCamilla(ApplyCamillaParams),
    /// Exports and applies the current design to Equalizer APO.
    ApplyEqapo,
    /// Removes SECS 2R's managed Equalizer APO include.
    RevertEqapo,
    /// Validates and stores application settings for both apply targets.
    ApplySettingsSet(ApplySettings),
    /// Installs the Windows managed host service with an elevation prompt.
    HostInstall,
    /// Stops and removes the Windows managed host service with an elevation prompt.
    HostUninstall,
    /// Clears every target persisted by the managed host service.
    HostStopManaging,
    /// Reports the application update state and the one-time "updated" notice.
    UpdateStatus,
    /// Checks for a newer release now, whatever the stored policy.
    UpdateCheck,
    /// Downloads the newer release found by the last check.
    UpdateDownload,
    /// Installs the downloaded release and starts the new version.
    UpdateRestart,
    /// Marks the one-time "updated" notice as shown.
    UpdateNoticeDismiss,
    /// Opens one release's page in the system browser.
    UpdateOpenRelease(UpdateOpenReleaseParams),
    /// Reports the opt-in local API server and token.
    LocalApiStatus,
    /// Replaces the local API bearer token and restarts its server when needed.
    LocalApiTokenRegenerate,
    /// Available compute devices and the effective application preference.
    ComputeStatus,
    /// Opens the official GPU runtime installation guide for this platform.
    OpenGpuHelp,
    /// Smoothed, normalized measurement curves and their shared frequency grid.
    MeasurementCurves(MeasurementCurvesParams),
    /// Ready-to-draw calibration curves and axis limits for one result tab.
    ResultCurves(ResultCurvesParams),
    /// Numeric metrics, filter counts, BA rows and coded result notices.
    ResultLines,
    /// Copies the last BA output alignment into the manual sub settings.
    SubTakeValues,
    /// Opens a project-file picker through the application host.
    DialogOpenProject,
    /// Opens a project save-file picker through the application host.
    DialogSaveProject(DialogSuggestedParams),
    /// Opens an mdat-file picker through the application host.
    DialogPickMdat,
    /// Opens a folder picker through the application host.
    DialogPickFolder(DialogPickFolderParams),
    /// Opens a typed save-file picker through the application host.
    DialogSaveFile(DialogSaveFileParams),
    /// Opens a typed file picker through the application host.
    DialogOpenFile(DialogOpenFileParams),
    /// Opens a folder in the operating-system file manager.
    OpenFolder(OpenFolderParams),
    /// Starts the live input level monitor.
    LevelMonitorStart(LevelMonitorStartParams),
    /// Stops the live input level monitor.
    LevelMonitorStop,
    /// Plays a role's level-check signal for 2.5 seconds.
    LevelPlay(LevelPlayParams),
    /// Starts watching measurement-method status.
    StatusWatchStart,
    /// Stops watching measurement-method status.
    StatusWatchStop,
    /// Returns the stored or derived export base folder.
    ExportFolderGet,
    /// Stores the export base folder in the open project.
    ExportFolderSet(ExportFolderSetParams),
    /// Internal representation of the optional wire precondition. Not a method.
    #[serde(skip)]
    #[ts(skip)]
    ForProject(u64, Box<Request>),
}

/// Optional top-level IPC metadata, including for methods without params.
/// Generation zero means the screen expects no open project.
#[derive(Debug, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectCondition {
    /// The open instance which owns this write. Omitted by legacy callers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub project_generation: Option<u64>,
}

// Keep the ordinary method enum and Rust constructors intact. Serde's
// remote derive reads/writes the method and params alongside the condition.
impl<'de> Deserialize<'de> for Request {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(default)]
            project_generation: Option<u64>,
            #[serde(flatten, with = "Request")]
            request: Request,
        }
        let wire = Wire::deserialize(deserializer)?;
        Ok(match wire.project_generation {
            Some(generation) => Self::ForProject(generation, Box::new(wire.request)),
            None => wire.request,
        })
    }
}

impl Serialize for Request {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            #[serde(flatten)]
            condition: ProjectCondition,
            #[serde(flatten, with = "Request")]
            request: &'a Request,
        }
        match self {
            Self::ForProject(generation, request) => Wire {
                condition: ProjectCondition {
                    project_generation: Some(*generation),
                },
                request,
            }
            .serialize(serializer),
            _ => Self::serialize(self, serializer),
        }
    }
}

impl Request {
    /// Every method name, as it appears on the wire, derived from the
    /// variants. `secs-policy` checks that each one is registered in
    /// `features.toml` as `ipc.<method>`.
    pub const METHODS: &'static [&'static str] = <Self as strum::VariantNames>::VARIANTS
        .split_last()
        .unwrap()
        .1;

    /// The wire name of this request's method.
    pub fn method(&self) -> &'static str {
        match self {
            Self::ForProject(_, request) => request.method(),
            _ => self.into(),
        }
    }

    /// Local-API policy carried by this request variant.
    pub const fn access(&self) -> MethodAccess {
        match self {
            Self::ForProject(_, request) => request.access(),
            Self::Bootstrap => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::ProjectNew(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ProjectOpen(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ProjectSave(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ProjectInfo => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::SampleLoad(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::Calibrate(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::RecommendXo(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::Mimo(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::Results => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::Export(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::JobCancel(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::Jobs => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::MeasureMethods => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::MeasureConfigure(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::MeasureConfigGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::MeasurementRecords => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::MicCalibrationGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::MicCalibrationSet(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::MicCalibrationClear => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::MicCalibrationAttach => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::LevelsGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::LevelsFillDefaults => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::LevelStop => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::MeasurePosition(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::PositionClear(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::Undo(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::RewLaunch => MethodAccess {
                ui_only: true,
                mutates: true,
            },
            Self::MdatScan(..) => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::MdatImport(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ConfigGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::ConfigApplyPreset(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ConfigSetSubCount(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ConfigSetSpeaker(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ConfigAddSpeaker => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ConfigRemoveSpeaker(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ConfigRenumber => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ConfigValidate => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::PatchSheetCsv(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::DspGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::DspSet(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::LayoutGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::LayoutSet(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::PositionEstimate => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::TargetGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::TargetSetPoints(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::TargetApplyPreset(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::TargetSave(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::TargetLoad(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::CalibrationSettingsGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::CalibrationSettingsSet(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::CalibrationSettingsEdit(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::SubWarnings => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::RewInfo => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::RewDriverSet(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ModeSpec(..) => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::AppSettingsGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::AppSettingsSet(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ApplyStatus => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::ApplyCamilla(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ApplyEqapo => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::RevertEqapo => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ApplySettingsSet(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::HostInstall => MethodAccess {
                ui_only: true,
                mutates: true,
            },
            Self::HostUninstall => MethodAccess {
                ui_only: true,
                mutates: true,
            },
            Self::HostStopManaging => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::UpdateStatus => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::UpdateCheck => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::UpdateDownload => MethodAccess {
                ui_only: true,
                mutates: true,
            },
            Self::UpdateRestart => MethodAccess {
                ui_only: true,
                mutates: true,
            },
            Self::UpdateNoticeDismiss => MethodAccess {
                ui_only: true,
                mutates: true,
            },
            Self::UpdateOpenRelease(..) => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::LocalApiStatus => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::LocalApiTokenRegenerate => MethodAccess {
                ui_only: true,
                mutates: true,
            },
            Self::ComputeStatus => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::OpenGpuHelp => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::MeasurementCurves(..) => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::ResultCurves(..) => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::ResultLines => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::SubTakeValues => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::DialogOpenProject => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::DialogSaveProject(..) => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::DialogPickMdat => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::DialogPickFolder(..) => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::DialogSaveFile(..) => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::DialogOpenFile(..) => MethodAccess {
                ui_only: true,
                mutates: false,
            },
            Self::OpenFolder(..) => MethodAccess {
                ui_only: true,
                mutates: true,
            },
            Self::LevelMonitorStart(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::LevelMonitorStop => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::LevelPlay(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::StatusWatchStart => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::StatusWatchStop => MethodAccess {
                ui_only: false,
                mutates: true,
            },
            Self::ExportFolderGet => MethodAccess {
                ui_only: false,
                mutates: false,
            },
            Self::ExportFolderSet(..) => MethodAccess {
                ui_only: false,
                mutates: true,
            },
        }
    }

    /// One value of every variant, in `METHODS` order. A new variant without
    /// an example still compiles; `method_names_match_the_wire` fails until it
    /// has one in its place. `local_api::access` pairs `METHODS` with these
    /// examples by position, so that test also keeps each method's local-API
    /// policy on the right name.
    pub(crate) fn examples() -> Vec<Request> {
        vec![
            Request::Bootstrap,
            Request::ProjectNew(ProjectNewParams {
                path: "x.secs".into(),
                preset: "2.1".into(),
                sub_count: 1,
                sample: false,
                tutorial: false,
            }),
            Request::ProjectOpen(ProjectPathParams {
                path: "x.secs".into(),
            }),
            Request::ProjectSave(ProjectSaveParams::default()),
            Request::ProjectInfo,
            Request::SampleLoad(SampleLoadParams::default()),
            Request::Calibrate(CalibrateParams::default()),
            Request::RecommendXo(None),
            Request::Mimo(MimoParams::default()),
            Request::Results,
            Request::Export(ExportParams {
                kind: ExportKind::CamillaDsp,
                folder: ".".into(),
                mdat_scope: None,
                design_name: None,
                camilla_devices: None,
                extra_rates: Vec::new(),
            }),
            Request::JobCancel(JobCancelParams { job: JobId(1) }),
            Request::Jobs,
            Request::MeasureMethods,
            Request::MeasureConfigure(MeasureConfigureParams::default()),
            Request::MeasureConfigGet,
            Request::MeasurementRecords,
            Request::MicCalibrationGet,
            Request::MicCalibrationSet(MicCalibrationSetParams {
                path: "mic.txt".into(),
            }),
            Request::MicCalibrationClear,
            Request::MicCalibrationAttach,
            Request::LevelsGet,
            Request::LevelsFillDefaults,
            Request::LevelStop,
            Request::MeasurePosition(MeasurePositionParams { position: 1 }),
            Request::PositionClear(PositionClearParams { position: 1 }),
            Request::Undo(UndoParams { token: "x".into() }),
            Request::RewLaunch,
            Request::MdatScan(MdatScanParams {
                path: "x.mdat".into(),
            }),
            Request::MdatImport(MdatImportParams {
                path: "x.mdat".into(),
                assignments: vec![],
                position: 1,
            }),
            Request::ConfigGet,
            Request::ConfigApplyPreset(ConfigPresetParams {
                preset: "2.1".into(),
                confirm: false,
            }),
            Request::ConfigSetSubCount(ConfigSubCountParams {
                count: 2,
                confirm: false,
            }),
            Request::ConfigSetSpeaker(ConfigSetSpeakerParams {
                index: 0,
                role: Some("L".into()),
                size: None,
                band_index: Some(0),
                out: Some(1),
                pol: Some("+".into()),
            }),
            Request::ConfigAddSpeaker,
            Request::ConfigRemoveSpeaker(ConfigIndexParams { index: 0 }),
            Request::ConfigRenumber,
            Request::ConfigValidate,
            Request::PatchSheetCsv(PathParams {
                path: "patch.csv".into(),
            }),
            Request::DspGet,
            Request::DspSet(DspSetParams {
                preset: Some("tesira".into()),
                fields: None,
            }),
            Request::LayoutGet,
            Request::LayoutSet(LayoutSetParams {
                count: Some(9),
                ..Default::default()
            }),
            Request::PositionEstimate,
            Request::TargetGet,
            Request::TargetSetPoints(TargetPointsParams {
                points: vec![(20.0, 0.0), (20_000.0, 0.0)],
            }),
            Request::TargetApplyPreset(TargetPresetParams {
                preset: "flat".into(),
            }),
            Request::TargetSave(PathParams {
                path: "target.json".into(),
            }),
            Request::TargetLoad(PathParams {
                path: "target.json".into(),
            }),
            Request::CalibrationSettingsGet,
            Request::CalibrationSettingsSet(CalibrationSettingsParams {
                settings: CalibrationSettings::default(),
            }),
            Request::CalibrationSettingsEdit(CalibrationSettingsEditParams {
                edit: crate::settings_edit::SettingEdit::MimoOn { on: true },
            }),
            Request::SubWarnings,
            Request::RewInfo,
            Request::RewDriverSet(RewDriverSetParams {
                driver: "ASIO".into(),
            }),
            Request::ModeSpec(ModeSpecParams {
                mode: Mode::Mixed,
                ultra_ms: None,
                mimo_fir: None,
            }),
            Request::AppSettingsGet,
            Request::AppSettingsSet(AppSettingsParams {
                settings: AppSettings::default(),
            }),
            Request::ApplyStatus,
            Request::ApplyCamilla(ApplyCamillaParams::default()),
            Request::ApplyEqapo,
            Request::RevertEqapo,
            Request::ApplySettingsSet(ApplySettings::default()),
            Request::HostInstall,
            Request::HostUninstall,
            Request::HostStopManaging,
            Request::UpdateStatus,
            Request::UpdateCheck,
            Request::UpdateDownload,
            Request::UpdateRestart,
            Request::UpdateNoticeDismiss,
            Request::UpdateOpenRelease(UpdateOpenReleaseParams {
                version: "0.36.0".into(),
            }),
            Request::LocalApiStatus,
            Request::LocalApiTokenRegenerate,
            Request::ComputeStatus,
            Request::OpenGpuHelp,
            Request::MeasurementCurves(MeasurementCurvesParams::default()),
            Request::ResultCurves(ResultCurvesParams {
                tab: ResultTab::Spl,
                channel: None,
                group: None,
                xo_hz: None,
                corrected: None,
            }),
            Request::ResultLines,
            Request::SubTakeValues,
            Request::DialogOpenProject,
            Request::DialogSaveProject(DialogSuggestedParams {
                suggested: "x.secs".into(),
            }),
            Request::DialogPickMdat,
            Request::DialogPickFolder(DialogPickFolderParams { start: None }),
            Request::DialogSaveFile(DialogSaveFileParams {
                kind: SaveFileKind::PatchSheet,
                suggested: "x.csv".into(),
            }),
            Request::DialogOpenFile(DialogOpenFileParams {
                kind: OpenFileKind::Target,
            }),
            Request::OpenFolder(OpenFolderParams { path: ".".into() }),
            Request::LevelMonitorStart(LevelMonitorStartParams::default()),
            Request::LevelMonitorStop,
            Request::LevelPlay(LevelPlayParams {
                role: "L".into(),
                master_dbfs: -20.0,
            }),
            Request::StatusWatchStart,
            Request::StatusWatchStop,
            Request::ExportFolderGet,
            Request::ExportFolderSet(ExportFolderSetParams { folder: ".".into() }),
        ]
    }
}

/// The successful result of a [`Request`], tagged with the same method name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "method", content = "data", rename_all = "snake_case")]
#[ts(export)]
pub enum Response {
    /// Answers [`Request::Bootstrap`].
    Bootstrap(BootstrapInfo),
    /// Answers [`Request::ProjectNew`].
    ProjectNew(ProjectInfo),
    /// Answers [`Request::ProjectOpen`].
    ProjectOpen(ProjectInfo),
    /// Answers [`Request::ProjectSave`].
    ProjectSave(ProjectSaved),
    /// Answers [`Request::ProjectInfo`].
    ProjectInfo(ProjectInfo),
    /// Answers [`Request::SampleLoad`].
    SampleLoad(JobStarted),
    /// Answers [`Request::Calibrate`].
    Calibrate(JobStarted),
    /// Answers [`Request::RecommendXo`].
    RecommendXo(JobStarted),
    /// Answers [`Request::Mimo`].
    Mimo(JobStarted),
    /// Answers [`Request::Results`].
    Results(ResultsSummary),
    /// Answers [`Request::Export`].
    Export(JobStarted),
    /// Answers [`Request::JobCancel`].
    JobCancel(JobSnapshot),
    /// Answers [`Request::Jobs`].
    Jobs(Vec<JobSnapshot>),
    /// Answers [`Request::MeasureMethods`].
    MeasureMethods(MeasureMethodsResult),
    /// Answers [`Request::MeasureConfigure`].
    MeasureConfigure(MeasureConfigResult),
    /// Measurement settings stored in the open project.
    MeasureConfigGet(MeasureConfigResult),
    /// Recording status for every arranged position.
    MeasurementRecords(MeasurementRecordsResult),
    /// Selected microphone calibration and attachment counts.
    MicCalibrationGet(MicCalibrationStatus),
    /// Selected microphone calibration after storing a file.
    MicCalibrationSet(MicCalibrationStatus),
    /// Empty microphone calibration status after clearing the selection.
    MicCalibrationClear(MicCalibrationStatus),
    /// Microphone calibration status after attaching it to eligible sweeps.
    MicCalibrationAttach(MicCalibrationStatus),
    /// Stored per-role level and SPL values.
    LevelsGet(LevelsResult),
    /// Stored values after filling missing level defaults.
    LevelsFillDefaults(LevelsResult),
    /// Confirms that the current level burst was stopped.
    LevelStop(()),
    /// Answers [`Request::MeasurePosition`].
    MeasurePosition(JobStarted),
    /// Answers [`Request::PositionClear`].
    PositionClear(UndoResult),
    /// Answers [`Request::Undo`].
    Undo(ProjectInfo),
    /// Answers [`Request::RewLaunch`].
    RewLaunch(RewStatusResult),
    /// Answers [`Request::MdatScan`].
    MdatScan(MdatScanResult),
    /// Answers [`Request::MdatImport`].
    MdatImport(JobStarted),
    /// Answers [`Request::ConfigGet`].
    ConfigGet(ConfigResult),
    /// Answers [`Request::ConfigApplyPreset`].
    ConfigApplyPreset(ConfigMutationResult),
    /// Answers [`Request::ConfigSetSubCount`].
    ConfigSetSubCount(ConfigMutationResult),
    /// Answers [`Request::ConfigSetSpeaker`].
    ConfigSetSpeaker(ConfigResult),
    /// Answers [`Request::ConfigAddSpeaker`].
    ConfigAddSpeaker(ConfigResult),
    /// Answers [`Request::ConfigRemoveSpeaker`].
    ConfigRemoveSpeaker(ConfigResult),
    /// Answers [`Request::ConfigRenumber`].
    ConfigRenumber(ConfigResult),
    /// Answers [`Request::ConfigValidate`].
    ConfigValidate(Vec<Notice>),
    /// Answers [`Request::PatchSheetCsv`].
    PatchSheetCsv(PathResult),
    /// Answers [`Request::DspGet`].
    DspGet(DspResult),
    /// Answers [`Request::DspSet`].
    DspSet(DspResult),
    /// Answers [`Request::LayoutGet`].
    LayoutGet(LayoutResult),
    /// Answers [`Request::LayoutSet`].
    LayoutSet(LayoutMutationResult),
    /// Answers [`Request::PositionEstimate`].
    PositionEstimate(PositionEstimateResult),
    /// Answers [`Request::TargetGet`].
    TargetGet(TargetResult),
    /// Answers [`Request::TargetSetPoints`].
    TargetSetPoints(TargetResult),
    /// Answers [`Request::TargetApplyPreset`].
    TargetApplyPreset(TargetResult),
    /// Answers [`Request::TargetSave`].
    TargetSave(PathResult),
    /// Answers [`Request::TargetLoad`].
    TargetLoad(TargetResult),
    /// Answers [`Request::CalibrationSettingsGet`].
    CalibrationSettingsGet(CalibrationSettings),
    /// Answers [`Request::CalibrationSettingsSet`].
    CalibrationSettingsSet(CalibrationSettings),
    /// Settings after one edit.
    CalibrationSettingsEdit(CalibrationSettings),
    /// Current settings-only filter warnings.
    SubWarnings(Vec<Notice>),
    /// Current REW facts; unavailable fields are null.
    RewInfo(RewInfoResult),
    /// Current REW facts after changing its driver.
    RewDriverSet(RewInfoResult),
    /// Answers [`Request::ModeSpec`].
    ModeSpec(ModeSpecResult),
    /// Answers [`Request::AppSettingsGet`].
    AppSettingsGet(AppSettings),
    /// Answers [`Request::AppSettingsSet`].
    AppSettingsSet(AppSettings),
    /// Current state of both application targets.
    ApplyStatus(ApplyStatus),
    /// The CamillaDSP application job.
    ApplyCamilla(JobStarted),
    /// The Equalizer APO application job.
    ApplyEqapo(JobStarted),
    /// Confirms removal of the managed Equalizer APO include.
    RevertEqapo(()),
    /// Stored application settings for both targets.
    ApplySettingsSet(ApplySettings),
    /// Confirms that the Windows managed host service installer was started.
    HostInstall(()),
    /// Confirms that the Windows managed host service uninstaller was started.
    HostUninstall(()),
    /// Confirms that every managed target was cleared.
    HostStopManaging(()),
    /// Application update state.
    UpdateStatus(UpdateStatus),
    /// Update state after the check finished.
    UpdateCheck(UpdateStatus),
    /// Update state once the download started.
    UpdateDownload(UpdateStatus),
    /// Confirms that installing and restarting started.
    UpdateRestart(()),
    /// Update state without the notice.
    UpdateNoticeDismiss(UpdateStatus),
    /// Confirms that the release page was handed to the system browser.
    UpdateOpenRelease(()),
    /// Current local API server and token state.
    LocalApiStatus(LocalApiStatus),
    /// Local API state after replacing its bearer token.
    LocalApiTokenRegenerate(LocalApiStatus),
    /// Device capability and automatic-selection result.
    ComputeStatus(ComputeStatus),
    /// GPU installation documentation opened by the application host.
    OpenGpuHelp(()),
    /// Measurement curves on the common display grid.
    MeasurementCurves(MeasurementCurvesResult),
    /// Calibration tab curves, ranges and staleness.
    ResultCurves(ResultCurvesResult),
    /// Numeric summary lines and BA table.
    ResultLines(ResultLinesResult),
    /// Stored settings after taking the last sub alignment.
    SubTakeValues(CalibrationSettings),
    /// The chosen project path, or null when cancelled.
    DialogOpenProject(Option<String>),
    /// The chosen project destination, or null when cancelled.
    DialogSaveProject(Option<String>),
    /// The chosen mdat path, or null when cancelled.
    DialogPickMdat(Option<String>),
    /// The chosen folder, or null when cancelled.
    DialogPickFolder(Option<String>),
    /// The chosen save destination, or null when cancelled.
    DialogSaveFile(Option<String>),
    /// The chosen source path, or null when cancelled.
    DialogOpenFile(Option<String>),
    /// Confirms that the folder-open request reached the host.
    OpenFolder(()),
    /// The live level-monitor job.
    LevelMonitorStart(JobStarted),
    /// The stopped live level-monitor job, when one was running.
    LevelMonitorStop(Option<JobSnapshot>),
    /// Confirms that role playback was accepted.
    LevelPlay(()),
    /// The measurement-status watch job.
    StatusWatchStart(JobStarted),
    /// The stopped status-watch job, when one was running.
    StatusWatchStop(Option<JobSnapshot>),
    /// The current export base folder.
    ExportFolderGet(ExportFolderResult),
    /// The stored export base folder.
    ExportFolderSet(ExportFolderResult),
}

impl Response {
    /// The job this response started that ends by itself, if any.
    /// Every variant is listed so a new response must explicitly choose whether to wait.
    pub fn finite_job(&self) -> Option<JobId> {
        match self {
            Self::SampleLoad(started)
            | Self::Calibrate(started)
            | Self::RecommendXo(started)
            | Self::Mimo(started)
            | Self::Export(started)
            | Self::ApplyCamilla(started)
            | Self::ApplyEqapo(started)
            | Self::MeasurePosition(started)
            | Self::MdatImport(started) => Some(started.job),
            Self::ProjectSave(saved) => saved.side_mdat_job,
            // These jobs run until explicitly stopped.
            Self::LevelMonitorStart(_) | Self::StatusWatchStart(_) => None,
            Self::Bootstrap(_)
            | Self::ProjectNew(_)
            | Self::ProjectOpen(_)
            | Self::ProjectInfo(_)
            | Self::Results(_)
            | Self::JobCancel(_)
            | Self::Jobs(_)
            | Self::MeasureMethods(_)
            | Self::MeasureConfigure(_)
            | Self::MeasureConfigGet(_)
            | Self::MeasurementRecords(_)
            | Self::MicCalibrationGet(_)
            | Self::MicCalibrationSet(_)
            | Self::MicCalibrationClear(_)
            | Self::MicCalibrationAttach(_)
            | Self::LevelsGet(_)
            | Self::LevelsFillDefaults(_)
            | Self::LevelStop(_)
            | Self::PositionClear(_)
            | Self::Undo(_)
            | Self::RewLaunch(_)
            | Self::MdatScan(_)
            | Self::ConfigGet(_)
            | Self::ConfigApplyPreset(_)
            | Self::ConfigSetSubCount(_)
            | Self::ConfigSetSpeaker(_)
            | Self::ConfigAddSpeaker(_)
            | Self::ConfigRemoveSpeaker(_)
            | Self::ConfigRenumber(_)
            | Self::ConfigValidate(_)
            | Self::PatchSheetCsv(_)
            | Self::DspGet(_)
            | Self::DspSet(_)
            | Self::LayoutGet(_)
            | Self::LayoutSet(_)
            | Self::PositionEstimate(_)
            | Self::TargetGet(_)
            | Self::TargetSetPoints(_)
            | Self::TargetApplyPreset(_)
            | Self::TargetSave(_)
            | Self::TargetLoad(_)
            | Self::CalibrationSettingsGet(_)
            | Self::CalibrationSettingsSet(_)
            | Self::CalibrationSettingsEdit(_)
            | Self::SubWarnings(_)
            | Self::RewInfo(_)
            | Self::RewDriverSet(_)
            | Self::ModeSpec(_)
            | Self::AppSettingsGet(_)
            | Self::AppSettingsSet(_)
            | Self::ApplyStatus(_)
            | Self::RevertEqapo(_)
            | Self::ApplySettingsSet(_)
            | Self::HostInstall(_)
            | Self::HostUninstall(_)
            | Self::HostStopManaging(_)
            | Self::UpdateStatus(_)
            | Self::UpdateCheck(_)
            | Self::UpdateDownload(_)
            | Self::UpdateRestart(_)
            | Self::UpdateNoticeDismiss(_)
            | Self::UpdateOpenRelease(_)
            | Self::LocalApiStatus(_)
            | Self::LocalApiTokenRegenerate(_)
            | Self::ComputeStatus(_)
            | Self::OpenGpuHelp(_)
            | Self::MeasurementCurves(_)
            | Self::ResultCurves(_)
            | Self::ResultLines(_)
            | Self::SubTakeValues(_)
            | Self::DialogOpenProject(_)
            | Self::DialogSaveProject(_)
            | Self::DialogPickMdat(_)
            | Self::DialogPickFolder(_)
            | Self::DialogSaveFile(_)
            | Self::DialogOpenFile(_)
            | Self::OpenFolder(_)
            | Self::LevelMonitorStop(_)
            | Self::LevelPlay(_)
            | Self::StatusWatchStop(_)
            | Self::ExportFolderGet(_)
            | Self::ExportFolderSet(_) => None,
        }
    }
}

#[cfg(test)]
mod response_tests {
    use super::*;

    #[test]
    fn finite_job_returns_each_finite_job_id() {
        let started = JobStarted {
            job: JobId(42),
            kind: JobKind::Export,
        };
        for response in [
            Response::SampleLoad(started.clone()),
            Response::Calibrate(started.clone()),
            Response::RecommendXo(started.clone()),
            Response::Mimo(started.clone()),
            Response::Export(started.clone()),
            Response::ApplyCamilla(started.clone()),
            Response::ApplyEqapo(started.clone()),
            Response::MeasurePosition(started.clone()),
            Response::MdatImport(started.clone()),
        ] {
            assert_eq!(response.finite_job(), Some(started.job));
        }
        // An answer without the field is from an older app.
        let saved = |side_mdat_job| {
            let mut answer = serde_json::json!({"method": "project_save", "data": {
                "path": "room.secs", "name": "room", "preset": "2.0", "sub_count": 0,
                "positions": [], "dirty": false, "tutorial": false, "migration_warnings": [],
            }});
            if let Some(job) = side_mdat_job {
                answer["data"]["side_mdat_job"] = serde_json::json!(job);
            }
            let response: Response = serde_json::from_value(answer).unwrap();
            response.finite_job()
        };
        assert_eq!(saved(Some(42)), Some(JobId(42)));
        assert_eq!(saved(None), None);
        assert_eq!(
            Response::LevelMonitorStart(started.clone()).finite_job(),
            None
        );
        assert_eq!(Response::StatusWatchStart(started).finite_job(), None);
        assert_eq!(Response::Jobs(Vec::new()).finite_job(), None);
    }
}

/// Optional measurement selection; an absent selection includes every recorded pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct MeasurementCurvesParams {
    /// Position numbers to include.
    #[ts(type = "number[] | null")]
    pub positions: Option<Vec<i64>>,
    /// Speaker roles to include.
    pub roles: Option<Vec<String>>,
}
/// A smoothed measurement curve shifted by the result's shared reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MeasurementCurve {
    /// Speaker role.
    pub role: String,
    /// Measurement position.
    #[ts(type = "number")]
    pub position: i64,
    /// Configuration kind: main, sub or top.
    pub kind: String,
    /// Levels in dB on the shared grid.
    pub values: Vec<f64>,
}
/// Display limits; both endpoints are data values, not logarithms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CurveAxes {
    /// Frequency bounds in Hz.
    pub frequency_hz: [f64; 2],
    /// Level or delay bounds.
    pub value: [f64; 2],
    /// Vertical unit: db or ms.
    pub unit: String,
}
/// Frequency band used to set zero dB on the measurement graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CurveReferenceBand {
    /// 200–2000 Hz mean of a main speaker.
    Mid,
    /// 40–120 Hz mean of a subwoofer.
    Sub,
}
/// The stored measurement that sets zero dB for every displayed curve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CurveReference {
    /// Configured speaker role.
    pub role: String,
    /// Measurement position.
    #[ts(type = "number")]
    pub position: i64,
    /// Frequency band used for the mean.
    pub band: CurveReferenceBand,
}
/// Measurement graph data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MeasurementCurvesResult {
    /// Shared 280-point logarithmic frequency grid in Hz.
    pub grid: Vec<f64>,
    /// One curve per recorded role and position.
    pub curves: Vec<MeasurementCurve>,
    /// Stored curve and band that set zero dB, or absent when nothing is measured.
    pub reference: Option<CurveReference>,
    /// Upstream default axis bounds.
    pub axes: CurveAxes,
}
/// The calibration graph to display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ResultTab {
    /// Sound pressure level relative to the target reference.
    Spl,
    /// Group delay in milliseconds.
    Gd,
    /// Crossover preview.
    Xo,
    /// Bass alignment.
    Ba,
}
/// Selection for one ready-to-draw result graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResultCurvesParams {
    /// Graph tab.
    pub tab: ResultTab,
    /// Selected main role; absent selects the first available channel.
    pub channel: Option<String>,
    /// Crossover group; absent selects the selected channel's group.
    pub group: Option<String>,
    /// Dragged crossover in Hz; absent uses the configured value.
    pub xo_hz: Option<f64>,
    /// Apply input correction to the XO preview; defaults to true.
    pub corrected: Option<bool>,
}
/// One named series on a result graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResultCurve {
    /// Series identity: before, after, target, mimo, main, sub, sum_before or sum_after.
    pub kind: String,
    /// Speaker role for per-sub curves, otherwise absent.
    pub role: Option<String>,
    /// Values on the response's shared grid.
    pub values: Vec<f64>,
}
/// A result graph whose calculations are entirely owned by the service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResultCurvesResult {
    /// Requested tab.
    pub tab: ResultTab,
    /// Shared frequency grid in Hz.
    pub grid: Vec<f64>,
    /// Ordered drawable series.
    pub curves: Vec<ResultCurve>,
    /// Upstream default axis bounds.
    pub axes: CurveAxes,
    /// Whether the retained result no longer matches current inputs.
    pub stale: bool,
    /// Whether the graph comes from a dedicated subs-only result.
    pub subs_only: bool,
    /// RC lower and upper bounds, with an unknown auto upper bound represented as null.
    pub rc_band_hz: Option<(f64, Option<f64>)>,
    /// Extra correction bands (ADR 0024), `(lo, hi)` in Hz, sorted; the
    /// graph shades outside `rc_band_hz` and these together. Empty when
    /// there are none or the tab shows no RC band.
    #[serde(default)]
    pub rc_bands_hz: Vec<(f64, f64)>,
    /// Selected crossover frequency for the draggable line.
    pub xo_hz: Option<f64>,
}
/// Values behind one channel's metrics and filters lines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChannelResultLine {
    /// Main role.
    pub role: String,
    /// Before and after percentage within one dB, 20–200 Hz.
    pub within_1db_pct: [f64; 2],
    /// Before and after group-delay spread, 20–100 Hz, in ms.
    pub gd_spread_ms: [f64; 2],
    /// Number of input PEQs.
    pub peq_count: usize,
    /// FIR taps, absent when no FIR is used.
    pub fir_taps: Option<usize>,
    /// Crossover frequency, absent without bass management.
    pub xo_hz: Option<f64>,
    /// Fresh, enabled MIMO support path count, absent when not shown.
    pub mimo_support_count: Option<usize>,
}
/// One sub's output alignment and fixed filters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SubResultRow {
    /// Sub role.
    pub role: String,
    /// Alignment mode code.
    pub mode: String,
    /// Output gain in dB.
    pub gain_db: f64,
    /// Output delay in ms.
    pub delay_ms: f64,
    /// Output polarity, plus or minus one.
    pub polarity: i8,
    /// Ordered all-pass frequency and Q pairs.
    pub allpass: Vec<(f64, f64)>,
    /// High-pass frequency and filter type.
    pub high_pass: (f64, String),
    /// Low-pass frequency and filter type.
    pub low_pass: (f64, String),
    /// Fixed and generated peaking filters as frequency, Q and gain.
    pub peq: Vec<(f64, f64, f64)>,
}
/// A typed BA layout summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SubLayoutLine {
    /// Bundle name.
    pub bundle: String,
    /// Layout code, dba or multi.
    pub kind: String,
    /// All members.
    pub members: Vec<String>,
    /// Front row roles.
    pub front: Vec<String>,
    /// Rear row roles.
    pub rear: Vec<String>,
    /// Rear delay in ms.
    pub rear_ms: f64,
    /// Automatic rear delay in ms, when available.
    pub auto_ms: Option<f64>,
    /// Manual rear trim in ms.
    pub trim_ms: f64,
    /// Shared peaking filters.
    pub peq: Vec<(f64, f64, f64)>,
}
/// BA metrics and table, independent of the selected main channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SubResultLines {
    /// Whether this BA result is stale.
    pub stale: bool,
    /// Whether a dedicated subs-only run supplies these values.
    pub subs_only: bool,
    /// Metric band in Hz.
    pub band_hz: [f64; 2],
    /// Before and after flatness in dB.
    pub flatness_db: [f64; 2],
    /// Before and after across-seat spread, absent for a single seat.
    pub seat_spread_db: Option<[f64; 2]>,
    /// Number of complete sub positions.
    pub positions: usize,
    /// Output rows in configuration order.
    pub rows: Vec<SubResultRow>,
    /// Bundle layouts.
    pub layouts: Vec<SubLayoutLine>,
    /// Filter and gain warning codes and their arguments.
    pub warnings: Vec<Notice>,
}
/// The RC ceiling line of the result lines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum RcCeiling {
    /// The design's own `rc_limit` note (ADR 0021): basis and evidence.
    Note { note: Note },
    /// A design from before the bases: only the ceiling it used.
    Legacy {
        hz: f64,
        auto: bool,
        schroeder_hz: Option<f64>,
    },
}

/// Numeric calibration summary lines; no localized sentences cross IPC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResultLinesResult {
    /// Whether the full calibration result is stale.
    pub stale: bool,
    /// Per-main metrics and filter counts.
    pub channels: Vec<ChannelResultLine>,
    /// Total delay in milliseconds, absent before calibration.
    pub total_delay_ms: Option<f64>,
    /// Typed engine notes.
    pub notes: Vec<Note>,
    /// Notices produced by service adapters rather than the engine.
    pub notices: Vec<Notice>,
    /// RC ceiling, absent before calibration.
    pub rc_limit: Option<RcCeiling>,
    /// Room-volume notices that follow the ceiling line (service notices,
    /// untyped by ADR 0042).
    pub rc: Vec<Notice>,
    /// BA metrics, table, layouts and warnings when at least two subs are available.
    pub ba: Option<SubResultLines>,
}

/// What the screen needs before it draws anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BootstrapInfo {
    /// Product name shown in the title bar and the about view.
    pub app_name: String,
    /// The SECS 2R version (the workspace version).
    pub version: String,
    /// True while the major version is 0: every 0.x build is a prerelease.
    pub prerelease: bool,
    /// The SECS 2 release this build follows.
    pub upstream: UpstreamBase,
    /// The operating-system platform running this build.
    pub platform: Platform,
    /// App log directory, when the caller supplied application data storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub log_dir: Option<String>,
    /// Application-settings load warning, when defaults replaced an unreadable file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub settings_notice: Option<Notice>,
}
/// The upstream SECS 2 release a build is ported from (`UPSTREAM.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpstreamBase {
    /// Upstream product name from `UPSTREAM.toml`.
    pub name: String,
    /// Upstream repository URL from `UPSTREAM.toml`.
    pub repository: String,
    /// Upstream release version from `UPSTREAM.toml`.
    pub version: String,
    /// Forty-character upstream Git commit from `UPSTREAM.toml`.
    pub commit: String,
    /// Upstream snapshot date from `UPSTREAM.toml`.
    pub date: String,
}
/// The operating-system platform running the service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Platform {
    /// `windows`, `macos` or `linux` (`std::env::consts::OS`).
    pub os: String,
    /// `x86_64` or `aarch64` (`std::env::consts::ARCH`).
    pub arch: String,
}

/// Inputs for creating a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectNewParams {
    /// Destination `.secs` file path. Only a tutorial may leave it empty.
    pub path: String,
    /// Speaker-layout preset name.
    pub preset: String,
    /// Number of subwoofers.
    pub sub_count: u8,
    /// Whether to create the fixed 7.1.4 sample-room project.
    pub sample: bool,
    /// Whether this is a tutorial session using the sample room. The session
    /// cannot be saved or exported; its measurements and results live in a
    /// temporary folder that is removed when the session ends, and `path` is
    /// only reported back.
    #[serde(default)]
    pub tutorial: bool,
}
/// Inputs for loading embedded or synthetic sample measurements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct SampleLoadParams {
    /// Synthetic position count, 2 to 17 (the largest layout); absent loads
    /// the one-position embedded room. Other counts are refused with
    /// `measurement_input` (`field = positions`).
    pub positions: Option<u32>,
}
/// A project file path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectPathParams {
    /// Source `.secs` file path.
    pub path: String,
}
/// Inputs for saving the open project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct ProjectSaveParams {
    /// Optional save-as `.secs` path; absent saves in place.
    pub path: Option<String>,
}
/// Screen-facing information about the open project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectInfo {
    /// Changes on every open or creation, even when the path stays the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub generation: Option<u64>,
    /// Open `.secs` file path.
    pub path: String,
    /// Project display name.
    pub name: String,
    /// Speaker-layout preset name.
    pub preset: String,
    /// Number of configured subwoofers.
    pub sub_count: usize,
    /// Measured position numbers.
    pub positions: Vec<i64>,
    /// Whether the in-memory project has unsaved changes.
    pub dirty: bool,
    /// Whether this open project is a non-writable tutorial session.
    pub tutorial: bool,
    /// Warnings produced while loading legacy project entries.
    pub migration_warnings: Vec<MigrationWarning>,
}
/// The saved project, and the job that writes its measurements beside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectSaved {
    /// The project as it was saved.
    #[serde(flatten)]
    pub project: ProjectInfo,
    /// The export job that writes the REW mdat beside the project file. It may
    /// have been running for an earlier save, which this one then joined.
    /// Absent in the answer of an app older than this field.
    #[serde(default)]
    pub side_mdat_job: Option<JobId>,
}
/// A project migration warning code and affected entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MigrationWarning {
    /// Stable warning code translated by the screen.
    pub code: String,
    /// Project entry affected by the warning.
    pub entry: String,
}

/// Optional settings for a calibration run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct CalibrateParams {
    /// Settings override; absent uses the open project.
    pub settings: Option<CalibrationSettings>,
    /// Designs the subwoofers only (upstream [서브만 계산]); the result is
    /// kept apart and shown by the BA tab until the next full run.
    #[serde(default)]
    pub subs_only: bool,
    /// Computes MIMO after the correction in the same job. Absent on the
    /// wire means false, so the TypeScript field is optional.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub mimo: bool,
    /// Uses reduced CPU resources for an automatic refresh.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub background: bool,
}
/// Optional settings for an XO recommendation run. The raw request may omit
/// `params`, which is equivalent to this default value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct RecommendXoParams {
    /// Uses reduced CPU resources for an automatic refresh.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub background: bool,
}
// ts-rs 12 requires content for adjacent newtypes even when serde accepts an
// absent Option. Describe just that variant with an optional named field.
#[derive(TS)]
#[allow(dead_code)]
struct RecommendXoRequest {
    #[ts(type = "\"recommend_xo\"")]
    method: String,
    #[ts(optional = nullable)]
    params: Option<RecommendXoParams>,
}

/// Optional settings for a MIMO run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct MimoParams {
    /// Settings for this run only; absent uses the open project. The override
    /// is not stored: the result book still judges the result against the
    /// project's stored settings, so a MIMO computed with other options than
    /// the project's shows as stale (audit #155 Q4).
    pub settings: Option<CalibrationSettings>,
}

/// A service-assigned long-running job identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
#[ts(export)]
pub struct JobId(#[ts(type = "number")] pub u64);
/// The operation performed by a long-running job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum JobKind {
    /// Records all configured roles at one measurement position.
    Measure,
    /// Loads embedded or deterministic synthetic sample measurements.
    SampleLoad,
    /// Imports assigned measurements from a REW mdat file.
    MdatImport,
    /// Computes a calibration design from project measurements.
    Calibrate,
    /// Scores crossover-frequency candidates.
    RecommendXo,
    /// Computes MIMO support paths.
    Mimo,
    /// Writes one selected export bundle.
    Export,
    /// Exports and applies the current design to a running target.
    Apply,
    /// Streams microphone levels and controls level-check playback.
    LevelMonitor,
    /// Watches measurement-method status changes.
    StatusWatch,
}
/// The current lifecycle state of a job.
///
/// A status added to this list has to be an end. An installed client that waits
/// for a job takes a status it does not know for the end: nothing would tell it
/// that such a job is over, and it would wait for an event that is long gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum JobStatus {
    /// The worker is still running and may accept cancellation.
    Running,
    /// Cancellation was requested and the worker has not stopped yet.
    CancelRequested,
    /// The worker completed and produced a result.
    Succeeded,
    /// The worker stopped with an error.
    Failed,
    /// The caller cancelled the operation.
    Cancelled,
}
impl JobStatus {
    /// Whether the job can no longer change state.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}
/// The immediate response after a job starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobStarted {
    /// Identifier assigned to the job.
    pub job: JobId,
    /// Operation the job performs.
    pub kind: JobKind,
}
/// The latest observable state of a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobSnapshot {
    /// Identifier assigned to the job.
    pub job: JobId,
    /// Operation the job performs.
    pub kind: JobKind,
    /// Current lifecycle state.
    pub status: JobStatus,
    /// Whether a cancellation request can still prevent commit.
    pub cancellable: bool,
    /// Most recently reported stage progress.
    pub progress: Option<JobProgress>,
    /// Failure once finished unsuccessfully.
    pub error: Option<IpcError>,
}
/// Progress within one named job stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobProgress {
    /// Stable stage code translated by the screen.
    pub stage: String,
    #[ts(type = "number")]
    /// Completed work units in this stage.
    pub done: u64,
    #[ts(type = "number")]
    /// Total work units in this stage.
    pub total: u64,
}
/// A pushed lifecycle event for a long-running job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "event", rename_all = "snake_case")]
#[ts(export)]
pub enum JobEvent {
    /// Announces a newly accepted job and its operation.
    Started { job: JobId, kind: JobKind },
    /// Reports completed and total work units for a stable stage code.
    Progress {
        job: JobId,
        stage: String,
        #[ts(type = "number")]
        done: u64,
        #[ts(type = "number")]
        total: u64,
    },
    /// Reports a presentation-neutral log code and template parameters.
    Log {
        job: JobId,
        code: String,
        params: BTreeMap<String, String>,
    },
    /// Reports a terminal status and an ephemeral operation result or error.
    /// Calibration and MIMO carry only a marker; read `results` for their summary.
    Finished {
        job: JobId,
        status: JobStatus,
        result: Option<Box<JobResult>>,
        error: Option<IpcError>,
    },
    /// Reports a live input level at the monitor cadence. Every level is
    /// finite: a silent input reads [`crate::rules::METER_FLOOR_DBFS`].
    Meter {
        job: JobId,
        rms_dbfs: f64,
        peak_dbfs: f64,
        spl_db: Option<f64>,
        clipping: bool,
    },
    /// Reports a changed measurement-method status snapshot.
    MeasureStatus {
        job: JobId,
        status: MeasureMethodsResult,
    },
}
/// The successful result produced by a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
#[ts(export)]
pub enum JobResult {
    /// Calibration committed; fetch the current screen summary with `results`.
    Calibration,
    /// Crossover recommendation computed for the current project.
    Xo(XoRecommendation),
    /// MIMO committed; fetch the current screen summary with `results`.
    Mimo,
    /// Paths written by an exporter.
    Export(ExportResult),
    /// A design applied to CamillaDSP or Equalizer APO.
    Apply(ApplyResult),
    /// Project state after a completed measurement.
    Measurement(ProjectInfo),
    /// Project state after an mdat import.
    MdatImport(ProjectInfo),
    /// A long-lived monitor or watcher stopped without a payload.
    Stopped,
}
/// The job to cancel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JobCancelParams {
    /// Identifier of the job to cancel.
    pub job: JobId,
}

/// The latest calibration and MIMO results.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ResultsSummary {
    /// Latest calibration result, including stale state.
    pub calibration: Option<CalibrationSummary>,
    /// Latest MIMO result, including stale state.
    pub mimo: Option<MimoSummary>,
    /// Whether the MIMO result goes into an export, and if not, why.
    pub mimo_export: MimoExportDecision,
    /// Whether graphs and result lines draw the current MIMO result.
    pub mimo_shown: bool,
    /// Export scope decisions, in `ExportKind` declaration order.
    pub exports: Vec<ExportAvailability>,
    /// The REW mdat file name the service would write for each scope.
    pub mdat_file_names: Vec<MdatFileName>,
    /// Whether a stored XO recommendation no longer matches its inputs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub xo_rec_stale: bool,
}
/// Whether the MIMO result goes into an export, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MimoExportDecision {
    /// The current MIMO support paths go into the export.
    Included,
    /// MIMO is switched off in the current settings.
    Off,
    /// No MIMO result has been computed or restored.
    None,
    /// The MIMO result does not match the current inputs or compute environment.
    Stale,
    /// MIMO needs at least three measured positions.
    TooFewPositions,
    /// The current MIMO result contains no support paths.
    NoSupports,
}
/// A presentation-neutral note or warning code with template parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Notice {
    /// Stable snake_case code derived from the engine note variant.
    pub code: String,
    /// String values for the screen message template.
    pub params: BTreeMap<String, String>,
}

/// A legacy zero may mean either no calculation or a measured zero.
/// Accompanies a missing spread in the calibration notices.
pub const LEGACY_SPREAD_UNKNOWN: &str = "legacy_spread_unknown";

/// The screen-facing summary of one calibration design.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CalibrationSummary {
    /// Whether this result was restored from the project cache instead of computed in this
    /// session; staged and before/after mdat need a live design.
    #[serde(default)]
    pub cached: bool,
    /// Whether current project inputs differ from this result.
    pub stale: bool,
    /// Which input first differs: measurements, settings or target.
    pub stale_reason: Option<String>,
    /// Calibration mode used to compute this result.
    pub mode: Mode,
    /// Ultra-mode latency limit used to compute this result, in milliseconds.
    pub ultra_ms: f64,
    /// Values for the upstream verdict card.
    pub verdict: VerdictSummary,
    /// Per-channel before-and-after metrics.
    pub scorecard: Vec<ChannelScore>,
    /// Late 20–150 Hz energy before and after correction at every measured position.
    #[serde(default)]
    pub late_energy: Vec<LateEnergy>,
    /// Total filter latency in milliseconds.
    pub latency_ms: f64,
    /// Typed engine notes translated by the screen.
    pub notes: Vec<Note>,
    /// Notices produced by service adapters rather than the engine.
    #[serde(default)]
    pub notices: Vec<Notice>,
    /// Main-channel roles in design order; filter coefficients stay in Rust.
    pub main_roles: Vec<String>,
    /// Subwoofer roles in design order; filter coefficients stay in Rust.
    pub sub_roles: Vec<String>,
}
/// Values shown by the upstream `step_calibration.py` verdict card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct VerdictSummary {
    /// Share within ±1 dB before correction, in percent.
    pub within_1db_before_pct: f64,
    /// Share within ±1 dB after correction, in percent.
    pub within_1db_after_pct: f64,
    /// Low-band group-delay spread before correction, in milliseconds.
    pub low_band_time_spread_before_ms: f64,
    /// Low-band group-delay spread after correction, in milliseconds.
    pub low_band_time_spread_after_ms: f64,
    /// Delay added by correction, in milliseconds.
    pub added_delay_ms: f64,
    /// Across-position level spread after correction, in dB. Zero is a valid
    /// result. Requires at least two subs and two positions with every sub.
    #[serde(default)]
    pub position_spread_db: Option<f64>,
}
/// Before-and-after scorecard metrics for one speaker role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChannelScore {
    /// Internal speaker role.
    pub role: String,
    /// Metrics before correction.
    pub before: MetricsSummary,
    /// Metrics after correction.
    pub after: MetricsSummary,
}
/// Late 20–150 Hz energy for one main role at one measured position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LateEnergy {
    /// Internal speaker role.
    pub role: String,
    /// Measured position number.
    pub position: u32,
    /// Late-to-early energy before correction, in dB.
    pub before_db: f64,
    /// Late-to-early energy after correction, in dB.
    pub after_db: f64,
}
/// The upstream `Metrics` fields for one response.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MetricsSummary {
    /// Reference level from upstream `Metrics.level`, in dB.
    pub level: f64,
    /// Share within ±1 dB from 20 Hz, in percent.
    pub in1_20: f64,
    /// Share within ±2 dB from 20 Hz, in percent.
    pub in2_20: f64,
    /// Share within ±1 dB from 200 Hz, in percent.
    pub in1_200: f64,
    /// Share within ±2 dB from 200 Hz, in percent.
    pub in2_200: f64,
    /// Share within ±1 dB from 2,000 Hz, in percent.
    pub in1_2000: f64,
    /// Share within ±2 dB from 2,000 Hz, in percent.
    pub in2_2000: f64,
    /// Phase rotation from upstream `Metrics.turns`, in turns.
    pub turns: f64,
    /// Group-delay spread near 20 Hz, in milliseconds.
    pub gd_20: f64,
    /// Group-delay spread near 100 Hz, in milliseconds.
    pub gd_100: f64,
    /// Group-delay spread near 500 Hz, in milliseconds.
    pub gd_500: f64,
    /// Largest absolute 1/24-octave group-delay peak, in milliseconds.
    pub gd24_abs: f64,
    /// Frequency of the largest absolute group-delay peak, in Hz.
    pub gd24_abs_hz: f64,
    /// Largest signed 1/24-octave group-delay peak, in milliseconds.
    pub gd24_max: f64,
    /// Span of 1/24-octave group delay, in milliseconds.
    pub gd24_span: f64,
    /// Group-delay spread near 30 Hz, in milliseconds.
    pub gd_30: f64,
    /// Pre-ringing level from upstream `Metrics.pre_db`, in dB.
    pub pre_db: f64,
}
/// The screen-facing summary of one MIMO run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MimoSummary {
    /// Actual computation backend, retained with the result.
    #[serde(default)]
    pub compute: ComputeReport,
    /// Whether current calibration inputs differ from this MIMO result.
    pub stale: bool,
    /// Realization kind, `iir` or `fir`.
    pub kind: String,
    /// Upper support frequency in Hz.
    pub fsiso: f64,
    /// Number of generated support paths.
    pub support_count: usize,
    /// Total FIR-tap budget across all generated paths.
    pub fir_taps_total: usize,
    /// FIR support taps at each output rate, rounding each path separately.
    /// Empty for IIR. Recomputed from paths when restoring an older cache.
    #[serde(default)]
    pub fir_taps_by_rate: Vec<RateTaps>,
    /// Typed engine notes translated by the screen.
    pub notes: Vec<Note>,
    /// Notices produced by service adapters rather than the engine.
    #[serde(default)]
    pub notices: Vec<Notice>,
    /// Number of distinct input roles with at least one generated support path.
    pub input_count: usize,
    /// Per-channel metrics after MIMO at the main position.
    #[serde(default)]
    pub scorecard: Vec<MimoChannelScore>,
    /// Late 20–150 Hz energy after MIMO at every measured position.
    #[serde(default)]
    pub late_energy: Vec<MimoLateEnergy>,
}
/// Scorecard metrics after MIMO for one main role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MimoChannelScore {
    /// Internal speaker role.
    pub role: String,
    /// Metrics after the MIMO support contributions are added.
    pub after_mimo: MetricsSummary,
}
/// Late 20–150 Hz energy after MIMO for one main role and measured position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MimoLateEnergy {
    /// Internal speaker role.
    pub role: String,
    /// Measured position number.
    pub position: u32,
    /// Late-to-early energy after MIMO, in dB.
    pub after_mimo_db: f64,
}
/// Crossover candidates and the best value for each group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct XoRecommendation {
    /// Best crossover frequency in Hz for each speaker group.
    pub best: Vec<(String, f64)>,
    /// Evaluated crossover frequencies in Hz.
    pub candidates: Vec<f64>,
    /// The comparison behind `best`: groups in configuration order, each with
    /// one row per candidate in candidate order.
    #[serde(default)]
    pub table: Vec<XoGroupScores>,
}

/// One group's crossover candidates and how each scored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct XoGroupScores {
    /// Speaker group name.
    pub group: String,
    /// One row per candidate, in candidate order.
    pub rows: Vec<XoCandidateScore>,
}

/// How one crossover candidate scored for a group.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct XoCandidateScore {
    /// Crossover frequency in Hz.
    pub hz: f64,
    /// Position-weighted share of 20–200 Hz within ±1 dB of the target, in
    /// percent (higher is better).
    pub flat_pct: f64,
    /// Group-delay span over 20–100 Hz at the reference position, in ms
    /// (lower is better).
    pub gd_ms: f64,
    /// Late-to-early energy ratio over 20–150 Hz, in dB (lower is better).
    pub late_db: f64,
    /// `flat_pct` minus the group-delay and late-energy penalties (higher is
    /// better); `best` holds the candidate with the highest.
    pub score: f64,
}

/// The supported export bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ExportKind {
    /// CamillaDSP configuration and FIR coefficient WAV files.
    CamillaDsp,
    /// REW mdat containing the upstream staged responses.
    StagedMdat,
    /// REW mdat containing the original measurements, the correction results
    /// or both ([`ExportParams::mdat_scope`]; upstream's before-and-after mdat).
    BeforeAfterMdat,
    /// Per-channel filter values as text plus FIR WAV files (upstream
    /// `calibration.export_filter_text`). Results with RC only.
    FilterText,
    /// A complete Equalizer APO configuration: `config.txt`, the filter file
    /// and FIR WAV files (upstream `calibration.export_eqapo`). RC, BA and
    /// MIMO support paths, which upstream refuses (docs/DEVIATIONS.md F12).
    EqualizerApo,
    /// One complete impulse response and response CSV per reachable
    /// input-to-output path, including RC, BA, LFE and MIMO operations. The
    /// design runs at 48 kHz; the files are written at the project's output
    /// rate and at each extra rate asked for (ADR 0017, audit #155 TD-143).
    Convolution,
}

/// Scope decision for one export kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportAvailability {
    pub kind: ExportKind,
    pub block: Option<ExportBlock>,
    pub warning: Option<ExportWarning>,
}

/// Something to know about an otherwise available export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ExportWarning {
    /// MIMO is shown but has no support paths; the files carry no MIMO.
    MimoWithoutSupports,
}

/// The REW file name for one content scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MdatFileName {
    pub scope: MdatScope,
    pub name: String,
}

/// FIR length at an output sample rate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RateTaps {
    pub rate: u32,
    pub taps: usize,
}

/// Why a filter export cannot carry the current result (upstream
/// `calibration.filter_export_block`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ExportBlock {
    /// The result has subs (BA); filter text carries RC only.
    Subs,
    /// The result includes MIMO; filter text does not carry it.
    Mimo,
    /// The result was restored from the cache and is stale; mdat needs the measurements' spectra,
    /// so it must be recalibrated first.
    StaleCache,
}

impl ExportBlock {
    /// The `params.reason` value of an [`ErrorCode::ExportScope`] error.
    pub fn name(self) -> &'static str {
        match self {
            Self::Subs => "subs",
            Self::Mimo => "mimo",
            Self::StaleCache => "stale_cache",
        }
    }
}

/// Upstream `filter_export_block`: whether `kind` can carry a result with
/// subs (`has_subs`) and MIMO support paths (`has_mimo`). CamillaDSP, the
/// mdat exports, Equalizer APO and convolution carry everything; filter text
/// carries RC only (subs are checked first, as upstream). Upstream stops MIMO at
/// Equalizer APO as well; its writer already routes the support paths, and
/// `secs-filters/tests/eqapo_playback.rs` plays them through the engine
/// (DEVIATIONS F12). The service reports this decision to the screen.
pub fn filter_export_block(
    kind: ExportKind,
    has_subs: bool,
    has_mimo: bool,
) -> Option<ExportBlock> {
    match kind {
        ExportKind::FilterText if has_subs => Some(ExportBlock::Subs),
        ExportKind::FilterText if has_mimo => Some(ExportBlock::Mimo),
        _ => None,
    }
}

/// Whether an export format can carry the current result. Stale cached
/// calibration blocks mdat; filter formats retain [`filter_export_block`].
pub fn export_block(
    kind: ExportKind,
    has_subs: bool,
    has_mimo: bool,
    stale_cache: bool,
) -> Option<ExportBlock> {
    match kind {
        ExportKind::StagedMdat | ExportKind::BeforeAfterMdat if stale_cache => {
            Some(ExportBlock::StaleCache)
        }
        _ => filter_export_block(kind, has_subs, has_mimo),
    }
}
/// What the REW mdat export ([`ExportKind::BeforeAfterMdat`]) carries
/// (docs/DEVIATIONS.md F19). The file name says which: `원 측정` for the
/// measurements, `보정 결과` for the computed responses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MdatScope {
    /// The main position's before-and-after responses (upstream's file) and
    /// the original measurements of the other positions.
    #[default]
    All,
    /// The original measurements of every position, as stored; needs no
    /// correction result.
    Measurements,
    /// The computed responses at the main position only.
    Results,
}

/// Sample formats accepted by CamillaDSP's Wasapi backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum CamillaWasapiFormat {
    /// Signed 32-bit integer.
    #[serde(rename = "S32")]
    S32,
    /// Signed 24-bit integer.
    #[serde(rename = "S24")]
    S24,
    /// Signed 16-bit integer.
    #[serde(rename = "S16")]
    S16,
    /// 32-bit floating point.
    #[serde(rename = "F32")]
    F32,
}

impl CamillaWasapiFormat {
    /// CamillaDSP configuration spelling.
    pub fn name(self) -> &'static str {
        match self {
            Self::S32 => "S32",
            Self::S24 => "S24",
            Self::S16 => "S16",
            Self::F32 => "F32",
        }
    }
}

/// CamillaDSP capture backend. Channel counts come from the export plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum CamillaCaptureDevice {
    /// File placeholder compatible with the existing export.
    #[default]
    File,
    /// Windows Audio Session API capture.
    Wasapi {
        /// Endpoint name; absent selects the system default.
        device: Option<String>,
        /// Sample representation.
        format: CamillaWasapiFormat,
        /// Request exclusive access.
        exclusive: bool,
        /// Capture a playback endpoint in shared mode.
        loopback: bool,
    },
    /// ASIO capture. Requires CamillaDSP's ASIO build (`camilladsp-windows-asio`).
    Asio {
        /// ASIO driver name.
        device: String,
    },
}

/// CamillaDSP playback backend. Channel counts come from the export plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum CamillaPlaybackDevice {
    /// File placeholder compatible with the existing export.
    #[default]
    File,
    /// Windows Audio Session API playback.
    Wasapi {
        /// Endpoint name; absent selects the system default.
        device: Option<String>,
        /// Sample representation.
        format: CamillaWasapiFormat,
        /// Request exclusive access.
        exclusive: bool,
    },
    /// ASIO playback. Requires CamillaDSP's ASIO build (`camilladsp-windows-asio`).
    Asio {
        /// ASIO driver name.
        device: String,
    },
}

/// Capture and playback backends for a CamillaDSP export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct CamillaDevices {
    /// Capture backend.
    pub capture: CamillaCaptureDevice,
    /// Playback backend.
    pub playback: CamillaPlaybackDevice,
}

/// The export bundle and destination folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportParams {
    /// Export bundle to write.
    pub kind: ExportKind,
    /// Destination folder path. An empty path uses the project's export folder
    /// and applies the upstream timestamped subfolder convention.
    pub folder: String,
    /// What the REW mdat carries; absent means [`MdatScope::All`]. Only
    /// [`ExportKind::BeforeAfterMdat`] takes it; other kinds refuse it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mdat_scope: Option<MdatScope>,
    /// Optional stable export name. Named exports replace the matching bundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub design_name: Option<String>,
    /// Optional CamillaDSP Windows backends. File placeholders are the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub camilla_devices: Option<CamillaDevices>,
    /// Additional convolution output rates. Other export kinds refuse a non-empty list.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub extra_rates: Vec<u32>,
}
/// Files written by a completed export job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportResult {
    /// Paths of all files written by the exporter.
    pub files: Vec<String>,
    /// Sample rate of the files in Hz. REW mdat always reports 48000.
    pub output_rate: u32,
    /// Notices about how the export went, such as an output rate that could
    /// not be read from the device or a side mdat that was left alone.
    #[serde(default)]
    pub notes: Vec<Notice>,
    /// Actual export folder written by the job.
    pub folder: String,
    /// Whether the exported calibration differed from current project inputs.
    pub stale: bool,
}

// P28 host, live-monitor, watch and export-folder types. Keep this block
// contiguous so the parallel M5 IPC additions merge without interleaving.
/// Optional suggested name for a save dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct DialogSuggestedParams {
    /// Suggested file name.
    pub suggested: String,
}
/// Optional starting folder for a folder picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct DialogPickFolderParams {
    /// Starting folder, when known.
    pub start: Option<String>,
}
/// The kind of file a host save dialog accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SaveFileKind {
    /// UTF-8 patch-sheet CSV.
    PatchSheet,
    /// Target-curve JSON.
    Target,
}
/// Typed save-file dialog parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DialogSaveFileParams {
    /// File type and filter.
    pub kind: SaveFileKind,
    /// Suggested file name.
    pub suggested: String,
}
/// The kind of file a host open dialog accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum OpenFileKind {
    /// Target-curve JSON.
    Target,
    /// Microphone response calibration text (`.txt`, `.cal` or `.frd`).
    MicCalibration,
    /// CamillaDSP executable selected for managed launching.
    CamillaExe,
}

impl OpenFileKind {
    /// File-dialog filter names and extensions in display order.
    pub fn filters(self, os: &str) -> &'static [(&'static str, &'static [&'static str])] {
        match self {
            Self::Target => &[("Target curve", &["json"])],
            Self::MicCalibration => &[
                ("Mic calibration", &["txt", "cal", "frd"]),
                ("All files", &["*"]),
            ],
            Self::CamillaExe if os == "windows" => &[("Executable", &["exe"])],
            Self::CamillaExe => &[],
        }
    }

    /// Project-file filters shared by open and save dialogs.
    pub fn project_filters() -> &'static [(&'static str, &'static [&'static str])] {
        &[("SECS project", &["secs"])]
    }

    /// Measurement-import filters in display order.
    pub fn measurement_filters() -> &'static [(&'static str, &'static [&'static str])] {
        &[
            ("Measurements", &["mdat", "liveproject"]),
            ("REW measurement", &["mdat"]),
            ("Dirac Live project", &["liveproject"]),
        ]
    }
}

/// Typed open-file dialog parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DialogOpenFileParams {
    /// File type and filter.
    pub kind: OpenFileKind,
}
/// Folder to reveal in the operating-system file manager.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenFolderParams {
    /// Folder path.
    pub path: String,
}
/// What a level monitor checks before it starts. The monitor shows the input
/// level only; `level_play` plays a role while it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct LevelMonitorStartParams {
    /// Speaker role that must be in the measurement plan. The start fails when
    /// it is not, and nothing is played either way.
    pub role: Option<String>,
}
/// Role and output level for one 2.5-second level-check burst.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LevelPlayParams {
    /// Internal speaker role.
    pub role: String,
    /// Master output level in dBFS.
    pub master_dbfs: f64,
}
/// Export base-folder update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportFolderSetParams {
    /// Absolute folder path to store in the open project. An empty one
    /// returns to the default folder.
    pub folder: String,
}
/// Current export base folder and whether it came from project storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportFolderResult {
    /// Export base folder.
    pub folder: String,
    /// True when `extra.export.folder` supplied this value.
    pub stored: bool,
}

// Measurement request and response types.
/// A validated microphone calibration file selected for the open project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MicCalibrationFile {
    /// File name as selected by the user.
    pub name: String,
    /// Full selected path; the project retains the decoded text separately.
    pub path: String,
    /// miniDSP serial number from `SERNO`, when present.
    pub serial: Option<String>,
    /// USB microphone sensitivity factor in dB.
    pub sens_factor_db: Option<f64>,
    /// Analog input gain from `AGain`, in dB.
    pub analog_gain_db: Option<f64>,
    /// Analog microphone sensitivity at 94 dB SPL, in dBFS.
    pub sensitivity_dbfs: Option<f64>,
    /// Quoted metadata lines other than the sensitivity header.
    pub notes: Vec<String>,
    /// Number of frequency-response points.
    pub points: u32,
    /// Lowest tabulated frequency in Hz.
    pub min_hz: f64,
    /// Highest tabulated frequency in Hz.
    pub max_hz: f64,
    /// Whether any response point includes phase.
    pub has_phase: bool,
}
/// Selected microphone calibration and recorded-measurement attachment counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MicCalibrationStatus {
    /// The project's selected file, or absent when none is selected.
    pub file: Option<MicCalibrationFile>,
    /// Recorded position-role pairs whose sidecar attaches a `meterCal` curve.
    pub attached: u32,
    /// Sweep measurements without a `meterCal` curve that can receive the file.
    pub attachable: u32,
}
/// A microphone calibration file selected by full path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MicCalibrationSetParams {
    /// Full path selected by the user.
    pub path: String,
}

/// Measurement methods available on this host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct MeasureMethodsResult {
    /// Stable identifiers for available measurement methods.
    pub methods: Vec<String>,
    /// Native endpoints with their channel counts.
    pub native_devices: Vec<MeasureDevice>,
    /// Native enumeration failure, without hiding the other methods.
    pub native_error: Option<IpcError>,
    /// REW process, API, and license status.
    pub rew: RewStatusResult,
    /// Positions present in the unmodified sample room.
    pub mock_positions: Vec<i64>,
    /// Roles present in the unmodified sample room.
    pub mock_roles: Vec<String>,
}
/// An enumerated native audio endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MeasureDevice {
    /// Backend endpoint identifier.
    pub id: String,
    /// Backend endpoint display name.
    pub name: String,
    /// Maximum number of input channels.
    pub input_channels: usize,
    /// Maximum number of output channels.
    pub output_channels: usize,
}
/// Measurement method and device settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct MeasureConfigureParams {
    /// Measurement method identifier.
    pub method: String,
    /// Optional input device identifier.
    pub input_device: Option<String>,
    /// Optional output device identifier.
    pub output_device: Option<String>,
    /// Optional one-based input channel number.
    pub input_channel: Option<u16>,
    /// One-based output channels in measurement-plan role order; empty preserves wiring.
    #[serde(default)]
    pub output_channels: Vec<u16>,
    /// Optional sweep length in samples.
    pub sweep_length: Option<usize>,
    /// Optional sweep repetition count; allowed values are 1, 2, 4 and 8.
    pub repetitions: Option<u8>,
    /// Optional sweep level in dBFS.
    pub sweep_level_dbfs: Option<f64>,
    /// Optional timing-reference mode.
    pub timing: Option<String>,
    /// Optional one-based loopback input channel.
    pub loopback_input_channel: Option<u16>,
    /// Optional acoustic timing-reference output channel.
    pub timing_ref_output: Option<u16>,
    /// Optional share preference: auto, exclusive, or shared.
    pub share_mode: Option<String>,
    /// Optional absolute path of the REW executable to start instead of the
    /// installed one; an empty string clears it (audit #186 TD-221). It is
    /// stored in this computer's app settings, which alone decide what starts,
    /// and noted in the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rew_executable: Option<String>,
}
/// The active measurement settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct MeasureConfigResult {
    /// Active measurement method identifier.
    pub method: String,
    /// Active sweep level in dBFS.
    pub sweep_level_dbfs: Option<f64>,
    /// Active input endpoint identifier; empty selects the default.
    pub input_device: String,
    /// Active output endpoint identifier; empty selects the default.
    pub output_device: String,
    /// One-based microphone input channel.
    pub input_channel: u16,
    /// Roles in the same order as output_channels.
    pub roles: Vec<String>,
    /// One-based output channels in measurement-plan role order.
    pub output_channels: Vec<u16>,
    /// Sweep length in samples.
    pub sweep_length: usize,
    /// Active repetition count after timing-reference normalization.
    pub repetitions: u8,
    /// Sweep sample rate in Hz.
    pub sample_rate: u32,
    /// Supported sweep lengths in samples, including the stored choice even if it exceeds the native playback budget.
    pub sweep_lengths: Vec<usize>,
    /// Timing-reference mode.
    pub timing: String,
    /// Optional one-based loopback input channel.
    pub loopback_input_channel: Option<u16>,
    /// Optional acoustic timing-reference output channel.
    pub timing_ref_output: Option<u16>,
    /// Share preference: auto, exclusive, or shared.
    pub share_mode: String,
    /// The REW executable the project names, when it names one. Never started:
    /// a project file can come from someone else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rew_executable: Option<String>,
    /// The REW executable chosen on this computer, the one `rew_launch` starts
    /// instead of the installed REW.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rew_executable_local: Option<String>,
}
/// Recording status and upstream source values for one arranged position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PositionRecord {
    /// One-based arranged position number.
    #[ts(type = "number")]
    pub position: i64,
    /// Whether every planned role is recorded at this position.
    pub done: bool,
    /// Planned roles that have a recording at this position.
    pub roles: Vec<String>,
    /// Source file/value by recorded role; native and REW sweeps use `measured`.
    pub sources: BTreeMap<String, String>,
}
/// Recording status for the complete measurement arrangement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MeasurementRecordsResult {
    /// One entry per arranged position.
    pub records: Vec<PositionRecord>,
}
/// Stored level-check readings, keyed by measurement role (upstream `extra['levels']`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LevelsResult {
    /// Measured input level in dBFS by role: the meter reading while that channel played.
    pub levels: BTreeMap<String, f64>,
    /// Measured sound-pressure level in dB SPL by role.
    pub spl: BTreeMap<String, f64>,
}
/// The measurement position to record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MeasurePositionParams {
    /// One-based measurement position number.
    pub position: i64,
}
/// The measurement position to clear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PositionClearParams {
    /// One-based measurement position number.
    pub position: i64,
}
/// A service-issued undo token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UndoParams {
    /// Opaque service-issued undo token.
    pub token: String,
}
/// An undo token and the project state it restores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UndoResult {
    /// Opaque token for the inverse action.
    pub token: String,
    /// Project state after the action.
    pub project: ProjectInfo,
}
/// Whether REW is running, reachable, and licensed as Pro.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct RewStatusResult {
    /// Whether an REW process is running.
    pub running: bool,
    /// Whether the REW API responds.
    pub reachable: bool,
    /// Observed automatic-sweep license state: unknown until success or rejection.
    pub pro: Option<bool>,
}
/// A requested REW audio driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RewDriverSetParams {
    /// Driver name as REW reports it (`ASIO` or `Java`).
    pub driver: String,
}
/// Facts from REW, distinct from project-stored measurement preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct RewInfoResult {
    /// The file `rew_launch` starts: the one chosen on this computer, else the installed REW.
    pub executable_path: Option<String>,
    pub running: bool,
    pub reachable: bool,
    pub version: Option<String>,
    /// REW's current audio driver, or null when it could not be read.
    pub driver: Option<String>,
    /// Observed automatic-sweep license state: unknown until success or rejection.
    pub pro: Option<bool>,
    /// REW's current input device, read from its own audio preferences.
    pub input_device: Option<String>,
    /// REW's current output device, read from its own audio preferences.
    pub output_device: Option<String>,
    /// REW's current input channel name.
    pub input: Option<String>,
    pub blocking: Option<bool>,
    /// Empty means no file loaded; null means unknown or per-input calibration.
    pub input_calibration_file: Option<String>,
    pub input_devices: Option<Vec<RewDeviceInfo>>,
    pub output_devices: Option<Vec<RewDeviceInfo>>,
    pub input_channel_names: Option<Vec<String>>,
    pub sample_rate: Option<f64>,
    pub sweep: Option<RewSweepInfo>,
    pub level_dbfs: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RewDeviceInfo {
    pub id: String,
    pub name: String,
    pub channels: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RewSweepInfo {
    pub start_hz: Option<f64>,
    pub end_hz: Option<f64>,
    pub length: Option<String>,
}

/// The REW mdat file to scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MdatScanParams {
    /// Source `.mdat` file path.
    pub path: String,
}
/// Measurements, suggested assignments, and problem codes found in an mdat file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct MdatScanResult {
    /// Measurements in file order, including assignment guesses.
    pub measurements: Vec<MdatScanMeasurement>,
    /// Suggested measurement-to-role assignments.
    pub suggestions: Vec<MdatAssignment>,
    /// Stable problem codes and template parameters.
    pub problems: Vec<Notice>,
}
/// One scanned measurement with an unambiguous row identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MdatScanMeasurement {
    /// Zero-based row index, also usable when titles repeat.
    pub index: usize,
    /// Original measurement title.
    pub title: String,
    /// Suggested internal role, or no assignment.
    pub role: Option<String>,
    /// Guessed one-based measurement position.
    pub position: i64,
    /// Whether the title explicitly names a position, including position 1.
    pub position_tagged: bool,
    /// Low-band classifier result, absent when no IR is available.
    pub looks_like_sub: Option<bool>,
}
/// An mdat measurement assigned to a speaker role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MdatAssignment {
    /// Measurement title from the mdat file.
    pub measurement: String,
    /// Internal speaker role.
    pub role: String,
    /// Optional zero-based row index to disambiguate repeated titles.
    pub index: Option<usize>,
    /// Optional per-row position overriding the import destination.
    pub position: Option<i64>,
}
/// An mdat file, its assignments, and destination position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MdatImportParams {
    /// Source `.mdat` file path.
    pub path: String,
    /// Accepted measurement-to-role assignments.
    pub assignments: Vec<MdatAssignment>,
    /// Destination measurement position number.
    pub position: i64,
}

// Project editing request and response types.
/// A filesystem path used by a project editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PathParams {
    /// File system path chosen by the user.
    pub path: String,
}
/// A path written by an editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PathResult {
    /// File system path that was written.
    pub path: String,
}
/// A preset change which may need measurement-clearing confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigPresetParams {
    /// Preset name (`2.0`, `2.1`, `2.2`, `4.0`, `4.1`, `4.2`, `5.1`, `7.1`, `7.1.4`, `9.1.6`, or `custom` for an empty layout).
    pub preset: String,
    /// Clears existing measurements; without it a project with measurements answers `confirm_required` (U5).
    #[serde(default)]
    pub confirm: bool,
}
/// A sub-count change which may need measurement-clearing confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigSubCountParams {
    /// Number of subwoofers, 0 to 8.
    pub count: i64,
    /// Clears existing measurements; without it a project with measurements answers `confirm_required` (U5).
    #[serde(default)]
    pub confirm: bool,
}
/// One speaker index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigIndexParams {
    /// Speaker index in `ConfigResult.speakers`.
    pub index: usize,
}
/// Optional edits to one speaker or one of its bands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigSetSpeakerParams {
    /// Speaker index in `ConfigResult.speakers`.
    pub index: usize,
    /// New role code; a sub role forces a single SUB band (`step2_config.py:988-1002`).
    pub role: Option<String>,
    /// New size: `small` (crossover applied) or `large` (full range).
    pub size: Option<String>,
    /// Band the output and polarity edits apply to; absent means the first band.
    pub band_index: Option<usize>,
    /// New measurement output channel (1-based).
    pub out: Option<i64>,
    /// New polarity: `+` normal or `-` inverted.
    pub pol: Option<String>,
}
/// One configured output band.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigBand {
    /// Band name: `FULL`, `LF`, `MF`, `HF` or `SUB`.
    pub band: String,
    /// Measurement output channel (1-based).
    pub out: i64,
    /// Polarity: `+` normal or `-` inverted.
    pub pol: String,
}
/// One configured speaker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigSpeaker {
    /// Role code (`L`, `C`, `SW1`, `Tfl`, ...).
    pub role: String,
    /// `small` (crossover applied) or `large` (full range); subs are `sub`.
    pub size: String,
    /// Bands in order; one band unless bi-amped.
    pub bands: Vec<ConfigBand>,
}
/// One upstream speaker group in upstream order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigGroup {
    /// Stable presentation group id: front, center, sub, surround, back, wide, top, height or other.
    pub id: String,
    /// Upstream group name used as the project and crossover-map key.
    pub key: String,
    /// Indices into `ConfigResult.speakers` that belong to this group.
    pub speaker_indices: Vec<usize>,
}
/// Values derived from the complete speaker configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigSummary {
    /// Number of speakers.
    pub speaker_count: usize,
    /// Number of measurement outputs in use.
    pub outputs: Vec<i64>,
    /// Highest output channel in use.
    pub max_channel: i64,
    /// Number of output channels used twice or more.
    pub duplicate_outputs: Vec<i64>,
    /// Number of subwoofers.
    pub sub_count: usize,
}
/// Screen-facing editable speaker configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigResult {
    /// Speakers in table order.
    pub speakers: Vec<ConfigSpeaker>,
    /// Preset name, or `custom` after any manual edit.
    pub preset: String,
    /// Measurement output device name (`config.device`).
    pub device: String,
    /// Table group header rows in upstream order.
    pub groups: Vec<ConfigGroup>,
    /// Counts the summary line shows.
    pub summary: ConfigSummary,
}
/// Configuration after a destructive edit and its optional inverse token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConfigMutationResult {
    /// The configuration after the edit.
    pub config: ConfigResult,
    /// Token for `undo` when the edit cleared measurements (U5).
    pub undo_token: Option<String>,
}
/// Output sample-rate selection stored with a DSP profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum OutputRateChoice {
    /// Resolve the rate from the default output endpoint when exporting.
    Auto,
    /// Always export at this rate in Hz.
    Fixed(u32),
}

/// The manually editable DSP profile fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DspFields {
    /// Output sample rate.
    pub output_rate: OutputRateChoice,
    /// Whether this profile permits changing the output rate.
    pub output_rate_editable: bool,
    /// FIR taps per channel.
    pub fir_taps: i64,
    /// Total FIR taps the DSP can run across channels.
    pub fir_budget: i64,
    /// IIR (PEQ) bands per channel.
    pub iir_bands: i64,
    /// All-pass bands per channel.
    pub allpass_bands: i64,
    /// Bass-management path delays the DSP offers.
    pub bm_path_delays: i64,
}
/// One DSP preset in the built-in table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DspPreset {
    /// Preset key (`camilla`, `tesira`, `tesira_forte`, `qsys`, `minidsp`, `custom`).
    pub key: String,
    /// Device name shown in the device list.
    pub name: String,
    /// The preset's filter resources.
    pub fields: DspFields,
}
/// A preset selection or a complete manual edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct DspSetParams {
    /// Selects a preset; absent with `fields` set means a manual edit.
    pub preset: Option<String>,
    /// Manual values; any manual edit makes the profile `custom`.
    pub fields: Option<DspFields>,
}
/// Editable DSP state and derived resolution values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DspResult {
    /// Current profile key.
    pub profile: String,
    /// Current device name.
    pub name: String,
    /// Current filter resources.
    pub fields: DspFields,
    /// Every preset, for the device list.
    pub presets: Vec<DspPreset>,
    /// FIR window length the taps give, in ms (note line).
    pub window_ms: f64,
    /// Frequency resolution the taps give, in Hz (note line).
    pub resolution_hz: f64,
}
/// Measurement timing-reference settings stored under `extra.devices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LayoutTiming {
    /// Timing reference: `acoustic`, `loopback` or `none`.
    pub reference: String,
    /// Reference speaker role for the acoustic reference (default `R`).
    pub role: String,
    /// Reference output channel for the loopback reference (1-based).
    pub output: i64,
}
/// One measurement microphone point in centimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LayoutPoint {
    /// Position number; 1 is the listening position.
    pub position: usize,
    /// Left-right offset from the centre seat, in cm (`layout_map.py`).
    pub x_cm: f64,
    /// Front-back offset from the centre seat, in cm (`layout_map.py`).
    pub y_cm: f64,
    /// Height step: 0 at ear height, +1 or -1 for ±20 cm.
    pub height: i8,
}
/// One supported measurement arrangement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LayoutArrangement {
    /// Number of positions: 1, 9, 13 or 17.
    pub count: usize,
    /// Microphone points of this arrangement.
    pub points: Vec<LayoutPoint>,
}
/// Editable arrangement and measurement options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LayoutResult {
    /// Chosen arrangement (`extra['array']`).
    pub count: usize,
    /// Start delay before each position as stored (`extra['start_delay']`):
    /// one of [`crate::rules::START_DELAYS`], `끄기` or `5 초` to `15 초`.
    pub start_delay: String,
    /// Timing reference and its reference speaker or output.
    pub timing: LayoutTiming,
    /// Every arrangement with its geometry, for the cards and maps.
    pub arrangements: Vec<LayoutArrangement>,
}
/// Optional arrangement and timing edits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct LayoutSetParams {
    /// New arrangement; changing it clears measurements (U5).
    pub count: Option<usize>,
    /// New start delay, one of [`crate::rules::START_DELAYS`]; any other
    /// value answers `invalid_request` (field `start_delay`).
    pub start_delay: Option<String>,
    /// New timing reference.
    pub timing: Option<LayoutTiming>,
    /// Clears existing measurements; without it a project with measurements answers `confirm_required` (U5).
    #[serde(default)]
    pub confirm: bool,
}
/// Arrangement after editing and its optional inverse token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LayoutMutationResult {
    /// The arrangement and options after the edit.
    pub layout: LayoutResult,
    /// Token for `undo` when the edit cleared measurements (U5).
    pub undo_token: Option<String>,
}
/// Position-duration estimate from upstream step 4 semantics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PositionEstimateResult {
    /// Number of positions in the arrangement.
    pub positions: usize,
    /// Estimated time per position, in seconds (`step4_layout.position_seconds`).
    pub per_position_seconds: f64,
    /// Estimated time for every position, without moving the microphone, in seconds.
    pub total_seconds: f64,
}
/// Target control points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TargetPointsParams {
    /// Target points as (Hz, dB); clamped to 10–24000 Hz and ±30 dB, at least two.
    pub points: Vec<(f64, f64)>,
}
/// One built-in target preset selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TargetPresetParams {
    /// Target preset: `default`, `flat`, `harman` or `cinema`.
    pub preset: String,
}
/// Target curve, selected preset, and built-in preset table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TargetResult {
    /// Target points as (Hz, dB).
    pub points: Vec<(f64, f64)>,
    /// Preset name, or absent when the points were edited (custom).
    pub preset: Option<String>,
    /// Preset names and points, in the order the screen offers them.
    pub presets: Vec<(String, Vec<(f64, f64)>)>,
}
/// Complete calibration settings replacement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CalibrationSettingsParams {
    /// The complete calibration settings to store.
    pub settings: CalibrationSettings,
}
/// Mode whose numeric specification should be returned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ModeSpecParams {
    /// Correction mode: `zero`, `mixed`, `linear` or `ultra`.
    pub mode: Mode,
    /// Latency limit for the ultra mode, in ms.
    pub ultra_ms: Option<f64>,
    /// Whether MIMO support paths use FIR instead of IIR.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mimo_fir: Option<bool>,
}
/// Presentation-neutral values underlying the upstream mode specification line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ModeSpecResult {
    /// Room-correction filters: `iir` (IIR only) or `iir_fir` (IIR plus FIR).
    pub rc_filter: String,
    /// FIR taps the mode uses (0 without FIR).
    pub fir_taps: usize,
    /// Channel FIR taps at each supported output rate.
    pub fir_taps_by_rate: Vec<RateTaps>,
    /// PEQ bands per channel, when the mode uses IIR.
    pub peq_bands: Option<usize>,
    /// MIMO support filter kind (`fir` when requested, otherwise `iir`).
    pub mimo_filter: String,
    /// Delay the FIR may add ahead of the main arrival (`lift_ms`), in ms.
    pub lift_ms: f64,
    /// Octave fraction of the excess-phase smoothing (6, or 24 in linear and ultra modes).
    pub phase_frac: f64,
    /// Upper latency bound of the mode, in ms.
    pub max_latency_ms: f64,
}
/// Application theme preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AppTheme {
    /// Follow the operating-system preference.
    #[default]
    System,
    /// Always use the light theme.
    Light,
    /// Always use the dark theme.
    Dark,
}
/// The skin set the screen draws with (docs/skins, ADR 0010).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AppSkin {
    /// The instrument skin: the default tokens.
    #[default]
    Default,
    /// Hardware Rack: a 19-inch rack faceplate.
    Rack,
    /// Signal Matrix: a routing board of cells on a grid.
    Matrix,
}
/// The logo on the rail and the window (docs/DEVIATIONS.md U12). The
/// installed program's own icon is always `Expert`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AppIcon {
    /// "전문가 모드": upstream's confirmed logo (`logo_b8.svg`).
    #[default]
    Expert,
    /// "킹반인 모드": SECS 2R's own logo (`apps/secs2r/icons/logo/civilian.svg`),
    /// a measured response and its correction on the target.
    Civilian,
}
/// Opt-in loopback API settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LocalApiSettings {
    /// Whether the app starts the local API server.
    pub enabled: bool,
    /// Loopback TCP port; zero asks the operating system for a free port.
    pub port: u16,
}
impl Default for LocalApiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: crate::local_api::DEFAULT_PORT,
        }
    }
}

/// How far SECS 2R controls one application target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ApplyLevel {
    /// Only write ordinary export files.
    #[default]
    Files,
    /// Apply on explicit request while the app is running.
    Apply,
    /// Keep the applied design active through the managed service.
    Manage,
}

/// CamillaDSP application settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CamillaApply {
    /// Selected control level.
    pub level: ApplyLevel,
    /// Plain websocket address in `host:port` form.
    pub address: String,
    /// CamillaDSP executable selected by the user for managed operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exe_path: Option<String>,
}
impl Default for CamillaApply {
    fn default() -> Self {
        Self {
            level: ApplyLevel::Files,
            address: "127.0.0.1:1234".into(),
            exe_path: None,
        }
    }
}

/// Equalizer APO application settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EqApoApply {
    /// Selected control level.
    pub level: ApplyLevel,
}

/// Settings for applying designs to external processors.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApplySettings {
    /// CamillaDSP settings.
    pub camilla: CamillaApply,
    /// Equalizer APO settings.
    pub eqapo: EqApoApply,
}

/// Optional device choices for a CamillaDSP application export.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApplyCamillaParams {
    /// Capture and playback choices; absent keeps file placeholders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub camilla_devices: Option<CamillaDevices>,
}

/// Equalizer APO edition detected from its installed path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EqApoVariant {
    /// The SourceForge Equalizer APO release.
    Official,
    /// EqualizerAPO-XT.
    Xt,
    /// An installation whose path does not identify either edition.
    Unknown,
}

/// Equalizer APO installation values supplied by the operating-system adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EqApoInstall {
    /// Equalizer APO configuration directory.
    pub config_path: String,
    /// Equalizer APO installation directory.
    pub install_path: String,
    /// Detected edition.
    pub variant: EqApoVariant,
}

/// State of SECS 2R's managed lines in Equalizer APO's `config.txt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum IncludeState {
    /// No managed marker exists.
    Absent,
    /// The marker and include line form one intact pair.
    Present,
    /// A marker exists without exactly one intact include pair.
    Damaged,
}

/// One CamillaDSP process kept running by the host service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ManagedCamilla {
    pub exe_path: String,
    pub config_path: String,
    pub port: u16,
    pub design_id: String,
}

/// One Equalizer APO include kept intact by the host service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ManagedEqApo {
    pub config_path: String,
    pub design_id: String,
}

/// Targets persisted by the host service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HostManaged {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub camilla: Option<ManagedCamilla>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub eqapo: Option<ManagedEqApo>,
    /// Interactive session that selected these targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(skip)]
    pub owner_session_id: Option<u32>,
    /// Stable SID bytes of that session's user token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(skip)]
    pub owner_user_sid: Option<String>,
}

/// A processor the host service can manage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HostTarget {
    Camilla,
    Eqapo,
}

/// What the managed-host pipe understands, reported in [`HostStatus::protocol`].
///
/// 1 added [`HostRequest::ReleaseTarget`]. The app is updated before the
/// service it talks to, and a service of protocol 0 closes the pipe on a
/// request it does not know, which its client can only take for a service that
/// hangs. Read the status first, and raise this number with every new request.
pub const HOST_PROTOCOL: u32 = 1;

/// A request sent over the local managed-host pipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
#[ts(export)]
pub enum HostRequest {
    Status,
    SetManaged(HostManaged),
    StopManaging,
    /// Stops managing one target and leaves the other as it is.
    ReleaseTarget {
        target: HostTarget,
    },
    Log {
        lines: u32,
    },
    /// Replaces the service with the signed `secs2r-host.exe` next to
    /// `secs2r-host.json` in `from_dir` (ADR 0020).
    UpdateSelf {
        from_dir: String,
    },
}

/// One JSON Lines entry from the managed host log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HostLogLine {
    /// UTC timestamp in RFC 3339 form.
    pub timestamp: String,
    /// Stable machine-readable event name.
    pub event: String,
    /// Event-specific string values such as a PID, path, or reason.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
}

impl HostLogLine {
    #[must_use]
    pub fn new(
        timestamp: String,
        event: HostLogEvent,
        fields: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        let fields: BTreeMap<_, _> = fields.into_iter().collect();
        debug_assert!(
            event
                .fields()
                .iter()
                .all(|field| fields.contains_key(*field)),
            "{event:?} without one of {:?}: {fields:?}",
            event.fields()
        );
        Self {
            timestamp,
            event: event.name().to_owned(),
            fields,
        }
    }
}

/// Why a managed CamillaDSP process is not simply running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ManagedProcessState {
    Running,
    BackingOff { until: String },
    GivenUp { reason: String },
    Stopped,
    NoSession,
    OtherUser,
}

/// Current CamillaDSP supervision state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ManagedProcess {
    pub state: ManagedProcessState,
    #[ts(type = "number | null")]
    pub pid: Option<u32>,
    pub restarts_in_window: u32,
}

impl Default for ManagedProcess {
    fn default() -> Self {
        Self {
            state: ManagedProcessState::Stopped,
            pid: None,
            restarts_in_window: 0,
        }
    }
}

/// Status returned by the managed host service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HostStatus {
    pub version: String,
    /// The service's [`HOST_PROTOCOL`]; 0 from a service older than the field.
    #[serde(default)]
    #[ts(skip)]
    pub protocol: u32,
    pub managed: HostManaged,
    pub camilla: ManagedProcess,
    pub eqapo_include: IncludeState,
    pub last_repair: Option<String>,
    /// Why the service cannot look after Equalizer APO's lines now: the last
    /// repair failed, or `config.txt` is not being watched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub eqapo_error: Option<String>,
}

/// One response returned over the local managed-host pipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
#[ts(export)]
pub enum HostResponse {
    Status(Box<HostStatus>),
    Ok,
    Log(Vec<HostLogLine>),
    Error(IpcError),
}

/// Windows service state visible to the app before a pipe call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ServiceState {
    #[default]
    NotInstalled,
    Stopped,
    Running,
    Unreachable,
}

/// How the running CamillaDSP configuration compares with the current result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum DesignMatch {
    /// The title and embedded identity match the current design.
    This { design_id: String },
    /// CamillaDSP runs another titled configuration.
    Other { title: String },
    /// There is not enough information to identify the running design.
    Unknown,
}

/// CamillaDSP status mirrored from the platform-neutral application client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CamillaStatus {
    pub version: String,
    pub state: String,
    pub stop_reason: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub config_path: Option<String>,
    pub capture_rate: Option<u32>,
    #[ts(type = "number | null")]
    pub clipped_samples: Option<u64>,
    pub processing_load_pct: Option<f64>,
    pub playback_peak_db: Option<Vec<f64>>,
}

/// Reachability and running design reported by CamillaDSP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CamillaApplyStatus {
    pub reachable: bool,
    pub error: Option<IpcError>,
    pub status: Option<CamillaStatus>,
    pub design: DesignMatch,
}

/// Installed and applied state of Equalizer APO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EqApoApplyStatus {
    pub installed: bool,
    pub variant: EqApoVariant,
    pub config_path: Option<String>,
    /// `absent` when `error` says that `config.txt` could not be read.
    pub include: IncludeState,
    pub applied_design_id: Option<String>,
    /// Why this installation's configuration could not be read. CamillaDSP and
    /// the managed service answer for themselves beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<IpcError>,
}

/// Current state of both application targets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApplyStatus {
    pub camilla: CamillaApplyStatus,
    pub eqapo: EqApoApplyStatus,
    /// Windows managed-host service state.
    #[serde(default)]
    pub host: ServiceState,
    /// Detailed host state when the service is running and reachable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host_status: Option<Box<HostStatus>>,
    /// Design ID of the current result, absent without one; the screen
    /// compares Equalizer APO's `applied_design_id` with it.
    #[serde(default)]
    pub current_design_id: Option<String>,
}

/// Result of applying an exported design.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ApplyOutcome {
    /// The target accepted the design.
    Applied,
    /// No CamillaDSP was running; the managed host will start it with the design.
    HandedOver,
    /// CamillaDSP rejected reload and the previous path was restored.
    RolledBack { error: IpcError },
}

/// Completed application job result, including notices from the export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApplyResult {
    pub outcome: ApplyOutcome,
    pub design_id: String,
    pub folder: String,
    pub stale: bool,
    #[serde(default)]
    pub notes: Vec<Notice>,
}

/// Application-local settings, independent of an open project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AppSettings {
    /// Application-local compute preference; never stored in an upstream project.
    #[serde(default)]
    pub compute: ComputePreference,
    /// Screen language: `ko`, `en` or `ru`.
    pub language: String,
    /// Application theme preference.
    #[serde(default)]
    pub theme: AppTheme,
    /// Logo on the rail and the window.
    #[serde(default)]
    pub icon: AppIcon,
    /// Skin set the screen draws with.
    #[serde(default)]
    pub skin: AppSkin,
    /// Opt-in loopback API server.
    #[serde(default)]
    pub local_api: LocalApiSettings,
    /// Applying designs to CamillaDSP and Equalizer APO.
    #[serde(default)]
    pub apply: ApplySettings,
    /// When to look for and install new releases.
    #[serde(default)]
    pub updates: UpdatePolicy,
    /// Recompute stale recommendations and calibration after edits (ADR 0029).
    #[serde(default)]
    pub auto_refresh: bool,
    /// Recently opened project paths, newest first (at most 10).
    pub recent_projects: Vec<String>,
    /// Last window size in logical pixels.
    pub last_window_size: Option<(u32, u32)>,
    /// REW executable to start instead of the installed one. Only
    /// `measure_configure` changes it; `app_settings_set` keeps the stored one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rew_executable: Option<String>,
}
impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: "en".into(),
            compute: ComputePreference::Auto,
            theme: AppTheme::System,
            icon: AppIcon::Expert,
            skin: AppSkin::Default,
            local_api: LocalApiSettings::default(),
            apply: ApplySettings::default(),
            updates: UpdatePolicy::Auto,
            auto_refresh: false,
            recent_projects: Vec::new(),
            last_window_size: None,
            rew_executable: None,
        }
    }
}
/// Complete application-local settings replacement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AppSettingsParams {
    /// The complete app settings to store.
    pub settings: AppSettings,
}

/// When SECS 2R looks for and installs new releases (ADR 0020).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum UpdatePolicy {
    /// Check, download in the background and install when the app closes.
    #[default]
    Auto,
    /// Check and report a newer release; download only on request.
    Notify,
    /// Never contact the release server.
    Off,
}

/// When a downloaded release is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum UpdateInstall {
    /// When the app closes, or at once with a restart.
    OnExit,
    /// Only when the user asks (a package that needs an administrator password).
    OnRequest,
}

/// Where the application update stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum UpdatePhase {
    /// The policy is `off`, or this build has no updater.
    Off,
    /// No check has finished since the app started.
    Idle,
    /// A check is running.
    Checking,
    /// The last check found no newer release.
    UpToDate,
    /// A newer release waits for a download request (policy `notify`).
    Available { version: String },
    /// A newer release is being downloaded.
    Downloading {
        version: String,
        #[ts(type = "number")]
        received: u64,
        #[ts(type = "number | null")]
        total: Option<u64>,
    },
    /// A newer release is downloaded and verified.
    Ready {
        version: String,
        install: UpdateInstall,
    },
    /// The installer is starting; the app closes next.
    Installing { version: String },
    /// A newer release exists, but this portable copy is replaced by hand.
    Portable { version: String, url: String },
    /// The last check, download or install failed.
    Failed { step: UpdateStep, reason: String },
}

/// What the updater was doing when it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum UpdateStep {
    Check,
    Download,
    Install,
}

/// Shown once when the app starts a newer version than it ran last time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateNotice {
    /// Version that downloaded the update.
    pub from: String,
    /// Version now running.
    pub to: String,
    /// The release's CHANGELOG section (Markdown).
    pub notes: String,
    /// Releases between `from` and `to` were skipped; their notes are only on
    /// the release page.
    pub skipped: bool,
    /// The release page of `to`.
    pub release_url: String,
}

/// The release whose page [`Request::UpdateOpenRelease`] opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateOpenReleaseParams {
    /// A release version such as `0.36.0`, without the `v` of its tag.
    pub version: String,
}

/// Application update state for the screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateStatus {
    /// Version now running.
    pub current: String,
    /// Stored policy.
    pub policy: UpdatePolicy,
    pub phase: UpdatePhase,
    /// When the last check finished, RFC 3339 UTC.
    pub checked_at: Option<String>,
    /// The one-time "updated" notice, until dismissed.
    pub notice: Option<UpdateNotice>,
}

/// A downloaded release waiting for its first start: `update.json` in the
/// app's config folder, written by the app or the host shell and read by the
/// app on its next start. Not sent over IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpdate {
    /// Version that downloaded the update.
    pub from: String,
    /// Version that will run after the install.
    pub to: String,
    /// The release's CHANGELOG section (Markdown).
    pub notes: String,
    /// The release before `to`, from the update manifest's `previous` field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
}

/// App-facing state of the opt-in local API server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LocalApiStatus {
    /// Configured enabled state.
    pub enabled: bool,
    /// Configured port, or the selected free port while running with port zero.
    pub port: u16,
    /// Whether a listener is currently running.
    pub running: bool,
    /// Most recent startup failure, when present.
    pub error: Option<String>,
    /// Loopback base URL.
    pub url: String,
    /// Current bearer token.
    pub token: String,
    /// Full token-file path.
    pub token_path: String,
}

/// Why a call failed. The screen maps each code to a written message with the
/// cause and the next action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ErrorCode {
    /// The request did not parse or named an unknown method.
    InvalidRequest,
    /// A bug: the service failed in a way it does not expect.
    Internal,
    /// The method is registered but not connected yet.
    NotImplemented,
    /// The method opens a window or program and is unavailable to local API clients.
    UiOnly,
    /// The selected operation or control level is unavailable on this host.
    Unsupported,
    /// A target file could not be changed because access was denied.
    PermissionDenied,
    /// CamillaDSP or Equalizer APO refused or failed an application request.
    ApplyFailed,
    /// The call requires an open project.
    ProjectNotOpen,
    /// Opening, reading, or writing project data failed.
    ProjectIo,
    /// Another job in the same group is running.
    JobBusy,
    /// The named job does not exist.
    JobNotFound,
    /// The caller cancelled the operation.
    Cancelled,
    /// Project measurements or settings are not valid engine inputs.
    EngineInput,
    /// Explicit GPU execution was requested but no usable GPU backend is available.
    ComputeUnavailable,
    /// The requested exporter failed.
    ExportFailed,
    /// The chosen export cannot carry the result (upstream
    /// `filter_export_block`); `params.reason` is an [`ExportBlock`] name.
    ExportScope,
    /// Cached results no longer match project inputs.
    StaleInputs,
    /// The audio backend or selected endpoint is unavailable.
    DeviceUnavailable,
    /// Recording completed but was discarded because it had a gap or corrupt samples.
    RecordingFailed,
    /// The backend refused a pinned audio share mode.
    ShareModeRefused,
    /// The REW API cannot be reached.
    RewUnreachable,
    /// REW requires a Pro license for this operation.
    RewProRequired,
    /// REW returned an HTTP or schema failure.
    RewFailed,
    /// A measurement setting or plan field is invalid.
    MeasurementInput,
    /// Tutorial sessions cannot save or export project data.
    TutorialBlocked,
    /// A destructive edit needs explicit confirmation while measurements exist.
    ConfirmRequired,
}
/// A coded IPC failure with template parameters and diagnostic detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct IpcError {
    /// Stable error code translated by the screen.
    pub code: ErrorCode,
    /// Values for the message template of `code` (file names, counts, ...).
    pub params: BTreeMap<String, String>,
    /// Whether trying the same call again can succeed. For API callers: the
    /// screen offers the action each code calls for and does not read this.
    pub retryable: bool,
    /// The raw error text, for the details view and the log only.
    pub detail: String,
}
impl IpcError {
    /// Creates a non-retryable error without template parameters.
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            params: BTreeMap::new(),
            retryable: false,
            detail: detail.into(),
        }
    }
    /// Creates an invalid-request error identifying the rejected field.
    pub fn invalid(field: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidRequest, detail).with_param("field", field)
    }

    /// Creates an I/O error with its path, distinguishing denied access.
    pub fn io(code: ErrorCode, path: impl AsRef<std::path::Path>, error: std::io::Error) -> Self {
        let code = if error.kind() == std::io::ErrorKind::PermissionDenied {
            ErrorCode::PermissionDenied
        } else {
            code
        };
        Self::new(code, error.to_string())
            .with_param("path", path.as_ref().to_string_lossy().into_owned())
    }

    /// Adds one screen message-template parameter.
    pub fn with_param(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.params.insert(key.into(), value.into());
        self
    }
}

/// The reply to every call: `{"ok": true, "data": ...}` or
/// `{"ok": false, "error": ...}`.
///
/// The TypeScript side declares the same union in `src/ipc/client.ts`
/// (`Envelope`); `envelope_wire_shape` below pins the JSON both sides rely on.
#[derive(Debug, Clone, PartialEq)]
pub enum Envelope {
    /// The answer of a request that succeeded.
    Ok(Box<Response>),
    /// Why a request failed.
    Err(IpcError),
}
impl Serialize for Envelope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("Envelope", 2)?;
        match self {
            Self::Ok(data) => {
                state.serialize_field("ok", &true)?;
                state.serialize_field("data", data)?;
            }
            Self::Err(error) => {
                state.serialize_field("ok", &false)?;
                state.serialize_field("error", error)?;
            }
        }
        state.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommend_xo_accepts_absent_null_and_background_params() {
        for (value, background) in [
            (serde_json::json!({"method": "recommend_xo"}), false),
            (
                serde_json::json!({"method": "recommend_xo", "params": null}),
                false,
            ),
            (
                serde_json::json!({"method": "recommend_xo", "params": {"background": true}}),
                true,
            ),
        ] {
            let request = serde_json::from_value::<Request>(value);
            assert!(
                request.is_ok(),
                "typed recommend_xo must accept optional params: {request:?}"
            );
            let encoded = serde_json::to_value(request.unwrap()).unwrap();
            assert_eq!(
                encoded["params"]["background"].as_bool().unwrap_or(false),
                background
            );
        }
    }

    #[test]
    fn io_error_preserves_path_and_permission_kind_td208() {
        let error = IpcError::io(
            ErrorCode::ProjectIo,
            r"C:\x\token",
            std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        );
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert_eq!(error.params["path"], r"C:\x\token");
        assert!(!error.retryable);
        let missing = IpcError::io(
            ErrorCode::ProjectIo,
            "missing",
            std::io::Error::from(std::io::ErrorKind::NotFound),
        );
        assert_eq!(missing.code, ErrorCode::ProjectIo);
        assert_eq!(missing.params["path"], "missing");
        let invalid = IpcError::invalid("field", "bad value");
        assert_eq!(invalid.code, ErrorCode::InvalidRequest);
        assert_eq!(invalid.params["field"], "field");
    }

    #[test]
    fn conditional_requests_keep_their_method_params_and_policy() {
        for request in Request::examples() {
            let mut wire = serde_json::to_value(&request).unwrap();
            wire["project_generation"] = 42.into();
            let parsed: Request = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(parsed.method(), request.method());
            assert_eq!(parsed.access(), request.access());
            assert_eq!(serde_json::to_value(parsed).unwrap(), wire);
        }
    }

    #[test]
    fn method_names_match_the_wire() {
        let examples = Request::examples();
        assert_eq!(examples.len(), Request::METHODS.len());
        for (method, request) in Request::METHODS.iter().zip(examples) {
            assert_eq!(*method, request.method());
            let wire = serde_json::to_value(&request).unwrap();
            assert_eq!(wire["method"], request.method());
        }
    }
    #[test]
    fn every_method_name_is_listed_and_parses() {
        for request in Request::examples() {
            let wire = serde_json::to_value(&request).unwrap();
            let parsed: Request = serde_json::from_value(wire).unwrap();
            assert_eq!(parsed.method(), request.method());
        }
    }
    #[test]
    fn camilla_executable_filter_is_windows_only() {
        assert_eq!(OpenFileKind::CamillaExe.filters("windows")[0].1, &["exe"]);
        assert!(OpenFileKind::CamillaExe.filters("linux").is_empty());
        assert!(OpenFileKind::CamillaExe.filters("macos").is_empty());
    }

    #[test]
    fn old_app_settings_without_local_api_use_the_disabled_default() {
        let settings: AppSettings = serde_json::from_str(
            r#"{"language":"ko","recent_projects":[],"last_window_size":null}"#,
        )
        .unwrap();
        assert_eq!(settings.local_api, LocalApiSettings::default());
        assert!(!settings.local_api.enabled);
        assert_eq!(settings.local_api.port, crate::local_api::DEFAULT_PORT);
    }

    #[test]
    fn calibrate_mimo_defaults_false_on_the_wire() {
        let old: CalibrateParams =
            serde_json::from_str(r#"{"settings":null,"subs_only":false}"#).unwrap();
        assert!(!old.mimo);
        assert!(!old.background);
        assert_eq!(CalibrateParams::default(), old);
        let xo: RecommendXoParams = serde_json::from_str("{}").unwrap();
        assert!(!xo.background);
        assert!(
            serde_json::from_str::<RecommendXoParams>(r#"{"background":true}"#)
                .unwrap()
                .background
        );
        let wire = serde_json::to_value(CalibrateParams {
            mimo: true,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(wire["mimo"], true);
    }

    #[test]
    fn mdat_scope_is_optional_on_the_wire() {
        let old: ExportParams =
            serde_json::from_str(r#"{"kind":"before_after_mdat","folder":""}"#).unwrap();
        assert_eq!(old.mdat_scope, None);
        assert!(old.extra_rates.is_empty());
        assert_eq!(old.mdat_scope.unwrap_or_default(), MdatScope::All);
        let wire = serde_json::to_value(&old).unwrap();
        assert!(wire.get("mdat_scope").is_none());
        let scoped = ExportParams {
            mdat_scope: Some(MdatScope::Measurements),
            design_name: None,
            camilla_devices: None,
            ..old
        };
        let wire = serde_json::to_value(&scoped).unwrap();
        assert_eq!(wire["mdat_scope"], "measurements");
        assert_eq!(
            serde_json::from_value::<ExportParams>(wire).unwrap(),
            scoped
        );
    }
    #[test]
    fn legacy_apply_result_defaults_to_no_notes() {
        let result: ApplyResult = serde_json::from_value(serde_json::json!({
            "outcome": { "kind": "applied" },
            "design_id": "test",
            "folder": "applied",
            "stale": false
        }))
        .unwrap();
        assert!(result.notes.is_empty());
    }

    #[test]
    fn envelope_wire_shape() {
        let ok = Envelope::Ok(Box::new(Response::Bootstrap(BootstrapInfo {
            app_name: "SECS 2R".into(),
            version: "0.0.1".into(),
            prerelease: true,
            upstream: UpstreamBase {
                name: "SECS".into(),
                repository: "https://example.invalid/secs".into(),
                version: "Beta".into(),
                commit: "0".repeat(40),
                date: "2026-10-12".into(),
            },
            platform: Platform {
                os: "linux".into(),
                arch: "x86_64".into(),
            },
            log_dir: None,
            settings_notice: None,
        })));
        let value = serde_json::to_value(ok).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["data"]["method"], "bootstrap");
        let value = serde_json::to_value(Envelope::Err(IpcError::new(
            ErrorCode::InvalidRequest,
            "bad",
        )))
        .unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"]["code"], "invalid_request");
    }

    #[test]
    fn compute_completion_events_are_payload_free_markers() {
        for (result, kind) in [
            (JobResult::Calibration, "calibration"),
            (JobResult::Mimo, "mimo"),
        ] {
            let event = JobEvent::Finished {
                job: JobId(1),
                status: JobStatus::Succeeded,
                result: Some(Box::new(result)),
                error: None,
            };
            let wire = serde_json::to_vec(&event).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&wire).unwrap();
            assert_eq!(value["result"], serde_json::json!({ "kind": kind }));
            assert!(wire.len() < 128, "completion must not carry a design");
            assert_eq!(serde_json::from_slice::<JobEvent>(&wire).unwrap(), event);
        }
    }

    #[test]
    fn job_snapshot_is_metadata_without_a_result_payload() {
        let snapshot = JobSnapshot {
            job: JobId(42),
            kind: JobKind::Mimo,
            status: JobStatus::Succeeded,
            cancellable: false,
            progress: None,
            error: None,
        };
        let wire = serde_json::to_value(&snapshot).unwrap();
        assert!(wire.get("result").is_none());
        assert_eq!(
            serde_json::from_value::<JobSnapshot>(wire).unwrap(),
            snapshot
        );
    }

    #[test]
    fn filter_export_scope_follows_upstream_but_eqapo_carries_mimo_f12() {
        use ExportKind::*;
        for kind in [
            CamillaDsp,
            StagedMdat,
            BeforeAfterMdat,
            EqualizerApo,
            Convolution,
        ] {
            for (subs, mimo) in [(false, false), (true, false), (false, true), (true, true)] {
                assert_eq!(filter_export_block(kind, subs, mimo), None, "{kind:?}");
            }
        }
        assert_eq!(filter_export_block(FilterText, false, false), None);
        assert_eq!(
            export_block(StagedMdat, false, false, true),
            Some(ExportBlock::StaleCache)
        );
        assert_eq!(
            export_block(BeforeAfterMdat, true, true, true),
            Some(ExportBlock::StaleCache)
        );
        assert_eq!(export_block(CamillaDsp, true, true, true), None);
        assert_eq!(
            filter_export_block(FilterText, true, false),
            Some(ExportBlock::Subs)
        );
        assert_eq!(
            filter_export_block(FilterText, true, true),
            Some(ExportBlock::Subs)
        );
        assert_eq!(
            filter_export_block(FilterText, false, true),
            Some(ExportBlock::Mimo)
        );
        assert_eq!(serde_json::to_value(FilterText).unwrap(), "filter_text");
        assert_eq!(serde_json::to_value(EqualizerApo).unwrap(), "equalizer_apo");
        assert_eq!(serde_json::to_value(Convolution).unwrap(), "convolution");
        assert_eq!(
            serde_json::to_value(ExportBlock::Subs).unwrap(),
            ExportBlock::Subs.name()
        );
        assert_eq!(
            serde_json::to_value(ExportBlock::Mimo).unwrap(),
            ExportBlock::Mimo.name()
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::ExportScope).unwrap(),
            "export_scope"
        );
    }
}
