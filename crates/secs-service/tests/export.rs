#![forbid(unsafe_code)]

mod support;
use support::*;

#[test]
fn project_save_returns_before_the_side_mdat_exists_and_a_job_writes_it_td149() {
    let root = temp_root("side-mdat-job");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let side_mdat = path.with_extension("mdat");
    let service = deterministic_service();
    open(&service, &path);
    let events = Arc::new(Events::holding_progress());

    let response = service.call(
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None }),
        events.clone(),
    );
    assert!(
        matches!(response, Envelope::Ok(response) if matches!(*response, Response::ProjectSave(_)))
    );
    assert!(!side_mdat.exists());
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));
    events.release_progress();
    assert!(matches!(
        events.wait(job, Duration::from_secs(30)),
        JobEvent::Finished {
            status: JobStatus::Succeeded,
            error: None,
            ..
        }
    ));
    assert!(side_mdat.is_file());
    secs_mdat::load_mdat_project(&fs::read(&side_mdat).unwrap(), &secs_jos::Limits::default())
        .unwrap();

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_side_mdat_job_reads_sources_from_the_snapshot_not_the_disk() {
    let root = temp_root("side-mdat-source-snapshot");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let store = secs_project::MeasurementStore::open(&path).unwrap();
    let raw = store
        .records()
        .into_iter()
        .flat_map(|record| record.ir.into_values())
        .find(|raw| !raw.is_empty())
        .unwrap();
    let wav = if Path::new(&raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        path.parent().unwrap().join(raw)
    };
    secs_project::save_source(
        &wav,
        Some(&secs_mdat::SourceInfo {
            strings: vec![("outputName".into(), "snapshot source".into())],
            ..Default::default()
        }),
    )
    .unwrap();

    let service = deterministic_service();
    open(&service, &path);
    secs_project::save_source(
        &wav,
        Some(&secs_mdat::SourceInfo {
            strings: vec![("outputName".into(), "disk source".into())],
            ..Default::default()
        }),
    )
    .unwrap();
    let events = Arc::new(Events::default());
    let response = service.call(
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None }),
        events.clone(),
    );
    assert!(matches!(response, Envelope::Ok(_)));
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));
    assert!(matches!(
        events.wait(job, Duration::from_secs(30)),
        JobEvent::Finished {
            status: JobStatus::Succeeded,
            ..
        }
    ));
    let loaded = secs_mdat::load_mdat_project(
        &fs::read(path.with_extension("mdat")).unwrap(),
        &secs_jos::Limits::default(),
    )
    .unwrap();
    assert!(loaded.measurements.iter().any(|measurement| {
        measurement
            .source_info
            .strings
            .iter()
            .any(|(name, value)| name == "outputName" && value == "snapshot source")
    }));
    assert!(loaded.measurements.iter().all(|measurement| {
        measurement
            .source_info
            .strings
            .iter()
            .all(|(name, value)| name != "outputName" || value != "disk source")
    }));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn side_mdat_failure_is_a_job_error_not_a_silent_save_td149() {
    let root = temp_root("side-mdat-job-error");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let side_mdat = path.with_extension("mdat");
    fs::create_dir(&side_mdat).unwrap();
    let service = service();
    open(&service, &path);
    let events = Arc::new(Events::default());

    let response = service.call(
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None }),
        events.clone(),
    );
    assert!(
        matches!(response, Envelope::Ok(response) if matches!(*response, Response::ProjectSave(_)))
    );
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));
    let JobEvent::Finished {
        status: JobStatus::Failed,
        error: Some(error),
        ..
    } = events.wait(job, Duration::from_secs(30))
    else {
        panic!("side mdat failure must finish the export job with an error")
    };
    assert!(
        error
            .detail
            .contains(&side_mdat.to_string_lossy().into_owned())
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn side_mdat_job_reports_sidecar_warnings_td183() {
    let root = temp_root("side-mdat-sidecar-warning");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let store = MeasurementStore::open(&path).unwrap();
    let record = store.records().into_iter().next().unwrap();
    let role = record.ir.keys().next().unwrap();
    let wav = path.parent().unwrap().join(&record.ir[role]);
    let sidecar = secs_project::source_path(&wav);
    secs_project::save_source(&wav, Some(&secs_mdat::SourceInfo::default())).unwrap();
    fs::remove_file(&sidecar).unwrap();
    fs::create_dir(&sidecar).unwrap();
    let service = deterministic_service();
    open(&service, &path);
    let events = Arc::new(Events::default());

    call_ok(
        &service,
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None }),
        events.clone(),
    );
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));
    assert!(matches!(
        events.wait(job, Duration::from_secs(30)),
        JobEvent::Finished {
            status: JobStatus::Succeeded,
            ..
        }
    ));
    let expected_entry = sidecar
        .components()
        .collect::<PathBuf>()
        .to_string_lossy()
        .into_owned();
    let values = lock(&events.values);
    assert!(
        values.iter().any(|event| {
            matches!(event, JobEvent::Log { code, params, .. }
                if code == "measurement.source.skipped"
                    && params.get("entry") == Some(&expected_entry))
        }),
        "events: {values:?}; sidecar: {}",
        sidecar.display()
    );
    drop(values);
    fs::remove_dir_all(root).unwrap();
}

fn new_project(service: &Service, path: &Path) {
    call_ok(
        service,
        Request::ProjectNew(ProjectNewParams {
            path: path.to_string_lossy().into_owned(),
            preset: "7.1.4".into(),
            sub_count: 1,
            sample: false,
            tutorial: false,
        }),
        Arc::new(NoEvents),
    );
}

/// What SECS notes on an original measurement at position 1.
const SECS_NOTES: &str = "SECS · 위치 1 · 원 측정";

/// An mdat of short measurements with these `(title, notes)`.
fn mdat_of(labels: &[(&str, &str)]) -> Vec<u8> {
    let items = labels
        .iter()
        .map(|(title, notes)| secs_mdat::MeasurementInput {
            title: (*title).into(),
            notes: (*notes).into(),
            sample_rate_hz: 48_000,
            samples: vec![1.0, 0.5, 0.25],
            start_time_s: 0.0,
            spl_offset_db: None,
            source_info: None,
            computed: false,
        })
        .collect::<Vec<_>>();
    secs_mdat::build(
        &items,
        secs_mdat::TEMPLATE,
        None,
        FIXED_MS,
        &mut || 1,
        &secs_compute::Context::serial(),
    )
    .unwrap()
}

fn mdat_titles(path: &Path) -> Vec<String> {
    secs_mdat::load(&fs::read(path).unwrap(), &Default::default())
        .unwrap()
        .measurements
        .into_iter()
        .map(|measurement| measurement.name)
        .collect()
}

/// The rows the scan of the measurement file at `path` suggests to import.
fn scan_file(service: &Service, path: &Path) -> Vec<secs_types::ipc::MdatAssignment> {
    let Response::MdatScan(scan) = call_ok(
        service,
        Request::MdatScan(secs_types::ipc::MdatScanParams {
            path: path.to_string_lossy().into_owned(),
        }),
        Arc::new(NoEvents),
    ) else {
        panic!()
    };
    scan.suggestions
}

/// Imports these rows of the file at `path` and returns how the job ended.
fn import_rows(
    service: &Service,
    path: &Path,
    assignments: Vec<secs_types::ipc::MdatAssignment>,
) -> JobEvent {
    let events = Arc::new(Events::default());
    let Response::MdatImport(started) = call_ok(
        service,
        Request::MdatImport(secs_types::ipc::MdatImportParams {
            path: path.to_string_lossy().into_owned(),
            assignments,
            position: 1,
        }),
        events.clone(),
    ) else {
        panic!()
    };
    events.wait(started.job, Duration::from_secs(30))
}

/// Imports the first `rows` suggested rows of the mdat at `path`.
fn import_mdat(service: &Service, path: &Path, rows: usize) {
    let mut assignments = scan_file(service, path);
    assignments.truncate(rows);
    finished_result(import_rows(service, path, assignments));
}

