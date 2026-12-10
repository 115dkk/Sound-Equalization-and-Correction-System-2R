use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use secs_camilla::{DesignLabels, Device, DeviceValue, Options as CamillaOptions};
use secs_export::ExportRun;
use secs_filters::FiltersError;
use secs_types::ipc::{
    CamillaCaptureDevice, CamillaDevices, CamillaPlaybackDevice, ErrorCode, ExportKind,
    ExportParams, ExportResult as IpcExportResult, IpcError, JobResult, JobStarted, Notice,
    OutputRateChoice,
};

use crate::{
    EventSink, Service,
    export_plan::{
        DesignSource, Destination, ExportPlan, ExportPurpose, LastExportRecord, ManifestMeta,
        MimoSelection,
    },
    lock,
    results::{MimoView, ProjectKeys},
    session,
};

#[derive(Debug)]
pub(crate) struct ExportResult {
    pub files: Vec<String>,
    pub output_rate: u32,
    pub notes: Vec<Notice>,
    pub folder: String,
    pub stale: bool,
    pub main_config: Option<std::path::PathBuf>,
    pub design_id: Option<String>,
}

impl ExportResult {
    pub(crate) fn into_ipc(self) -> IpcExportResult {
        IpcExportResult {
            files: self.files,
            output_rate: self.output_rate,
            notes: self.notes,
            folder: self.folder,
            stale: self.stale,
        }
    }
}

struct ExportFinish {
    kind: ExportKind,
    staging: std::path::PathBuf,
    final_folder: std::path::PathBuf,
    index_root: Option<std::path::PathBuf>,
    explicit_unnamed: bool,
    replace_named: bool,
    paths: Vec<std::path::PathBuf>,
    output_rate: u32,
    notes: Vec<Notice>,
    stale: bool,
    main_config: Option<std::path::PathBuf>,
    manifest: Option<crate::design_export::DesignMetadata>,
    compute_report: Option<secs_types::compute::ComputeReport>,
    record: Option<LastExportRecord>,
    includes_mimo: bool,
}

struct FinishDeps<'a> {
    job: &'a crate::jobs::JobContext,
    session: &'a Arc<std::sync::Mutex<crate::Session>>,
    clock: &'a Arc<dyn Fn() -> crate::LocalTime + Send + Sync>,
    clock_offset_seconds: &'a Arc<dyn Fn() -> i32 + Send + Sync>,
    log: &'a crate::LogSink,
}

struct PreparedFolder {
    prepared: std::path::PathBuf,
    destination: std::path::PathBuf,
    relative_files: Vec<std::path::PathBuf>,
    moved: bool,
}

impl PreparedFolder {
    fn path_for(destination: &Path, job: secs_types::ipc::JobId) -> std::path::PathBuf {
        let name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "export".into());
        destination.with_file_name(format!(".{name}.prepare-{}", job.0))
    }

    fn write(mut self, log: &crate::LogSink) -> Result<Vec<std::path::PathBuf>, IpcError> {
        crate::design_export::replace_folder_with_log(&self.prepared, &self.destination, log)
            .map_err(export_error)?;
        self.moved = true;
        Ok(self
            .relative_files
            .iter()
            .map(|relative| self.destination.join(relative))
            .collect())
    }
}

impl Drop for PreparedFolder {
    fn drop(&mut self) {
        if !self.moved {
            let _ = std::fs::remove_dir_all(&self.prepared);
        }
    }
}

struct ConvolutionWriter {
    prepared: Option<secs_filters::PreparedConvolution>,
}

impl ConvolutionWriter {
    fn prepare(
        run: &secs_filters::FilterRun<'_>,
        options: &secs_filters::Options,
        design_name: Option<&str>,
        ctx: &secs_compute::Context,
    ) -> Result<Self, IpcError> {
        Ok(Self {
            prepared: Some(
                secs_filters::prepare_convolution_named_with_options(
                    run,
                    options,
                    design_name,
                    ctx,
                )
                .map_err(filter_error)?,
            ),
        })
    }

    fn write(
        mut self,
        folder: &Path,
        log: &crate::LogSink,
        job: &crate::jobs::JobContext,
    ) -> Result<Vec<std::path::PathBuf>, IpcError> {
        let installed = self
            .prepared
            .take()
            .expect("convolution writer was prepared")
            .install_reported(
                folder,
                &|done, total| job.report_progress("export.write", done, total),
                &|done, total| job.report_progress("export.install", done, total),
            )
            .map_err(filter_error)?;
        log_leftover_backup(log, installed.leftover_backup);
        Ok(installed.files)
    }
}

struct EqapoWriter {
    prepared: PreparedFolder,
}

impl EqapoWriter {
    fn prepare(
        run: &secs_filters::FilterRun<'_>,
        destination: &Path,
        options: &secs_filters::Options,
        outputs: Option<&[(String, usize)]>,
        job: &crate::jobs::JobContext,
    ) -> Result<Self, IpcError> {
        let prepared = PreparedFolder::path_for(destination, job.id());
        match std::fs::remove_dir_all(&prepared) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(export_error(error)),
        }
        let installed = secs_filters::export_eqapo_reported(
            run,
            &prepared,
            options,
            outputs,
            &|done, total| job.report_progress("export.prepare", done, total),
            &|done, total| job.report_progress("export.write", done, total),
            &|done, total| job.report_progress("export.install", done, total),
        )
        .map_err(filter_error)?;
        let relative_files = installed
            .files
            .iter()
            .map(|path| {
                path.strip_prefix(&prepared)
                    .expect("prepared Equalizer APO files stay below their folder")
                    .to_owned()
            })
            .collect();
        Ok(Self {
            prepared: PreparedFolder {
                prepared,
                destination: destination.to_owned(),
                relative_files,
                moved: false,
            },
        })
    }

    fn write(self, log: &crate::LogSink) -> Result<Vec<std::path::PathBuf>, IpcError> {
        self.prepared.write(log)
    }
}

struct FilterTextWriter {
    prepared: PreparedFolder,
}

impl FilterTextWriter {
    fn prepare(
        run: &secs_filters::FilterRun<'_>,
        destination: &Path,
        options: &secs_filters::Options,
        job: &crate::jobs::JobContext,
    ) -> Result<Self, IpcError> {
        let prepared = PreparedFolder::path_for(destination, job.id());
        match std::fs::remove_dir_all(&prepared) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(export_error(error)),
        }
        let installed = secs_filters::export_filter_text_reported(
            run,
            &prepared,
            options,
            &|done, total| job.report_progress("export.prepare", done, total),
            &|done, total| job.report_progress("export.write", done, total),
            &|done, total| job.report_progress("export.install", done, total),
        )
        .map_err(filter_error)?;
        let relative_files = installed
            .files
            .iter()
            .map(|path| {
                path.strip_prefix(&prepared)
                    .expect("prepared filter text stays below its folder")
                    .to_owned()
            })
            .collect();
        Ok(Self {
            prepared: PreparedFolder {
                prepared,
                destination: destination.to_owned(),
                relative_files,
                moved: false,
            },
        })
    }

    fn write(self, log: &crate::LogSink) -> Result<Vec<std::path::PathBuf>, IpcError> {
        self.prepared.write(log)
    }
}

