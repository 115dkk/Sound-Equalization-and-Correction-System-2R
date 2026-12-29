//! Command execution over the application service.

use crate::args::*;
use crate::runner::Runner;
use secs_api::Secs;
use secs_types::ipc::*;
use secs_types::role::{PRESETS, RoleKind, role_info};
use serde::Serialize;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

pub(crate) fn run(action: Action, runner: &mut Runner) {
    match action {
        Action::ComputeInfo => {
            runner.call(Request::ComputeStatus);
        }
        Action::Bootstrap => {
            runner.call(Request::Bootstrap);
        }
        Action::Check => check(runner),
        Action::Project { action } => match action {
            ProjectAction::New {
                path,
                preset,
                subs,
                sample,
                force,
            } => {
                let params = ProjectNewParams {
                    path: path.to_string_lossy().into_owned(),
                    sub_count: subs.unwrap_or_else(|| preset_subs(&preset)),
                    preset,
                    sample,
                    tutorial: false,
                };
                // The service installs the complete project without replacing
                // a file that appeared after this command was started.
                match runner.engine.service().create_project(params, force) {
                    Ok(info) => print_json(&serde_json::json!({
                        "reply": Envelope::Ok(Box::new(Response::ProjectNew(info)))
                    })),
                    Err(mut error) => {
                        if error.code == ErrorCode::ConfirmRequired {
                            error.detail.push_str(". Use --force to replace it");
                        }
                        runner.fail(error.into());
                    }
                }
            }
            ProjectAction::Info { path } => {
                runner.open(&path);
                runner.call(Request::ProjectInfo);
            }
            ProjectAction::Set {
                path,
                mimo,
                mimo_supports,
                mimo_early,
                mimo_seat_guard,
                low_limit,
                lf_align,
                mode_decay,
                hf_phase,
                dip_limit,
                main_delay_off,
                peq_derivatives,
                mimo_iir_derivatives,
                rc_bands,
            } => {
                use secs_types::calibration::ScalarValue;
                use secs_types::settings_edit::SettingEdit;
                runner.open(&path);
                // Names, rather than array positions, pair parsed values with declarations.
                // The array length still makes adding a flag without a parsed value a build error.
                let values: [_; crate::SCALAR_FLAGS.len()] = [
                    (
                        "mimo",
                        mimo.map(|value| ScalarValue::Bool(matches!(value, Switch::On))),
                    ),
                    (
                        "mimo-supports",
                        mimo_supports
                            .map(|value| ScalarValue::Bool(matches!(value, SupportKind::Fir))),
                    ),
                    ("mimo-early", mimo_early.map(ScalarValue::Number)),
                    (
                        "mimo-seat-guard",
                        mimo_seat_guard.map(|value| ScalarValue::Bool(matches!(value, Switch::On))),
                    ),
                    ("low-limit", low_limit.map(ScalarValue::LowLimit)),
                    (
                        "lf-align",
                        lf_align.map(|value| ScalarValue::Bool(matches!(value, Switch::On))),
                    ),
                    (
                        "mode-decay",
                        mode_decay.map(|value| ScalarValue::Bool(matches!(value, Switch::On))),
                    ),
                    (
                        "hf-phase",
                        hf_phase.map(|value| ScalarValue::Bool(matches!(value, Switch::On))),
                    ),
                    (
                        "dip-limit",
                        dip_limit.map(|value| ScalarValue::Bool(matches!(value, Switch::On))),
                    ),
                    (
                        "main-delay-off",
                        main_delay_off.map(|value| ScalarValue::Bool(matches!(value, Switch::On))),
                    ),
                ];
                let scalar_edit = |(flag, kind): &(&str, &str)| {
                    values
                        .iter()
                        .find(|(value_flag, _)| value_flag == flag)
                        .unwrap_or_else(|| panic!("declared scalar flag {flag} has a parsed value"))
                        .1
                        .clone()
                        .map(|value| {
                            SettingEdit::scalar(kind, value)
                                .expect("declared scalar flag and payload")
                        })
                };
                // Derivative edits retain their position between the MIMO and input flags.
                let before_derivatives = crate::SCALAR_FLAGS
                    .iter()
                    .position(|(flag, _)| *flag == "low-limit")
                    .expect("input flag boundary");
                let mut edits = crate::SCALAR_FLAGS[..before_derivatives]
                    .iter()
                    .filter_map(&scalar_edit)
                    .collect::<Vec<_>>();
                if peq_derivatives.is_some() || mimo_iir_derivatives.is_some() {
                    edits.push(SettingEdit::AnalyticDerivatives {
                        peq: peq_derivatives
                            .map(|choice| matches!(choice, PeqDerivativeChoice::Analytic)),
                        mimo_iir: mimo_iir_derivatives
                            .map(|choice| matches!(choice, MimoIirDerivativeChoice::Analytic)),
                    });
                }
                edits.extend(
                    crate::SCALAR_FLAGS[before_derivatives..]
                        .iter()
                        .filter_map(scalar_edit),
                );
                if let Some(RcBandsArg(bands)) = rc_bands {
                    edits.push(SettingEdit::RcBands { bands });
                }
                let changed = !edits.is_empty();
                for edit in edits {
                    runner.call(Request::CalibrationSettingsEdit(
                        CalibrationSettingsEditParams { edit },
                    ));
                }
                if changed {
                    runner.save();
                }
                runner.call(Request::CalibrationSettingsGet);
            }
        },
        Action::Sample { project, positions } => {
            runner.open(&project);
            runner.call(Request::SampleLoad(SampleLoadParams { positions }));
            runner.save();
        }
        Action::Measure {
            project,
            position,
            method,
        } => {
            runner.open(&project);
            if let Some(method) = method {
                runner.call(Request::MeasureConfigure(MeasureConfigureParams {
                    method: method.name().into(),
                    ..Default::default()
                }));
            }
            runner.call(Request::MeasurePosition(MeasurePositionParams { position }));
            runner.save();
        }
        Action::ImportMdat {
            project,
            file,
            position,
        } => {
            runner.open(&project);
            let path = file.to_string_lossy().into_owned();
            let scan = runner.call(Request::MdatScan(MdatScanParams { path: path.clone() }));
            let assignments = match scan {
                Some(Response::MdatScan(result)) => rows_of_project(runner, result, position),
                _ => Vec::new(),
            };
            runner.call(Request::MdatImport(MdatImportParams {
                path,
                assignments,
                position,
            }));
            runner.save();
        }
        Action::Calibrate { project, mimo } => {
            runner.open(&project);
            runner.calibrate(None, mimo);
            runner.call(Request::Results);
        }
        Action::RecommendXo {
            project,
            background,
        } => {
            runner.open(&project);
            runner.call(Request::RecommendXo(Some(
                secs_types::ipc::RecommendXoParams { background },
            )));
        }
        Action::Mimo { project } => {
            runner.open(&project);
            // One job for both checks the MIMO conditions before it calibrates.
            runner.calibrate(None, true);
            runner.call(Request::Results);
        }
        Action::Export {
            project,
            kind,
            out,
            mdat_scope,
            extra_rates,
            design_name,
            camilla,
        } => {
            let backend_requested =
                camilla.camilla_capture.is_some() || camilla.camilla_playback.is_some();
            let devices = match camilla_devices(camilla) {
                Ok(devices) => devices,
                Err(error) => {
                    runner.fail(error.into());
                    return;
                }
            };
            runner.open(&project);
            // Forward explicit backends to the service even when they name the default.
            let camilla_devices =
                (kind == ExportChoice::CamillaDsp || backend_requested).then_some(devices);
            runner.export(
                kind.into(),
                &out,
                mdat_scope.map(Into::into),
                design_name,
                camilla_devices,
                extra_rates,
            );
        }
        Action::Apply { action } => match action {
            ApplyAction::Camilla {
                project,
                address,
                camilla,
            } => {
                let devices = match camilla_devices(camilla) {
                    Ok(devices) => devices,
                    Err(error) => {
                        runner.fail(error.into());
                        return;
                    }
                };
                runner.open(&project);
                let mut settings = ApplySettings::default();
                settings.camilla.level = ApplyLevel::Apply;
                if let Some(address) = address {
                    settings.camilla.address = address;
                }
                runner.call(Request::ApplySettingsSet(settings));
                runner.call(Request::ApplyCamilla(ApplyCamillaParams {
                    camilla_devices: Some(devices),
                }));
            }
            ApplyAction::Eqapo {
                project: None,
                revert: true,
            } => {
                runner.call(Request::RevertEqapo);
            }
            ApplyAction::Eqapo {
                project: Some(project),
                revert: false,
            } => {
                runner.open(&project);
                let mut settings = ApplySettings::default();
                settings.eqapo.level = ApplyLevel::Apply;
                runner.call(Request::ApplySettingsSet(settings));
                runner.call(Request::ApplyEqapo);
            }
            ApplyAction::Eqapo { .. } => {
                unreachable!("clap requires exactly one of project and --revert")
            }
            ApplyAction::Status => {
                runner.call(Request::ApplyStatus);
            }
        },
        Action::Host { action } => match action {
            HostAction::Status => {
                runner.call(Request::ApplyStatus);
            }
            HostAction::Install => {
                runner.call(Request::HostInstall);
            }
            HostAction::Uninstall => {
                runner.call(Request::HostUninstall);
            }
            HostAction::StopManaging => {
                runner.call(Request::HostStopManaging);
            }
        },
        Action::Run {
            out,
            project,
            fill,
            mimo,
        } => full_run(runner, &out, project.as_deref(), fill, mimo),
    }
}