#[test]
fn saving_an_unmeasured_project_leaves_the_users_mdat_beside_it_td273() {
    let root = temp_root("side-mdat-unmeasured");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let users = path.with_extension("mdat");
    fs::write(&users, b"measured in REW").unwrap();
    let service = service();
    new_project(&service, &path);

    let (_, result) = save_side_mdat(&service);

    assert_eq!(fs::read(&users).unwrap(), b"measured in REW");
    assert!(result.files.is_empty());
    // Nothing was going to be written, so there is nothing to report.
    assert!(result.notes.is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn saving_after_importing_a_same_named_mdat_keeps_the_original_and_says_so_td274() {
    let root = temp_root("side-mdat-original");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let original = path.with_extension("mdat");
    let bytes = fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../oracle/goldens/mdat/build_3_real_48000_bytes.bin"),
    )
    .unwrap();
    fs::write(&original, &bytes).unwrap();
    let service = service();
    new_project(&service, &path);
    import_mdat(&service, &original, usize::MAX);

    let (events, result) = save_side_mdat(&service);

    assert!(
        fs::read(&original).unwrap() == bytes,
        "the REW original was changed"
    );
    assert!(result.files.is_empty());
    let shown = original.to_string_lossy().into_owned();
    assert_eq!(result.notes.len(), 1);
    assert_eq!(result.notes[0].code, "side_mdat_kept");
    assert_eq!(result.notes[0].params["path"], shown);
    assert!(
        lock(&events.values).iter().any(|event| matches!(
            event,
            JobEvent::Log { code, params, .. }
                if code == "side_mdat_kept" && params["path"] == shown
        )),
        "the job log does not say the file was kept"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_side_mdat_upstream_wrote_is_replaced_by_the_next_save_td274() {
    let root = temp_root("side-mdat-own");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let side_mdat = path.with_extension("mdat");
    let fixture = secs_oracle::Fixture::load("service_mdat", "side_multi_unplanned");
    let upstream = fixture.blob(&fixture.outputs()["side_mdat"]);
    fs::write(&side_mdat, &upstream).unwrap();
    let service = deterministic_service();
    open(&service, &path);

    let (_, result) = save_side_mdat(&service);

    assert_eq!(result.files, [side_mdat.to_string_lossy()]);
    assert!(result.notes.is_empty());
    let titles = mdat_titles(&side_mdat);
    let stored = stored_titles_and_rates(&path)
        .into_iter()
        .map(|(_, title, _)| title)
        .collect::<Vec<_>>();
    assert_eq!(titles, stored);
    fs::remove_dir_all(root).unwrap();
}

/// A side mdat moved without its project is the only copy of its measurements.
#[test]
fn a_side_mdat_imported_in_part_is_kept_until_the_project_holds_all_of_it_td274() {
    let root = temp_root("side-mdat-moved");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let moved = path.with_extension("mdat");
    let bytes = mdat_of(&[("L_P1", SECS_NOTES), ("R_P1", SECS_NOTES)]);
    fs::write(&moved, &bytes).unwrap();
    let service = service();
    new_project(&service, &path);

    import_mdat(&service, &moved, 1);
    let (_, result) = save_side_mdat(&service);
    assert!(fs::read(&moved).unwrap() == bytes, "R_P1 was lost");
    assert_eq!(result.notes[0].code, "side_mdat_kept");
    // Opened again, the project still knows where its measurement came from.
    let service = self::service();
    open(&service, &path);
    let (_, result) = save_side_mdat(&service);
    assert!(fs::read(&moved).unwrap() == bytes, "R_P1 was lost");
    assert_eq!(result.notes[0].code, "side_mdat_kept");

    import_mdat(&service, &moved, usize::MAX);
    let (_, result) = save_side_mdat(&service);
    assert_eq!(result.files, [moved.to_string_lossy()]);
    assert!(result.notes.is_empty());
    fs::remove_dir_all(root).unwrap();
}

/// A file this project's save wrote stays its side mdat, whatever file its
/// measurements were imported from.
#[test]
fn a_side_mdat_this_project_wrote_follows_a_cleared_position_td274() {
    // A REW file of the same name in another folder, with and without notes of
    // its own, and a side mdat that was moved here without its project.
    let second = SECS_NOTES.replace('1', "2");
    for (name, folder, notes) in [
        ("rew", "rew", ["", ""]),
        ("noted", "rew", ["mic at the sofa", "mic at the sofa"]),
        ("moved", "", [SECS_NOTES, second.as_str()]),
    ] {
        let root = temp_root(&format!("side-mdat-cleared-{name}"));
        let source = root.join(folder).join("room.mdat");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        let labels = [
            ("L_P1", notes[0]),
            ("R_P1", notes[0]),
            ("L_P2", notes[1]),
            ("R_P2", notes[1]),
        ];
        fs::write(&source, mdat_of(&labels)).unwrap();
        let path = root.join("room.secs");
        let side_mdat = path.with_extension("mdat");
        let service = service();
        new_project(&service, &path);
        import_mdat(&service, &source, usize::MAX);
        let (_, result) = save_side_mdat(&service);
        assert!(result.notes.is_empty(), "{name}: {:?}", result.notes);
        assert_eq!(mdat_titles(&side_mdat), ["L_P1", "R_P1", "L_P2", "R_P2"]);

        call_ok(
            &service,
            Request::PositionClear(secs_types::ipc::PositionClearParams { position: 2 }),
            Arc::new(NoEvents),
        );
        let (_, result) = save_side_mdat(&service);

        assert!(result.notes.is_empty(), "{name}: {:?}", result.notes);
        assert_eq!(mdat_titles(&side_mdat), ["L_P1", "R_P1"], "{name}");
        fs::remove_dir_all(root).unwrap();
    }
}

/// REW can save to the same name while the side mdat is being built.
#[test]
fn an_mdat_saved_there_while_the_side_mdat_is_built_is_kept_td274() {
    for own_file_first in [false, true] {
        let root = temp_root("side-mdat-raced");
        fs::create_dir_all(&root).unwrap();
        let (path, _) = write_case(&root, "room");
        let destination = path.with_extension("mdat");
        if own_file_first {
            fs::write(&destination, mdat_of(&[("L_P1", SECS_NOTES)])).unwrap();
        }
        // The builder asks for its first uuid after the file there was checked.
        let raced = destination.clone();
        let service = Service::new(Deps {
            uuid: Arc::new(Mutex::new(Box::new(move || {
                fs::write(&raced, b"measured in REW").unwrap();
                Ok(1)
            }))),
            ..Deps::default()
        });
        open(&service, &path);

        let (_, result) = save_side_mdat(&service);

        assert!(
            fs::read(&destination).unwrap() == b"measured in REW",
            "the file REW saved was overwritten"
        );
        assert!(result.files.is_empty());
        assert_eq!(result.notes[0].code, "side_mdat_kept");
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn successive_saves_to_two_paths_write_both_side_mdats_td149() {
    let root = temp_root("side-mdat-two-paths");
    fs::create_dir_all(&root).unwrap();
    let (source, _) = write_case(&root, "room");
    let first = root.join("first.secs");
    let second = root.join("second.secs");
    let first_mdat = first.with_extension("mdat");
    let second_mdat = second.with_extension("mdat");
    let (blocked_tx, blocked_rx) = std::sync::mpsc::sync_channel(1);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let uuid_calls = Arc::new(AtomicU64::new(0));
    let worker_gate = gate.clone();
    let worker_calls = uuid_calls.clone();
    let service = Service::new(Deps {
        uuid: Arc::new(Mutex::new(Box::new(move || {
            let call = worker_calls.fetch_add(1, Ordering::Relaxed);
            if call == 0 {
                blocked_tx.send(()).unwrap();
                let mut released = lock(&worker_gate.0);
                while !*released {
                    released = worker_gate.1.wait(released).unwrap();
                }
            }
            Ok(0x1234_5678_9abc_def0 + u128::from(call))
        }))),
        unix_ms: Arc::new(|| FIXED_MS),
        ..Deps::default()
    });
    open(&service, &source);
    let events = Arc::new(Events::default());

    call_ok(
        &service,
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams {
            path: Some(first.to_string_lossy().into_owned()),
        }),
        events.clone(),
    );
    blocked_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));
    call_ok(
        &service,
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams {
            path: Some(second.to_string_lossy().into_owned()),
        }),
        events.clone(),
    );
    *lock(&gate.0) = true;
    gate.1.notify_all();
    for job in events.started_jobs(JobKind::Export) {
        assert!(matches!(
            events.wait(job, Duration::from_secs(30)),
            JobEvent::Finished {
                status: JobStatus::Succeeded,
                error: None,
                ..
            }
        ));
    }
    assert!(events.try_wait(job, Duration::from_secs(1)).is_some());
    assert!(first_mdat.is_file(), "first side mdat was not written");
    assert!(second_mdat.is_file(), "second side mdat was not written");

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn saves_while_a_side_mdat_job_runs_coalesce_into_one_job_td149() {
    let root = temp_root("side-mdat-coalesce");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let side_mdat = path.with_extension("mdat");
    let mut store = MeasurementStore::open(&path).unwrap();
    let record = store.records().into_iter().next().unwrap();
    let role = record.ir.keys().next().unwrap().clone();
    let raw = PathBuf::from(record.ir[&role].clone());
    let wav = if raw.is_absolute() {
        raw
    } else {
        path.parent().unwrap().join(raw)
    };
    let (samples, sample_rate) = store.ir_of(&role, record.pos).unwrap();
    let mut samples = samples.to_vec();
    let changed_sample = if samples[0] == 0.25 { 0.5 } else { 0.25 };

    let (blocked_tx, blocked_rx) = std::sync::mpsc::sync_channel(1);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let uuid_calls = Arc::new(AtomicU64::new(0));
    let worker_gate = gate.clone();
    let worker_calls = uuid_calls.clone();
    let service = Service::new(Deps {
        uuid: Arc::new(Mutex::new(Box::new(move || {
            let call = worker_calls.fetch_add(1, Ordering::Relaxed);
            if call == 0 {
                blocked_tx.send(()).unwrap();
                let mut released = lock(&worker_gate.0);
                while !*released {
                    released = worker_gate.1.wait(released).unwrap();
                }
            }
            Ok(0x1234_5678_9abc_def0 + u128::from(call))
        }))),
        unix_ms: Arc::new(|| FIXED_MS),
        ..Deps::default()
    });
    open(&service, &path);
    let events = Arc::new(Events::default());

    call_ok(
        &service,
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None }),
        events.clone(),
    );
    blocked_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    samples[0] = changed_sample;
    fs::write(
        &wav,
        secs_project::try_write_wav_float32(&samples, sample_rate).unwrap(),
    )
    .unwrap();
    for _ in 0..2 {
        call_ok(
            &service,
            Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None }),
            events.clone(),
        );
    }
    let Response::Jobs(running) = call_ok(&service, Request::Jobs, Arc::new(NoEvents)) else {
        panic!("jobs request must return snapshots")
    };
    let running_side_mdats = running
        .iter()
        .filter(|snapshot| snapshot.kind == JobKind::Export && !snapshot.status.is_terminal())
        .count();
    let started = events.started_jobs(JobKind::Export);
    *lock(&gate.0) = true;
    gate.1.notify_all();
    for job in &started {
        events.wait(*job, Duration::from_secs(30));
    }

    assert_eq!(
        started.len(),
        1,
        "side mdat saves started more than one job"
    );
    assert_eq!(
        running_side_mdats, 1,
        "more than one side mdat job was running"
    );
    let loaded =
        secs_mdat::load_mdat_project(&fs::read(&side_mdat).unwrap(), &secs_jos::Limits::default())
            .unwrap();
    let measurement = loaded
        .measurements
        .iter()
        .find(|measurement| measurement.title == format!("{role}_P{}", record.pos))
        .unwrap();
    let (saved, _) = loaded.ir_provider.get_ir(&measurement.uuid).unwrap();
    assert!((saved[0] - f64::from(changed_sample)).abs() < 1e-6);

    fs::remove_dir_all(root).unwrap();
}

/// Holds the first request for a UUID. The side mdat job asks for one after it
/// read the measurements, so a test can save again before the job writes its
/// file.
struct UuidGate {
    blocked: std::sync::mpsc::Receiver<()>,
    released: std::sync::mpsc::Sender<()>,
}

impl UuidGate {
    /// The gate, and a service whose first UUID is `first`.
    fn before(first: Result<u128, secs_export::ExportError>) -> (Service, Self) {
        let (blocking, blocked) = std::sync::mpsc::channel();
        let (released, release) = std::sync::mpsc::channel();
        let mut first = Some(first);
        let mut next = 0x1234_5678_9abc_def0;
        let service = Service::new(Deps {
            uuid: Arc::new(Mutex::new(Box::new(move || {
                if let Some(first) = first.take() {
                    blocking.send(()).unwrap();
                    release.recv().unwrap();
                    return first;
                }
                next += 1;
                Ok(next)
            }))),
            unix_ms: Arc::new(|| FIXED_MS),
            ..Deps::default()
        });
        (service, Self { blocked, released })
    }

    fn wait(&self) {
        self.blocked.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    fn release(&self) {
        self.released.send(()).unwrap();
    }
}

/// Saves the open project, under `path` when one is given.
fn save_to(service: &Service, path: Option<&Path>, events: Arc<dyn EventSink>) {
    call_ok(
        service,
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams {
            path: path.map(|path| path.to_string_lossy().into_owned()),
        }),
        events,
    );
}

