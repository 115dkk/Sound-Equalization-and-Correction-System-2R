#![forbid(unsafe_code)]
use secs_mdat::{Boxed, SourceDate};
use secs_project::{
    MeasurementResult, MeasurementStore, Project, PyJson, save_source, source_path,
};
use secs_service::EventSink;
use secs_service::mdat_import::*;
use secs_service::measurement_file;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{collections::BTreeSet, path::PathBuf};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "secs-service-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[derive(Debug)]
struct SaveEvents(std::sync::mpsc::Sender<secs_types::ipc::JobEvent>);

impl EventSink for SaveEvents {
    fn send(&self, event: secs_types::ipc::JobEvent) {
        let _ = self.0.send(event);
    }
}

fn save_and_wait(service: &secs_service::Service) {
    let (send, receive) = std::sync::mpsc::channel();
    assert!(matches!(
        service.call(
            secs_types::ipc::Request::ProjectSave(Default::default()),
            std::sync::Arc::new(SaveEvents(send)),
        ),
        secs_types::ipc::Envelope::Ok(_)
    ));
    loop {
        let event = receive
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("side mdat job did not finish");
        if let secs_types::ipc::JobEvent::Finished { status, error, .. } = event {
            assert_eq!(status, secs_types::ipc::JobStatus::Succeeded, "{error:?}");
            break;
        }
    }
}
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().into())
        .collect()
}
fn optional(v: &Value) -> Vec<Option<String>> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}
/// Project text without the values of its `uuid` objects: an imported row is
/// identified by its content here and by its row number upstream (D37).
fn without_uuids(text: &str) -> String {
    let mut inside = false;
    text.lines()
        .map(|line| {
            let value = inside && line.contains("\": ");
            inside = line.trim() == "\"uuid\": {" || inside && value;
            if value {
                line.split("\": ").next().unwrap().to_owned() + "\":\n"
            } else {
                line.to_owned() + "\n"
            }
        })
        .collect()
}
/// Upstream drops the SPL offset a file gives its measurements. The
/// comparisons with it are about everything else.
fn forget_spl_offsets(store: &mut MeasurementStore) {
    let PyJson::Array(entries) = &mut store.project_mut().measurements else {
        return;
    };
    for entry in entries {
        if let PyJson::Object(fields) = entry {
            fields.retain(|(name, _)| name != "spl_offset");
        }
    }
    store.save().unwrap();
}
/// The sentence upstream's dialog shows for what `problem_notices` reports.
fn problem_sentence(assignment: &[Option<String>], positions: &[i64]) -> String {
    let notices = problem_notices(assignment, positions);
    let Some(notice) = notices.first() else {
        return String::new();
    };
    if notice.code == "mdat_nothing_selected" {
        return "불러올 측정이 없습니다. 하나 이상 역할을 고르세요.".into();
    }
    assert_eq!(notice.code, "mdat_duplicate_roles");
    let doubles: Vec<(i64, String)> = serde_json::from_str(&notice.params["roles"]).unwrap();
    // Upstream adds the position only when the file fills several.
    let used = assignment.iter().zip(positions);
    let used = used.filter(|(role, _)| role.is_some());
    let several = used.map(|(_, pos)| pos).collect::<BTreeSet<_>>().len() > 1;
    let names = doubles.iter().map(|(pos, role)| {
        let role = secs_types::role::role_code(role);
        if several {
            format!("{role} P{pos}")
        } else {
            role.into()
        }
    });
    let names = names.collect::<Vec<String>>().join(", ");
    format!("같은 역할이 두 번 배정됐습니다: {names}")
}
#[test]
fn service_mdat_every_oracle_value_and_imported_secs_bytes() {
    let dir = root().join("oracle/goldens/service_mdat");
    let mut count = 0;
    for file in std::fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let v: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let (input, out) = (&v["inputs"], &v["outputs"]);
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name.starts_with("titles") {
            let titles = strings(&input["titles"]);
            let roles = strings(&input["roles"]);
            let flags = input["flags"]
                .as_array()
                .unwrap()
                .iter()
                .map(Value::as_bool)
                .collect::<Vec<_>>();
            assert_eq!(
                json!(titles.iter().map(|t| split_position(t)).collect::<Vec<_>>()),
                out["split"],
                "{name}"
            );
            assert_eq!(
                json!(
                    titles
                        .iter()
                        .map(|t| match_role(t, &roles, &BTreeSet::new()))
                        .collect::<Vec<_>>()
                ),
                out["match"],
                "{name}"
            );
            assert_eq!(
                json!(
                    titles
                        .iter()
                        .map(|t| split_position(t).0 != t.trim())
                        .collect::<Vec<_>>()
                ),
                out["position_tagged"]
            );
            let used = roles.iter().take(1).cloned().collect();
            assert_eq!(
                json!(
                    titles
                        .iter()
                        .map(|t| match_role(t, &roles, &used))
                        .collect::<Vec<_>>()
                ),
                out["match_used"],
                "{name}"
            );
            assert_eq!(
                json!(suggest_assignment(&titles, &roles)),
                out["suggest"],
                "{name}"
            );
            assert_eq!(
                json!(auto_assign(&titles, &roles, &flags)),
                out["auto"],
                "{name}"
            );
        } else if name.starts_with("problems") {
            let positions = input["positions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_i64().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                json!(problem_sentence(
                    &optional(&input["assignment"]),
                    &positions
                )),
                *out
            );
        } else if name == "source_generated" {
            let directory = TempDir::new("mdat-source");
            let project_path = directory.0.join("source.secs");
            let irs = project_path.with_extension("irs");
            std::fs::create_dir_all(&irs).unwrap();
            let wav = irs.join("L_P1.wav");
            std::fs::write(&wav, []).unwrap();
            let mut project = Project::from_preset("2.0").unwrap();
            project.measurements = PyJson::Array(vec![PyJson::Object(vec![
                ("pos".into(), PyJson::Int("1".into())),
                (
                    "ir".into(),
                    PyJson::Object(vec![(
                        "L".into(),
                        PyJson::Str("source.irs/L_P1.wav".into()),
                    )]),
                ),
            ])]);
            std::fs::write(&project_path, project.save_text()).unwrap();
            for case in ["rew", "missing_cal"] {
                std::fs::write(source_path(&wav), out["json"][case].as_str().unwrap()).unwrap();
                let info = MeasurementStore::open(&project_path)
                    .unwrap()
                    .source_of("L", 1)
                    .unwrap();
                match case {
                    "rew" => {
                        assert_eq!(
                            info.strings,
                            vec![
                                ("outputName".into(), "출력 장치, out 1".into()),
                                ("sourceFileName".into(), "입력 장치".into()),
                            ]
                        );
                        assert_eq!(info.date, Some(SourceDate::Int(1_704_164_645_000)));
                        assert_eq!(
                            info.boxed,
                            vec![("usesEmbeddedCalData".into(), Boxed::Boolean(true))]
                        );
                        let cal = &info.cal[0].1;
                        assert_eq!(cal.source_name, "마이크.cal");
                        assert_eq!(cal.freq, Some(vec![20.0, 1000.0]));
                        assert_eq!(cal.gain, Some(vec![-1.25, 0.25]));
                        assert_eq!(cal.phase, Some(vec![0.5, 0.0]));
                    }
                    "missing_cal" => {
                        let cal = &info.cal[0].1;
                        assert_eq!(cal.source_name, "없음.cal");
                        assert_eq!(cal.freq, None);
                        assert_eq!(cal.gain, None);
                        assert_eq!(cal.phase, None);
                    }
                    _ => unreachable!(),
                }
                save_source(&wav, Some(&info)).unwrap();
            }
        } else if name.starts_with("file_") {
            let source = root().join(input["path"].as_str().unwrap());
            let scan = scan_for(&source, &strings(&input["roles"]), None, 1).unwrap();
            let service = secs_service::Service::new(secs_service::Deps::default());
            let secs_types::ipc::Envelope::Ok(response) = service.call(
                secs_types::ipc::Request::MdatScan(secs_types::ipc::MdatScanParams {
                    path: source.to_string_lossy().into_owned(),
                }),
                std::sync::Arc::new(secs_service::NoEvents),
            ) else {
                panic!("scan IPC failed")
            };
            let secs_types::ipc::Response::MdatScan(result) = *response else {
                panic!()
            };
            assert_eq!(
                json!(
                    result
                        .measurements
                        .iter()
                        .map(|m| m.position_tagged)
                        .collect::<Vec<_>>()
                ),
                out["position_tagged"]
            );
            assert_eq!(
                json!(
                    scan.measurements
                        .iter()
                        .map(|m| &m.info.title)
                        .collect::<Vec<_>>()
                ),
                out["titles"]
            );
            assert_eq!(
                json!(
                    scan.measurements
                        .iter()
                        .map(|m| m.looks_like_sub)
                        .collect::<Vec<_>>()
                ),
                out["flags"]
            );
            assert_eq!(
                json!(
                    scan.measurements
                        .iter()
                        .map(|m| (&m.title_base, m.position))
                        .collect::<Vec<_>>()
                ),
                out["split"]
            );
            assert_eq!(
                json!(
                    scan.measurements
                        .iter()
                        .map(|m| &m.role)
                        .collect::<Vec<_>>()
                ),
                out["assignment"]
            );
            let temp = TempDir::new(&format!("mdat-{name}"));
            let target = temp.0.join("import.secs");
            let mut project = Project::load_text(&input["project"].to_string()).unwrap();
            project
                .extra
                .push(("array".into(), PyJson::Int("9".into())));
            let mut store = MeasurementStore::new(&target, project);
            assert_eq!(
                load_mdat(&mut store, &source, None).unwrap() as u64,
                out["import_count"].as_u64().unwrap()
            );
            if let Some(text) = out["secs"].as_str() {
                forget_spl_offsets(&mut store);
                let saved = std::fs::read_to_string(&target).unwrap();
                let legacy = saved
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("\"output_rate\":"))
                    .collect::<Vec<_>>()
                    .join("\n")
                    + "\n";
                assert_eq!(without_uuids(&legacy), without_uuids(text), "{name}");
            }
        }
        count += 1;
    }
    assert_eq!(count, 43);
}