/// The devices that the `--camilla-*` options name.
fn camilla_devices(args: CamillaDeviceArgs) -> Result<CamillaDevices, IpcError> {
    let CamillaDeviceArgs {
        camilla_capture,
        camilla_playback,
        camilla_capture_device,
        camilla_playback_device,
        camilla_capture_format,
        camilla_playback_format,
        camilla_capture_exclusive,
        camilla_playback_exclusive,
        camilla_capture_loopback,
    } = args;
    let capture = camilla_capture.unwrap_or_default();
    let playback = camilla_playback.unwrap_or_default();
    let no_device = |backend| backend == CamillaBackendChoice::File;
    let not_wasapi = |backend| backend != CamillaBackendChoice::Wasapi;
    // The arguments ask for the backend option, not for a backend that uses the value.
    let unused = [
        (
            "--camilla-capture-device",
            camilla_capture_device.is_some() && no_device(capture),
        ),
        (
            "--camilla-capture-format",
            camilla_capture_format.is_some() && not_wasapi(capture),
        ),
        (
            "--camilla-capture-exclusive",
            camilla_capture_exclusive && not_wasapi(capture),
        ),
        (
            "--camilla-capture-loopback",
            camilla_capture_loopback && not_wasapi(capture),
        ),
        (
            "--camilla-playback-device",
            camilla_playback_device.is_some() && no_device(playback),
        ),
        (
            "--camilla-playback-format",
            camilla_playback_format.is_some() && not_wasapi(playback),
        ),
        (
            "--camilla-playback-exclusive",
            camilla_playback_exclusive && not_wasapi(playback),
        ),
    ];
    if let Some((option, _)) = unused.iter().find(|(_, unused)| *unused) {
        return Err(IpcError::new(
            ErrorCode::InvalidRequest,
            format!("{option} has no effect with this CamillaDSP backend"),
        )
        .with_param("reason", "camilla_devices"));
    }
    Ok(CamillaDevices {
        capture: match capture {
            CamillaBackendChoice::File => CamillaCaptureDevice::File,
            CamillaBackendChoice::Wasapi => CamillaCaptureDevice::Wasapi {
                device: camilla_capture_device,
                format: camilla_capture_format.unwrap_or_default().into(),
                exclusive: camilla_capture_exclusive,
                loopback: camilla_capture_loopback,
            },
            CamillaBackendChoice::Asio => CamillaCaptureDevice::Asio {
                device: camilla_capture_device.unwrap_or_default(),
            },
        },
        playback: match playback {
            CamillaBackendChoice::File => CamillaPlaybackDevice::File,
            CamillaBackendChoice::Wasapi => CamillaPlaybackDevice::Wasapi {
                device: camilla_playback_device,
                format: camilla_playback_format.unwrap_or_default().into(),
                exclusive: camilla_playback_exclusive,
            },
            CamillaBackendChoice::Asio => CamillaPlaybackDevice::Asio {
                device: camilla_playback_device.unwrap_or_default(),
            },
        },
    })
}

