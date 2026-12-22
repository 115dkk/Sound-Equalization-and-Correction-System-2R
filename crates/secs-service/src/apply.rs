use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use secs_types::ipc::*;

use crate::export_plan::ExportPurpose;
use crate::{
    ApplyAdapter, EventSink, LogLevel, LogSink, ManagedHostAdapter, Service, results::MimoView,
};

const TIMEOUT: Duration = Duration::from_secs(2);
const EQAPO_FOLDER: &str = "SECS2R";
const EQAPO_BACKUP: &str = "config.txt.secs2r-backup";
const CAMILLA_CURRENT: &str = "camilladsp-current.txt";
const RETAINED_GENERATIONS: &str = "secs-retained-generations.txt";
/// The [`HOST_PROTOCOL`] that brought [`HostRequest::ReleaseTarget`].
const RELEASE_PROTOCOL: u32 = 1;

impl Service {
    /// Each target answers for itself: one that cannot be read never hides the
    /// others or the managed service.
    pub(crate) fn apply_status(&self) -> ApplyStatus {
        let current = self.current_design_identity();
        let address = self.app_settings.apply().camilla.address;
        let camilla = match self.deps.apply.camilla_status(&address, TIMEOUT) {
            Ok(status) => {
                let design = match (&current, &status.title, &status.description) {
                    (Some(identity), Some(title), Some(description))
                        if secs_camilla::config_carries_design(title, description, identity) =>
                    {
                        DesignMatch::This {
                            design_id: identity.design_id.clone(),
                        }
                    }
                    (_, Some(title), _) => DesignMatch::Other {
                        title: title.clone(),
                    },
                    _ => DesignMatch::Unknown,
                };
                CamillaApplyStatus {
                    reachable: true,
                    error: None,
                    status: Some(status),
                    design,
                }
            }
            Err(error) => CamillaApplyStatus {
                reachable: false,
                error: Some(error),
                status: None,
                design: DesignMatch::Unknown,
            },
        };
        let host = self.deps.managed_host.service_state();
        let host_status = (host == ServiceState::Running)
            .then(|| host_status(self.deps.managed_host.as_ref()).ok())
            .flatten();
        ApplyStatus {
            camilla,
            eqapo: self.eqapo_status(),
            host,
            host_status,
            current_design_id: current.map(|identity| identity.design_id),
        }
    }