#[test]
fn side_mdat_bytes_match_upstream_for_every_import_case() {
    for fixture in secs_oracle::Fixture::all("service_mdat", "file_") {
        let directory = TempDir::new(&format!("side-mdat-{}", fixture.id.replace('/', "-")));
        let source = root().join(fixture.inputs()["path"].as_str().unwrap());
        let target = directory.0.join("import.secs");
        std::fs::write(&target, fixture.outputs()["secs"].as_str().unwrap()).unwrap();
        for (relative, text) in fixture.outputs()["source_sidecars"].as_object().unwrap() {
            let path = directory.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text.as_str().unwrap()).unwrap();
        }
        // Import once through Rust as the product path does, then save with the
        // oracle's fixed UUID sequence and clock.
        let mut project = Project::load_text(&fixture.inputs()["project"].to_string()).unwrap();
        project
            .extra
            .push(("array".into(), PyJson::Int("9".into())));
        let mut store = MeasurementStore::new(&target, project);
        assert_eq!(
            load_mdat(&mut store, &source, None).unwrap() as u64,
            fixture.outputs()["import_count"].as_u64().unwrap()
        );
        forget_spl_offsets(&mut store);
        let mut next = 1_u128;
        let deps = secs_service::Deps {
            uuid: std::sync::Arc::new(std::sync::Mutex::new(Box::new(move || {
                let value = next;
                next += 1;
                Ok(value)
            }))),
            unix_ms: std::sync::Arc::new(|| 1_704_164_645_000),
            ..Default::default()
        };
        let service = secs_service::Service::new(deps);
        let secs_types::ipc::Envelope::Ok(_) = service.call(
            secs_types::ipc::Request::ProjectOpen(secs_types::ipc::ProjectPathParams {
                path: target.to_string_lossy().into_owned(),
            }),
            std::sync::Arc::new(secs_service::NoEvents),
        ) else {
            panic!("{} open", fixture.id)
        };
        save_and_wait(&service);
        assert_eq!(
            std::fs::read(target.with_extension("mdat")).unwrap(),
            fixture.blob(&fixture.outputs()["side_mdat"]),
            "{}",
            fixture.id
        );
    }
}