/// The subwoofers a layout preset brings. The service refuses a name it does not know.
fn preset_subs(preset: &str) -> u8 {
    PRESETS
        .iter()
        .filter(|(name, _)| *name == preset)
        .flat_map(|(_, roles)| *roles)
        .map(|role| u8::from(role_info(role).kind == RoleKind::Sub))
        .sum()
}

/// The suggested rows the open project has a channel and a position for; the others are
/// named, one reply each, because a wrong layout would otherwise lose them unseen.
fn rows_of_project(
    runner: &mut Runner,
    scan: MdatScanResult,
    position: i64,
) -> Vec<MdatAssignment> {
    let (roles, positions) = match measured_layout(runner) {
        Ok(layout) => layout,
        Err(error) => {
            runner.fail(error);
            return Vec::new();
        }
    };
    let (assignments, skipped) = split_rows(scan, &roles, positions, position);
    for row in skipped {
        print_json(&serde_json::json!({"reply": {
            "ok": true,
            "data": {
                "skipped": row.title,
                "role": row.role,
                "position": row.position,
            },
        }}));
    }
    assignments
}

/// The roles the open project measures (each band of a multi-way speaker is its own, as in
/// the measurement plan) and the number of its positions.
fn measured_layout(runner: &Runner) -> Result<(Vec<String>, usize), secs_api::Error> {
    let Response::ConfigGet(config) = runner.engine.call(Request::ConfigGet)? else {
        unreachable!("config_get has one response variant")
    };
    let Response::LayoutGet(layout) = runner.engine.call(Request::LayoutGet)? else {
        unreachable!("layout_get has one response variant")
    };
    let roles = config
        .speakers
        .into_iter()
        .flat_map(|speaker| {
            if speaker.bands.len() <= 1 {
                vec![speaker.role]
            } else {
                let band = |band: ConfigBand| format!("{}:{}", speaker.role, band.band);
                speaker.bands.into_iter().map(band).collect()
            }
        })
        .collect();
    Ok((roles, layout.count))
}