    pub(crate) fn start_apply_camilla(
        &self,
        params: ApplyCamillaParams,
        events: Arc<dyn EventSink>,
    ) -> Result<JobStarted, IpcError> {
        let settings = self.app_settings.apply().camilla;
        let managed_exe = if settings.level == ApplyLevel::Manage {
            Some(
                settings
                    .exe_path
                    .clone()
                    .filter(|path| !path.trim().is_empty())
                    .ok_or_else(|| {
                        IpcError::new(
                            ErrorCode::InvalidRequest,
                            "managed CamillaDSP needs an executable path",
                        )
                        .with_param("field", "apply.camilla.exe_path")
                    })?,
            )
        } else {
            None
        };
        check_level(settings.level, "camilladsp")?;
        let managed_port = port_from_address(&settings.address)?;
        let final_folder = self.app_data_path().join("applied/camilladsp");
        let stage = crate::design_export::staging_folder(&final_folder);
        remove_stage(&stage)?;
        let address = settings.address;
        let final_for_job = final_folder.clone();
        let current_marker = final_folder.with_file_name(CAMILLA_CURRENT);
        let apply = self.deps.apply.clone();
        let managed_host = self.deps.managed_host.clone();
        let log = self.deps.log.clone();
        let plan = self.plan_export(
            ExportParams {
                kind: ExportKind::CamillaDsp,
                folder: stage.to_string_lossy().into_owned(),
                mdat_scope: None,
                design_name: None,
                camilla_devices: params.camilla_devices,
                // Applying writes one rate: the profile's output rate.
                extra_rates: Vec::new(),
            },
            ExportPurpose::Apply,
        )?;
        self.start_export(plan, events, move |result| {
            let design_id = result.design_id.clone().ok_or_else(|| {
                IpcError::new(ErrorCode::Internal, "CamillaDSP export has no design id")
            })?;
            let stage = PathBuf::from(&result.folder);
            let main_config = result.main_config.as_ref().ok_or_else(|| {
                IpcError::new(ErrorCode::Internal, "CamillaDSP export has no main config")
            })?;
            let relative = main_config.strip_prefix(&stage).map_err(|_| {
                IpcError::new(
                    ErrorCode::Internal,
                    "CamillaDSP main config is outside the export folder",
                )
            })?;
            let text = fs::read_to_string(stage.join(relative))
                .map_err(|error| io_error(stage.join(relative), &error))?;
            // CamillaDSP identifies a convolution filter by its absolute file
            // name, so every attempt gets another generation even when the
            // design id is unchanged.
            if let Err(error) = apply.before_generation_install(&final_for_job, &stage) {
                if let Err(cleanup) = remove_stage(&stage) {
                    log(
                        LogLevel::Warn,
                        "apply",
                        &format!(
                            "could not remove staging folder {}: {}",
                            stage.display(),
                            cleanup.detail
                        ),
                    );
                }
                return Err(error);
            }
            let generation =
                crate::deploy::install(&final_for_job, design_folder(&design_id), &stage)?;
            let config = generation.dir.join(relative);
            let marker_before = marker_generation(&final_for_job, &current_marker);
            let (outcome, reported_previous) =
                match apply.camilla_apply_report(&address, &config, &text, TIMEOUT) {
                    Ok(result) => result,
                    Err(error)
                        if managed_exe.is_some()
                            && error
                                .params
                                .get("reason")
                                .is_some_and(|reason| reason == "connection_refused") =>
                    {
                        (ApplyOutcome::HandedOver, None)
                    }
                    Err(error) => {
                        let reported_previous = error
                            .params
                            .get("previous_path")
                            .and_then(|path| applied_generation(&final_for_job, Path::new(path)));
                        let mut retained = vec![generation.name.as_str()];
                        if let Some(previous) = marker_before.as_deref() {
                            retained.push(previous);
                        }
                        if let Some(previous) = reported_previous.as_deref() {
                            retained.push(previous);
                        }
                        remember_retained(&final_for_job, &retained, &log);
                        mark_generation_uncertain(&current_marker, &generation.name, &log);
                        return Err(error);
                    }
                };
            let reported_generation = reported_previous
                .as_deref()
                .and_then(|path| applied_generation(&final_for_job, Path::new(path)));
            if matches!(&outcome, ApplyOutcome::RolledBack { .. }) {
                // Reload may have opened this generation before the old path was
                // restored. Keep it through the next successful apply.
                remember_retained(&final_for_job, &[generation.name.as_str()], &log);
            } else {
                if let Err(error) =
                    apply
                        .before_camilla_marker_write(&current_marker)
                        .and_then(|()| {
                            crate::deploy::write_entry(&current_marker, generation.name.as_bytes())
                        })
                {
                    log(
                        LogLevel::Error,
                        "apply",
                        &format!(
                            "could not record active CamillaDSP generation {}: {}",
                            generation.name, error.detail
                        ),
                    );
                }
                let managing = managed_exe.is_some();
                if let Some(exe_path) = managed_exe
                    && let Err(error) = managed_host
                        .call(&HostRequest::SetManaged(HostManaged {
                            camilla: Some(ManagedCamilla {
                                exe_path,
                                config_path: config.to_string_lossy().into_owned(),
                                port: managed_port,
                                design_id: design_id.clone(),
                            }),
                            eqapo: None,
                            ..HostManaged::default()
                        }))
                        .and_then(expect_host_ok)
                {
                    let mut retained = Vec::new();
                    if let Some(previous) = reported_generation.as_deref() {
                        retained.push(previous);
                    }
                    remember_retained(&final_for_job, &retained, &log);
                    return Err(error);
                }
                // The marker is diagnostic only. Retirement follows the path
                // CamillaDSP reported during this apply (audit #155 TD-108).
                let mut keep = vec![generation.name.as_str()];
                if let Some(previous) = reported_generation.as_deref() {
                    keep.push(previous);
                }
                // The service starts its own design again whenever CamillaDSP
                // ends. Handed this one just now, it holds no other.
                let managed = if managing {
                    Ok(None)
                } else {
                    reach_host(managed_host.as_ref())
                };
                let known = reported_generation.is_some() && managed.is_ok();
                let managed = managed
                    .ok()
                    .flatten()
                    .and_then(|status| status.managed.camilla)
                    .and_then(|camilla| {
                        applied_generation(&final_for_job, Path::new(&camilla.config_path))
                    });
                keep.extend(managed.as_deref());
                retire_after_success(&final_for_job, &keep, known, &log);
            }
            Ok(JobResult::Apply(ApplyResult {
                outcome,
                design_id,
                folder: generation.dir.to_string_lossy().into_owned(),
                stale: result.stale,
            }))
        })
    }