struct BeforeAfterMdatWriter {
    destination: std::path::PathBuf,
    bytes: Vec<u8>,
}

impl BeforeAfterMdatWriter {
    #[allow(clippy::too_many_arguments)]
    fn prepare(
        run: Option<&ExportRun<'_>>,
        scope: secs_export::MdatScope,
        originals: &[secs_export::Original],
        folder: &Path,
        mimo: Option<&secs_export::MimoResponses>,
        sources: Option<&secs_export::Sources>,
        spl_offset: Option<f64>,
        now_ms: i64,
        uuid: &crate::UuidSource,
        job: &crate::jobs::JobContext,
    ) -> Result<Self, IpcError> {
        if run.is_some() {
            job.report_progress("export.responses", 0, 0);
        }
        let items = secs_export::rew_mdat_items(run, scope, originals, mimo, sources)
            .map_err(rew_export_error)?;
        let label = run.map(|run| run.settings.label()).unwrap_or_default();
        let bytes = secs_export::mdat_items_to_bytes(
            &items,
            spl_offset,
            now_ms,
            lock(uuid).as_mut(),
            &|done, total| job.report_progress("export.prepare", done, total),
        )
        .map_err(rew_export_error)?;
        Ok(Self {
            destination: folder.join(secs_export::rew_mdat_filename(scope, &label)),
            bytes,
        })
    }

    fn write(self, job: &crate::jobs::JobContext) -> Result<std::path::PathBuf, IpcError> {
        if let Some(parent) = self.destination.parent() {
            std::fs::create_dir_all(parent).map_err(export_error)?;
        }
        write_mdat_reported(&self.destination, &self.bytes, job)?;
        Ok(self.destination)
    }
}

struct StagedMdatWriter {
    destination: std::path::PathBuf,
    bytes: Vec<u8>,
}

impl StagedMdatWriter {
    fn prepare(
        run: &ExportRun<'_>,
        folder: &Path,
        mimo: Option<&secs_export::MimoResponses>,
        spl_offset: Option<f64>,
        now_ms: i64,
        uuid: &crate::UuidSource,
        job: &crate::jobs::JobContext,
    ) -> Result<Self, IpcError> {
        let label = run.settings.label();
        job.report_progress("export.responses", 0, 0);
        let items = match mimo {
            Some(mimo) => secs_export::stage_items_mimo(run, mimo, Some(&label)),
            None => secs_export::stage_items(run, Some(&label)),
        }
        .map_err(export_error)?;
        let bytes = secs_export::mdat_items_to_bytes(
            &items,
            spl_offset,
            now_ms,
            lock(uuid).as_mut(),
            &|done, total| job.report_progress("export.prepare", done, total),
        )
        .map_err(rew_export_error)?;
        Ok(Self {
            destination: folder.join(secs_export::staged_mdat_filename(&label)),
            bytes,
        })
    }

    fn write(self, job: &crate::jobs::JobContext) -> Result<std::path::PathBuf, IpcError> {
        if let Some(parent) = self.destination.parent() {
            std::fs::create_dir_all(parent).map_err(export_error)?;
        }
        write_mdat_reported(&self.destination, &self.bytes, job)?;
        Ok(self.destination)
    }
}

/// Writes an mdat's bytes in chunks so the job can say how far the write is.
/// The count is the bytes handed to the file: `write_atomic` syncs once after
/// the last chunk and renames, as it did for the whole buffer (a sync per
/// chunk would only slow the save).
fn write_mdat_reported(
    destination: &Path,
    bytes: &[u8],
    job: &crate::jobs::JobContext,
) -> Result<(), IpcError> {
    const CHUNK_BYTES: usize = 1024 * 1024;

    let total = u64::try_from(bytes.len()).expect("the resident mdat length fits in u64");
    if total == 0 {
        return secs_types::fs::write_atomic(destination, |_| Ok(())).map_err(export_error);
    }
    job.report_progress("export.write", 0, total);
    secs_types::fs::write_atomic(destination, |file| {
        use std::io::Write as _;

        let mut done = 0_u64;
        for chunk in bytes.chunks(CHUNK_BYTES) {
            file.write_all(chunk)?;
            done = done
                .checked_add(u64::try_from(chunk.len()).expect("one mdat chunk length fits in u64"))
                .expect("written mdat bytes do not exceed the total");
            job.report_progress("export.write", done, total);
        }
        Ok(())
    })
    .map_err(export_error)
}

struct CamillaWriter<'a> {
    graph: &'a secs_graph::ExportGraph,
    folder: &'a Path,
    devices: Option<&'a CamillaDevices>,
    output_rate: u32,
    project_name: Option<String>,
    design_name: String,
    design_id: String,
    labels: secs_camilla::RunLabels,
    prepared: Option<secs_camilla::PreparedConfig>,
    main_config: std::path::PathBuf,
}

impl CamillaWriter<'_> {
    fn prepare(&mut self, job: &crate::jobs::JobContext) -> Result<(), IpcError> {
        let (capture, playback) = camilla_options(
            self.devices,
            self.graph.chain().mains.len() + usize::from(!self.graph.chain().subs.is_empty()),
            self.graph.chain().mains.len() + self.graph.chain().subs.len(),
        );
        let mut options = CamillaOptions {
            capture,
            playback,
            output_rate: self.output_rate,
            design: Some(DesignLabels {
                project_name: self.project_name.clone(),
                design_name: self.design_name.clone(),
                design_id: self.design_id.clone(),
                bypass: false,
            }),
            headroom: true,
            labels: true,
            bypass: true,
            ..CamillaOptions::default()
        };
        options.note = self.labels.note.clone();
        options.latency_ms = Some(self.labels.latency_ms);
        options.mode = self.labels.mode.clone();
        let name = format!("secs_{}", options.mode);
        self.main_config = self.folder.join("configs").join(format!("{name}.yml"));
        self.prepared = Some(
            secs_camilla::prepare_config_reported(
                self.graph.chain(),
                self.folder,
                &name,
                &options,
                self.graph.mimo(),
                &|done, total| job.report_progress("export.prepare", done, total),
            )
            .map_err(export_error)?,
        );
        Ok(())
    }

    fn write(
        self,
        log: &crate::LogSink,
        job: &crate::jobs::JobContext,
    ) -> Result<(Vec<std::path::PathBuf>, std::path::PathBuf), IpcError> {
        let installed = secs_camilla::install_prepared_reported(
            self.folder,
            self.prepared.expect("CamillaDSP writer was prepared"),
            &|done, total| job.report_progress("export.write", done, total),
            &|done, total| job.report_progress("export.install", done, total),
        )
        .map_err(export_error)?;
        log_leftover_backup(log, installed.leftover_backup);
        Ok((installed.files, self.main_config))
    }
}