#[test]
fn side_mdat_orders_multiple_positions_and_unplanned_roles_like_upstream() {
    let fixture = secs_oracle::Fixture::load("service_mdat", "side_multi_unplanned");
    let directory = TempDir::new("side-multi");
    let target = directory.0.join("multi.secs");
    let project = Project::from_preset("7.1.4").unwrap();
    let mut store = MeasurementStore::new(&target, project);
    for (pos, role, samples, rate, t0, offset) in [
        (2, "Z", vec![0.25, -0.5, 1.0], 44_100, 0.002, None),
        (
            1,
            "SW1",
            vec![1.0, 0.0, -0.25],
            48_000,
            -0.001,
            Some(116.25),
        ),
        (1, "Tfl", vec![0.5, 0.25, 0.0], 48_000, 0.0, Some(117.5)),
    ] {
        store
            .record(
                MeasurementResult {
                    role: role.into(),
                    pos,
                    ir: samples,
                    sample_rate: rate,
                    t0_s: t0,
                    spl_db: None,
                    spl_offset_db: offset,
                    snr_db: None,
                    uuid: Some(format!("{role}-{pos}")),
                    source: None,
                    source_info: None,
                },
                Some(&["Tfl".into(), "SW1".into()]),
            )
            .unwrap();
    }
    let mut next = 1_u128;
    let deps = secs_service::Deps {
        uuid: std::sync::Arc::new(std::sync::Mutex::new(Box::new(move || {
            let value = next;
            next += 1;
            Ok(value)
        }))),
        unix_ms: std::sync::Arc::new(|| 1_704_164_645_000),
        ..Default::default()
    };
    let service = secs_service::Service::new(deps);
    assert!(matches!(
        service.call(
            secs_types::ipc::Request::ProjectOpen(secs_types::ipc::ProjectPathParams {
                path: target.to_string_lossy().into_owned()
            }),
            std::sync::Arc::new(secs_service::NoEvents)
        ),
        secs_types::ipc::Envelope::Ok(_)
    ));
    save_and_wait(&service);
    assert_eq!(
        std::fs::read(target.with_extension("mdat")).unwrap(),
        fixture.blob(&fixture.outputs()["side_mdat"])
    );
}
/// Upstream `load_mdat` with its dialog accepted: `picks` in file order (a
/// row they do not reach is skipped), or each row's suggested role and
/// position.
fn load_mdat(
    store: &mut MeasurementStore,
    path: &std::path::Path,
    picks: Option<&[Assignment]>,
) -> Result<usize, secs_service::MeasureError> {
    let plan = secs_service::plan_for(store.project(), &Default::default());
    let current = store
        .pending_positions(&plan.positions, &plan.roles)
        .first()
        .copied()
        .unwrap_or(1);
    let reader = measurement_file::open(path, &plan.roles, None, current)?;
    let mut assignments: Vec<Assignment> = match picks {
        Some(picks) => picks.to_vec(),
        None => reader
            .rows()
            .iter()
            .map(|row| Assignment {
                role: row.role.clone(),
                position: Some(row.position),
            })
            .collect(),
    };
    assignments.resize(
        reader.rows().len(),
        Assignment {
            role: None,
            position: None,
        },
    );
    let name = path.file_name().unwrap().to_string_lossy();
    measurement_file::import(store, reader.as_ref(), &name, &assignments)
}
#[test]
fn test_load_mdat_assigns_roles_by_title_and_preserves_other_positions() {
    let dir = TempDir::new("mdat-merge");
    let path = dir.0.join("merge.secs");
    let mut store = MeasurementStore::new(&path, Project::from_preset("2.1").unwrap());
    let source = root().join("oracle/goldens/mdat/build_3_96000_bytes.bin");
    let picks = [
        Assignment {
            role: Some("L".into()),
            position: Some(1),
        },
        Assignment {
            role: Some("R".into()),
            position: Some(2),
        },
        Assignment {
            role: Some("SW1".into()),
            position: Some(1),
        },
    ];
    assert_eq!(load_mdat(&mut store, &source, Some(&picks)).unwrap(), 3);
    let previous = store.entry_for(2).unwrap();
    let picks = [Assignment {
        role: Some("L".into()),
        position: Some(1),
    }];
    assert_eq!(load_mdat(&mut store, &source, Some(&picks)).unwrap(), 1);
    assert_eq!(store.entry_for(2).unwrap(), previous);
    assert!(store.entry_for(1).unwrap().ir.contains_key("SW1"));
    for (position, role) in [(1, "L"), (2, "R")] {
        assert_eq!(
            store.entry_for(position).unwrap().source[role],
            "build_3_96000_bytes.bin"
        );
    }
    assert!(store.clear_position(1));
    store.save().unwrap();
    assert_eq!(store.records().len(), 1);
}
#[test]
fn test_mdat_titles_match_biamp_roles() {
    let roles = ["L:LF", "L:HF", "R:LF", "R:HF", "SW1"].map(String::from);
    assert_eq!(
        match_role("L Fin", &roles, &BTreeSet::new()).as_deref(),
        Some("L:LF")
    );
    assert_eq!(
        match_role("L Fin 2", &roles, &BTreeSet::from(["L:LF".into()])).as_deref(),
        Some("L:HF")
    );
    assert_eq!(
        match_role("R HF sweep", &roles, &BTreeSet::new()).as_deref(),
        Some("R:HF")
    );
}
#[test]
fn test_mdat_cancel_and_missing_file_leave_measurements_unchanged() {
    let directory = TempDir::new("mdat-missing");
    let mut store = MeasurementStore::new(
        directory.0.join("missing.secs"),
        Project::from_preset("2.1").unwrap(),
    );
    let before = store.project().save_text();
    assert!(load_mdat(&mut store, &root().join("missing.mdat"), None).is_err());
    assert_eq!(store.project().save_text(), before);
}
#[test]
fn test_mdat_dialog_repeated_duplicate_skip_and_cancel() {
    for _ in 0..3 {
        assert!(!problem_notices(&[None, None], &[1, 1]).is_empty());
        assert!(!problem_notices(&[Some("L".into()), Some("L".into())], &[1, 1]).is_empty());
        assert!(problem_notices(&[Some("L".into()), Some("L".into())], &[1, 2]).is_empty());
    }
}