    pub(crate) fn start_apply_eqapo(
        &self,
        events: Arc<dyn EventSink>,
    ) -> Result<JobStarted, IpcError> {
        let settings = self.app_settings.apply().eqapo;
        check_level(settings.level, "equalizer_apo")?;
        let install = (self.deps.eqapo_install)().ok_or_else(|| {
            IpcError::new(ErrorCode::Unsupported, "Equalizer APO is not installed")
                .with_param("target", "equalizer_apo")
        })?;
        let config_root = eqapo_config_root(&install.config_path)?;
        let final_folder = config_root.join(EQAPO_FOLDER);
        let stage = crate::design_export::staging_folder(&final_folder);
        remove_stage(&stage)?;
        let final_for_job = final_folder.clone();
        let apply = self.deps.apply.clone();
        let managed = settings.level == ApplyLevel::Manage;
        let managed_host = self.deps.managed_host.clone();
        let log = self.deps.log.clone();
        let plan = self.plan_export(
            ExportParams {
                kind: ExportKind::EqualizerApo,
                folder: stage.to_string_lossy().into_owned(),
                mdat_scope: None,
                design_name: None,
                camilla_devices: None,
                // Applying writes one rate: the profile's output rate.
                extra_rates: Vec::new(),
            },
            ExportPurpose::Apply,
        )?;
        self.start_export(plan, events, move |result| {
            let design_id = result.design_id.clone().ok_or_else(|| {
                IpcError::new(ErrorCode::Internal, "Equalizer APO export has no design id")
            })?;
            let stage = PathBuf::from(&result.folder);
            let entry = final_for_job.join("SECS.txt");
            let previous_entry = match fs::read(&entry) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(io_error(&entry, &error)),
            };
            let previous_generation = previous_entry
                .as_deref()
                .and_then(secs_filters::generation_from_entry)
                .map(str::to_owned);
            if let Err(error) = apply.before_generation_install(&final_for_job, &stage) {
                if let Err(cleanup) = remove_stage(&stage) {
                    log(
                        LogLevel::Warn,
                        "apply",
                        &format!(
                            "could not remove staging folder {}: {}",
                            stage.display(),
                            cleanup.detail
                        ),
                    );
                }
                return Err(error);
            }
            let generation =
                crate::deploy::install(&final_for_job, design_folder(&design_id), &stage)?;
            let entry_text = secs_filters::generation_entry(&generation.name);
            let config = config_root.join("config.txt");
            let switched = crate::deploy::write_entry(&entry, entry_text.as_bytes())
                .and_then(|()| ensure_eqapo_include(&config, apply.as_ref()));
            if let Err(error) = switched {
                let restore = match previous_entry {
                    Some(bytes) => crate::deploy::write_entry(&entry, &bytes),
                    None => match fs::remove_file(&entry) {
                        Ok(()) => Ok(()),
                        Err(remove) if remove.kind() == std::io::ErrorKind::NotFound => Ok(()),
                        Err(remove) => Err(io_error(&entry, &remove)),
                    },
                };
                let mut retained = vec![generation.name.as_str()];
                if let Some(previous) = previous_generation.as_deref() {
                    retained.push(previous);
                }
                remember_retained(&final_for_job, &retained, &log);
                if let Err(rollback) = restore {
                    return Err(IpcError::new(
                        ErrorCode::ApplyFailed,
                        format!(
                            "entry switch failed ({}); rollback failed ({})",
                            error.detail, rollback.detail
                        ),
                    ));
                }
                // SECS.txt may already have pointed at this generation. A reader that
                // opened it before the rollback can still resolve the nested include
                // (audit #155 TD-105).
                return Err(error);
            }
            let mut keep = vec!["SECS.txt", generation.name.as_str()];
            if let Some(previous) = previous_generation.as_deref() {
                keep.push(previous);
            }
            retire_after_success(&final_for_job, &keep, previous_generation.is_some(), &log);
            if managed {
                expect_host_ok(managed_host.call(&HostRequest::SetManaged(HostManaged {
                    camilla: None,
                    eqapo: Some(ManagedEqApo {
                        config_path: config_root.to_string_lossy().into_owned(),
                        design_id: design_id.clone(),
                    }),
                    ..HostManaged::default()
                }))?)?;
            }
            Ok(JobResult::Apply(ApplyResult {
                outcome: ApplyOutcome::Applied,
                design_id,
                folder: generation.dir.to_string_lossy().into_owned(),
                stale: result.stale,
            }))
        })
    }

    pub(crate) fn revert_eqapo(&self) -> Result<(), IpcError> {
        let install = (self.deps.eqapo_install)().ok_or_else(|| {
            IpcError::new(ErrorCode::Unsupported, "Equalizer APO is not installed")
                .with_param("target", "equalizer_apo")
        })?;
        let path = eqapo_config_root(&install.config_path)?.join("config.txt");
        let text = read_eqapo_config(&path)?;
        // A service that watches config.txt puts the lines back within seconds.
        self.release_managed(HostTarget::Eqapo, self.app_settings.apply().eqapo.level)?;
        if let Some(updated) = self.deps.apply.eqapo_without_include(&text)? {
            write_changed(&path, updated.as_bytes())?;
        }
        Ok(())
    }

    pub(crate) fn apply_settings_set(
        &self,
        settings: ApplySettings,
    ) -> Result<ApplySettings, IpcError> {
        validate_address(&settings.camilla.address)?;
        let mut app = self.app_settings.get();
        self.release_lowered(&app.apply, &settings)?;
        app.apply = settings.clone();
        self.app_settings.set(app)?;
        Ok(settings)
    }

    /// Has the managed service let go of `target`, and only of it. `level` is
    /// the stored control level: when the service cannot be asked, it is what
    /// tells whether the target was put under management.
    fn release_managed(&self, target: HostTarget, level: ApplyLevel) -> Result<(), IpcError> {
        let host = self.deps.managed_host.as_ref();
        let status = match reach_host(host) {
            Ok(Some(status)) => status,
            Err(error) if level == ApplyLevel::Manage => {
                return Err(release_error("host_unreachable", target, &error.detail));
            }
            Ok(None) | Err(_) => return Ok(()),
        };
        let managed = match target {
            HostTarget::Camilla => status.managed.camilla.is_some(),
            HostTarget::Eqapo => status.managed.eqapo.is_some(),
        };
        if !managed {
            return Ok(());
        }
        if status.protocol < RELEASE_PROTOCOL {
            return Err(release_error(
                "host_outdated",
                target,
                &format!("version {} cannot release one target", status.version),
            ));
        }
        host.call(&HostRequest::ReleaseTarget { target })
            .and_then(expect_host_ok)
            .map_err(|error| release_error("host_release", target, &error.detail))
    }

    /// Ends management of each target whose level leaves `manage`. Otherwise
    /// the service would go on with a design the screen no longer shows, and
    /// start it again after the next logon.
    pub(crate) fn release_lowered(
        &self,
        stored: &ApplySettings,
        next: &ApplySettings,
    ) -> Result<(), IpcError> {
        for (target, from, to) in [
            (
                HostTarget::Camilla,
                stored.camilla.level,
                next.camilla.level,
            ),
            (HostTarget::Eqapo, stored.eqapo.level, next.eqapo.level),
        ] {
            if from == ApplyLevel::Manage && to != ApplyLevel::Manage {
                self.release_managed(target, from)?;
            }
        }
        Ok(())
    }

    pub(crate) fn host_install(&self) -> Result<(), IpcError> {
        self.deps.managed_host.install()
    }

    pub(crate) fn host_uninstall(&self) -> Result<(), IpcError> {
        self.deps.managed_host.uninstall()
    }

    pub(crate) fn host_stop_managing(&self) -> Result<(), IpcError> {
        expect_host_ok(self.deps.managed_host.call(&HostRequest::StopManaging)?)
    }

    fn app_data_path(&self) -> PathBuf {
        self.deps.app_data_path.clone()
    }

    fn eqapo_status(&self) -> EqApoApplyStatus {
        let Some(install) = (self.deps.eqapo_install)() else {
            return EqApoApplyStatus {
                installed: false,
                variant: EqApoVariant::Unknown,
                config_path: None,
                include: IncludeState::Absent,
                applied_design_id: None,
                error: None,
            };
        };
        let (include, applied_design_id, error) = match self.eqapo_config(&install.config_path) {
            Ok((include, applied)) => (include, applied, None),
            Err(error) => (IncludeState::Absent, None, Some(error)),
        };
        EqApoApplyStatus {
            installed: true,
            variant: install.variant,
            config_path: Some(install.config_path),
            include,
            applied_design_id,
            error,
        }
    }

    /// SECS 2R's lines in `config.txt` and the design they name.
    fn eqapo_config(&self, config_path: &str) -> Result<(IncludeState, Option<String>), IpcError> {
        let root = eqapo_config_root(config_path)?;
        let config = root.join("config.txt");
        let include = match fs::read(&config) {
            Ok(bytes) => self
                .deps
                .apply
                .eqapo_include_state(&decode_eqapo_config(&config, bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => IncludeState::Absent,
            Err(error) => return Err(io_error(&config, &error)),
        };
        let bundle = root.join(EQAPO_FOLDER);
        let applied_manifest = fs::read(bundle.join("SECS.txt"))
            .ok()
            .and_then(|entry| {
                let generation = secs_filters::generation_from_entry(&entry)?;
                crate::design_export::read_manifest(&bundle.join(generation))
                    .ok()
                    .flatten()
            })
            .or_else(|| crate::design_export::read_manifest(&bundle).ok().flatten());
        Ok((include, applied_manifest.map(|manifest| manifest.design_id)))
    }

    fn current_design_identity(&self) -> Option<secs_camilla::DesignLabels> {
        self.read_open(|open, compute| {
            let project = open.project();
            let chain = open
                .results
                .live_calibration()
                .map(|run| run.design().signal_chain())
                .or_else(|| open.results.cached().map(|cache| &cache.calibration_chain))?;
            let mimo = match open.results.mimo(project, compute).exported() {
                Some(MimoView::Live(result)) => Some(&result.run.paths),
                Some(MimoView::Cached(cache)) => cache.mimo_paths.as_ref(),
                None => None,
            };
            let design_id = crate::design_export::design_id(chain, mimo).ok()?;
            let description =
                crate::export_run::describe(&open.results, project, compute, (self.deps.clock)())
                    .ok()?;
            Some(secs_camilla::DesignLabels {
                project_name: (!project.name.trim().is_empty())
                    .then(|| project.name.trim().to_owned()),
                design_name: description.label().to_owned(),
                design_id,
                bypass: false,
            })
        })
        .ok()
        .flatten()
    }
}

fn check_level(level: ApplyLevel, target: &str) -> Result<(), IpcError> {
    if level == ApplyLevel::Files {
        return Err(IpcError::new(
            ErrorCode::Unsupported,
            "the target is configured for file export only",
        )
        .with_param("target", target));
    }
    if level == ApplyLevel::Manage && !cfg!(target_os = "windows") {
        return Err(IpcError::new(
            ErrorCode::Unsupported,
            "managed application is available only on Windows",
        )
        .with_param("target", target));
    }
    Ok(())
}

fn port_from_address(address: &str) -> Result<u16, IpcError> {
    validate_address(address)?;
    address
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse().ok())
        .ok_or_else(|| {
            IpcError::new(
                ErrorCode::InvalidRequest,
                "CamillaDSP address must end in a port",
            )
            .with_param("field", "camilla.address")
        })
}