fn commit_write<T>(
    job: &crate::jobs::JobContext,
    write: impl FnOnce() -> Result<T, IpcError>,
) -> Result<T, IpcError> {
    job.begin_commit()?;
    write()
}

fn finish_export(mut finish: ExportFinish, deps: FinishDeps<'_>) -> Result<ExportResult, IpcError> {
    if let Some(path) = write_compute_provenance(&finish.staging, finish.compute_report.as_ref())? {
        finish.paths.push(path);
    }
    let mut written_design_id = None;
    if let Some(metadata) = finish.manifest.as_ref() {
        let (manifest_path, design_id) = crate::design_export::write_manifest_reported(
            &finish.staging,
            metadata,
            &|done, total| deps.job.report_progress("export.manifest", done, total),
        )
        .map_err(export_error)?;
        finish.paths.push(manifest_path);
        written_design_id = Some(design_id);
    }
    if finish.replace_named {
        crate::design_export::replace_folder_with_log(
            &finish.staging,
            &finish.final_folder,
            deps.log,
        )
        .map_err(export_error)?;
        for path in &mut finish.paths {
            if let Ok(relative) = path.strip_prefix(&finish.staging) {
                *path = finish.final_folder.join(relative);
            }
        }
        if let Some(path) = &mut finish.main_config
            && let Ok(relative) = path.strip_prefix(&finish.staging)
        {
            *path = finish.final_folder.join(relative);
        }
    }
    if let Some(base) = &finish.index_root {
        if finish.explicit_unnamed {
            crate::design_export::rebuild_index_selected_with_log(
                base,
                &finish.final_folder,
                deps.log,
            )
            .map_err(export_error)?;
        } else {
            crate::design_export::rebuild_index_with_log(base, deps.log).map_err(export_error)?;
        }
    }
    let result = ExportResult {
        files: finish
            .paths
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
        output_rate: finish.output_rate,
        notes: finish.notes,
        folder: finish.final_folder.to_string_lossy().into_owned(),
        stale: finish.stale,
        main_config: finish.main_config,
        design_id: written_design_id.clone(),
    };
    if let Some(record) = finish.record {
        lock(deps.session).record_export(secs_types::local_api::LastExport {
            kind: finish.kind,
            folder: result.folder.clone(),
            mimo: record.includes_mimo || finish.includes_mimo,
            mode: record.mode,
            design_name: record.design_name,
            design_id: written_design_id,
            time: (deps.clock)()
                .shift_seconds((deps.clock_offset_seconds)().saturating_neg())
                .rfc3339_utc(),
        });
    }
    Ok(result)
}

fn log_leftover_backup(log: &crate::LogSink, leftover: Option<(std::path::PathBuf, String)>) {
    if let Some((path, error)) = leftover {
        log(
            crate::LogLevel::Warn,
            "export",
            &format!(
                "backup folder {} could not be removed after install: {error}",
                path.display()
            ),
        );
    }
}

fn fallback_notice(rate: Option<f64>) -> Notice {
    let mut params = BTreeMap::new();
    if let Some(rate) = rate {
        params.insert("rate".into(), rate.to_string());
    }
    Notice {
        code: "output_rate_fallback".into(),
        params,
    }
}

fn resolve_output_rate(
    choice: OutputRateChoice,
    backend: &dyn Fn() -> Box<dyn secs_audio::AudioBackend>,
) -> (u32, Vec<Notice>) {
    match choice {
        OutputRateChoice::Fixed(rate) => return (rate, Vec::new()),
        OutputRateChoice::Auto => {}
    }
    let endpoints = match backend().enumerate() {
        Ok(endpoints) => endpoints,
        Err(_) => return (48_000, vec![fallback_notice(None)]),
    };
    let Some(rate) = endpoints
        .iter()
        .find(|endpoint| endpoint.is_default_output)
        .map(|endpoint| endpoint.default_samplerate)
    else {
        return (48_000, vec![fallback_notice(None)]);
    };
    if rate.is_finite()
        && rate.fract() == 0.0
        && (0.0..=f64::from(u32::MAX)).contains(&rate)
        && secs_dsp::rate::is_output_rate(rate as u32)
    {
        (rate as u32, Vec::new())
    } else {
        (48_000, vec![fallback_notice(Some(rate))])
    }
}

fn eqapo_outputs(project: &secs_project::Project) -> Option<Vec<(String, usize)>> {
    project
        .config
        .speakers
        .iter()
        .map(|speaker| {
            let [band] = speaker.bands.as_slice() else {
                return None;
            };
            Some((speaker.role.clone(), usize::try_from(band.out).ok()?))
        })
        .collect()
}

/// The extra convolution rates to write. A rate equal to the main rate is
/// refused when the user chose that rate, and dropped when `Auto` resolved to
/// it: the screen cannot know the device's rate before the export starts.
fn extra_rates_for(rates: &[u32], output_rate: u32, auto: bool) -> Result<Vec<u32>, IpcError> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for &rate in rates {
        if !secs_dsp::rate::is_output_rate(rate) {
            return Err(IpcError::new(
                ErrorCode::InvalidRequest,
                "unsupported extra output sample rate",
            )
            .with_param("rate", rate.to_string()));
        }
        if !seen.insert(rate) || (rate == output_rate && !auto) {
            return Err(IpcError::new(
                ErrorCode::InvalidRequest,
                "extra output sample rates must be distinct from the main rate and each other",
            )
            .with_param("rate", rate.to_string()));
        }
        if rate != output_rate {
            out.push(rate);
        }
    }
    Ok(out)
}