/// Rows whose title names no position keep `--position` (TD-36): the scan's
/// suggested position for them is only the current position guess. The service
/// judges that position, because the caller chose it.
fn split_rows(
    scan: MdatScanResult,
    roles: &[String],
    positions: usize,
    position: i64,
) -> (Vec<MdatAssignment>, Vec<MdatScanMeasurement>) {
    let mut suggestions = scan.suggestions;
    let mut assignments = Vec::new();
    let mut skipped = Vec::new();
    for mut row in scan.measurements {
        let has_position = !row.position_tagged
            || usize::try_from(row.position).is_ok_and(|at| (1..=positions).contains(&at));
        let suggested = suggestions
            .iter()
            .position(|suggestion| suggestion.index == Some(row.index))
            .map(|at| suggestions.remove(at))
            .filter(|suggestion| has_position && roles.contains(&suggestion.role));
        if !row.position_tagged {
            row.position = position;
        }
        match suggested {
            Some(mut assignment) => {
                if !row.position_tagged {
                    assignment.position = None;
                }
                assignments.push(assignment);
            }
            None => skipped.push(row),
        }
    }
    (assignments, skipped)
}

fn check(runner: &mut Runner) {
    let info = match runner.engine.call(Request::Bootstrap) {
        Ok(Response::Bootstrap(info)) => info,
        Ok(_) => unreachable!("bootstrap has one response variant"),
        Err(error) => {
            runner.fail(error);
            return;
        }
    };
    let available = std::thread::available_parallelism().map_or(1, usize::from);
    let serial =
        secs_compute::Context::serial().map((0_i64..32).collect(), |value| value * value + 3);
    let parallel_context = secs_compute::Context::new(
        available,
        secs_compute::MemoryBudget::new(u64::MAX),
        Arc::new(secs_compute::NoProgress),
        secs_compute::CancelToken::new(),
    );
    let parallel = parallel_context.map((0_i64..32).collect(), |value| value * value + 3);
    let parallel_status = match (serial, parallel) {
        (Ok(serial), Ok(parallel)) if serial == parallel => "ok".to_owned(),
        (Ok(_), Ok(_)) => {
            runner.ok = false;
            "wrong".to_owned()
        }
        (left, right) => {
            runner.ok = false;
            format!("error: {left:?} / {right:?}")
        }
    };
    print_json(&serde_json::json!({"reply": {"ok": runner.ok, "data": {
        "version": info.version,
        "upstream": info.upstream,
        "platform": info.platform,
        "available_parallelism": available,
        "rayon_threads": rayon::current_num_threads(),
        "parallel": parallel_status,
        "status": if runner.ok { "ok" } else { "error" }
    }}}));
}