fn host_status(host: &dyn ManagedHostAdapter) -> Result<Box<HostStatus>, IpcError> {
    match host.call(&HostRequest::Status)? {
        HostResponse::Status(status) => Ok(status),
        HostResponse::Error(error) => Err(error),
        HostResponse::Ok | HostResponse::Log(_) => Err(IpcError::new(
            ErrorCode::ApplyFailed,
            "managed host returned the wrong response",
        )),
    }
}

/// The managed service's status, `None` without a service. `Err` when one is
/// installed but does not say.
fn reach_host(host: &dyn ManagedHostAdapter) -> Result<Option<Box<HostStatus>>, IpcError> {
    match host.service_state() {
        ServiceState::NotInstalled => Ok(None),
        ServiceState::Running => host_status(host).map(Some),
        state @ (ServiceState::Stopped | ServiceState::Unreachable) => Err(IpcError::new(
            ErrorCode::ApplyFailed,
            format!("the managed service is {state:?}"),
        )),
    }
}

fn release_error(reason: &str, target: HostTarget, detail: &str) -> IpcError {
    IpcError::new(
        ErrorCode::ApplyFailed,
        format!("the managed service still manages {target:?}: {detail}"),
    )
    .with_param("reason", reason)
}

fn expect_host_ok(response: HostResponse) -> Result<(), IpcError> {
    match response {
        HostResponse::Ok => Ok(()),
        HostResponse::Error(error) => Err(error),
        HostResponse::Status(_) | HostResponse::Log(_) => Err(IpcError::new(
            ErrorCode::ApplyFailed,
            "managed host returned the wrong response",
        )),
    }
}