/// An mdat with one full-range impulse per title.
fn full_range_rows(titles: &[&str], spl_offset_db: Option<f64>) -> Vec<u8> {
    let rows = titles
        .iter()
        .enumerate()
        .map(|(index, title)| {
            let mut samples = vec![0.0; 4096];
            samples[100 + index] = 1.0;
            secs_mdat::MeasurementInput {
                title: (*title).into(),
                notes: String::new(),
                sample_rate_hz: 48_000,
                samples,
                start_time_s: 0.0,
                spl_offset_db,
                source_info: None,
                computed: false,
            }
        })
        .collect::<Vec<_>>();
    let mut uuid = 0_u128;
    secs_mdat::build(
        &rows,
        secs_mdat::TEMPLATE,
        None,
        0,
        &mut || {
            uuid += 1;
            uuid
        },
        &secs_compute::Context::serial(),
    )
    .unwrap()
}

/// A REW file whose subwoofer rows carry a side instead of a number ("SUB L",
/// "SUB R", the titles of the 2026-11-08 forum report) and whose subs play
/// full range (low-pass off): the titles name subs, so the rows take the free
/// sub roles in file order even though the spectral check says otherwise.
#[test]
fn sub_rows_titled_with_a_side_take_the_free_sub_roles() {
    let dir = TempDir::new("mdat-sub-sides");
    let path = dir.0.join("sides.mdat");
    let bytes = full_range_rows(&["L", "R", "SUB L", "SUB R"], None);
    std::fs::write(&path, bytes).unwrap();
    let roles = ["L", "R", "SW1", "SW2"].map(String::from);
    let scan = scan_for(&path, &roles, None, 1).unwrap();
    assert_eq!(
        scan.measurements
            .iter()
            .map(|m| m.looks_like_sub)
            .collect::<Vec<_>>(),
        [Some(false); 4],
        "the impulses are full range, so only the titles can name the subs"
    );
    assert_eq!(
        scan.measurements
            .iter()
            .map(|m| m.role.as_deref())
            .collect::<Vec<_>>(),
        [Some("L"), Some("R"), Some("SW1"), Some("SW2")]
    );
}

