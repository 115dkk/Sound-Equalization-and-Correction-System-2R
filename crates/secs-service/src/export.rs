use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use secs_camilla::{DesignLabels, Device, DeviceValue, Options as CamillaOptions};
use secs_export::{ExportError, ExportRun, MdatScope};
use secs_filters::FiltersError;
use secs_types::calibration::{CalibrationSettings, SampleRatePolicy, mode_tag};
use secs_types::ipc::{
    CamillaCaptureDevice, CamillaDevices, CamillaPlaybackDevice, ErrorCode, ExportKind,
    ExportParams, ExportResult as IpcExportResult, IpcError, JobResult, JobStarted, Notice,
    OutputRateChoice,
};

use crate::{
    EventSink, Service,
    export_plan::{
        DesignChain, DesignMdatExport, Destination, ExportContent, ExportPlan, ExportPurpose,
        FilterExport, FilterFormat, LastExportRecord, ManifestMeta, MdatDesign, MdatItems,
    },
    export_run::ExportDescription,
    lock,
    results::{MimoView, ProjectKeys, RunView},
    session::{self, ProjectSnapshot},
};

#[derive(Debug)]
pub(crate) struct ExportResult {
    pub files: Vec<String>,
    pub output_rate: u32,
    pub notes: Vec<Notice>,
    pub folder: String,
    pub stale: bool,
    pub main_config: Option<PathBuf>,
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

/// What a writer put in its folder.
struct Written {
    /// The paths the export reports, in the writer's order.
    reported: Vec<PathBuf>,
    /// Every file of a filter bundle relative to the folder, helper files
    /// included, for the design record. An mdat has no record.
    bundle: Vec<PathBuf>,
    /// The configuration a CamillaDSP apply loads.
    main_config: Option<PathBuf>,
    /// What the design record of a filter bundle says besides its files.
    manifest: Option<crate::design_export::DesignMetadata>,
}

/// The settled parts of a plan that every kind finishes with.
struct ExportFinish {
    kind: ExportKind,
    destination: Destination,
    output_rate: u32,
    notes: Vec<Notice>,
    compute: Option<secs_types::compute::ComputeReport>,
    stale: bool,
    record: Option<LastExportRecord>,
}

/// What an export job takes from the service.
struct ExportDeps {
    session: Arc<std::sync::Mutex<crate::Session>>,
    uuid: crate::UuidSource,
    clock: Arc<dyn Fn() -> crate::LocalTime + Send + Sync>,
    clock_offset_seconds: Arc<dyn Fn() -> i32 + Send + Sync>,
    log: crate::LogSink,
}

/// One running export. Every writer prepares its files first, which can be
/// cancelled, and stores them through [`commit_write`].
struct ExportJob<'a> {
    deps: &'a ExportDeps,
    job: &'a crate::jobs::JobContext,
    ctx: &'a secs_compute::Context,
    /// The folder the writer puts its files in.
    folder: &'a Path,
}