fn validate_address(address: &str) -> Result<(), IpcError> {
    let valid = if let Some(rest) = address.strip_prefix('[') {
        rest.split_once("]:").is_some_and(|(host, port)| {
            !host.is_empty() && port.parse::<u16>().is_ok_and(|port| port != 0)
        })
    } else {
        address.rsplit_once(':').is_some_and(|(host, port)| {
            !host.is_empty()
                && !host.contains(':')
                && !host.chars().any(char::is_whitespace)
                && port.parse::<u16>().is_ok_and(|port| port != 0)
        })
    };
    if valid {
        Ok(())
    } else {
        Err(IpcError::new(
            ErrorCode::InvalidRequest,
            "CamillaDSP address must be host:port",
        )
        .with_param("field", "camilla.address"))
    }
}

fn io_error(path: impl AsRef<Path>, error: &std::io::Error) -> IpcError {
    crate::fs::io_failure(path.as_ref(), error, ErrorCode::ApplyFailed)
}

fn non_io_error(path: impl AsRef<Path>, error: impl std::fmt::Display) -> IpcError {
    IpcError::new(ErrorCode::ApplyFailed, error.to_string())
        .with_param("path", path.as_ref().to_string_lossy())
}

/// The applied folder of one design: the start of its id, short enough for
/// Windows paths and unique among the designs a user applies.
fn design_folder(design_id: &str) -> &str {
    design_id.get(..16).unwrap_or(design_id)
}