/// The oracle's three rows (L, Tfl, SW1) with the second one's IR and the
/// third one's group delay taken out, as REW saves an average and an
/// excess-phase copy.
#[test]
fn a_row_without_an_ir_does_not_stop_the_other_rows() {
    let dir = TempDir::new("mdat-no-ir");
    let bytes =
        std::fs::read(root().join("oracle/goldens/mdat/build_3_real_48000_bytes.bin")).unwrap();
    let mut stream = secs_jos::parse(&bytes, &Default::default()).unwrap();
    let rows = stream
        .values
        .iter()
        .filter_map(|value| match value {
            secs_jos::Value::Node(id)
                if stream.class_name(*id) == Some("roomeqwizard.MeasData") =>
            {
                Some(*id)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    // Named like the readable row, which must keep the channel.
    let title = stream.get(rows[0], "shortDesc").unwrap().clone();
    assert!(stream.set(rows[1], "shortDesc", title));
    assert!(stream.set(rows[1], "irData", secs_jos::Value::Null));
    assert!(stream.set(rows[2], "gdValues", secs_jos::Value::Null));
    let path = dir.0.join("average.mdat");
    std::fs::write(&path, secs_jos::write(&stream)).unwrap();

    let roles = ["L", "R", "SW1"].map(String::from);
    let reader = measurement_file::open(&path, &roles, None, 1).unwrap();
    assert_eq!(
        reader
            .rows()
            .iter()
            .map(|row| (row.looks_like_sub.is_some(), row.role.as_deref()))
            .collect::<Vec<_>>(),
        [(true, Some("L")), (false, None), (true, Some("SW1"))]
    );
    let target = dir.0.join("average.secs");
    let mut store = MeasurementStore::new(&target, Project::from_preset("2.1").unwrap());
    let project_before = store.project().save_text();
    let no_assignment = Assignment {
        role: None,
        position: None,
    };
    let unreadable_assignment = Assignment {
        role: Some("R".into()),
        position: Some(1),
    };
    let readable_assignment = Assignment {
        role: Some("L".into()),
        position: Some(1),
    };
    for assignments in [
        [no_assignment, unreadable_assignment.clone()],
        [readable_assignment, unreadable_assignment],
    ] {
        let error = load_mdat(&mut store, &path, Some(&assignments)).unwrap_err();
        assert!(matches!(
            error,
            secs_service::MeasureError::InputField { field: "assignments", detail }
                if detail.contains("has no IR")
        ));
        assert!(store.records().is_empty());
        assert_eq!(store.project().save_text(), project_before);
        assert!(!target.exists());
    }

    // The job must fail even when the only selected role names an existing
    // row, and the index disambiguates it from the readable row.
    use secs_types::ipc::{
        Envelope, ErrorCode, JobEvent, JobStatus, MdatAssignment, MdatImportParams,
        ProjectPathParams, Request, Response,
    };
    std::fs::write(&target, &project_before).unwrap();
    let service = secs_service::Service::new(secs_service::Deps::default());
    assert!(matches!(
        service.call(
            Request::ProjectOpen(ProjectPathParams {
                path: target.to_string_lossy().into_owned(),
            }),
            std::sync::Arc::new(secs_service::NoEvents),
        ),
        Envelope::Ok(_)
    ));
    let saved_before = std::fs::read_to_string(&target).unwrap();
    let assignments = vec![MdatAssignment {
        measurement: reader.rows()[1].title.clone(),
        role: "R".into(),
        index: Some(1),
        position: None,
    }];
    for (assignments, detail) in [
        (assignments, "has no IR"),
        (vec![], "mdat_nothing_selected"),
    ] {
        let (send, receive) = std::sync::mpsc::channel();
        let response = service.call(
            Request::MdatImport(MdatImportParams {
                path: path.to_string_lossy().into_owned(),
                assignments,
                position: 1,
            }),
            std::sync::Arc::new(SaveEvents(send)),
        );
        let Envelope::Ok(response) = response else {
            panic!("import job must be accepted: {response:?}");
        };
        let Response::MdatImport(started) = *response else {
            panic!("expected mdat import job");
        };
        loop {
            if let JobEvent::Finished {
                job,
                status,
                result,
                error,
            } = receive
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
            {
                assert_eq!(job, started.job);
                assert_eq!(status, JobStatus::Failed);
                assert!(result.is_none());
                let error = error.unwrap();
                assert_eq!(error.code, ErrorCode::MeasurementInput);
                assert_eq!(
                    error.params.get("field").map(String::as_str),
                    Some("assignments")
                );
                assert!(error.detail.contains(detail));
                break;
            }
        }
        assert_eq!(std::fs::read_to_string(&target).unwrap(), saved_before);
    }

    assert_eq!(load_mdat(&mut store, &path, None).unwrap(), 2);
    assert_eq!(
        store
            .entry_for(1)
            .unwrap()
            .ir
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        ["L", "SW1"]
    );
}

#[test]
fn rows_titled_with_channel_words_keep_their_channel() {
    let dir = TempDir::new("mdat-words");
    let path = dir.0.join("words.mdat");
    let roles = ["L", "R", "C", "SW1"].map(String::from);
    for titles in [["Right", "Left"], ["오른쪽", "왼쪽"]] {
        std::fs::write(&path, full_range_rows(&titles, None)).unwrap();
        let scan = scan_for(&path, &roles, None, 1).unwrap();
        assert_eq!(
            scan.measurements
                .iter()
                .map(|m| m.role.as_deref())
                .collect::<Vec<_>>(),
            [Some("R"), Some("L")],
            "{titles:?}"
        );
    }
}

fn scan_ipc(path: &std::path::Path) -> secs_types::ipc::MdatScanResult {
    let service = secs_service::Service::new(secs_service::Deps::default());
    let secs_types::ipc::Envelope::Ok(response) = service.call(
        secs_types::ipc::Request::MdatScan(secs_types::ipc::MdatScanParams {
            path: path.to_string_lossy().into_owned(),
        }),
        std::sync::Arc::new(secs_service::NoEvents),
    ) else {
        panic!("scan IPC failed")
    };
    let secs_types::ipc::Response::MdatScan(result) = *response else {
        panic!()
    };
    result
}

/// REW's own names say nothing about the channel, so the rows take the
/// channels in file order (upstream), and the scan says which ones did.
#[test]
fn channels_picked_without_a_name_are_reported_as_guessed() {
    let dir = TempDir::new("mdat-guessed");
    let path = dir.0.join("guessed.mdat");
    std::fs::write(
        &path,
        full_range_rows(&["Right side sweep", "Dec 25 10:01:02"], None),
    )
    .unwrap();
    let scan = scan_ipc(&path);
    assert_eq!(
        scan.measurements
            .iter()
            .map(|m| m.role.as_deref())
            .collect::<Vec<_>>(),
        [Some("L"), Some("R")]
    );
    let guessed = scan
        .problems
        .iter()
        .find(|notice| notice.code == "mdat_guessed_roles")
        .expect("the guesses are reported");
    assert_eq!(guessed.params["rows"], "[0,1]");

    // Named rows are not guesses; a sub that names no number is one.
    std::fs::write(&path, full_range_rows(&["L", "R Fin", "SUB L"], None)).unwrap();
    let scan = scan_ipc(&path);
    assert_eq!(scan.problems.len(), 1);
    assert_eq!(scan.problems[0].params["rows"], "[2]");
    std::fs::write(&path, full_range_rows(&["L", "Right"], None)).unwrap();
    assert!(scan_ipc(&path).problems.is_empty());
}

/// The offset between the stored samples and the level REW draws belongs to
/// the measurement: the side mdat must show it at the level it had in REW.
#[test]
fn an_imported_measurement_keeps_its_spl_offset() {
    let dir = TempDir::new("mdat-spl-offset");
    let source = dir.0.join("rew.mdat");
    let target = dir.0.join("room.secs");
    std::fs::write(&source, full_range_rows(&["L"], Some(125.0))).unwrap();
    let mut store = MeasurementStore::new(&target, Project::from_preset("2.1").unwrap());
    assert_eq!(load_mdat(&mut store, &source, None).unwrap(), 1);
    let service = secs_service::Service::new(secs_service::Deps::default());
    assert!(matches!(
        service.call(
            secs_types::ipc::Request::ProjectOpen(secs_types::ipc::ProjectPathParams {
                path: target.to_string_lossy().into_owned(),
            }),
            std::sync::Arc::new(secs_service::NoEvents),
        ),
        secs_types::ipc::Envelope::Ok(_)
    ));
    save_and_wait(&service);
    let side = secs_mdat::load(
        &std::fs::read(target.with_extension("mdat")).unwrap(),
        &Default::default(),
    )
    .unwrap();
    let ir = side.measurements[0].impulse_response.as_ref().unwrap();
    assert_eq!(ir.spl_offset_db, 125.0);
    assert_eq!(
        store.entry_for(1).unwrap().spl_offset.get("L"),
        Some(&125.0)
    );
}

/// The reason tells a damaged file from a missing one and from one that holds
/// nothing to import.
#[test]
fn a_refused_mdat_says_what_is_wrong_with_the_file() {
    let dir = TempDir::new("mdat-refused");
    let whole = full_range_rows(&["L"], None);
    let damaged = dir.0.join("damaged.mdat");
    std::fs::write(&damaged, &whole[..whole.len() / 2]).unwrap();
    let mut stream = secs_jos::parse(&whole, &Default::default()).unwrap();
    let id = stream
        .values
        .iter()
        .find_map(|value| match value {
            secs_jos::Value::Node(id)
                if stream.class_name(*id) == Some("roomeqwizard.MeasData") =>
            {
                Some(*id)
            }
            _ => None,
        })
        .unwrap();
    let ir = match stream.get(id, "irData") {
        Some(secs_jos::Value::Node(id)) => *id,
        _ => unreachable!(),
    };
    let sampled = match stream.get(ir, "ir") {
        Some(secs_jos::Value::Node(id)) => *id,
        _ => unreachable!(),
    };
    let bad_timing = dir.0.join("nonfinite-start.mdat");
    assert!(stream.set(sampled, "startTime", secs_jos::Value::Double(f64::NAN)));
    std::fs::write(&bad_timing, secs_jos::write(&stream)).unwrap();
    assert!(stream.set(id, "irData", secs_jos::Value::Null));
    let averages = dir.0.join("averages.mdat");
    std::fs::write(&averages, secs_jos::write(&stream)).unwrap();
    let dirac = dir.0.join("damaged.liveproject");
    std::fs::write(&dirac, b"half a file").unwrap();
    for (path, reason) in [
        (&dirac, "file_format"),
        (&damaged, "file_format"),
        (&bad_timing, "file_format"),
        (&averages, "no_measurements"),
        (&dir.0.join("missing.mdat"), "file_unreadable"),
    ] {
        let service = secs_service::Service::new(secs_service::Deps::default());
        let secs_types::ipc::Envelope::Err(error) = service.call(
            secs_types::ipc::Request::MdatScan(secs_types::ipc::MdatScanParams {
                path: path.to_string_lossy().into_owned(),
            }),
            std::sync::Arc::new(secs_service::NoEvents),
        ) else {
            panic!("{path:?} must be refused")
        };
        assert_eq!(
            error.params.get("reason").map(String::as_str),
            Some(reason),
            "{path:?}"
        );
        if path == &bad_timing {
            assert!(error.detail.contains("startTime"), "{error:?}");
        }
    }
}