impl ExportJob<'_> {
    fn write_filter(
        &self,
        kind: ExportKind,
        export: FilterExport,
        output_rate: u32,
        notes: &mut Vec<Notice>,
    ) -> Result<Written, IpcError> {
        let FilterExport {
            format,
            chain,
            mimo,
            description,
            manifest,
        } = export;
        let graph = secs_graph::ExportGraph::build(
            chain.get(),
            mimo.as_ref(),
            secs_graph::LfeChoice::DOLBY,
        )
        .map_err(graph_error)?;
        // The graph has its own copy of both.
        drop((chain, mimo));
        peq_notice(graph.chain(), output_rate, notes);
        if let FilterFormat::Convolution { extra_rates, .. } = &format {
            for &rate in extra_rates {
                peq_notice(graph.chain(), rate, notes);
            }
        }
        let run = description.filters();
        let options = |extra_rates| secs_filters::Options {
            output_rate,
            extra_rates,
        };
        let mut bypass_config = None;
        let mut written = match format {
            FilterFormat::CamillaDsp { devices } => {
                let labels = description.camilla();
                bypass_config = Some(format!("configs/secs_{}_bypass.yml", labels.mode));
                self.write_camilla(&graph, devices.as_ref(), labels, &manifest, output_rate)?
            }
            FilterFormat::FilterText => self.install(
                secs_filters::prepare_filter_text(&graph, &run, &options(Vec::new()), self.ctx)
                    .map_err(filter_error)?,
            )?,
            FilterFormat::EqualizerApo { outputs } => self.install(
                secs_filters::prepare_eqapo(
                    &graph,
                    &run,
                    &options(Vec::new()),
                    outputs.as_deref(),
                    self.ctx,
                )
                .map_err(filter_error)?,
            )?,
            FilterFormat::Convolution {
                extra_rates,
                design_name,
            } => self.install(
                secs_filters::prepare_convolution(
                    &graph,
                    &run,
                    &options(extra_rates),
                    design_name.as_deref(),
                    self.ctx,
                )
                .map_err(filter_error)?,
            )?,
        };
        written.manifest = Some(crate::design_export::DesignMetadata {
            design_name: manifest.display_design_name,
            project_name: manifest.project_name,
            app_version: manifest.app_version,
            created_utc: manifest.created_utc,
            export_kind: kind,
            mode: description.mode().to_owned(),
            latency_ms: description.latency_ms(),
            output_rate,
            output_rate_auto: manifest.output_rate_auto,
            graph,
            bypass_config,
        });
        Ok(written)
    }

    fn write_camilla(
        &self,
        graph: &secs_graph::ExportGraph,
        devices: Option<&CamillaDevices>,
        labels: secs_camilla::RunLabels,
        manifest: &ManifestMeta,
        output_rate: u32,
    ) -> Result<Written, IpcError> {
        let (capture, playback) = camilla_options(
            devices,
            graph.chain().mains.len() + usize::from(!graph.chain().subs.is_empty()),
            graph.chain().mains.len() + graph.chain().subs.len(),
        );
        let name = format!("secs_{}", labels.mode);
        let options = CamillaOptions {
            capture,
            playback,
            output_rate,
            design: Some(DesignLabels {
                project_name: manifest.project_name.clone(),
                design_name: manifest.display_design_name.clone(),
                design_id: manifest.design_id.clone(),
                bypass: false,
            }),
            headroom: true,
            labels: true,
            bypass: true,
            note: labels.note,
            latency_ms: Some(labels.latency_ms),
            mode: labels.mode,
            ..CamillaOptions::default()
        };
        let config_dir = self.folder.join("configs");
        let prepared = secs_camilla::prepare_config(
            graph,
            self.folder,
            &config_dir,
            &name,
            &format!("{name}_"),
            &options,
            self.ctx,
            &|_| {},
        )
        .map_err(|error| match error {
            secs_camilla::CamillaError::Io(_) => export_error(error),
            secs_camilla::CamillaError::Graph(graph) => graph_error(graph),
            _ => design_error(error),
        })?;
        let mut written = self.install(prepared.into_bundle())?;
        // The writer leaves an `in.raw` that is already there, which may be the
        // user's own signal by now. The configuration reads it all the same, so
        // it stays among the bundle's files.
        let input = PathBuf::from("in.raw");
        let reads_input =
            devices.is_none_or(|devices| matches!(devices.capture, CamillaCaptureDevice::File));
        if reads_input && !written.bundle.contains(&input) {
            written.bundle.push(input);
        }
        written.main_config = Some(config_dir.join(format!("{name}.yml")));
        Ok(written)
    }

    fn install(&self, prepared: secs_graph::files::PreparedBundle) -> Result<Written, IpcError> {
        let bundle = prepared
            .files()
            .iter()
            .map(|(path, _)| path.clone())
            .collect();
        let installed = commit_write(self.job, || {
            secs_graph::files::install_bundle(self.folder, prepared, self.ctx, &|_, _| Ok(()))
                .map_err(export_error)
        })?;
        log_leftover_backup(&self.deps.log, installed.leftover_backup);
        Ok(Written {
            reported: installed.files,
            bundle,
            main_config: None,
            manifest: None,
        })
    }

    fn write_design_mdat(
        &self,
        export: DesignMdatExport,
        now_ms: i64,
    ) -> Result<Written, IpcError> {
        let DesignMdatExport {
            items,
            design,
            project,
            spl_offset,
        } = export;
        project.log_source_warnings(self.job);
        let (design, settings, mimo) = match design {
            MdatDesign::Live {
                design,
                settings,
                mimo,
            } => (design, settings, mimo),
            MdatDesign::Replay {
                sample_rate_policy,
                mimo,
                description,
            } => {
                let (design, settings) = self.replay(&project, sample_rate_policy)?;
                let mimo = mimo
                    .map(|paths| {
                        let applied = design
                            .mimo_responses(&paths)
                            .map_err(super::calibration::engine_error)?;
                        Ok::<_, IpcError>(description.mimo_responses(paths, applied))
                    })
                    .transpose()?;
                (Arc::new(design), settings, mimo)
            }
        };
        let run = ExportRun {
            design: &design,
            settings: &settings,
        };
        let label = settings.label();
        let (name, items) = match items {
            MdatItems::Staged => {
                self.job
                    .report_progress(secs_types::rules::stage::EXPORT_RESPONSES, 0, 0);
                let items = match &mimo {
                    Some(mimo) => secs_export::stage_items_mimo(&run, mimo, Some(&label)),
                    None => secs_export::stage_items(&run, Some(&label)),
                };
                (
                    secs_export::staged_mdat_filename(&label),
                    items.map_err(rew_export_error)?,
                )
            }
            MdatItems::BeforeAfter(scope) => {
                let originals = (scope == MdatScope::All)
                    .then(|| self.load_originals(&project))
                    .transpose()?;
                let originals = originals
                    .as_ref()
                    .map_or(&[][..], |loaded| loaded.values.as_slice());
                let sources = project
                    .sources
                    .iter()
                    .map(|(position, roles)| {
                        let roles = roles.iter();
                        let roles = roles.map(|(role, source)| (role.clone(), (**source).clone()));
                        (*position, roles.collect())
                    })
                    .collect::<secs_export::Sources>();
                self.job
                    .report_progress(secs_types::rules::stage::EXPORT_RESPONSES, 0, 0);
                let items = secs_export::rew_mdat_items(
                    Some(&run),
                    scope,
                    originals,
                    mimo.as_ref(),
                    Some(&sources),
                );
                (
                    secs_export::rew_mdat_filename(scope, &label),
                    items.map_err(rew_export_error)?,
                )
            }
        };
        self.write_mdat(&name, &items, spl_offset, now_ms)
    }

    /// Calculates a cached design again from the stored measurements.
    fn replay(
        &self,
        project: &ProjectSnapshot,
        sample_rate_policy: SampleRatePolicy,
    ) -> Result<(secs_engine::Design, CalibrationSettings), IpcError> {
        let loaded = project.load_measurements(&self.deps.session, self.job, self.ctx.budget())?;
        self.job
            .cancel()
            .check()
            .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?;
        let planned_keys = ProjectKeys::of(&project.project);
        session::commit(
            &self.deps.session,
            project.ticket,
            self.job,
            session::Finality::Streaming,
            |open| {
                let project = open.project();
                let settings = secs_project::calibration_from_project(project);
                let current_keys = ProjectKeys::of(project);
                if planned_keys != current_keys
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
        settings.sample_rate_policy = sample_rate_policy;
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
            self.ctx,
        )
        .map_err(super::calibration::engine_error)?;
        Ok((calibration.design, settings))
    }

    /// Reads the stored measurements, and refuses them when one was recorded
    /// again meanwhile: its new samples would get the old time and level.
    fn load_originals(
        &self,
        project: &ProjectSnapshot,
    ) -> Result<crate::measurement_load::LoadedOriginals<'_>, IpcError> {
        let loaded = project.load_originals(self.job, self.ctx.budget())?;
        if project.recorded_again(&self.deps.session).is_some() {
            return Err(IpcError::new(
                ErrorCode::StaleInputs,
                "project changed while computing",
            ));
        }
        Ok(loaded)
    }

    fn write_measurements(
        &self,
        project: &ProjectSnapshot,
        now_ms: i64,
    ) -> Result<Written, IpcError> {
        let originals = self.load_originals(project)?;
        let scope = MdatScope::Measurements;
        let items = secs_export::rew_mdat_items(None, scope, &originals.values, None, None)
            .map_err(rew_export_error)?;
        self.write_mdat(
            &secs_export::rew_mdat_filename(scope, ""),
            &items,
            None,
            now_ms,
        )
    }

    fn write_mdat(
        &self,
        name: &str,
        items: &[secs_mdat::MeasurementInput],
        spl_offset: Option<f64>,
        now_ms: i64,
    ) -> Result<Written, IpcError> {
        let bytes = mdat_bytes(items, spl_offset, now_ms, &self.deps.uuid, self.ctx)
            .map_err(rew_export_error)?;
        let destination = self.folder.join(name);
        commit_write(self.job, || {
            std::fs::create_dir_all(self.folder).map_err(export_error)?;
            write_mdat_file(&destination, &bytes, self.ctx)
        })?;
        Ok(Written {
            reported: vec![destination],
            bundle: Vec::new(),
            main_config: None,
            manifest: None,
        })
    }

    fn finish(&self, finish: ExportFinish, written: Written) -> Result<ExportResult, IpcError> {
        let ExportFinish {
            kind,
            destination,
            output_rate,
            mut notes,
            compute,
            stale,
            record,
        } = finish;
        let Written {
            reported: mut paths,
            mut bundle,
            mut main_config,
            manifest,
        } = written;
        let staging = destination.staging.as_path();
        let final_folder = destination.final_folder.as_path();
        if let Some(path) = write_compute_provenance(staging, compute.as_ref())? {
            paths.push(path);
            bundle.push(COMPUTE_PROVENANCE.into());
        }
        let mut design_id = None;
        if let Some(metadata) = &manifest {
            let (manifest_path, id) =
                crate::design_export::write_manifest(staging, &bundle, metadata, self.ctx)
                    .map_err(export_error)?;
            paths.push(manifest_path);
            design_id = Some(id);
        }
        if destination.replaces_folder() {
            crate::design_export::replace_folder_with_log(staging, final_folder, &self.deps.log)
                .map_err(export_error)?;
            for path in paths.iter_mut().chain(&mut main_config) {
                if let Ok(relative) = path.strip_prefix(staging) {
                    *path = final_folder.join(relative);
                }
            }
        }
        if let Some(base) = &destination.index_root {
            let rebuilt = if destination.explicit_unnamed {
                crate::design_export::rebuild_index_selected_with_log(
                    base,
                    final_folder,
                    &self.deps.log,
                )
            } else {
                crate::design_export::rebuild_index_with_log(base, &self.deps.log)
            };
            // The bundle is already installed, and the next export builds the
            // index again (docs/DEVIATIONS.md F21): a folder that may not be
            // written beside the chosen one, such as C:\, is not a failed export.
            if let Err(error) = rebuilt {
                let path = crate::design_export::index_path(base);
                (self.deps.log)(
                    crate::LogLevel::Warn,
                    "export",
                    &format!("could not write design index {}: {error}", path.display()),
                );
                notes.push(Notice {
                    code: "design_index_failed".into(),
                    params: [
                        ("path".into(), path.to_string_lossy().into_owned()),
                        ("error".into(), error.to_string()),
                    ]
                    .into(),
                });
            }
        }
        let result = ExportResult {
            files: paths
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            output_rate,
            notes,
            folder: final_folder.to_string_lossy().into_owned(),
            stale,
            main_config,
            design_id: design_id.clone(),
        };
        if let Some(record) = record {
            lock(&self.deps.session).record_export(secs_types::local_api::LastExport {
                kind,
                folder: result.folder.clone(),
                mimo: record.includes_mimo,
                mode: record.mode,
                design_name: record.design_name,
                design_id,
                time: (self.deps.clock)()
                    .shift_seconds((self.deps.clock_offset_seconds)().saturating_neg())
                    .rfc3339_utc(),
            });
        }
        Ok(result)
    }
}