fn applied_generation(root: &Path, config: &Path) -> Option<String> {
    let relative = config.strip_prefix(root).ok()?;
    let mut components = relative.components();
    let std::path::Component::Normal(name) = components.next()? else {
        return None;
    };
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || !components.all(|component| matches!(component, std::path::Component::Normal(_)))
    {
        return None;
    }
    let generation = root.join(name);
    if crate::design_export::design_folder_state(&generation).ok()?
        == crate::design_export::DesignFolderState::Design
    {
        name.to_str().map(str::to_owned)
    } else {
        None
    }
}

fn mark_generation_uncertain(path: &Path, generation: &str, log: &LogSink) {
    let value = format!("?{generation}");
    if let Err(error) = crate::deploy::write_entry(path, value.as_bytes()) {
        log(
            LogLevel::Error,
            "apply",
            &format!(
                "could not record uncertain CamillaDSP generation {generation}: {}",
                error.detail
            ),
        );
    }
}

fn marker_generation(root: &Path, marker: &Path) -> Option<String> {
    let value = fs::read_to_string(marker).ok()?;
    let name = value.trim().strip_prefix('?').unwrap_or(value.trim());
    if !valid_generation_name(name) {
        return None;
    }
    let folder = root.join(name);
    (crate::design_export::design_folder_state(&folder).ok()?
        == crate::design_export::DesignFolderState::Design)
        .then(|| name.to_owned())
}