impl Service {
    pub(crate) fn plan_export(
        &self,
        mut params: ExportParams,
        purpose: ExportPurpose,
    ) -> Result<ExportPlan, IpcError> {
        let (ticket, output_rate_choice) = {
            let session = lock(&self.session);
            let ticket = session.ticket()?;
            let open = session.require().map_err(IpcError::from)?;
            (ticket, open.project().dsp.output_rate)
        };
        let output_rate_auto = output_rate_choice == OutputRateChoice::Auto;
        let facts = crate::export_folder::kind_facts(params.kind);
        let (output_rate, output_rate_notes) = if facts.is_mdat {
            (48_000, Vec::new())
        } else {
            resolve_output_rate(output_rate_choice, self.deps.audio_backend.as_ref())
        };
        let now = (self.deps.clock)();
        let now_ms = (self.deps.unix_ms)();
        self.with_open_ticket(ticket, |open, compute_key| {
            if open.tutorial {
                return Err(IpcError::new(
                    ErrorCode::TutorialBlocked,
                    "tutorial sessions cannot export",
                )
                .with_param("reason", "tutorial"));
            }
            if !params.folder.is_empty() && !Path::new(&params.folder).is_absolute() {
                return Err(IpcError::new(
                    ErrorCode::InvalidRequest,
                    "export folder must be an absolute path",
                )
                .with_param("reason", "relative_folder")
                .with_param("field", "folder"));
            }
            let requested_design_name = crate::design_export::validate_design_name(
                params.design_name.as_deref(),
            )
            .map_err(|reason| {
                IpcError::new(ErrorCode::InvalidRequest, "invalid design name")
                    .with_param("reason", reason)
            })?;
            if requested_design_name.is_some() && !facts.needs_design_name {
                return Err(IpcError::new(
                    ErrorCode::InvalidRequest,
                    "design_name only applies to filter exports",
                )
                .with_param("reason", "design_name"));
            }
            if params.camilla_devices.is_some() && !facts.accepts_camilla_devices {
                return Err(IpcError::new(
                    ErrorCode::InvalidRequest,
                    "camilla_devices only applies to CamillaDSP",
                )
                .with_param("reason", "camilla_devices"));
            }
            if let Some(devices) = &params.camilla_devices {
                let invalid_asio = matches!(&devices.capture, CamillaCaptureDevice::Asio { device } if device.trim().is_empty())
                    || matches!(&devices.playback, CamillaPlaybackDevice::Asio { device } if device.trim().is_empty());
                let invalid_loopback = matches!(
                    &devices.capture,
                    CamillaCaptureDevice::Wasapi {
                        exclusive: true,
                        loopback: true,
                        ..
                    }
                );
                if invalid_asio || invalid_loopback {
                    return Err(IpcError::new(
                        ErrorCode::InvalidRequest,
                        "invalid CamillaDSP device options",
                    )
                    .with_param(
                        "reason",
                        if invalid_asio {
                            "camilla_asio_device"
                        } else {
                            "camilla_wasapi_loopback_exclusive"
                        },
                    ));
                }
            }
            if params.mdat_scope.is_some() && !facts.accepts_mdat_scope {
                return Err(IpcError::new(
                    ErrorCode::InvalidRequest,
                    "mdat_scope only applies to REW mdat",
                )
                .with_param("reason", "mdat_scope"));
            }
            if !params.extra_rates.is_empty() && !facts.accepts_extra_rates {
                return Err(IpcError::new(
                    ErrorCode::InvalidRequest,
                    "extra_rates only applies to convolution export",
                )
                .with_param("reason", "extra_rates"));
            }
            params.extra_rates =
                extra_rates_for(&params.extra_rates, output_rate, output_rate_auto)?;
            let mdat_scope = params.mdat_scope.unwrap_or_default();
            let project = open.project();
            let project_keys = ProjectKeys::of(project);
            let eqapo_outputs = if facts.collects_eqapo_outputs {
                eqapo_outputs(project)
            } else {
                None
            };
            let project_mode = secs_types::calibration::mode_tag(
                secs_project::calibration_from_project(project).mode,
            )
            .to_owned();

            if facts.accepts_mdat_scope
                && mdat_scope == secs_export::MdatScope::Measurements
            {
                if open
                    .store()
                    .records()
                    .iter()
                    .all(|record| record.ir.values().all(String::is_empty))
                {
                    return Err(IpcError::new(
                        ErrorCode::EngineInput,
                        "there are no measurements to export",
                    )
                    .with_param("reason", "no_measurements"));
                }
                let snapshot = session::ProjectSnapshot::of(ticket, open);
                let final_folder = if params.folder.is_empty() {
                    crate::export_folder::measurement_mdat_folder(
                        &self.resolved_export_base_for(open)?,
                        now,
                    )
                } else {
                    Path::new(&params.folder).to_path_buf()
                };
                return Ok(ExportPlan {
                    kind: params.kind,
                    purpose,
                    source: DesignSource::Measurements {
                        snapshot: Arc::new(snapshot),
                    },
                    mimo: None,
                    description: crate::export_run::ExportDescription::measurements(
                        secs_project::calibration_from_project(project).mode,
                        now,
                    ),
                    destination: Destination {
                        staging: final_folder.clone(),
                        final_folder,
                        index_root: None,
                        explicit_unnamed: !params.folder.is_empty(),
                    },
                    manifest: ManifestMeta {
                        project_name: None,
                        app_version: self.deps.app_version.to_string(),
                        created_utc: None,
                        display_design_name: String::new(),
                        output_rate_auto: false,
                        design_id: None,
                    },
                    record: (purpose == ExportPurpose::Export).then_some(LastExportRecord {
                        mode: project_mode,
                        includes_mimo: false,
                        design_name: None,
                    }),
                    output_rate: 48_000,
                    output_rate_notes: Vec::new(),
                    extra_rates: Vec::new(),
                    eqapo_outputs: None,
                    camilla_devices: None,
                    mdat_scope,
                    originals: None,
                    source_sidecars: None,
                    project_keys,
                    ticket,
                    stale: false,
                    spl_offset: None,
                    now_ms,
                });
            }

            let stale = {
                let calibration = open.results.calibration(project);
                if calibration.is_none() {
                    return Err(IpcError::new(
                        ErrorCode::EngineInput,
                        "calibration must run before export",
                    ));
                }
                calibration.is_some_and(crate::results::RunView::stale)
            };
            let live = open.results.live_calibration();
            let cached = open.results.cached();
            let mdat = facts.is_mdat;
            let source = if let Some(run) = live {
                DesignSource::Live {
                    design: run.shared_design(),
                    settings: Arc::new(run.settings.clone()),
                }
            } else {
                let cached = cached.ok_or_else(|| {
                    IpcError::new(ErrorCode::Internal, "run cache disappeared")
                })?;
                let chain = Arc::new(cached.calibration_chain.clone());
                if mdat {
                    DesignSource::Replay {
                        snapshot: Arc::new(session::ProjectSnapshot::of(ticket, open)),
                        chain,
                        sample_rate_policy: cached.labels.sample_rate_policy,
                    }
                } else {
                    DesignSource::Cached { chain }
                }
            };
            let description = crate::export_run::describe(&open.results, project, compute_key, now)?;
            let mimo = match open.results.mimo(project, compute_key).exported() {
                Some(MimoView::Live(result)) => Some(MimoSelection {
                    paths: Arc::new(result.run.paths.clone()),
                    applied: mdat.then(|| Arc::new(result.run.applied.clone())),
                    compute: result.summary.compute.clone(),
                }),
                Some(MimoView::Cached(cache)) => Some(MimoSelection {
                    paths: Arc::new(
                        cache
                            .mimo_paths
                            .clone()
                            .expect("exported cached MIMO has paths"),
                    ),
                    applied: None,
                    compute: cache
                        .mimo
                        .as_ref()
                        .expect("exported cached MIMO has summary")
                        .compute
                        .clone(),
                }),
                None => None,
            };
            let includes_mimo = mimo.is_some() && facts.is_filter;
            let export_chain = source
                .chain()
                .expect("a design export has a live or cached chain");
            if let Some(block) = secs_types::ipc::export_block(
                params.kind,
                !export_chain.subs.is_empty(),
                includes_mimo,
                live.is_none() && stale,
            ) {
                return Err(IpcError::new(
                    ErrorCode::ExportScope,
                    "the chosen filter export cannot carry this result",
                )
                .with_param("reason", block.name()));
            }
            let project_name =
                (!project.name.trim().is_empty()).then(|| project.name.trim().to_owned());
            let display_design_name = requested_design_name
                .clone()
                .unwrap_or_else(|| description.label().to_owned());
            let created_utc = facts.writes_manifest
                .then(|| crate::design_export::created_utc(now_ms).map_err(export_error))
                .transpose()?;
            let design_id = facts.writes_manifest
                .then(|| {
                    secs_graph::design::design_id(
                        export_chain,
                        mimo.as_ref().map(|selection| selection.paths.as_ref()),
                        secs_graph::LfeChoice::DOLBY,
                    )
                    .map_err(export_error)
                })
                .transpose()?;
            let explicit =
                (!params.folder.is_empty()).then(|| Path::new(&params.folder).to_path_buf());
            let explicit_unnamed = explicit.is_some() && requested_design_name.is_none();
            let default_base = if explicit.is_none() {
                Some(self.resolved_export_base_for(open)?)
            } else {
                None
            };
            let base = explicit
                .clone()
                .or(default_base.clone())
                .unwrap_or_default();
            let final_folder = if let Some(name) = requested_design_name.as_deref() {
                crate::design_export::named_folder(&base, params.kind, name)
            } else if let Some(explicit) = explicit {
                explicit
            } else {
                let base = default_base.as_deref().expect("resolved export base");
                crate::export_folder::kind_folder(
                    base,
                    params.kind,
                    if facts.is_mdat {
                        mimo.is_some()
                    } else {
                        includes_mimo
                    },
                    description.mode(),
                    now,
                )
            };
            let staging = if requested_design_name.is_some() {
                crate::design_export::staging_folder(&final_folder)
            } else {
                final_folder.clone()
            };
            let index_root = if facts.writes_manifest && purpose == ExportPurpose::Export {
                if requested_design_name.is_some() {
                    Some(base)
                } else if let Some(base) = default_base {
                    Some(base)
                } else {
                    final_folder.parent().map(Path::to_path_buf)
                }
            } else {
                None
            };
            let snapshot = mdat.then(|| session::ProjectSnapshot::of(ticket, open));
            Ok(ExportPlan {
                kind: params.kind,
                purpose,
                source,
                mimo,
                description,
                destination: Destination {
                    staging,
                    final_folder,
                    index_root,
                    explicit_unnamed,
                },
                manifest: ManifestMeta {
                    project_name,
                    app_version: self.deps.app_version.to_string(),
                    created_utc,
                    display_design_name,
                    output_rate_auto,
                    design_id,
                },
                record: (purpose == ExportPurpose::Export).then_some(LastExportRecord {
                    mode: project_mode,
                    includes_mimo: open.results.mimo(project, compute_key).exported().is_some(),
                    design_name: requested_design_name,
                }),
                output_rate,
                output_rate_notes: output_rate_notes.clone(),
                extra_rates: params.extra_rates.clone(),
                eqapo_outputs,
                camilla_devices: params.camilla_devices.clone(),
                mdat_scope,
                originals: (facts.accepts_mdat_scope
                    && mdat_scope == secs_export::MdatScope::All)
                    .then(|| session::ProjectSnapshot::of(ticket, open)),
                source_sidecars: snapshot,
                project_keys,
                ticket,
                stale,
                spl_offset: secs_project::project_spl_offset(project),
                now_ms,
            })
        })
    }
    pub(crate) fn start_export<F>(
        &self,
        plan: ExportPlan,
        events: Arc<dyn EventSink>,
        complete: F,
    ) -> Result<JobStarted, IpcError>
    where
        F: FnOnce(ExportResult) -> Result<JobResult, IpcError> + Send + 'static,
    {
        let job_kind = plan.purpose.job_kind();
        let uuid = self.deps.uuid.clone();
        let session_for_design = self.session.clone();
        let completion_clock = self.deps.clock.clone();
        let completion_offset = self.deps.clock_offset_seconds.clone();
        let log = self.deps.log.clone();
        self.start_job(job_kind, events, move |job| {
            let ExportPlan {
                kind,
                purpose: _,
                source,
                mimo: selection,
                description,
                destination,
                manifest,
                record,
                output_rate,
                output_rate_notes,
                extra_rates,
                eqapo_outputs,
                camilla_devices,
                mdat_scope,
                originals,
                source_sidecars,
                project_keys,
                ticket,
                stale,
                spl_offset,
                now_ms,
            } = plan;
            job.cancel()
                .check()
                .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?;
            let ctx = super::calibration::compute_context(&job, false);

            if let DesignSource::Measurements { snapshot } = source {
                let originals = snapshot.load_originals(&job, ctx.budget())?;
                if originals.values.is_empty() {
                    return Err(IpcError::new(
                        ErrorCode::EngineInput,
                        "there are no measurements to export",
                    )
                    .with_param("reason", "no_measurements"));
                }
                let folder = destination.staging.as_path();
                let writer = BeforeAfterMdatWriter::prepare(
                    None,
                    mdat_scope,
                    &originals.values,
                    folder,
                    None,
                    None,
                    None,
                    now_ms,
                    &uuid,
                    &job,
                )?;
                let result = finish_export(
                    ExportFinish {
                        kind,
                        staging: folder.to_owned(),
                        final_folder: destination.final_folder,
                        index_root: destination.index_root,
                        explicit_unnamed: destination.explicit_unnamed,
                        replace_named: false,
                        paths: vec![commit_write(&job, || writer.write(&job))?],
                        output_rate: 48_000,
                        notes: Vec::new(),
                        stale: false,
                        main_config: None,
                        manifest: None,
                        compute_report: None,
                        record,
                        includes_mimo: false,
                    },
                    FinishDeps {
                        job: &job,
                        session: &session_for_design,
                        clock: &completion_clock,
                        clock_offset_seconds: &completion_offset,
                        log: &log,
                    },
                )?;
                return complete(result);
            }

            let facts = crate::export_folder::kind_facts(kind);
            let mdat = facts.is_mdat;
            let replay = matches!(source, DesignSource::Replay { .. });
            let (mut live_values, replay_snapshot, cached_sample_rate_policy, export_chain) =
                match source {
                    DesignSource::Live { design, settings } => {
                        let chain = Arc::new(design.signal_chain().clone());
                        (
                            mdat.then(|| (design, Arc::unwrap_or_clone(settings))),
                            None,
                            None,
                            chain,
                        )
                    }
                    DesignSource::Cached { chain } => (None, None, None, chain),
                    DesignSource::Replay {
                        snapshot,
                        chain,
                        sample_rate_policy,
                    } => (None, Some(snapshot), Some(sample_rate_policy), chain),
                    DesignSource::Measurements { .. } => unreachable!(),
                };
            let sources = source_sidecars
                .as_ref()
                .map(|snapshot| {
                    snapshot.log_source_warnings(&job);
                    snapshot
                        .sources
                        .iter()
                        .map(|(position, roles)| {
                            (
                                *position,
                                roles
                                    .iter()
                                    .map(|(role, source)| (role.clone(), source.as_ref().clone()))
                                    .collect(),
                            )
                        })
                        .collect::<secs_export::Sources>()
                })
                .unwrap_or_default();

            let (mimo_paths, mimo_applied, compute_report) =
                selection.map_or((None, None, None), |selection| {
                    (
                        Some(selection.paths),
                        selection.applied,
                        Some(selection.compute),
                    )
                });
            let mut mimo = if mdat {
                match (mimo_paths.as_ref(), mimo_applied) {
                    (Some(paths), Some(applied)) => Some(
                        description
                            .mimo_responses((**paths).clone(), Arc::unwrap_or_clone(applied)),
                    ),
                    _ => None,
                }
            } else {
                None
            };
            let cached_mimo_paths = replay
                .then(|| mimo_paths.as_ref().map(|paths| (**paths).clone()))
                .flatten();
            let export_mimo = facts
                .is_filter
                .then(|| mimo_paths.map(Arc::unwrap_or_clone))
                .flatten();
            let includes_mimo = export_mimo.is_some();
            let folder_includes_mimo =
                mimo.is_some() || includes_mimo || cached_mimo_paths.is_some();
            let export_graph = facts
                .writes_manifest
                .then(|| {
                    secs_graph::ExportGraph::build(
                        &export_chain,
                        export_mimo.as_ref(),
                        secs_graph::LfeChoice::DOLBY,
                    )
                    .map_err(export_error)
                })
                .transpose()?;
            let requested_design_name = record
                .as_ref()
                .and_then(|record| record.design_name.clone());
            let folder = destination.staging.as_path();
            let final_destination = destination.final_folder;
            let registry_base = destination.index_root;
            let explicit_unnamed = destination.explicit_unnamed;
            let mut main_config = None;
            let paths = match kind {
                ExportKind::CamillaDsp => {
                    let graph = export_graph
                        .as_ref()
                        .expect("a filter export has one validated graph");
                    let mut writer = CamillaWriter {
                        graph,
                        folder,
                        devices: camilla_devices.as_ref(),
                        output_rate,
                        project_name: manifest.project_name.clone(),
                        design_name: manifest.display_design_name.clone(),
                        design_id: manifest.design_id.clone().expect("filter export design id"),
                        labels: description.camilla(),
                        prepared: None,
                        main_config: std::path::PathBuf::new(),
                    };
                    writer.prepare(&job)?;
                    let (files, config) = commit_write(&job, || writer.write(&log, &job))?;
                    main_config = Some(config);
                    files
                }
                ExportKind::FilterText | ExportKind::EqualizerApo | ExportKind::Convolution => {
                    debug_assert!(facts.uses_filter_run);
                    let graph = export_graph
                        .as_ref()
                        .expect("a filter export has one validated graph");
                    let run = description.filters(graph.chain(), graph.mimo());
                    let options = secs_filters::Options {
                        output_rate,
                        extra_rates,
                    };
                    match kind {
                        ExportKind::FilterText => {
                            let writer = FilterTextWriter::prepare(&run, folder, &options, &job)?;
                            commit_write(&job, || writer.write(&log))?
                        }
                        ExportKind::EqualizerApo => {
                            let writer = EqapoWriter::prepare(
                                &run,
                                folder,
                                &options,
                                eqapo_outputs.as_deref(),
                                &job,
                            )?;
                            commit_write(&job, || writer.write(&log))?
                        }
                        ExportKind::Convolution => {
                            let writer = ConvolutionWriter::prepare(
                                &run,
                                &options,
                                requested_design_name.as_deref(),
                                &ctx,
                            )?;
                            commit_write(&job, || writer.write(folder, &log, &job))?
                        }
                        _ => unreachable!(),
                    }
                }
                kind => {
                    let (design, settings) = if let Some(values) = live_values.take() {
                        values
                    } else {
                        let loaded = replay_snapshot
                            .ok_or_else(|| {
                                IpcError::new(ErrorCode::Internal, "replay snapshot disappeared")
                            })?
                            .load_measurements(&job, ctx.budget())?;
                        job.cancel()
                            .check()
                            .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?;
                        session::commit(
                            &session_for_design,
                            ticket,
                            &job,
                            session::Finality::Streaming,
                            |open| {
                                let project = open.project();
                                let settings = secs_project::calibration_from_project(project);
                                let current_keys = ProjectKeys::of(project);
                                if project_keys != current_keys
                                    || !open
                                        .results
                                        .inputs_unchanged_since(&current_keys, &settings)
                                {
                                    return Err(IpcError::new(
                                        ErrorCode::StaleInputs,
                                        "project changed while computing",
                                    ));
                                }
                                Ok(((), false))
                            },
                        )?;
                        let mut settings = secs_project::calibration_from_project(&loaded.project);
                        if let Some(policy) = cached_sample_rate_policy {
                            settings.sample_rate_policy = policy;
                        }
                        let groups = super::calibration::project_groups(&loaded.project);
                        let inverted = loaded.project.config.inverted_mains();
                        let view = secs_engine::ProjectView {
                            groups: &groups,
                            project_xo: &loaded.project.xo,
                            target: &loaded.project.target,
                            inverted: &inverted,
                        };
                        let calibration = secs_engine::calibrate(
                            &secs_engine::CalibrationRequest {
                                view: &view,
                                irs: &loaded.values,
                                settings: &settings,
                                subs_only: false,
                            },
                            &ctx,
                        )
                        .map_err(super::calibration::engine_error)?;
                        let design = calibration.design;
                        drop(loaded);
                        if let Some(paths) = cached_mimo_paths.as_ref() {
                            mimo = Some(
                                description.mimo_responses(
                                    paths.clone(),
                                    design
                                        .mimo_responses(paths)
                                        .map_err(super::calibration::engine_error)?,
                                ),
                            );
                        }
                        (Arc::new(design), settings)
                    };
                    let originals = originals
                        .map(|snapshot| snapshot.load_originals(&job, ctx.budget()))
                        .transpose()?;
                    let original_values = originals
                        .as_ref()
                        .map_or(&[][..], |loaded| loaded.values.as_slice());
                    let run = ExportRun {
                        design: &design,
                        settings: &settings,
                    };
                    if kind == ExportKind::StagedMdat {
                        let writer = StagedMdatWriter::prepare(
                            &run,
                            folder,
                            mimo.as_ref(),
                            spl_offset,
                            now_ms,
                            &uuid,
                            &job,
                        )?;
                        vec![commit_write(&job, || writer.write(&job))?]
                    } else {
                        let writer = BeforeAfterMdatWriter::prepare(
                            Some(&run),
                            mdat_scope,
                            original_values,
                            folder,
                            mimo.as_ref(),
                            Some(&sources),
                            spl_offset,
                            now_ms,
                            &uuid,
                            &job,
                        )?;
                        vec![commit_write(&job, || writer.write(&job))?]
                    }
                }
            };
            let manifest_metadata =
                manifest
                    .design_id
                    .is_some()
                    .then(|| crate::design_export::DesignMetadata {
                        design_name: manifest.display_design_name,
                        project_name: manifest.project_name,
                        app_version: manifest.app_version,
                        created_utc: manifest.created_utc.expect("filter export timestamp"),
                        export_kind: kind,
                        mode: description.mode().to_owned(),
                        latency_ms: description.latency_ms(),
                        output_rate,
                        output_rate_auto: manifest.output_rate_auto,
                        graph: export_graph.expect("a manifest export has one validated graph"),
                        bypass_config: facts.accepts_camilla_devices.then(|| {
                            format!("configs/secs_{}_bypass.yml", description.camilla().mode)
                        }),
                    });
            let result = finish_export(
                ExportFinish {
                    kind,
                    staging: folder.to_owned(),
                    final_folder: final_destination,
                    index_root: registry_base,
                    explicit_unnamed,
                    replace_named: requested_design_name.is_some(),
                    paths,
                    output_rate,
                    notes: output_rate_notes,
                    stale,
                    main_config,
                    manifest: manifest_metadata,
                    compute_report,
                    record,
                    includes_mimo: folder_includes_mimo,
                },
                FinishDeps {
                    job: &job,
                    session: &session_for_design,
                    clock: &completion_clock,
                    clock_offset_seconds: &completion_offset,
                    log: &log,
                },
            )?;
            complete(result)
        })
    }
}