fn commit_write<T>(
    job: &crate::jobs::JobContext,
    write: impl FnOnce() -> Result<T, IpcError>,
) -> Result<T, IpcError> {
    job.begin_commit()?;
    write()
}

/// Builds an mdat of `items`. Every measurement and mdat of the process draws
/// from the one UUID source, so it is let go before the file is built.
pub(crate) fn mdat_bytes(
    items: &[secs_mdat::MeasurementInput],
    spl_offset: Option<f64>,
    now_ms: i64,
    uuid: &crate::UuidSource,
    ctx: &secs_compute::Context,
) -> Result<Vec<u8>, ExportError> {
    let uuids = {
        let mut uuid = lock(uuid);
        items
            .iter()
            .map(|_| uuid.as_mut()())
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut uuids = uuids.into_iter();
    // The builder asks for exactly one UUID per item.
    let mut next = || {
        uuids
            .next()
            .ok_or_else(|| ExportError::Random("no UUID left".into()))
    };
    secs_export::mdat_items_to_bytes(items, spl_offset, now_ms, &mut next, ctx)
}

/// Writes an mdat's bytes in chunks so the job can say how far the write is.
/// The count is the bytes handed to the file: `write_atomic` syncs once after
/// the last chunk and renames, as it did for the whole buffer (a sync per
/// chunk would only slow the save).
fn write_mdat_file(
    destination: &Path,
    bytes: &[u8],
    ctx: &secs_compute::Context,
) -> Result<(), IpcError> {
    const CHUNK_BYTES: usize = 1024 * 1024;

    let total = u64::try_from(bytes.len()).expect("the resident mdat length fits in u64");
    if total == 0 {
        return secs_types::fs::write_atomic(destination, |_| Ok(())).map_err(export_error);
    }
    let progress = ctx.stage(secs_types::rules::stage::EXPORT_WRITE, total);
    secs_types::fs::write_atomic(destination, |file| {
        use std::io::Write as _;

        let mut done = 0_u64;
        for chunk in bytes.chunks(CHUNK_BYTES) {
            file.write_all(chunk)?;
            done = done
                .checked_add(u64::try_from(chunk.len()).expect("one mdat chunk length fits in u64"))
                .expect("written mdat bytes do not exceed the total");
            progress.set(done);
        }
        Ok(())
    })
    .map_err(export_error)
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

/// Adds the `output_rate_peq` note when a main's PEQ response at `rate` leaves
/// the 48 kHz design by more than 0.5 dB, for the main and frequency where it
/// leaves it most. Rebuilding an RBJ cascade at another rate bends its treble
/// even when each centre, Q and gain stays the same (ADR 0017).
fn peq_notice(chain: &secs_types::chain::SignalChain, rate: u32, notes: &mut Vec<Notice>) {
    if rate == secs_graph::SAMPLE_RATE {
        return;
    }
    let upper = 20000_f64.min(0.45 * f64::from(rate));
    let frequencies = (20..=upper as u32).map(f64::from).collect::<Vec<_>>();
    let mut worst = (0.5, None);
    for main in &chain.mains {
        let mut difference = vec![0.; frequencies.len()];
        for &(hz, q, gain) in main.input_peq.iter().chain(&main.top_peq) {
            let response =
                |sr| secs_dsp::response::peaking_response(&frequencies, hz, q, gain, f64::from(sr));
            let designed = response(secs_graph::SAMPLE_RATE);
            let emitted = response(rate);
            for ((db, original), actual) in difference.iter_mut().zip(designed).zip(emitted) {
                *db += 10. * (actual.norm_sqr() / original.norm_sqr()).log10();
            }
        }
        for (hz, db) in frequencies.iter().zip(difference) {
            if db.abs() > worst.0 {
                worst = (db.abs(), Some((main.role.as_str(), hz)));
            }
        }
    }
    if let (db, Some((role, hz))) = worst {
        notes.push(Notice {
            code: "output_rate_peq".into(),
            params: BTreeMap::from([
                ("role".into(), role.into()),
                ("rate".into(), rate.to_string()),
                ("hz".into(), hz.to_string()),
                ("db".into(), format!("{db:.2}")),
            ]),
        });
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

fn no_calibration() -> IpcError {
    IpcError::new(ErrorCode::EngineInput, "calibration must run before export")
}

/// Refuses parameters that do not apply to the kind or cannot be used, and
/// returns the design name and the extra rates to write.
fn check_params(
    params: &ExportParams,
    output_rate: u32,
    output_rate_auto: bool,
) -> Result<(Option<String>, Vec<u32>), IpcError> {
    let facts = crate::export_folder::kind_facts(params.kind);
    let refused = |detail: &str, reason: &str| {
        IpcError::new(ErrorCode::InvalidRequest, detail).with_param("reason", reason)
    };
    crate::export_folder::refuse_relative(&params.folder)?;
    let design_name = crate::design_export::validate_design_name(params.design_name.as_deref())
        .map_err(|reason| refused("invalid design name", &reason))?;
    if design_name.is_some() && !facts.needs_design_name {
        return Err(refused(
            "design_name only applies to filter exports",
            "design_name",
        ));
    }
    if let Some(devices) = &params.camilla_devices {
        if !facts.accepts_camilla_devices {
            return Err(refused(
                "camilla_devices only applies to CamillaDSP",
                "camilla_devices",
            ));
        }
        if matches!(&devices.capture, CamillaCaptureDevice::Asio { device } if device.trim().is_empty())
            || matches!(&devices.playback, CamillaPlaybackDevice::Asio { device } if device.trim().is_empty())
        {
            return Err(refused(
                "invalid CamillaDSP device options",
                "camilla_asio_device",
            ));
        }
        if matches!(
            &devices.capture,
            CamillaCaptureDevice::Wasapi {
                exclusive: true,
                loopback: true,
                ..
            }
        ) {
            return Err(refused(
                "invalid CamillaDSP device options",
                "camilla_wasapi_loopback_exclusive",
            ));
        }
    }
    if params.mdat_scope.is_some() && !facts.accepts_mdat_scope {
        return Err(refused("mdat_scope only applies to REW mdat", "mdat_scope"));
    }
    if !params.extra_rates.is_empty() && !facts.accepts_extra_rates {
        return Err(refused(
            "extra_rates only applies to convolution export",
            "extra_rates",
        ));
    }
    let extra_rates = extra_rates_for(&params.extra_rates, output_rate, output_rate_auto)?;
    Ok((design_name, extra_rates))
}

/// Plans an mdat of the original measurements. It has no design, so the
/// project's own mode stands in the export record.
fn plan_measurements(
    kind: ExportKind,
    purpose: ExportPurpose,
    project: ProjectSnapshot,
    folder: PathBuf,
    explicit: bool,
    now_ms: i64,
) -> Result<ExportPlan, IpcError> {
    if project
        .records()
        .iter()
        .all(|record| record.ir.values().all(String::is_empty))
    {
        return Err(rew_export_error(ExportError::NoMeasurements));
    }
    let mode = mode_tag(secs_project::calibration_from_project(&project.project).mode);
    Ok(ExportPlan {
        kind,
        purpose,
        content: ExportContent::Measurements(Box::new(project)),
        destination: Destination {
            staging: folder.clone(),
            staging_is_ours: false,
            final_folder: folder,
            index_root: None,
            explicit_unnamed: explicit,
        },
        record: (purpose == ExportPurpose::Export).then(|| LastExportRecord {
            mode: mode.to_owned(),
            includes_mimo: false,
            design_name: None,
        }),
        output_rate: 48_000,
        output_rate_notes: Vec::new(),
        compute: None,
        stale: false,
        now_ms,
    })
}

impl Service {
    pub(crate) fn plan_export(
        &self,
        params: ExportParams,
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
            let (design_name, extra_rates) = check_params(&params, output_rate, output_rate_auto)?;
            let scope = params.mdat_scope.unwrap_or_default();
            let explicit = !params.folder.is_empty();
            let base = if explicit {
                PathBuf::from(&params.folder)
            } else {
                self.resolved_export_base_for(open)?
            };
            if scope == MdatScope::Measurements {
                let folder = if explicit {
                    base
                } else {
                    crate::export_folder::measurement_mdat_folder(&base, now)
                };
                let project = ProjectSnapshot::of(ticket, open);
                return plan_measurements(params.kind, purpose, project, folder, explicit, now_ms);
            }

            let project = open.project();
            let calibration = open
                .results
                .calibration(project)
                .ok_or_else(no_calibration)?;
            let description =
                crate::export_run::describe(&open.results, project, compute_key, now)?;
            let mimo = open.results.mimo(project, compute_key).exported();
            if let Some(block) = open.results.export_block(project, compute_key, params.kind) {
                return Err(IpcError::new(
                    ErrorCode::ExportScope,
                    "the chosen filter export cannot carry this result",
                )
                .with_param("reason", block.name()));
            }
            // The exported result's own mode: the project's setting may have
            // changed since, and a stale result can still be exported.
            let mode = description.mode();
            let filter = |format, description: ExportDescription| {
                let project_name = project.name.trim();
                let manifest = ManifestMeta {
                    project_name: (!project_name.is_empty()).then(|| project_name.to_owned()),
                    app_version: self.deps.app_version.to_string(),
                    created_utc: crate::design_export::created_utc(now_ms).map_err(export_error)?,
                    display_design_name: design_name
                        .clone()
                        .unwrap_or_else(|| description.label().to_owned()),
                    output_rate_auto,
                    design_id: open
                        .results
                        .design_id(project, compute_key)
                        .map_err(export_error)?
                        .ok_or_else(no_calibration)?,
                };
                Ok::<_, IpcError>(ExportContent::Filter(Box::new(FilterExport {
                    format,
                    chain: match calibration {
                        RunView::Live { run, .. } => DesignChain::Live(run.shared_design()),
                        RunView::Cached { cache, .. } => {
                            DesignChain::Cached(cache.calibration_chain.clone())
                        }
                    },
                    mimo: mimo.and_then(MimoView::paths).cloned(),
                    description,
                    manifest,
                })))
            };
            let mdat = |items, description: ExportDescription| {
                let paths = mimo.and_then(MimoView::paths).cloned();
                ExportContent::Design(Box::new(DesignMdatExport {
                    items,
                    design: match calibration {
                        RunView::Live { run, .. } => MdatDesign::Live {
                            design: run.shared_design(),
                            settings: run.settings.clone(),
                            mimo: paths
                                .zip(mimo.and_then(MimoView::applied).cloned())
                                .map(|(paths, applied)| description.mimo_responses(paths, applied)),
                        },
                        RunView::Cached { cache, .. } => MdatDesign::Replay {
                            sample_rate_policy: cache.labels.sample_rate_policy,
                            mimo: paths,
                            description,
                        },
                    },
                    project: ProjectSnapshot::of(ticket, open),
                    spl_offset: secs_project::project_spl_offset(project),
                }))
            };
            let content = match params.kind {
                ExportKind::CamillaDsp => filter(
                    FilterFormat::CamillaDsp {
                        devices: params.camilla_devices,
                    },
                    description,
                )?,
                ExportKind::FilterText => filter(FilterFormat::FilterText, description)?,
                ExportKind::EqualizerApo => filter(
                    FilterFormat::EqualizerApo {
                        outputs: eqapo_outputs(project),
                    },
                    description,
                )?,
                ExportKind::Convolution => filter(
                    FilterFormat::Convolution {
                        extra_rates,
                        design_name: design_name.clone(),
                    },
                    description,
                )?,
                ExportKind::StagedMdat => mdat(MdatItems::Staged, description),
                ExportKind::BeforeAfterMdat => mdat(MdatItems::BeforeAfter(scope), description),
            };
            let final_folder = match design_name.as_deref() {
                Some(name) => crate::design_export::named_folder(&base, params.kind, name),
                None if explicit => base.clone(),
                None => {
                    crate::export_folder::kind_folder(&base, params.kind, mimo.is_some(), mode, now)
                }
            };
            let explicit_unnamed = explicit && design_name.is_none();
            let index_root = if !facts.writes_manifest || purpose != ExportPurpose::Export {
                None
            } else if explicit_unnamed {
                final_folder.parent().map(Path::to_path_buf)
            } else {
                Some(base)
            };
            Ok(ExportPlan {
                kind: params.kind,
                purpose,
                content,
                destination: Destination {
                    staging: if design_name.is_some() {
                        crate::design_export::staging_folder(&final_folder)
                    } else {
                        final_folder.clone()
                    },
                    // An apply passes the staging folder it named as `folder`.
                    staging_is_ours: design_name.is_some() || purpose == ExportPurpose::Apply,
                    final_folder,
                    index_root,
                    explicit_unnamed,
                },
                record: (purpose == ExportPurpose::Export).then(|| LastExportRecord {
                    mode: mode.to_owned(),
                    includes_mimo: mimo.is_some(),
                    design_name,
                }),
                output_rate,
                output_rate_notes,
                compute: mimo.and_then(MimoView::compute).cloned(),
                stale: calibration.stale(),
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
        let deps = ExportDeps {
            session: self.session.clone(),
            uuid: self.deps.uuid.clone(),
            clock: self.deps.clock.clone(),
            clock_offset_seconds: self.deps.clock_offset_seconds.clone(),
            log: self.deps.log.clone(),
        };
        self.start_job(plan.purpose.job_kind(), events, move |job| {
            let ExportPlan {
                kind,
                purpose: _,
                content,
                destination,
                record,
                output_rate,
                mut output_rate_notes,
                compute,
                stale,
                now_ms,
            } = plan;
            let folder = destination.staging.clone();
            // Dropped last, after `complete` has installed the folder or failed.
            let _staging = destination
                .staging_is_ours
                .then(|| crate::design_export::StagingGuard::new(folder.clone(), deps.log.clone()));
            job.cancel()
                .check()
                .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?;
            let ctx = super::calibration::compute_context(&job, false);
            let export = ExportJob {
                deps: &deps,
                job: &job,
                ctx: &ctx,
                folder: &folder,
            };
            let written = match content {
                ExportContent::Filter(filter) => {
                    export.write_filter(kind, *filter, output_rate, &mut output_rate_notes)?
                }
                ExportContent::Design(mdat) => export.write_design_mdat(*mdat, now_ms)?,
                ExportContent::Measurements(project) => {
                    export.write_measurements(&project, now_ms)?
                }
            };
            complete(export.finish(
                ExportFinish {
                    kind,
                    destination,
                    output_rate,
                    notes: output_rate_notes,
                    compute,
                    stale,
                    record,
                },
                written,
            )?)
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

const COMPUTE_PROVENANCE: &str = "compute-provenance.json";

fn write_compute_provenance(
    folder: &Path,
    report: Option<&secs_types::compute::ComputeReport>,
) -> Result<Option<std::path::PathBuf>, IpcError> {
    let path = folder.join(COMPUTE_PROVENANCE);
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

fn rew_export_error(error: ExportError) -> IpcError {
    match error {
        ExportError::NoMeasurements => IpcError::new(
            ErrorCode::EngineInput,
            "there are no measurements to export",
        )
        .with_param("reason", "no_measurements"),
        ExportError::NoResult => {
            IpcError::new(ErrorCode::EngineInput, "calibration must run before export")
        }
        ExportError::Io(_) | ExportError::Random(_) => export_error(error),
        _ => design_error(error),
    }
}

fn export_error(error: impl std::fmt::Display) -> IpcError {
    IpcError::new(ErrorCode::ExportFailed, error.to_string())
}

fn design_error(error: impl std::fmt::Display) -> IpcError {
    export_error(error).with_param("reason", "invalid_design")
}

fn graph_error(error: secs_graph::GraphError) -> IpcError {
    if let secs_graph::GraphError::AboveNyquist { ref hz, rate, .. } = error {
        export_error(&error)
            .with_param("reason", "above_nyquist")
            .with_param("hz", hz.clone())
            .with_param("rate", rate.to_string())
    } else {
        design_error(error)
    }
}

fn filter_error(error: FiltersError) -> IpcError {
    match error {
        FiltersError::Scope(block) => IpcError::new(ErrorCode::ExportScope, error.to_string())
            .with_param("reason", block.name()),
        FiltersError::Cancelled => IpcError::new(ErrorCode::Cancelled, "cancelled"),
        FiltersError::Graph(graph) => graph_error(graph),
        FiltersError::Io(_) => export_error(error),
        FiltersError::Invalid(_) => design_error(error),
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
    fn independent_rate_cases_match_the_rbj_magnitude() {
        // The expected values come from the RBJ magnitude written with real
        // cosines and sines, swept in quarter hertz outside this code.
        let mut chain = secs_types::chain::SignalChain {
            sample_rate: 48000,
            mains: vec![],
            subs: vec![],
            sub_bus_peq: vec![],
            main_extra_ms: 0.,
            lift_ms: 0.,
            latency_ms: 0.,
        };
        chain.mains.push(secs_types::chain::MainChannel {
            role: "R".into(),
            input_peq: vec![],
            fir: vec![1.],
            gain_db: 0.,
            polarity: None,
            delay_ms: 0.,
            xo_hz: None,
            top_peq: vec![],
            align_delay_ms: 0.,
        });
        for (rate, fc, q, gain, expected) in [
            (44100, 16500., 2., 3., None),
            (88200, 8400., 3.4, -4., None),
            (96000, 3450., 2.42, 6., None),
            (176400, 13780., 5.2, -7.5, Some("2.16")),
            (192000, 17920., 1.8, 4., Some("2.32")),
        ] {
            chain.mains[0].top_peq = vec![(fc, q, gain)];
            let mut notes = Vec::new();
            peq_notice(&chain, rate, &mut notes);
            assert_eq!(
                notes.first().map(|n| n.params["db"].as_str()),
                expected,
                "{rate}"
            );
        }
        // One note for the rate, for the main that changes most.
        let mut quieter = chain.mains[0].clone();
        quieter.role = "L".into();
        quieter.top_peq = vec![(17920., 1.8, 2.)];
        chain.mains.insert(0, quieter);
        let mut notes = Vec::new();
        peq_notice(&chain, 192000, &mut notes);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].params["role"], "R");
        assert_eq!(notes[0].params["db"], "2.32");
    }

    #[test]
    fn export_names_the_filter_a_44100_hz_output_cannot_hold() {
        let error = filter_error(FiltersError::Graph(secs_graph::GraphError::AboveNyquist {
            field: "main.L.peq".into(),
            hz: "22300".into(),
            rate: 44100,
        }));
        assert_eq!(error.code, ErrorCode::ExportFailed);
        assert_eq!(error.params["reason"], "above_nyquist");
        assert_eq!(error.params["hz"], "22300");
        assert_eq!(error.params["rate"], "44100");
    }

    #[test]
    fn export_content_errors_distinguish_file_errors() {
        let error = filter_error(FiltersError::Graph(secs_graph::GraphError::Invalid(
            "main.L".into(),
        )));
        assert_eq!(
            error.params.get("reason").map(String::as_str),
            Some("invalid_design")
        );
        let io = filter_error(FiltersError::Io(std::io::Error::other("write")));
        assert!(!io.params.contains_key("reason"));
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