fn valid_generation_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

fn read_retained(root: &Path) -> Result<Vec<String>, IpcError> {
    let path = root.join(RETAINED_GENERATIONS);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(&path, &error)),
    };
    let text = std::str::from_utf8(&bytes).map_err(|error| non_io_error(&path, error))?;
    let mut names = Vec::new();
    for name in text.lines() {
        if name.is_empty() || !valid_generation_name(name) {
            return Err(IpcError::new(
                ErrorCode::ApplyFailed,
                "retained generation record contains an invalid folder name",
            )
            .with_param("path", path.to_string_lossy()));
        }
        names.push(name.to_owned());
    }
    names.sort();
    names.dedup();
    Ok(names)
}

fn remember_retained(root: &Path, names: &[&str], log: &LogSink) {
    if names.is_empty() {
        return;
    }
    let requested = names.join(", ");
    let mut retained = match read_retained(root) {
        Ok(retained) => retained,
        Err(error) => {
            log(
                LogLevel::Error,
                "apply",
                &format!(
                    "could not retain applied generations [{requested}]; keeping the unreadable record: {}",
                    error.detail
                ),
            );
            return;
        }
    };
    retained.extend(
        names
            .iter()
            .filter(|name| valid_generation_name(name))
            .map(|name| (*name).to_owned()),
    );
    retained.sort();
    retained.dedup();
    let mut bytes = retained.join("\n").into_bytes();
    bytes.push(b'\n');
    let path = root.join(RETAINED_GENERATIONS);
    if let Err(error) = crate::deploy::write_entry(&path, &bytes) {
        log(
            LogLevel::Error,
            "apply",
            &format!(
                "could not record retained applied generations [{}]: {}",
                retained.join(", "),
                error.detail
            ),
        );
    }
}

/// Removes every generation outside `keep`, once all that may still be read
/// are `known` to be in it.
fn retire_after_success(root: &Path, keep: &[&str], known: bool, log: &LogSink) {
    if !known {
        return;
    }
    let retained = match read_retained(root) {
        Ok(retained) => retained,
        Err(error) => {
            log(
                LogLevel::Error,
                "apply",
                &format!(
                    "could not read retained applied generations; skipping retirement: {}",
                    error.detail
                ),
            );
            return;
        }
    };
    let mut keep = keep
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    keep.extend(retained);
    keep.push(RETAINED_GENERATIONS.to_owned());
    keep.sort();
    keep.dedup();
    let keep_refs = keep.iter().map(String::as_str).collect::<Vec<_>>();
    if let Err(error) = crate::deploy::prune(root, &keep_refs) {
        log(
            LogLevel::Error,
            "apply",
            &format!(
                "could not retire old applied generations while keeping [{}]: {}",
                keep.join(", "),
                error.detail
            ),
        );
        return;
    }
    let path = root.join(RETAINED_GENERATIONS);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log(
            LogLevel::Error,
            "apply",
            &format!(
                "could not clear retained applied generations: {}",
                io_error(&path, &error).detail
            ),
        ),
    }
}