fn camilla_options(
    devices: Option<&CamillaDevices>,
    inputs: usize,
    outputs: usize,
) -> (Option<Device>, Option<Device>) {
    let Some(devices) = devices else {
        return (None, None);
    };
    let capture = match &devices.capture {
        CamillaCaptureDevice::File => None,
        CamillaCaptureDevice::Wasapi {
            device,
            format,
            exclusive,
            loopback,
        } => {
            let mut values = vec![
                ("type".into(), DeviceValue::Str("Wasapi".into())),
                ("channels".into(), DeviceValue::Int(inputs as i64)),
            ];
            if let Some(device) = device {
                values.push(("device".into(), DeviceValue::Str(device.clone())));
            }
            values.extend([
                ("format".into(), DeviceValue::Str(format.name().into())),
                ("exclusive".into(), DeviceValue::Bool(*exclusive)),
                ("loopback".into(), DeviceValue::Bool(*loopback)),
            ]);
            Some(Device(values))
        }
        CamillaCaptureDevice::Asio { device } => Some(Device(vec![
            ("type".into(), DeviceValue::Str("Asio".into())),
            ("channels".into(), DeviceValue::Int(inputs as i64)),
            ("device".into(), DeviceValue::Str(device.clone())),
        ])),
    };
    let playback = match &devices.playback {
        CamillaPlaybackDevice::File => None,
        CamillaPlaybackDevice::Wasapi {
            device,
            format,
            exclusive,
        } => {
            let mut values = vec![
                ("type".into(), DeviceValue::Str("Wasapi".into())),
                ("channels".into(), DeviceValue::Int(outputs as i64)),
            ];
            if let Some(device) = device {
                values.push(("device".into(), DeviceValue::Str(device.clone())));
            }
            values.extend([
                ("format".into(), DeviceValue::Str(format.name().into())),
                ("exclusive".into(), DeviceValue::Bool(*exclusive)),
            ]);
            Some(Device(values))
        }
        CamillaPlaybackDevice::Asio { device } => Some(Device(vec![
            ("type".into(), DeviceValue::Str("Asio".into())),
            ("channels".into(), DeviceValue::Int(outputs as i64)),
            ("device".into(), DeviceValue::Str(device.clone())),
        ])),
    };
    (capture, playback)
}