#[test]
fn reopening_during_a_side_save_does_not_retry_it_when_saving_another_project() {
    let root = temp_root("side-mdat-reopened");
    fs::create_dir_all(&root).unwrap();
    let (a, _) = write_case(&root.join("a.secs"), "room");
    let (b, _) = write_case(&root.join("b.secs"), "room");
    let (service, gate) = UuidGate::before(Ok(1));
    open(&service, &a);
    let events = Arc::new(Events::default());
    save_to(&service, None, events.clone());
    gate.wait();
    open(&service, &a);
    gate.release();
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));
    let JobEvent::Finished {
        status: JobStatus::Failed,
        error: Some(error),
        ..
    } = events.wait(job, Duration::from_secs(30))
    else {
        panic!("the reopened project must invalidate the in-flight save")
    };
    assert_eq!(error.code, ErrorCode::StaleInputs);
    assert!(!a.with_extension("mdat").exists());

    open(&service, &b);
    save_side_mdat(&service);
    assert!(b.with_extension("mdat").is_file());
    assert!(!a.with_extension("mdat").exists(), "retried a stale save");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_side_mdat_that_fails_does_not_hold_back_the_save_behind_it_td408() {
    let root = temp_root("side-mdat-failed-first");
    fs::create_dir_all(&root).unwrap();
    let (first, _) = write_case(&root, "room");
    let second = root.join("second.secs");
    let first_mdat = first.with_extension("mdat");
    let second_mdat = second.with_extension("mdat");
    fs::create_dir(&first_mdat).unwrap();
    let (service, gate) = UuidGate::before(Ok(1));
    open(&service, &first);
    let events = Arc::new(Events::default());

    save_to(&service, None, events.clone());
    gate.wait();
    save_to(&service, Some(&second), events.clone());
    gate.release();
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));
    let JobEvent::Finished {
        status: JobStatus::Failed,
        error: Some(error),
        ..
    } = events.wait(job, Duration::from_secs(30))
    else {
        panic!("the side mdat that failed must be a job error")
    };

    assert_eq!(error.params["path"], first_mdat.to_string_lossy());
    assert_eq!(events.started_jobs(JobKind::Export), [job]);
    let stored = stored_titles_and_rates(&first)
        .into_iter()
        .map(|(_, title, _)| title)
        .collect::<Vec<_>>();
    assert_eq!(mdat_titles(&second_mdat), stored);

    // The next save tries the failed file again.
    fs::remove_dir(&first_mdat).unwrap();
    save_side_mdat(&service);
    assert_eq!(mdat_titles(&first_mdat), stored);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn every_side_mdat_that_fails_in_one_job_is_named_td408() {
    let root = temp_root("side-mdat-both-failed");
    fs::create_dir_all(&root).unwrap();
    let (first, _) = write_case(&root, "room");
    let second = root.join("second.secs");
    let mdats = [&first, &second].map(|path| path.with_extension("mdat"));
    for mdat in &mdats {
        fs::create_dir(mdat).unwrap();
    }
    let (service, gate) = UuidGate::before(Ok(1));
    open(&service, &first);
    let events = Arc::new(Events::default());

    save_to(&service, None, events.clone());
    gate.wait();
    save_to(&service, Some(&second), events.clone());
    gate.release();
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));
    let JobEvent::Finished {
        error: Some(error), ..
    } = events.wait(job, Duration::from_secs(30))
    else {
        panic!("side mdats that failed must be a job error")
    };

    for mdat in &mdats {
        let shown = mdat.to_string_lossy();
        assert!(error.detail.contains(&*shown), "{shown}: {}", error.detail);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_side_mdat_that_fails_gives_way_to_a_newer_save_of_the_same_project_td408() {
    let root = temp_root("side-mdat-failed-then-newer");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let no_uuid = secs_export::ExportError::Random("no randomness".into());
    let (service, gate) = UuidGate::before(Err(no_uuid));
    open(&service, &path);
    let events = Arc::new(Events::default());

    save_to(&service, None, events.clone());
    gate.wait();
    save_to(&service, None, events.clone());
    gate.release();

    let written = side_mdat_written(&events);
    assert_eq!(
        written.files,
        [path.with_extension("mdat").to_string_lossy()]
    );
    assert_eq!(events.started_jobs(JobKind::Export).len(), 1);
    fs::remove_dir_all(root).unwrap();
}

/// Cancels the job that reports progress once `written` exists.
#[derive(Debug)]
struct CancelAfterFile {
    service: Arc<Service>,
    events: Events,
    written: PathBuf,
}

impl EventSink for CancelAfterFile {
    fn send(&self, event: JobEvent) {
        self.events.send(event.clone());
        if let JobEvent::Progress { job, .. } = event
            && self.written.is_file()
        {
            call_ok(
                &self.service,
                Request::JobCancel(JobCancelParams { job }),
                Arc::new(NoEvents),
            );
        }
    }
}

#[test]
fn a_side_mdat_behind_a_written_one_can_be_cancelled_td408() {
    let root = temp_root("side-mdat-cancel-second");
    fs::create_dir_all(&root).unwrap();
    let (first, _) = write_case(&root, "room");
    let second = root.join("second.secs");
    let second_mdat = second.with_extension("mdat");
    let (service, gate) = UuidGate::before(Ok(1));
    let service = Arc::new(service);
    open(&service, &first);
    let sink = Arc::new(CancelAfterFile {
        service: service.clone(),
        events: Events::default(),
        written: first.with_extension("mdat"),
    });

    save_to(&service, None, sink.clone());
    gate.wait();
    save_to(&service, Some(&second), sink.clone());
    gate.release();
    let job = sink
        .events
        .wait_started(JobKind::Export, Duration::from_secs(2));

    assert_eq!(
        sink.events.wait_finished(job, Duration::from_secs(30)),
        JobStatus::Cancelled
    );
    assert!(sink.written.is_file());
    assert!(!second_mdat.exists());
    let third = root.join("third.secs");
    let next = Arc::new(Events::default());
    save_to(&service, Some(&third), next.clone());
    side_mdat_written(&next);
    assert!(third.with_extension("mdat").exists());
    assert!(!second_mdat.exists(), "a cancelled save was retried");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn shutdown_waits_for_a_running_side_mdat_job_td149() {
    let root = temp_root("side-mdat-shutdown");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let side_mdat = path.with_extension("mdat");
    let (blocked_tx, blocked_rx) = std::sync::mpsc::sync_channel(1);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let worker_gate = gate.clone();
    let first = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let worker_first = first.clone();
    let service = Arc::new(Service::new(Deps {
        uuid: Arc::new(Mutex::new(Box::new(move || {
            if worker_first.swap(false, Ordering::Relaxed) {
                blocked_tx.send(()).unwrap();
                let mut released = lock(&worker_gate.0);
                while !*released {
                    released = worker_gate.1.wait(released).unwrap();
                }
            }
            Ok(0x1234_5678_9abc_def0)
        }))),
        unix_ms: Arc::new(|| FIXED_MS),
        ..Deps::default()
    }));
    open(&service, &path);
    let events = Arc::new(Events::default());
    call_ok(
        &service,
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None }),
        events.clone(),
    );
    blocked_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));

    let shutdown_service = service.clone();
    let (shutdown_tx, shutdown_rx) = std::sync::mpsc::sync_channel(1);
    let shutdown = std::thread::spawn(move || {
        shutdown_tx
            .send(shutdown_service.shutdown(Duration::from_secs(5)))
            .unwrap();
    });
    let returned_early = shutdown_rx.recv_timeout(Duration::from_millis(200)).ok();
    *lock(&gate.0) = true;
    gate.1.notify_all();
    let completed = returned_early.unwrap_or_else(|| {
        shutdown_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("shutdown did not finish after the side mdat job")
    });
    shutdown.join().unwrap();

    assert!(
        returned_early.is_none(),
        "shutdown returned before the side mdat job"
    );
    assert!(completed);
    assert!(matches!(
        events.wait(job, Duration::from_secs(30)),
        JobEvent::Finished {
            status: JobStatus::Succeeded,
            error: None,
            ..
        }
    ));
    assert!(side_mdat.is_file());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn side_mdat_failure_reaches_the_log_sink_td151() {
    let root = temp_root("side-mdat-log");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let side_mdat = path.with_extension("mdat");
    fs::create_dir(&side_mdat).unwrap();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink_lines = lines.clone();
    let service = Service::new(Deps {
        log: Arc::new(move |level, scope, line| {
            lock(&sink_lines).push((level, scope.to_owned(), line.to_owned()));
        }),
        ..Deps::default()
    });
    open(&service, &path);

    let events = Arc::new(Events::default());
    let response = service.call(
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None }),
        events.clone(),
    );
    assert!(
        matches!(response, Envelope::Ok(response) if matches!(*response, Response::ProjectSave(_)))
    );
    let job = events.wait_started(JobKind::Export, Duration::from_secs(2));
    assert!(matches!(
        events.wait(job, Duration::from_secs(30)),
        JobEvent::Finished {
            status: JobStatus::Failed,
            error: Some(_),
            ..
        }
    ));
    assert!(lock(&lines).is_empty());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn camilla_export_cancelled_before_commit_writes_nothing_td196() {
    let root = temp_root("cancel-camilla-prepare");
    fs::create_dir_all(&root).unwrap();
    let destination = root.join("export");
    fs::create_dir(&destination).unwrap();
    let (path, settings) = write_case(&root, "room");
    let service = Arc::new(deterministic_service());
    open(&service, &path);
    let calibration_events = Arc::new(Events::default());
    let calibration = start_calibration(&service, calibration_events.clone(), settings);
    finished_result(calibration_events.wait(calibration, Duration::from_secs(120)));
    let Response::DspSet(camilla) = call_ok(
        &service,
        Request::DspSet(DspSetParams {
            preset: Some("camilla".into()),
            fields: None,
        }),
        Arc::new(NoEvents),
    ) else {
        panic!();
    };
    let mut fields = camilla.fields;
    fields.output_rate = OutputRateChoice::Fixed(96_000);
    call_ok(
        &service,
        Request::DspSet(DspSetParams {
            preset: None,
            fields: Some(fields),
        }),
        Arc::new(NoEvents),
    );
    let events = Arc::new(Events::default());
    let sink = Arc::new(CancelFirstExportProgress {
        service: service.clone(),
        events: events.clone(),
        requested: std::sync::atomic::AtomicBool::new(false),
    });
    let Response::Export(started) = call_ok(
        &service,
        Request::Export(ExportParams {
            kind: ExportKind::CamillaDsp,
            folder: destination.to_string_lossy().into_owned(),
            mdat_scope: None,
            design_name: None,
            camilla_devices: None,
            extra_rates: Vec::new(),
        }),
        sink.clone(),
    ) else {
        panic!();
    };

    assert!(matches!(
        events.wait(started.job, Duration::from_secs(180)),
        JobEvent::Finished {
            status: JobStatus::Cancelled,
            ..
        }
    ));
    assert!(sink.requested.load(Ordering::SeqCst));
    assert_eq!(fs::read_dir(&destination).unwrap().count(), 0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn camilla_yaml_carries_the_run_rc_basis_and_factor_live_and_reopened() {
    let root = temp_root("camilla-rc-evidence");
    fs::create_dir_all(&root).unwrap();
    let (path, mut settings) = write_case(&root, "room");
    settings.rc_hi = None;
    settings.room_volume_m3 = Some(60.);
    settings.rc_hi_basis = secs_types::calibration::RcHiBasis::Strict;
    settings.rc_hi_transition = 2;
    let live = deterministic_service();
    open(&live, &path);
    let events = Arc::new(Events::default());
    let job = start_calibration(&live, events.clone(), settings);
    finished_result(events.wait(job, Duration::from_secs(120)));
    let run = read_results(&live).calibration.unwrap();
    let expected = run
        .notes
        .iter()
        .find_map(|note| match note {
            secs_types::notes::Note::RcLimit {
                hz,
                auto: true,
                schroeder_hz: Some(strict),
                factor: 2,
                ..
            } => Some(format!(
                "RC upper {hz:.0} Hz (strict Schroeder {strict:.0} Hz x 2)"
            )),
            _ => None,
        })
        .expect("measured Schroeder frequency");
    let reopened = deterministic_service();
    open(&reopened, &path);
    assert!(read_results(&reopened).calibration.unwrap().cached);
    for (name, service) in [("live", &live), ("cached", &reopened)] {
        let export = export_and_wait(
            service,
            ExportKind::CamillaDsp,
            &root.join(name),
            Arc::new(Events::default()),
        );
        let main = export
            .files
            .iter()
            .find(|path| path.ends_with(".yml") && !path.ends_with("_bypass.yml"))
            .unwrap();
        let yaml = fs::read_to_string(main).unwrap();
        let header = yaml
            .lines()
            .find(|line| line.starts_with("# mode "))
            .unwrap();
        assert!(header.contains(&expected), "{name}: {header}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn changing_only_output_rate_keeps_calibration_fresh_for_export() {
    let root = temp_root("output-rate-fresh");
    fs::create_dir_all(&root).unwrap();
    let (path, settings) = write_case(&root, "dolby");
    let service = deterministic_service();
    open(&service, &path);

    let calibration_events = Arc::new(Events::default());
    let calibration = start_calibration(&service, calibration_events.clone(), settings);
    finished_result(calibration_events.wait(calibration, Duration::from_secs(120)));

    let Response::DspSet(camilla) = call_ok(
        &service,
        Request::DspSet(DspSetParams {
            preset: Some("camilla".into()),
            fields: None,
        }),
        Arc::new(NoEvents),
    ) else {
        panic!("CamillaDSP preset must be selected")
    };
    let mut fields = camilla.fields;
    fields.output_rate = OutputRateChoice::Fixed(96_000);
    let Response::DspSet(changed) = call_ok(
        &service,
        Request::DspSet(DspSetParams {
            preset: None,
            fields: Some(fields),
        }),
        Arc::new(NoEvents),
    ) else {
        panic!("output rate must change")
    };
    assert_eq!(changed.fields.output_rate, OutputRateChoice::Fixed(96_000));

    let result = export_and_wait(
        &service,
        ExportKind::CamillaDsp,
        &root.join("export"),
        Arc::new(Events::default()),
    );
    assert!(!result.stale);
    assert_eq!(result.output_rate, 96_000);
    assert!(result.notes.is_empty());
    let manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(Path::new(&result.folder).join("secs-design.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["sample_rate"], 96_000);
    assert_eq!(manifest["design_sample_rate"], 48_000);
    assert_eq!(manifest["output_rate_auto"], false);
    fs::remove_dir_all(root).unwrap();
}

fn remove_subs(path: &Path) {
    let mut store = MeasurementStore::open(path).unwrap();
    store
        .project_mut()
        .config
        .speakers
        .retain(|speaker| speaker.size != "sub");
    store.save().unwrap();
}

fn progress_reports(events: &Events, job: JobId) -> Vec<(String, u64, u64)> {
    lock(&events.values)
        .iter()
        .filter_map(|event| match event {
            JobEvent::Progress {
                job: event_job,
                stage,
                done,
                total,
            } if *event_job == job => Some((stage.clone(), *done, *total)),
            _ => None,
        })
        .collect()
}

fn bundle_file_count(root: &Path) -> u64 {
    let mut folders = vec![root.to_owned()];
    let mut count = 0_u64;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let file_type = entry.file_type().unwrap();
            if file_type.is_dir() {
                folders.push(entry.path());
            } else if file_type.is_file()
                && !matches!(
                    entry.file_name().to_str(),
                    Some("secs-design.json") | Some("compute-provenance.json")
                )
            {
                count = count.checked_add(1).unwrap();
            }
        }
    }
    count
}

fn assert_progress_contract(
    kind: ExportKind,
    reports: &[(String, u64, u64)],
    expected_stages: &[&str],
) {
    assert!(!reports.is_empty(), "{kind:?} emitted no progress");
    assert!(
        reports
            .iter()
            .all(|(stage, _, _)| stage != "export.camilla.prepare" && stage != "design"),
        "{kind:?}: {reports:?}"
    );
    let mut starts = vec![0];
    for index in 1..reports.len() {
        if reports[index - 1].0 != reports[index].0 {
            starts.push(index);
        }
    }
    starts.push(reports.len());
    let stages = starts
        .windows(2)
        .map(|range| reports[range[0]].0.as_str())
        .collect::<Vec<_>>();
    assert_eq!(stages, expected_stages, "{kind:?}: {reports:?}");
    for range in starts.windows(2) {
        let stage = &reports[range[0]..range[1]];
        if stage[0].0 == "export.responses" {
            assert_eq!(stage.len(), 1, "{kind:?}: {stage:?}");
            assert_eq!((stage[0].1, stage[0].2), (0, 0), "{kind:?}");
            continue;
        }

        let total = stage[0].2;
        assert!(total > 0, "{kind:?}: {stage:?}");
        assert_eq!((stage[0].1, stage[0].2), (0, total), "{kind:?}");
        assert_eq!(
            (stage.last().unwrap().1, stage.last().unwrap().2),
            (total, total),
            "{kind:?}"
        );
        assert!(
            stage
                .iter()
                .all(|(_, done, item_total)| *item_total == total && done <= item_total),
            "{kind:?}: {stage:?}"
        );
        assert!(
            stage.windows(2).all(|pair| pair[0].1 <= pair[1].1),
            "{kind:?}: {stage:?}"
        );
    }
}

#[test]
fn export_jobs_report_real_prepare_and_write_progress() {
    let root = temp_root("export-progress");
    fs::create_dir_all(&root).unwrap();
    let (path, settings) = write_case(&root, "room");
    remove_subs(&path);
    let service = deterministic_service();
    open(&service, &path);
    let calibration_events = Arc::new(Events::default());
    let calibration = start_calibration(&service, calibration_events.clone(), settings);
    finished_result(calibration_events.wait(calibration, Duration::from_secs(120)));

    for kind in [
        ExportKind::CamillaDsp,
        ExportKind::EqualizerApo,
        ExportKind::Convolution,
        ExportKind::FilterText,
        ExportKind::BeforeAfterMdat,
        ExportKind::StagedMdat,
    ] {
        let folder = root.join(format!("progress-{kind:?}"));
        let events = Arc::new(Events::default());
        let Response::Export(started) = call_ok(
            &service,
            Request::Export(ExportParams {
                kind,
                folder: folder.to_string_lossy().into_owned(),
                mdat_scope: (kind == ExportKind::BeforeAfterMdat).then_some(MdatScope::Results),
                design_name: None,
                camilla_devices: None,
                extra_rates: Vec::new(),
            }),
            events.clone(),
        ) else {
            panic!("{kind:?} export must start")
        };
        let JobResult::Export(result) =
            finished_result(events.wait(started.job, Duration::from_secs(180)))
        else {
            panic!("{kind:?} export must return files")
        };
        let reports = progress_reports(&events, started.job);
        let prepare = if kind == ExportKind::Convolution {
            "filters.convolution"
        } else {
            "export.prepare"
        };
        let expected_stages =
            if matches!(kind, ExportKind::BeforeAfterMdat | ExportKind::StagedMdat) {
                vec!["export.responses", prepare, "export.write"]
            } else {
                vec![prepare, "export.write", "export.install", "export.manifest"]
            };
        assert_progress_contract(kind, &reports, &expected_stages);

        let mut summary = Vec::new();
        for stage in &expected_stages {
            let matching = reports
                .iter()
                .filter(|(reported, _, _)| reported == stage)
                .collect::<Vec<_>>();
            let first = matching.first().unwrap();
            let last = matching.last().unwrap();
            summary.push(format!(
                "{stage} ({},{}) -> ({},{}), {} reports",
                first.1,
                first.2,
                last.1,
                last.2,
                matching.len()
            ));
        }
        println!("{kind:?}: {}", summary.join("; "));

        if matches!(
            kind,
            ExportKind::CamillaDsp
                | ExportKind::EqualizerApo
                | ExportKind::Convolution
                | ExportKind::FilterText
        ) {
            let expected_total = bundle_file_count(Path::new(&result.folder));
            let install = reports
                .iter()
                .filter(|(stage, _, _)| stage == "export.install")
                .collect::<Vec<_>>();
            assert_eq!(
                install.first().map(|(_, done, total)| (*done, *total)),
                Some((0, expected_total))
            );
            assert_eq!(
                install.last().map(|(_, done, total)| (*done, *total)),
                Some((expected_total, expected_total))
            );
        }

        if matches!(kind, ExportKind::BeforeAfterMdat | ExportKind::StagedMdat) {
            let mdat = result
                .files
                .iter()
                .find(|path| {
                    Path::new(path)
                        .extension()
                        .is_some_and(|value| value == "mdat")
                })
                .expect("mdat export returns its mdat file");
            let file_len = fs::metadata(mdat).unwrap().len();
            let write_total = reports
                .iter()
                .find(|(stage, _, _)| stage == "export.write")
                .unwrap()
                .2;
            assert_eq!(write_total, file_len, "{kind:?}");
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn iir_only_export_skips_prepare_progress_but_reports_write() {
    let root = temp_root("iir-export-progress");
    fs::create_dir_all(&root).unwrap();
    let (path, mut settings) = write_case(&root, "room");
    remove_subs(&path);
    settings.mode = secs_types::calibration::Mode::Zero;
    let service = deterministic_service();
    open(&service, &path);
    let calibration_events = Arc::new(Events::default());
    let calibration = start_calibration(&service, calibration_events.clone(), settings);
    finished_result(calibration_events.wait(calibration, Duration::from_secs(120)));
    let events = Arc::new(Events::default());
    let folder = root.join("filter-text");
    let Response::Export(started) = call_ok(
        &service,
        Request::Export(ExportParams {
            kind: ExportKind::FilterText,
            folder: folder.to_string_lossy().into_owned(),
            mdat_scope: None,
            design_name: None,
            camilla_devices: None,
            extra_rates: Vec::new(),
        }),
        events.clone(),
    ) else {
        panic!("filter text export must start")
    };
    let JobResult::Export(result) =
        finished_result(events.wait(started.job, Duration::from_secs(180)))
    else {
        panic!("filter text export must return files")
    };

    let reports = progress_reports(&events, started.job);
    assert_progress_contract(
        ExportKind::FilterText,
        &reports,
        &["export.write", "export.install", "export.manifest"],
    );
    assert!(
        reports
            .iter()
            .all(|(stage, _, _)| stage != "export.prepare")
    );
    let expected_total = bundle_file_count(Path::new(&result.folder));
    let install = reports
        .iter()
        .filter(|(stage, _, _)| stage == "export.install")
        .collect::<Vec<_>>();
    assert_eq!(
        install.last().map(|(_, done, total)| (*done, *total)),
        Some((expected_total, expected_total))
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn measurement_mdat_exports_every_position_without_a_result() {
    let root = temp_root("measurement-mdat");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room_dba");
    let stored = stored_titles_and_rates(&path);
    assert!(
        stored
            .iter()
            .map(|(position, _, _)| *position)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            >= 2
    );
    let service = deterministic_service();
    open(&service, &path);
    assert!(read_results(&service).calibration.is_none());
    let base = root.join("automatic");
    call_ok(
        &service,
        Request::ExportFolderSet(secs_types::ipc::ExportFolderSetParams {
            folder: base.to_string_lossy().into_owned(),
        }),
        Arc::new(NoEvents),
    );
    let export_events = Arc::new(Events::default());
    let result = export_scope_and_wait(
        &service,
        ExportKind::BeforeAfterMdat,
        Path::new(""),
        Some(MdatScope::Measurements),
        export_events.clone(),
    );
    assert!(!lock(&export_events.values).iter().any(
        |event| matches!(event, JobEvent::Progress { stage, .. } if stage == "export.responses")
    ));
    assert!(!result.stale);
    assert_eq!(result.output_rate, 48_000);
    assert!(result.notes.is_empty());
    let folder = PathBuf::from(&result.folder);
    assert_eq!(folder.parent(), Some(base.as_path()));
    assert_eq!(
        folder.file_name().and_then(|name| name.to_str()),
        Some("SECS_mdat_measurements_20240102-030405")
    );
    assert_eq!(result.files.len(), 1);
    let file = Path::new(&result.files[0]);
    assert_eq!(
        file.file_name().and_then(|name| name.to_str()),
        Some("SECS 원 측정.mdat")
    );
    assert!(!folder.join("compute-provenance.json").exists());
    let loaded =
        secs_mdat::load_mdat_project(&fs::read(file).unwrap(), &secs_jos::Limits::default())
            .unwrap();
    assert_eq!(loaded.measurements.len(), stored.len());
    for (measurement, (_, title, sample_rate)) in loaded.measurements.iter().zip(&stored) {
        assert_eq!(&measurement.title, title);
        assert_eq!(measurement.sample_rate, i64::from(*sample_rate));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rew_mdat_scope_names_say_what_the_file_holds() {
    let root = temp_root("rew-mdat-scopes");
    fs::create_dir_all(&root).unwrap();
    let (path, settings) = write_case(&root, "room_dba");
    let stored = stored_titles_and_rates(&path);
    let service = deterministic_service();
    open(&service, &path);
    let events = Arc::new(Events::default());
    let calibration = start_calibration(&service, events.clone(), settings.clone());
    finished_result(events.wait(calibration, Duration::from_secs(120)));

    let all = export_scope_and_wait(
        &service,
        ExportKind::BeforeAfterMdat,
        &root.join("all"),
        Some(MdatScope::All),
        Arc::new(Events::default()),
    );
    let label = settings.label();
    let all_filename = format!("SECS 원 측정+보정 결과 {label}.mdat");
    assert_eq!(
        Path::new(&all.files[0])
            .file_name()
            .and_then(|name| name.to_str()),
        Some(all_filename.as_str())
    );
    let all_loaded = secs_mdat::load_mdat_project(
        &fs::read(&all.files[0]).unwrap(),
        &secs_jos::Limits::default(),
    )
    .unwrap();
    let direct = secs_engine_testkit::production_case("room_dba", 1);
    let run = secs_export::ExportRun {
        design: &direct.design,
        settings: &settings,
    };
    let main_position = direct.design.main_position();
    let before_after =
        secs_export::rew_mdat_items(Some(&run), MdatScope::All, &[], None, None).unwrap();
    assert_eq!(
        all_loaded.measurements[..before_after.len()]
            .iter()
            .map(|measurement| measurement.title.as_str())
            .collect::<Vec<_>>(),
        before_after
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>()
    );
    let other_titles = stored
        .iter()
        .filter(|(position, _, _)| *position != main_position)
        .map(|(_, title, _)| title.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        all_loaded.measurements[before_after.len()..]
            .iter()
            .map(|measurement| measurement.title.as_str())
            .collect::<Vec<_>>(),
        other_titles
    );

    let results = export_scope_and_wait(
        &service,
        ExportKind::BeforeAfterMdat,
        &root.join("results"),
        Some(MdatScope::Results),
        Arc::new(Events::default()),
    );
    let results_filename = format!("SECS 보정 결과 {label}.mdat");
    assert_eq!(
        Path::new(&results.files[0])
            .file_name()
            .and_then(|name| name.to_str()),
        Some(results_filename.as_str())
    );
    let results_loaded = secs_mdat::load_mdat_project(
        &fs::read(&results.files[0]).unwrap(),
        &secs_jos::Limits::default(),
    )
    .unwrap();
    let expected_results =
        secs_export::rew_mdat_items(Some(&run), MdatScope::Results, &[], None, None).unwrap();
    assert_eq!(
        results_loaded
            .measurements
            .iter()
            .map(|measurement| measurement.title.as_str())
            .collect::<Vec<_>>(),
        expected_results
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>()
    );
    assert!(results_loaded.measurements.iter().all(|measurement| {
        !measurement.title.contains("_1 ")
            && (measurement.title.contains("_2 ") || measurement.title.contains("_3 "))
    }));

    let default = export_scope_and_wait(
        &service,
        ExportKind::BeforeAfterMdat,
        &root.join("default"),
        None,
        Arc::new(Events::default()),
    );
    assert_eq!(
        fs::read(&default.files[0]).unwrap(),
        fs::read(&all.files[0]).unwrap()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn exported_measurements_keep_their_curves_and_results_drop_them() {
    use secs_mdat::{CalInfo, SourceInfo};

    let root = temp_root("rew-mdat-curves");
    fs::create_dir_all(&root).unwrap();
    let (path, settings) = write_case(&root, "room_dba");
    let direct = secs_engine_testkit::production_case("room_dba", 1);
    let position = direct.design.main_position();
    let role = direct.design.main_roles().next().unwrap().to_owned();
    let ir_path = secs_project::ir_file(&path, &role, i64::from(position));
    let (raw, _) = secs_project::read_mono_float_wav(&fs::read(&ir_path).unwrap()).unwrap();
    secs_project::save_source(
        &ir_path,
        Some(&SourceInfo {
            strings: vec![("outputName".into(), "calibrated microphone".into())],
            cal: vec![(
                "meterCal".into(),
                CalInfo {
                    inverse_c_selected: false,
                    source_name: "mic.cal".into(),
                    source_path: "mic.cal".into(),
                    freq: Some(vec![20.0, 20_000.0]),
                    gain: Some(vec![6.0, 6.0]),
                    phase: None,
                    boxed: Vec::new(),
                },
            )],
            ..SourceInfo::default()
        }),
    )
    .unwrap();
    let service = deterministic_service();
    open(&service, &path);
    let events = Arc::new(Events::default());
    let calibration = start_calibration(&service, events.clone(), settings);
    finished_result(events.wait(calibration, Duration::from_secs(120)));
    let export = export_scope_and_wait(
        &service,
        ExportKind::BeforeAfterMdat,
        &root.join("all"),
        Some(MdatScope::All),
        Arc::new(Events::default()),
    );
    let loaded = secs_mdat::load_mdat_project(
        &fs::read(&export.files[0]).unwrap(),
        &secs_jos::Limits::default(),
    )
    .unwrap();
    let measured = loaded
        .measurements
        .iter()
        .find(|measurement| measurement.title.contains(&format!("_{role}_1 ")))
        .unwrap();
    assert!(
        measured
            .source_info
            .cal
            .iter()
            .any(|(name, _)| name == "meterCal")
    );
    let (exported, sample_rate) = loaded.ir_provider.get_ir(&measured.uuid).unwrap();
    assert_eq!(sample_rate, 48_000);
    let expected = raw
        .iter()
        .map(|&sample| f64::from((f64::from(sample) * 0.01) as f32 / 0.01_f32))
        .collect::<Vec<_>>();
    assert_eq!(
        exported
            .iter()
            .map(|sample| sample.to_bits())
            .collect::<Vec<_>>(),
        expected
            .iter()
            .map(|sample| sample.to_bits())
            .collect::<Vec<_>>()
    );
    let computed = loaded
        .measurements
        .iter()
        .find(|measurement| measurement.title.contains(&format!("_{role}_2 ")))
        .unwrap();
    let meter = computed
        .source_info
        .cal
        .iter()
        .find(|(name, _)| name == "meterCal")
        .map(|(_, meter)| meter)
        .unwrap();
    assert!(meter.source_name.is_empty());
    assert!(meter.source_path.is_empty());
    assert!(meter.freq.is_none() && meter.gain.is_none() && meter.phase.is_none());
    assert_eq!(
        computed
            .source_info
            .strings
            .iter()
            .find(|(name, _)| name == "outputName")
            .map(|(_, value)| value.as_str()),
        Some("calibrated microphone")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn relative_export_folder_is_rejected_td211() {
    let root = temp_root("relative-export");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let service = service();
    call_ok(
        &service,
        Request::ProjectNew(ProjectNewParams {
            path: path.to_string_lossy().into_owned(),
            preset: "2.0".into(),
            sub_count: 0,
            sample: false,
            tutorial: false,
        }),
        Arc::new(NoEvents),
    );
    let relative = format!(
        "relative-export-{}-{}",
        std::process::id(),
        TEMP.fetch_add(1, Ordering::Relaxed)
    );
    let relative_path = PathBuf::from(&relative);
    let _ = fs::remove_dir_all(&relative_path);
    let events = Arc::new(Events::default());

    let Envelope::Err(error) = service.call(
        Request::Export(ExportParams {
            kind: ExportKind::CamillaDsp,
            folder: relative.clone(),
            mdat_scope: None,
            design_name: None,
            camilla_devices: None,
            extra_rates: Vec::new(),
        }),
        events.clone(),
    ) else {
        panic!("a relative export folder must fail before a job starts")
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(
        error.params.get("reason").map(String::as_str),
        Some("relative_folder")
    );
    assert_eq!(
        error.params.get("field").map(String::as_str),
        Some("folder")
    );
    assert!(lock(&events.values).is_empty());
    assert!(!relative_path.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn mdat_scope_is_refused_for_other_kinds() {
    let root = temp_root("mdat-scope-invalid");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let service = deterministic_service();
    call_ok(
        &service,
        Request::ProjectNew(ProjectNewParams {
            path: path.to_string_lossy().into_owned(),
            preset: "2.0".into(),
            sub_count: 0,
            sample: false,
            tutorial: false,
        }),
        Arc::new(NoEvents),
    );
    for kind in [
        ExportKind::CamillaDsp,
        ExportKind::StagedMdat,
        ExportKind::FilterText,
        ExportKind::EqualizerApo,
        ExportKind::Convolution,
    ] {
        let Envelope::Err(error) = service.call(
            Request::Export(ExportParams {
                kind,
                folder: root
                    .join(format!("{kind:?}"))
                    .to_string_lossy()
                    .into_owned(),
                mdat_scope: Some(MdatScope::All),
                design_name: None,
                camilla_devices: None,
                extra_rates: Vec::new(),
            }),
            Arc::new(NoEvents),
        ) else {
            panic!("{kind:?} must refuse mdat_scope");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(
            error.params.get("reason").map(String::as_str),
            Some("mdat_scope")
        );
    }
    let Envelope::Err(error) = service.call(
        Request::Export(ExportParams {
            kind: ExportKind::BeforeAfterMdat,
            folder: root.join("empty").to_string_lossy().into_owned(),
            mdat_scope: Some(MdatScope::Measurements),
            design_name: None,
            camilla_devices: None,
            extra_rates: Vec::new(),
        }),
        Arc::new(NoEvents),
    ) else {
        panic!("an empty project must refuse a measurement-only export");
    };
    assert_eq!(error.code, ErrorCode::EngineInput);
    assert_eq!(
        error.params.get("reason").map(String::as_str),
        Some("no_measurements")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn eqapo_export_uses_windows_lfe_and_the_edited_system_output() {
    let root = temp_root("eqapo-device-channels");
    fs::create_dir_all(&root).unwrap();
    let (path, settings) = write_case(&root, "room");
    let mut store = MeasurementStore::open(&path).unwrap();
    store
        .project_mut()
        .config
        .speakers
        .retain(|speaker| speaker.role != "C");
    store.save().unwrap();

    let service = deterministic_service();
    open(&service, &path);
    for (index, out) in [(3, 6), (2, 5), (3, 4)] {
        let Response::ConfigSetSpeaker(_) = call_ok(
            &service,
            Request::ConfigSetSpeaker(secs_types::ipc::ConfigSetSpeakerParams {
                index,
                role: None,
                size: None,
                band_index: Some(0),
                out: Some(out),
                pol: None,
            }),
            Arc::new(NoEvents),
        ) else {
            panic!("speaker output edit must succeed")
        };
    }
    let calibration_events = Arc::new(Events::default());
    let job = start_calibration(&service, calibration_events.clone(), settings);
    assert!(matches!(
        finished_result(calibration_events.wait(job, Duration::from_secs(120))),
        JobResult::Calibration
    ));

    let folder = root.join("eqapo");
    export_and_wait(
        &service,
        ExportKind::EqualizerApo,
        &folder,
        Arc::new(Events::default()),
    );
    let config = fs::read_to_string(folder.join("config.txt")).unwrap();
    assert!(config.contains("Eval: outSW1 = 5"));
    assert!(config.contains("Eval: inLFE = 4"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn oracle_project_calibrates_recommends_xo_and_exports() {
    let root = temp_root("oracle-flow");
    fs::create_dir_all(&root).unwrap();
    let (path, settings) = write_case(&root, "dolby");
    let service = deterministic_service();
    open(&service, &path);

    let calibration_events = Arc::new(Events::default());
    let calibration_job = start_calibration(&service, calibration_events.clone(), settings.clone());
    let JobResult::Calibration =
        finished_result(calibration_events.wait(calibration_job, Duration::from_secs(120)))
    else {
        panic!("calibration completion must be returned");
    };
    let results = read_results(&service);
    assert!(!results.calibration.as_ref().unwrap().stale);
    assert!(
        results
            .calibration
            .as_ref()
            .unwrap()
            .notices
            .iter()
            .all(|notice| notice.code != "measurement_resampled")
    );
    assert_eq!(results.calibration.as_ref().unwrap().main_roles.len(), 11);
    let direct = secs_engine_testkit::production_case("dolby", 1);
    assert_eq!(cached_chain(&path), *direct.design.signal_chain());
    let blocked_folder = root.join("blocked-filter-text-subs");
    let Envelope::Err(error) = service.call(
        Request::Export(ExportParams {
            kind: ExportKind::FilterText,
            folder: blocked_folder.to_string_lossy().into_owned(),
            mdat_scope: None,
            design_name: None,
            camilla_devices: None,
            extra_rates: Vec::new(),
        }),
        Arc::new(NoEvents),
    ) else {
        panic!("filter text with subs must fail synchronously");
    };
    assert_eq!(error.code, ErrorCode::ExportScope);
    assert_eq!(error.params.get("reason").map(String::as_str), Some("subs"));
    assert!(!blocked_folder.exists());

    let xo_events = Arc::new(Events::default());
    let Response::RecommendXo(xo_started) =
        call_ok(&service, Request::RecommendXo(None), xo_events.clone())
    else {
        panic!("XO recommendation must start");
    };
    let JobResult::Xo(recommendation) =
        finished_result(xo_events.wait(xo_started.job, Duration::from_secs(120)))
    else {
        panic!("XO result must be returned");
    };
    let view = secs_engine::ProjectView {
        groups: &direct.config.groups,
        project_xo: &settings.xo,
        target: &direct.config.target,
        inverted: &[],
    };
    let ctx = secs_compute::Context::new(
        1,
        secs_compute::MemoryBudget::new(u64::MAX),
        Arc::new(secs_compute::NoProgress),
        secs_compute::CancelToken::new(),
    );
    let direct_xo = secs_engine::xo::recommend_xo(
        &view,
        &direct.measurements,
        &settings,
        &secs_engine::Tuning::default(),
        &secs_engine::xo::XO_CANDIDATES,
        &ctx,
    )
    .unwrap();
    assert_eq!(recommendation.best, direct_xo.best);
    assert_eq!(recommendation.candidates, direct_xo.candidates);
    // The comparison behind the choice reaches the screen row for row.
    assert_eq!(recommendation.table.len(), direct_xo.table.len());
    for (sent, (group, rows)) in recommendation.table.iter().zip(&direct_xo.table) {
        assert_eq!(&sent.group, group);
        assert_eq!(sent.rows.len(), rows.len());
        for (sent, row) in sent.rows.iter().zip(rows) {
            assert_eq!(
                (sent.hz, sent.flat_pct, sent.gd_ms, sent.late_db, sent.score),
                (
                    row.fc,
                    row.scores.flat,
                    row.scores.gd,
                    row.scores.late,
                    row.score
                )
            );
        }
    }
    let Response::CalibrationSettingsGet(applied) = call_ok(
        &service,
        Request::CalibrationSettingsGet,
        Arc::new(NoEvents),
    ) else {
        panic!()
    };
    assert_eq!(applied.xo_rec, recommendation.best);
    for (group, hz) in &recommendation.best {
        assert_eq!(
            applied.xo.iter().find(|(name, _)| name == group),
            Some(&(group.clone(), *hz))
        );
    }
    assert_eq!(
        read_results(&service).calibration.unwrap().stale_reason,
        Some("settings".into())
    );

    for kind in [
        ExportKind::CamillaDsp,
        ExportKind::StagedMdat,
        ExportKind::BeforeAfterMdat,
        ExportKind::EqualizerApo,
    ] {
        let folder = root.join(format!("export-{kind:?}"));
        let events = Arc::new(Events::default());
        let Response::Export(started) = call_ok(
            &service,
            Request::Export(ExportParams {
                kind,
                folder: folder.to_string_lossy().into_owned(),
                mdat_scope: None,
                design_name: None,
                camilla_devices: None,
                extra_rates: Vec::new(),
            }),
            events.clone(),
        ) else {
            panic!("export must start");
        };
        let JobResult::Export(export) =
            finished_result(events.wait(started.job, Duration::from_secs(120)))
        else {
            panic!("export result must be returned");
        };
        assert!(!export.files.is_empty());
        assert!(export.files.iter().all(|file| Path::new(file).exists()));
        match kind {
            ExportKind::CamillaDsp => {
                let snapshot = snapshot_relative_files(&folder, &export.files);
                let labels = secs_camilla::RunLabels {
                    mode: export_mode(&settings),
                    note: secs_camilla::note::camilla_note_with_evidence(
                        settings.mode,
                        direct.design.latency_ms(),
                        direct.design.rc_hi,
                        &[],
                        None,
                        &direct.design.notes,
                    ),
                    latency_ms: direct.design.latency_ms(),
                };
                let project_name = {
                    let store = secs_project::MeasurementStore::open(&path).unwrap();
                    (!store.project().name.trim().is_empty())
                        .then(|| store.project().name.trim().to_owned())
                };
                let design_id = secs_graph::design::design_id(
                    direct.design.signal_chain(),
                    None,
                    secs_graph::LfeChoice::DOLBY,
                )
                .unwrap();
                let options = secs_camilla::Options {
                    design: Some(secs_camilla::DesignLabels {
                        project_name,
                        design_name: secs_types::calibration::mode_label(
                            settings.mode,
                            Some(settings.ultra_ms),
                        ),
                        design_id,
                        bypass: false,
                    }),
                    headroom: true,
                    labels: true,
                    bypass: true,
                    note: labels.note,
                    latency_ms: Some(labels.latency_ms),
                    mode: labels.mode,
                    ..secs_camilla::Options::default()
                };
                let graph = secs_graph::ExportGraph::build(
                    direct.design.signal_chain(),
                    None,
                    secs_graph::LfeChoice::DOLBY,
                )
                .unwrap();
                let name = format!("secs_{}", options.mode);
                let prepared = secs_camilla::prepare_config(
                    &graph,
                    &folder,
                    &folder.join("configs"),
                    &name,
                    &format!("{name}_"),
                    &options,
                    &secs_compute::Context::serial(),
                    &|_| {},
                )
                .unwrap();
                let direct_files = secs_graph::files::install_bundle(
                    &folder,
                    prepared.into_bundle(),
                    &secs_compute::Context::serial(),
                    &|_, _| Ok(()),
                )
                .unwrap()
                .files;
                assert_eq!(export.files.len(), direct_files.len() + 1);
                compare_snapshot(&folder, &snapshot, &direct_files);
            }
            ExportKind::StagedMdat | ExportKind::BeforeAfterMdat => {
                let bytes = fs::read(&export.files[0]).unwrap();
                let run = secs_export::ExportRun {
                    design: &direct.design,
                    settings: &settings,
                };
                let items = match kind {
                    ExportKind::StagedMdat => {
                        secs_export::stage_items(&run, Some(&settings.label())).unwrap()
                    }
                    ExportKind::BeforeAfterMdat => {
                        secs_export::before_after_items(&run, None).unwrap()
                    }
                    _ => unreachable!(),
                };
                let mut uuid = || Ok(0x1234_5678_9abc_def0);
                let expected = secs_export::mdat_items_to_bytes(
                    &items,
                    None,
                    FIXED_MS,
                    &mut uuid,
                    &secs_compute::Context::serial(),
                )
                .unwrap();
                assert_eq!(&bytes, &expected);

                #[cfg(target_os = "windows")]
                {
                    let (expected_len, expected_sha256) = match kind {
                        ExportKind::StagedMdat => (
                            40_210_131,
                            "6842b2f827b2a75cffc7c3ff3b50f160780aa753e6b4e468940808bd84061fb0",
                        ),
                        ExportKind::BeforeAfterMdat => (
                            13_626_567,
                            "59fcafd406a5a467c550a7fb4d8b16647061540a73083b9de248c28c56bacbe8",
                        ),
                        _ => unreachable!(),
                    };
                    assert_eq!(bytes.len(), expected_len);
                    assert_eq!(
                        Sha256::digest(&bytes)
                            .iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<String>(),
                        expected_sha256
                    );
                }
            }
            ExportKind::EqualizerApo => {
                let snapshot = snapshot_relative_files(&folder, &export.files);
                let direct_folder = folder.clone();
                let export_run = secs_export::ExportRun {
                    design: &direct.design,
                    settings: &settings,
                };
                let rc_pieces = secs_export::rc_pieces(&export_run);
                let label = settings.label();
                let filter_run = secs_filters::FilterRun {
                    mode: &export_mode(&settings),
                    note: &secs_camilla::note::eqapo_note(
                        &export_mode(&settings),
                        direct.design.latency_ms(),
                        direct.design.rc_hi,
                        &[],
                        None,
                    ),
                    label: &label,
                    latency_ms: direct.design.latency_ms(),
                    rc_pieces: &rc_pieces,
                    stamp: "2024-01-02 03:04",
                };
                let outputs = direct
                    .config
                    .mains
                    .iter()
                    .chain(&direct.config.subs)
                    .enumerate()
                    .map(|(index, role)| (role.clone(), index + 1))
                    .collect::<Vec<_>>();
                let graph = secs_graph::ExportGraph::build(
                    direct.design.signal_chain(),
                    None,
                    secs_graph::LfeChoice::DOLBY,
                )
                .unwrap();
                let prepared = secs_filters::prepare_eqapo(
                    &graph,
                    &filter_run,
                    &secs_filters::Options::default(),
                    Some(&outputs),
                    &secs_compute::Context::serial(),
                )
                .unwrap();
                let direct_files = secs_graph::files::install_bundle(
                    &direct_folder,
                    prepared,
                    &secs_compute::Context::serial(),
                    &|_, _| Ok(()),
                )
                .unwrap()
                .files;
                let mut direct_snapshot: Vec<_> = direct_files
                    .iter()
                    .map(|file| {
                        (
                            file.strip_prefix(&direct_folder).unwrap().to_owned(),
                            fs::read(file).unwrap(),
                        )
                    })
                    .collect();
                direct_snapshot.sort_by(|left, right| left.0.cmp(&right.0));
                let snapshot: Vec<_> = snapshot
                    .into_iter()
                    .filter(|(path, _)| path != Path::new("secs-design.json"))
                    .collect();
                assert_eq!(snapshot, direct_snapshot);
            }
            ExportKind::FilterText | ExportKind::Convolution => unreachable!(),
        }
    }
    let status = service.status();
    let last = status.last_export.expect("successful export is remembered");
    assert_eq!(last.kind, ExportKind::EqualizerApo);
    assert_eq!(
        last.folder,
        root.join("export-EqualizerApo").to_string_lossy()
    );
    assert!(!last.mimo);
    assert_eq!(last.mode, "mixed");
    assert_eq!(last.time, "2024-01-02T03:04:05Z");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn measurement_mdat_reads_outside_session_lock_and_cancels_during_read() {
    let root = temp_root("measurement-export-read");
    fs::create_dir_all(&root).unwrap();
    let (source, _) = write_case(&root, "dolby");
    let service = service();
    open(&service, &source);
    let folder = root.join("measurement-export");
    let events = Arc::new(PausedProgress::default());
    let Response::Export(started) = call_ok(
        &service,
        Request::Export(ExportParams {
            kind: ExportKind::BeforeAfterMdat,
            folder: folder.to_string_lossy().into_owned(),
            mdat_scope: Some(MdatScope::Measurements),
            design_name: None,
            camilla_devices: None,
            extra_rates: Vec::new(),
        }),
        events.clone(),
    ) else {
        panic!()
    };
    events.wait_until_paused();
    let Response::ProjectInfo(info) = call_ok(&service, Request::ProjectInfo, Arc::new(NoEvents))
    else {
        panic!()
    };
    assert_eq!(info.path, source.to_string_lossy());
    call_ok(
        &service,
        Request::JobCancel(JobCancelParams { job: started.job }),
        Arc::new(NoEvents),
    );
    events.release();
    let finished = events.events.wait(started.job, Duration::from_secs(120));
    assert!(matches!(
        finished,
        JobEvent::Finished {
            status: JobStatus::Cancelled,
            ..
        }
    ));
    assert!(!folder.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn measurement_mdat_rejects_all_originals_that_exceed_one_budget_td130() {
    let root = temp_root("measurement-export-budget");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("large.secs");
    let mut store = MeasurementStore::new(&path, Project::from_preset("2.0").unwrap());
    for (role, position) in [("L", 1), ("R", 2)] {
        store
            .record(
                MeasurementResult {
                    role: role.into(),
                    pos: position,
                    ir: vec![0.0; 786_432],
                    sample_rate: 48_000,
                    t0_s: 0.0,
                    spl_db: None,
                    spl_offset_db: None,
                    snr_db: None,
                    uuid: None,
                    source: Some("test".into()),
                    source_info: None,
                },
                None,
            )
            .unwrap();
    }
    store.save().unwrap();

    let service = Service::new(Deps {
        memory: Arc::new(secs_compute::FixedMemory(64 * 1024 * 1024)),
        ..Deps::default()
    });
    open(&service, &path);
    let events = Arc::new(Events::default());
    let Response::Export(started) = call_ok(
        &service,
        Request::Export(ExportParams {
            kind: ExportKind::BeforeAfterMdat,
            folder: root.join("export").to_string_lossy().into_owned(),
            mdat_scope: Some(MdatScope::Measurements),
            design_name: None,
            camilla_devices: None,
            extra_rates: Vec::new(),
        }),
        events.clone(),
    ) else {
        panic!()
    };
    let first = events.try_wait(started.job, Duration::from_secs(1));
    if first.is_none() {
        call_ok(
            &service,
            Request::JobCancel(JobCancelParams { job: started.job }),
            Arc::new(NoEvents),
        );
        let _ = events.wait(started.job, Duration::from_secs(10));
    }
    let Some(JobEvent::Finished {
        status: JobStatus::Failed,
        error: Some(error),
        ..
    }) = first
    else {
        panic!("the export must be refused: {first:?}")
    };
    assert_eq!(error.params["reason"], "memory_budget");
    // The screen says how much was needed and how much there was (TD-375).
    let bytes = |name: &str| error.params[name].parse::<u64>().unwrap();
    assert_eq!(bytes("total"), 64 * 1024 * 1024);
    assert!(bytes("requested") > bytes("total"));
    fs::remove_dir_all(root).unwrap();
}

/// The scan's reading of a file serves the import that follows, and goes with
/// that import or with the project it was scanned for. The file is made
/// unreadable behind an unchanged size and time, so an import succeeds only
/// with what the scan kept.
#[test]
fn a_scanned_file_serves_one_import_and_is_not_kept_after_it_td310() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for (name, original) in [
        (
            "room.mdat",
            manifest.join("../../oracle/goldens/mdat/build_3_real_48000_bytes.bin"),
        ),
        (
            "room.liveproject",
            manifest.join("../secs-dirac/tests/data/minimal.liveproject"),
        ),
    ] {
        let root = temp_root("scan-kept");
        fs::create_dir_all(&root).unwrap();
        let bytes = fs::read(original).unwrap();
        let file = root.join(name);
        let write = |bytes: &[u8]| {
            fs::write(&file, bytes).unwrap();
            fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
                .unwrap();
        };
        let project = root.join("project.secs");
        let service = service();
        new_project(&service, &project);
        let scan_then_spoil = || {
            write(&bytes);
            let rows = scan_file(&service, &file);
            write(&vec![0; bytes.len()]);
            rows
        };
        let refused = |event: JobEvent| {
            matches!(event, JobEvent::Finished { status: JobStatus::Failed, error: Some(error), .. }
                if error.code == ErrorCode::MeasurementInput)
        };

        let rows = scan_then_spoil();
        finished_result(import_rows(&service, &file, rows.clone()));
        assert!(
            refused(import_rows(&service, &file, rows)),
            "{name}: the import left the file in memory"
        );

        let rows = scan_then_spoil();
        new_project(&service, &root.join("other.secs"));
        assert!(
            refused(import_rows(&service, &file, rows)),
            "{name}: a new project left the file in memory"
        );

        let rows = scan_then_spoil();
        open(&service, &project);
        assert!(
            refused(import_rows(&service, &file, rows)),
            "{name}: another project left the file in memory"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn mdat_import_reads_the_file_once_before_taking_the_session_lock() {
    let root = temp_root("import-once");
    fs::create_dir_all(&root).unwrap();
    let service = Arc::new(service());
    call_ok(
        &service,
        Request::ProjectNew(ProjectNewParams {
            path: root.join("room.secs").to_string_lossy().into_owned(),
            preset: "7.1.4".into(),
            sub_count: 1,
            sample: false,
            tutorial: false,
        }),
        Arc::new(NoEvents),
    );
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../oracle/goldens/mdat/build_3_real_48000_bytes.bin");
    let Response::MdatScan(scan) = call_ok(
        &service,
        Request::MdatScan(secs_types::ipc::MdatScanParams {
            path: golden.to_string_lossy().into_owned(),
        }),
        Arc::new(NoEvents),
    ) else {
        panic!()
    };
    let fifo = Fifo::create(&root.join("room.mdat"), fs::read(&golden).unwrap());
    let events = Arc::new(Events::default());
    let Response::MdatImport(started) = call_ok(
        &service,
        Request::MdatImport(secs_types::ipc::MdatImportParams {
            path: fifo.path.to_string_lossy().into_owned(),
            assignments: scan.suggestions,
            position: 1,
        }),
        events.clone(),
    ) else {
        panic!()
    };
    assert!(
        matches!(
            call_within(&service, Request::ProjectInfo, Duration::from_secs(5)),
            Some(Envelope::Ok(_))
        ),
        "project_info waited for the mdat parse"
    );
    let writer = fifo.release();
    let Some(finished) = events.try_wait(started.job, Duration::from_secs(30)) else {
        fifo.release();
        panic!("mdat import read the file a second time");
    };
    finished_result(finished);
    writer.join().unwrap();
    let Response::ProjectInfo(info) = call_ok(&service, Request::ProjectInfo, Arc::new(NoEvents))
    else {
        panic!()
    };
    assert_eq!(info.positions, [1]);
    fs::remove_dir_all(root).unwrap();
}

/// A save that arrives while another one starts the side mdat job answers with
/// that job, and the job list has it (audit #266 TD-324).
#[test]
fn a_save_during_the_start_of_a_side_mdat_job_names_that_job_td324() {
    #[derive(Debug)]
    struct SaveOnStart {
        service: Arc<Service>,
        joined: Mutex<Option<(JobId, bool)>>,
    }
    fn save(service: &Service, events: Arc<dyn EventSink>) -> JobId {
        let save = Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None });
        call_ok(service, save, events)
            .finite_job()
            .expect("a save names its side mdat job")
    }
    impl EventSink for SaveOnStart {
        fn send(&self, event: JobEvent) {
            if let JobEvent::Started { .. } = event {
                let job = save(&self.service, Arc::new(NoEvents));
                let Response::Jobs(jobs) =
                    call_ok(&self.service, Request::Jobs, Arc::new(NoEvents))
                else {
                    panic!("jobs request must return snapshots")
                };
                let listed = jobs.iter().any(|snapshot| snapshot.job == job);
                *lock(&self.joined) = Some((job, listed));
            }
        }
    }

    let root = temp_root("side-mdat-join");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let service = Arc::new(deterministic_service());
    open(&service, &path);
    let events = Arc::new(SaveOnStart {
        service: service.clone(),
        joined: Mutex::default(),
    });
    let job = save(&service, events.clone());
    assert_eq!(*lock(&events.joined), Some((job, true)));
    assert!(service.shutdown(Duration::from_secs(30)));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_save_after_a_cancel_gets_a_side_mdat_job_of_its_own() {
    let root = temp_root("save-after-cancel");
    fs::create_dir_all(&root).unwrap();
    let (path, _) = write_case(&root, "room");
    let service = service();
    open(&service, &path);
    let events = Arc::new(Events::holding_progress());
    let save = |sink| {
        call_ok(
            &service,
            Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None }),
            sink,
        )
        .finite_job()
        .unwrap()
    };
    let job = save(events.clone());
    events.wait_until(Duration::from_secs(10), |list| {
        list.iter().any(|e| matches!(e, JobEvent::Progress { .. }))
    });
    call_ok(
        &service,
        Request::JobCancel(JobCancelParams { job }),
        Arc::new(NoEvents),
    );
    let next = Arc::new(Events::default());
    let number = save(next.clone());
    events.release_progress();
    assert_eq!(
        events.wait_finished(job, Duration::from_secs(30)),
        JobStatus::Cancelled
    );
    assert_ne!(job, number);
    side_mdat_written(&next);
    assert!(path.with_extension("mdat").exists());
    fs::remove_dir_all(root).unwrap();
}

/// Records R_P1 again after the job has begun to read the measurements.
fn replace_while_reading(side: bool) {
    let root = temp_root("replace-during-read");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("room.secs");
    let service = service();
    new_project(&service, &path);
    let source = root.join("input.mdat");
    fs::write(&source, mdat_of(&[("L_P1", ""), ("R_P1", "")])).unwrap();
    import_mdat(&service, &source, 2);
    let events = Arc::new(Events::holding_progress());
    let request = if side {
        Request::ProjectSave(secs_types::ipc::ProjectSaveParams { path: None })
    } else {
        Request::Export(ExportParams {
            kind: ExportKind::BeforeAfterMdat,
            folder: root.join("export").to_string_lossy().into_owned(),
            mdat_scope: Some(MdatScope::Measurements),
            design_name: None,
            camilla_devices: None,
            extra_rates: vec![],
        })
    };
    let job = call_ok(&service, request, events.clone())
        .finite_job()
        .unwrap();
    events.wait_until(Duration::from_secs(10), |list| {
        list.iter().any(|e| matches!(e, JobEvent::Progress { .. }))
    });
    let replacement = root.join("other.mdat");
    let item = secs_mdat::MeasurementInput {
        title: "R_P1".into(),
        notes: String::new(),
        sample_rate_hz: 48000,
        samples: vec![0.125, 0.5, 0.25],
        start_time_s: -0.125,
        spl_offset_db: None,
        source_info: None,
        computed: false,
    };
    fs::write(
        &replacement,
        secs_mdat::build(
            &[item],
            secs_mdat::TEMPLATE,
            None,
            FIXED_MS,
            &mut || 2,
            &secs_compute::Context::serial(),
        )
        .unwrap(),
    )
    .unwrap();
    import_mdat(&service, &replacement, 1);
    events.release_progress();
    let done = events.wait(job, Duration::from_secs(30));
    if side {
        finished_result(done);
        let right = |file: &Path| {
            let file = secs_mdat::load(&fs::read(file).unwrap(), &Default::default()).unwrap();
            let right = file.measurements.into_iter().find(|m| m.name == "R_P1");
            right.unwrap().impulse_response.unwrap()
        };
        let (written, expected) = (right(&path.with_extension("mdat")), right(&replacement));
        assert_eq!(written.start_time_s, expected.start_time_s);
        assert_eq!(written.samples, expected.samples);
    } else {
        assert!(
            matches!(&done, JobEvent::Finished { error: Some(error), .. } if error.code == ErrorCode::StaleInputs),
            "{done:?}"
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_measurement_recorded_while_the_side_mdat_is_read_is_not_mixed_with_the_old_one() {
    replace_while_reading(true);
}
#[test]
fn an_export_of_measurements_ends_stale_when_one_is_recorded_again() {
    replace_while_reading(false);
}

#[cfg(unix)]
#[test]
fn a_save_while_a_replaced_project_is_removed_is_the_side_mdat_that_stays() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_root("save-during-cleanup");
    let target = root.join("taken.secs");
    let locked = target.with_extension("irs").join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::write(&target, b"old").unwrap();
    fs::write(locked.join("old"), b"prior").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    let (send, recv) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let service = Service::new(Deps {
        log: Arc::new(move |_, scope, _| {
            if scope == "save" {
                send.send(()).unwrap();
                lock(&wait).recv_timeout(Duration::from_secs(30)).unwrap();
            }
        }),
        ..Deps::default()
    });
    let source = root.join("source.mdat");
    fs::write(
        &source,
        mdat_of(&[("L_P1", ""), ("R_P1", ""), ("L_P2", ""), ("R_P2", "")]),
    )
    .unwrap();
    new_project(&service, &root.join("room.secs"));
    import_mdat(&service, &source, 4);
    std::thread::scope(|scope| {
        scope.spawn(|| save_to(&service, Some(&target), Arc::new(NoEvents)));
        if recv.recv_timeout(Duration::from_secs(10)).is_err() {
            return;
        }
        call_ok(
            &service,
            Request::PositionClear(secs_types::ipc::PositionClearParams { position: 2 }),
            Arc::new(NoEvents),
        );
        save_to(&service, None, Arc::new(NoEvents));
        assert!(service.shutdown(Duration::from_secs(20)));
        resume.send(()).unwrap();
    });
    assert!(service.shutdown(Duration::from_secs(20)));
    let mut blocked = false;
    for entry in fs::read_dir(&root).unwrap() {
        let folder = entry.unwrap().path().join("locked");
        if folder.is_dir() {
            blocked = true;
            fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    let titles = mdat_titles(&target.with_extension("mdat"));
    fs::remove_dir_all(root).unwrap();
    // A privileged test process can remove the folder despite its mode.
    if blocked {
        assert_eq!(titles, ["L_P1", "R_P1"]);
    }
}

/// A calibrated Zero-mode project whose cached chain the test sets by hand.
struct ZeroRoom {
    root: PathBuf,
    path: PathBuf,
    saved: serde_json::Value,
    chain: secs_types::chain::SignalChain,
}

impl ZeroRoom {
    fn new(name: &str) -> Self {
        let root = temp_root(name);
        fs::create_dir_all(&root).unwrap();
        let (path, mut settings) = write_case(&root, "room");
        // The filter-value text takes no subs.
        remove_subs(&path);
        settings.mode = secs_types::calibration::Mode::Zero;
        let service = deterministic_service();
        open(&service, &path);
        let events = Arc::new(Events::default());
        let job = start_calibration(&service, events.clone(), settings);
        finished_result(events.wait(job, Duration::from_secs(120)));
        let saved = serde_json::from_slice(&fs::read(Self::cache(&path)).unwrap()).unwrap();
        let mut chain = cached_chain(&path);
        for main in &mut chain.mains {
            main.input_peq.clear();
            main.top_peq.clear();
        }
        Self {
            root,
            path,
            saved,
            chain,
        }
    }

    fn cache(path: &Path) -> PathBuf {
        path.with_extension("irs").join("secs_run_cache.json")
    }

    /// Exports with `peq` as the first main's only band.
    fn export(&mut self, kind: ExportKind, peq: (f64, f64, f64), rate: u32) -> JobEvent {
        self.chain.mains[0].input_peq = vec![peq];
        self.saved["results"]["calibration_chain"] = serde_json::to_value(&self.chain).unwrap();
        fs::write(
            Self::cache(&self.path),
            serde_json::to_vec(&self.saved).unwrap(),
        )
        .unwrap();
        let service = deterministic_service();
        open(&service, &self.path);
        let set = |preset, fields| {
            let Response::DspSet(dsp) = call_ok(
                &service,
                Request::DspSet(DspSetParams { preset, fields }),
                Arc::new(NoEvents),
            ) else {
                panic!("dsp.set must answer");
            };
            dsp.fields
        };
        let mut fields = set(Some("camilla".into()), None);
        fields.output_rate = OutputRateChoice::Fixed(rate);
        set(None, Some(fields));
        let events = Arc::new(Events::default());
        let Response::Export(started) = call_ok(
            &service,
            Request::Export(ExportParams {
                kind,
                folder: self
                    .root
                    .join(format!("{kind:?}-{rate}-{}", peq.0))
                    .to_string_lossy()
                    .into_owned(),
                mdat_scope: None,
                design_name: None,
                camilla_devices: None,
                extra_rates: Vec::new(),
            }),
            events.clone(),
        ) else {
            panic!("export must start");
        };
        events.wait(started.job, Duration::from_secs(180))
    }
}

#[test]
fn zero_mode_warns_for_a_changed_treble_response_only() {
    let mut room = ZeroRoom::new("zero-rate-notice");
    for (rate, hz, warn) in [
        (96000, 12000., true),
        (48000, 12000., false),
        (96000, 450., false),
    ] {
        let JobResult::Export(result) =
            finished_result(room.export(ExportKind::CamillaDsp, (hz, 0.7, -6.), rate))
        else {
            panic!("an export result");
        };
        let notice = result.notes.iter().find(|n| n.code == "output_rate_peq");
        assert_eq!(notice.is_some(), warn, "{hz} Hz at {rate} Hz");
        if let Some(note) = notice {
            assert_eq!(note.params["role"], room.chain.mains[0].role);
            assert_eq!(note.params["rate"], "96000");
            assert!((note.params["db"].parse::<f64>().unwrap() - 2.33).abs() < 0.05);
            assert!(note.params["hz"].parse::<f64>().unwrap() > 12000.);
        }
    }
    fs::remove_dir_all(room.root).unwrap();
}

#[test]
fn every_filter_export_refuses_a_band_above_the_output_nyquist() {
    let mut room = ZeroRoom::new("zero-above-nyquist");
    for kind in [
        ExportKind::CamillaDsp,
        ExportKind::FilterText,
        ExportKind::EqualizerApo,
        ExportKind::Convolution,
    ] {
        let peq = (22300.8479, 3.1611, -16.98);
        let JobEvent::Finished {
            error: Some(error), ..
        } = room.export(kind, peq, 44100)
        else {
            panic!("{kind:?} wrote a filter above 22,050 Hz");
        };
        assert_eq!(error.code, ErrorCode::ExportFailed, "{kind:?}");
        assert_eq!(error.params["reason"], "above_nyquist", "{kind:?}");
        assert_eq!(error.params["hz"], "22300.85", "{kind:?}");
        assert_eq!(error.params["rate"], "44100", "{kind:?}");
        assert!(
            !room.root.join(format!("{kind:?}-44100-{}", peq.0)).exists(),
            "{kind:?} left files"
        );
        finished_result(room.export(kind, peq, 48000));
    }
    fs::remove_dir_all(room.root).unwrap();
}