fn full_run(runner: &mut Runner, out: &Path, project: Option<&Path>, fill: FillChoice, mimo: bool) {
    if let Some(project) = project {
        runner.open(project);
    } else {
        let path = out.join("project/sample.secs");
        let params = ProjectNewParams {
            path: path.to_string_lossy().into_owned(),
            preset: "7.1.4".into(),
            sub_count: 3,
            sample: true,
            tutorial: false,
        };
        match runner.engine.service().create_project(params, false) {
            Ok(info) => print_json(&serde_json::json!({
                "reply": Envelope::Ok(Box::new(Response::ProjectNew(info)))
            })),
            Err(error) => {
                runner.fail(error.into());
                return;
            }
        }
        match fill {
            FillChoice::Sample => {
                runner.call(Request::SampleLoad(SampleLoadParams::default()));
            }
            FillChoice::Mock => {
                runner.configure_mock();
                runner.call(Request::MeasurePosition(MeasurePositionParams {
                    position: 1,
                }));
            }
        }
        runner.save();
    }
    // The project's own calibration settings apply; the CLI changes none.
    runner.calibrate(None, mimo);
    let results = match runner.call(Request::Results) {
        Some(Response::Results(results)) => Some(results),
        _ => None,
    };
    let has_subs = results
        .as_ref()
        .and_then(|results| results.calibration.as_ref())
        .is_some_and(|calibration| !calibration.sub_roles.is_empty());
    let has_mimo = results.as_ref().is_some_and(|results| {
        results.mimo_export == secs_types::ipc::MimoExportDecision::Included
    });
    for (kind, cli_name) in secs_service::export_folder::export_kinds() {
        let stale_cache = results
            .as_ref()
            .and_then(|results| results.calibration.as_ref())
            .is_some_and(|calibration| calibration.cached && calibration.stale);
        if let Some(block) = secs_types::ipc::export_block(kind, has_subs, has_mimo, stale_cache) {
            print_json(&serde_json::json!({"reply": {
                "ok": true,
                "data": {
                    "skipped": cli_name,
                    "reason": block.name(),
                },
            }}));
            continue;
        }
        runner.export(
            kind,
            &out.join("export").join(cli_name),
            None,
            None,
            None,
            Vec::new(),
        );
    }
}