fn write_compute_provenance(
    folder: &Path,
    report: Option<&secs_types::compute::ComputeReport>,
) -> Result<Option<std::path::PathBuf>, IpcError> {
    let path = folder.join("compute-provenance.json");
    if let Some(report) =
        report.filter(|report| report.accelerated_systems > 0 || report.fallbacks > 0)
    {
        let bytes = serde_json::to_vec_pretty(report).map_err(export_error)?;
        secs_types::fs::write_atomic_bytes(&path, &bytes).map_err(export_error)?;
        Ok(Some(path))
    } else {
        // Reusing an export directory must not retain an earlier GPU run's metadata.
        match std::fs::remove_file(&path) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(export_error(error)),
        }
        Ok(None)
    }
}

fn rew_export_error(error: secs_export::ExportError) -> IpcError {
    match error {
        secs_export::ExportError::NoMeasurements => IpcError::new(
            ErrorCode::EngineInput,
            "there are no measurements to export",
        )
        .with_param("reason", "no_measurements"),
        secs_export::ExportError::NoResult => {
            IpcError::new(ErrorCode::EngineInput, "calibration must run before export")
        }
        error => export_error(error),
    }
}

fn export_error(error: impl std::fmt::Display) -> IpcError {
    IpcError::new(ErrorCode::ExportFailed, error.to_string())
}