fn remove_stage(path: &Path) -> Result<(), IpcError> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(path, &error)),
    }
}

fn eqapo_config_root(raw: &str) -> Result<PathBuf, IpcError> {
    let path = PathBuf::from(raw);
    if path.is_absolute() && path.is_dir() {
        return Ok(path);
    }
    Err(IpcError::new(
        ErrorCode::Unsupported,
        "Equalizer APO config path must be an absolute directory",
    )
    .with_param("reason", "eqapo_config_path")
    .with_param("path", raw))
}

fn config_encoding_error(path: &Path, detail: impl Into<String>) -> IpcError {
    IpcError::new(ErrorCode::ApplyFailed, detail)
        .with_param("reason", "config_encoding")
        .with_param("path", path.to_string_lossy().into_owned())
}

fn decode_eqapo_config(path: &Path, bytes: Vec<u8>) -> Result<String, IpcError> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return Err(config_encoding_error(
            path,
            format!("Equalizer APO config {} is UTF-16", path.display()),
        ));
    }
    String::from_utf8(bytes).map_err(|error| {
        config_encoding_error(
            path,
            format!(
                "Equalizer APO config {} is not UTF-8: {error}",
                path.display()
            ),
        )
    })
}

fn read_eqapo_config(path: &Path) -> Result<String, IpcError> {
    let bytes = fs::read(path).map_err(|error| io_error(path, &error))?;
    decode_eqapo_config(path, bytes)
}

fn ensure_eqapo_include(config: &Path, apply: &dyn ApplyAdapter) -> Result<(), IpcError> {
    let text = read_eqapo_config(config)?;
    let Some(updated) = apply.eqapo_with_include(&text)? else {
        return Ok(());
    };
    let backup = config.with_file_name(EQAPO_BACKUP);
    if !backup.exists() {
        write_changed(&backup, text.as_bytes())?;
    }
    write_changed(config, updated.as_bytes())
}

fn write_changed(path: &Path, bytes: &[u8]) -> Result<(), IpcError> {
    if fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| io_error(path, &error))?;
    }
    crate::fs::write_atomic(path, bytes, ErrorCode::ApplyFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_require_a_nonzero_port() {
        for value in ["127.0.0.1:1234", "localhost:1", "[::1]:1234"] {
            assert!(validate_address(value).is_ok(), "{value}");
        }
        for value in ["localhost", ":1234", "host:0", "host:no", "a:b:1"] {
            assert!(validate_address(value).is_err(), "{value}");
        }
    }

    #[test]
    fn permission_denied_is_classified_by_kind_not_by_english_text_td154() {
        let korean = std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "액세스가 거부되었습니다.",
        );
        assert_eq!(
            io_error(Path::new("config.txt"), &korean).code,
            ErrorCode::PermissionDenied
        );
        let fallback = std::io::Error::other("permission denied");
        assert_eq!(
            io_error(Path::new("config.txt"), &fallback).code,
            ErrorCode::PermissionDenied
        );
        let other = std::io::Error::other("disk full");
        assert_eq!(
            io_error(Path::new("config.txt"), &other).code,
            ErrorCode::ApplyFailed
        );
    }

    #[test]
    fn permission_mapping_carries_the_path() {
        let error = io_error(
            Path::new("config.txt"),
            &std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        );
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert_eq!(
            error.params.get("path").map(String::as_str),
            Some("config.txt")
        );
    }
}