pub(crate) fn print_json(value: &impl Serialize) {
    let line = match serde_json::to_string(value) {
        Ok(line) => line,
        Err(error) => {
            eprintln!("secs2r-cli: could not serialize output: {error}");
            return;
        }
    };
    // `println!` panics when nobody reads the output or the disk is full. On a job's thread
    // that loses the job's last event, and the command waits for it until JOB_TIMEOUT.
    let written = writeln!(std::io::stdout().lock(), "{line}");
    if let Err(error) = written {
        if error.kind() != std::io::ErrorKind::BrokenPipe {
            let _ = writeln!(
                std::io::stderr(),
                "secs2r-cli: could not write output: {error}"
            );
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::runner::{deps, set_clock};
    use secs_api::EngineBuilder;

    static TEMP: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn apply_eqapo_opens_the_project_and_uses_the_injected_install() {
        let root = std::env::temp_dir().join(format!(
            "secs2r-cli-apply-{}-{}",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let config = root.join("eqapo");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("config.txt"), b"Preamp: -3 dB\n").unwrap();
        let install = EqApoInstall {
            config_path: config.to_string_lossy().into_owned(),
            install_path: "EqualizerAPO-XT/current".into(),
            variant: EqApoVariant::Xt,
        };
        let mut injected = deps(true, None);
        injected.app_data_path = root.join("app-data");
        injected.eqapo_install = Arc::new(move || Some(install.clone()));
        let mut runner = Runner {
            engine: EngineBuilder::from_deps(injected).build(),
            ok: true,
        };
        let project = root.join("room.secs");
        runner.call(Request::ProjectNew(ProjectNewParams {
            path: project.to_string_lossy().into_owned(),
            preset: "2.0".into(),
            sub_count: 0,
            sample: true,
            tutorial: false,
        }));
        runner.call(Request::SampleLoad(SampleLoadParams::default()));
        runner.calibrate(None, false);
        assert!(runner.ok, "oracle sample project preparation failed");

        run(
            Action::Apply {
                action: ApplyAction::Eqapo {
                    project: Some(project),
                    revert: false,
                },
            },
            &mut runner,
        );
        assert!(runner.ok);
        let entry = fs::read_to_string(config.join("SECS2R/SECS.txt")).unwrap();
        let generation = entry
            .strip_prefix("Include: ")
            .and_then(|value| value.strip_suffix("\\config.txt\r\n"))
            .expect("SECS.txt must contain one generation include");
        let generation = config.join("SECS2R").join(generation);
        assert!(generation.join("config.txt").is_file());
        assert!(generation.join("secs-design.json").is_file());
        assert!(
            fs::read_to_string(config.join("config.txt"))
                .unwrap()
                .contains("Include: SECS2R\\SECS.txt")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cli_export_records_utc_under_a_nonzero_clock_offset_td152() {
        use secs_service::LocalTime;

        let root = std::env::temp_dir().join(format!(
            "secs2r-cli-clock-{}-{}",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let mut injected = deps(true, None);
        set_clock(
            &mut injected,
            Arc::new(|| LocalTime {
                year: 2024,
                month: 1,
                day: 2,
                hour: 12,
                minute: 4,
                second: 5,
            }),
            Arc::new(|| 32_400),
            Arc::new(|| 1_704_164_645_000),
        );
        injected.app_data_path = root.join("app-data");
        let mut runner = Runner {
            engine: EngineBuilder::from_deps(injected).build(),
            ok: true,
        };
        runner.call(Request::ProjectNew(ProjectNewParams {
            path: root.join("room.secs").to_string_lossy().into_owned(),
            preset: "2.0".into(),
            sub_count: 0,
            sample: true,
            tutorial: false,
        }));
        runner.call(Request::SampleLoad(SampleLoadParams::default()));
        runner.calibrate(None, false);
        let output = root.join("export");
        runner.export(
            ExportKind::EqualizerApo,
            &output,
            None,
            None,
            None,
            Vec::new(),
        );
        assert!(runner.ok);
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(output.join("secs-design.json")).unwrap()).unwrap();
        let created = manifest["created_utc"].clone();
        let last_export = runner.engine.service().status().last_export.unwrap().time;
        fs::remove_dir_all(root).unwrap();
        assert_eq!(created, "2024-01-02T03:04:05.000Z");
        assert_eq!(last_export, "2024-01-02T03:04:05Z");
    }

    /// The service may already leave out of its suggestions what the project lacks.
    #[test]
    fn rows_outside_the_project_are_split_off_whoever_filters_them() {
        let row = |index, title: &str, role: Option<&str>, position, position_tagged| {
            MdatScanMeasurement {
                index,
                title: title.into(),
                role: role.map(Into::into),
                position,
                position_tagged,
                looks_like_sub: Some(false),
            }
        };
        let measurements = vec![
            row(0, "L", Some("L"), 1, false),
            row(1, "L_P9", Some("L"), 9, true),
            row(2, "L_P10", Some("L"), 10, true),
            row(3, "C", Some("C"), 1, false),
            row(4, "room", None, 1, false),
        ];
        let suggest = |kept: &[usize]| {
            let suggestions = measurements
                .iter()
                .filter(|row| kept.contains(&row.index))
                .map(|row| MdatAssignment {
                    measurement: row.title.clone(),
                    role: row.role.clone().unwrap(),
                    index: Some(row.index),
                    position: Some(row.position),
                })
                .collect();
            MdatScanResult {
                measurements: measurements.clone(),
                suggestions,
                problems: Vec::new(),
            }
        };
        let roles = ["L".to_owned(), "R".to_owned()];
        for scan in [suggest(&[0, 1, 2, 3]), suggest(&[0, 1])] {
            let (assignments, skipped) = split_rows(scan, &roles, 9, 3);
            let assignments: Vec<_> = assignments
                .iter()
                .map(|row| (row.index, row.position))
                .collect();
            assert_eq!(assignments, [(Some(0), None), (Some(1), Some(9))]);
            let skipped: Vec<_> = skipped
                .iter()
                .map(|row| (row.title.as_str(), row.position))
                .collect();
            assert_eq!(skipped, [("L_P10", 10), ("C", 3), ("room", 3)]);
        }
    }

    #[derive(Debug)]
    struct RejectingCamilla;

    impl secs_service::ApplyAdapter for RejectingCamilla {
        fn camilla_status(
            &self,
            _address: &str,
            _timeout: std::time::Duration,
        ) -> Result<CamillaStatus, IpcError> {
            unreachable!("applying reads no status")
        }

        fn camilla_apply(
            &self,
            _address: &str,
            _config_path: &Path,
            _config_text: &str,
            _timeout: std::time::Duration,
        ) -> Result<ApplyOutcome, IpcError> {
            Ok(ApplyOutcome::RolledBack {
                error: IpcError::new(ErrorCode::ApplyFailed, "reload rejected"),
            })
        }

        fn eqapo_include_state(&self, _config_text: &str) -> IncludeState {
            unreachable!("CamillaDSP only")
        }

        fn eqapo_with_include(&self, _config_text: &str) -> Result<Option<String>, IpcError> {
            unreachable!("CamillaDSP only")
        }

        fn eqapo_without_include(&self, _config_text: &str) -> Result<Option<String>, IpcError> {
            unreachable!("CamillaDSP only")
        }
    }

    #[test]
    fn a_rolled_back_apply_is_a_failure() {
        let root = std::env::temp_dir().join(format!(
            "secs2r-cli-rollback-{}-{}",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let mut injected = deps(true, None);
        injected.app_data_path = root.join("app-data");
        injected.apply = Arc::new(RejectingCamilla);
        let mut runner = Runner {
            engine: EngineBuilder::from_deps(injected).build(),
            ok: true,
        };
        let project = root.join("room.secs");
        runner.call(Request::ProjectNew(ProjectNewParams {
            path: project.to_string_lossy().into_owned(),
            preset: "2.0".into(),
            sub_count: 0,
            sample: false,
            tutorial: false,
        }));
        runner.call(Request::SampleLoad(SampleLoadParams::default()));
        runner.calibrate(None, false);
        assert!(runner.ok, "sample project preparation failed");

        run(
            Action::Apply {
                action: ApplyAction::Camilla {
                    project,
                    address: Some("127.0.0.1:9".into()),
                    camilla: CamillaDeviceArgs {
                        camilla_capture: Some(CamillaBackendChoice::Wasapi),
                        camilla_playback: Some(CamillaBackendChoice::Wasapi),
                        ..CamillaDeviceArgs::default()
                    },
                },
            },
            &mut runner,
        );
        // The adapter was reached: the refused generation is kept (ADR 0018).
        assert!(root.join("app-data/applied/camilladsp").is_dir());
        assert!(!runner.ok);
        fs::remove_dir_all(root).unwrap();
    }
}