fn filter_error(error: FiltersError) -> IpcError {
    match error {
        FiltersError::Scope(block) => IpcError::new(ErrorCode::ExportScope, error.to_string())
            .with_param("reason", block.name()),
        FiltersError::Cancelled => IpcError::new(ErrorCode::Cancelled, "cancelled"),
        _ => export_error(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secs_audio::{
        AudioBackend, AudioError, Direction, Endpoint, InputSession, OutputSession, ProbeResult,
        ShareMode, StreamSpec,
    };

    struct FakeBackend {
        endpoints: Vec<Endpoint>,
        fail: bool,
    }

    impl AudioBackend for FakeBackend {
        fn name(&self) -> &'static str {
            "output-rate-test"
        }

        fn enumerate(&self) -> Result<Vec<Endpoint>, AudioError> {
            if self.fail {
                Err(AudioError::Backend("test failure".into()))
            } else {
                Ok(self.endpoints.clone())
            }
        }

        fn probe(
            &self,
            _: &Endpoint,
            _: Direction,
            _: StreamSpec,
            _: ShareMode,
        ) -> Result<ProbeResult, AudioError> {
            unreachable!("the output-rate resolver only enumerates endpoints")
        }

        fn open_output(
            &self,
            _: &Endpoint,
            _: StreamSpec,
            _: ShareMode,
        ) -> Result<Box<dyn OutputSession>, AudioError> {
            unreachable!("the output-rate resolver only enumerates endpoints")
        }

        fn open_input(
            &self,
            _: &Endpoint,
            _: StreamSpec,
            _: ShareMode,
        ) -> Result<Box<dyn InputSession>, AudioError> {
            unreachable!("the output-rate resolver only enumerates endpoints")
        }
    }

    fn endpoint(rate: f64, is_default_output: bool) -> Endpoint {
        Endpoint {
            id: rate.to_string(),
            name: "test".into(),
            host_api: "test".into(),
            max_input_channels: 0,
            max_output_channels: 2,
            default_samplerate: rate,
            is_default_input: false,
            is_default_output,
        }
    }

    fn resolved(
        choice: OutputRateChoice,
        endpoints: Vec<Endpoint>,
        fail: bool,
    ) -> (u32, Vec<Notice>) {
        resolve_output_rate(choice, &move || {
            Box::new(FakeBackend {
                endpoints: endpoints.clone(),
                fail,
            })
        })
    }

    #[test]
    fn bundle_backup_removal_failure_is_an_export_warning_td198() {
        let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log: crate::LogSink = Arc::new(move |level, scope, line| {
            sink.lock()
                .unwrap()
                .push((level, scope.to_owned(), line.to_owned()));
        });
        let backup = std::path::PathBuf::from("leftover-backup");

        log_leftover_backup(&log, Some((backup.clone(), "backup is busy".into())));

        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(
            (lines[0].0, lines[0].1.as_str()),
            (crate::LogLevel::Warn, "export")
        );
        assert_eq!(
            lines[0].2,
            format!(
                "backup folder {} could not be removed after install: backup is busy",
                backup.display()
            )
        );
    }

    #[test]
    fn output_rate_resolver_uses_fixed_and_supported_default_rates() {
        assert_eq!(
            resolved(OutputRateChoice::Fixed(192_000), Vec::new(), true),
            (192_000, Vec::new())
        );
        for rate in [44_100.0, 96_000.0] {
            assert_eq!(
                resolved(OutputRateChoice::Auto, vec![endpoint(rate, true)], false),
                (rate as u32, Vec::new())
            );
        }
    }

    #[test]
    fn extra_rates_drop_the_resolved_auto_rate_and_refuse_a_chosen_one() {
        // Auto resolved to 44.1 kHz: the screen could not know, so it is dropped.
        assert_eq!(
            extra_rates_for(&[44_100, 96_000], 44_100, true).unwrap(),
            vec![96_000]
        );
        // A fixed main rate repeated as an extra rate is the user's mistake.
        assert!(extra_rates_for(&[48_000], 48_000, false).is_err());
        assert!(extra_rates_for(&[96_000, 96_000], 48_000, true).is_err());
        assert!(extra_rates_for(&[32_000], 48_000, false).is_err());
        assert_eq!(
            extra_rates_for(&[], 48_000, false).unwrap(),
            Vec::<u32>::new()
        );
    }

    #[test]
    fn output_rate_resolver_falls_back_for_bad_missing_and_failed_defaults() {
        let (rate, notes) = resolved(
            OutputRateChoice::Auto,
            vec![endpoint(32_000.0, true)],
            false,
        );
        assert_eq!(rate, 48_000);
        assert_eq!(notes[0].code, "output_rate_fallback");
        assert_eq!(
            notes[0].params.get("rate").map(String::as_str),
            Some("32000")
        );

        for (endpoints, fail) in [(vec![endpoint(96_000.0, false)], false), (Vec::new(), true)] {
            let (rate, notes) = resolved(OutputRateChoice::Auto, endpoints, fail);
            assert_eq!(rate, 48_000);
            assert_eq!(notes[0].code, "output_rate_fallback");
            assert!(notes[0].params.is_empty());
        }
    }

    #[test]
    fn provenance_records_actual_acceleration_and_clears_previous_gpu_metadata() {
        use secs_types::compute::{ComputeBackend, ComputeReport, ComputeStage};
        let folder =
            std::env::temp_dir().join(format!("secs-compute-export-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        assert!(
            write_compute_provenance(&folder, Some(&ComputeReport::default()))
                .unwrap()
                .is_none()
        );
        let mut report = ComputeReport {
            backend: ComputeBackend::Cuda,
            device: Some("Test GPU".into()),
            stage: Some(ComputeStage::IdealFirSweep),
            accelerated_systems: 2,
            ..Default::default()
        };
        let path = write_compute_provenance(&folder, Some(&report))
            .unwrap()
            .unwrap();
        let saved: ComputeReport = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved, report);
        report.backend = ComputeBackend::Cpu;
        report.accelerated_systems = 0;
        report.cpu_systems = 2;
        report.fallbacks = 2;
        write_compute_provenance(&folder, Some(&report)).unwrap();
        let fallback: ComputeReport =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(fallback, report);
        assert!(write_compute_provenance(&folder, None).unwrap().is_none());
        assert!(!path.exists());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
