//! One import flow for measurement files, over two format readers: REW
//! `.mdat` (port of SECS 2 `step5.load_mdat`, GPL-3.0-only) and Dirac Live
//! `.liveproject` (new in SECS 2R, ADR 0013).
//!
//! A request reads the file once into a reader; the assignment dialog shows
//! the reader's rows, and the import records the assigned rows into the
//! store with the file name as their source.

use std::collections::BTreeSet;
use std::path::Path;

use secs_mdat::SourceInfo;
use secs_project::{MeasurementResult, MeasurementStore};
use sha2::{Digest, Sha256};

use crate::{dirac_import, mdat_import};

use crate::measure::{
    MeasureError, MeasurementSettings, plan_for, position_count, validate_samples,
};

/// The same serialized size limit used by the MDAT writer.
pub(crate) const MDAT_FILE_LIMIT: u64 = secs_mdat::MAX_FILE_BYTES as u64;

/// The largest Dirac Live project a request reads: the parser's own file
/// budget. A project keeps every recording, so 14 channels at 9 positions
/// already pass the 256 MiB an mdat is held to.
pub(crate) fn dirac_file_limit() -> u64 {
    secs_dirac::Limits::default().max_file_bytes as u64
}

/// A row's role and position as the dialog (or a caller) assigned them.
/// Per-row positions let the dialog override the file's suggestion.
#[derive(Debug, Clone)]
pub struct Assignment {
    pub role: Option<String>,
    /// `None` keeps the row's suggested position.
    pub position: Option<i64>,
}

/// One row of a measurement file as the assignment dialog shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct FileRow {
    pub title: String,
    /// Suggested, 1-based.
    pub position: i64,
    /// Suggested.
    pub role: Option<String>,
    /// The low-band classifier's verdict; `None` means the row has no IR and
    /// cannot be selected for import.
    pub looks_like_sub: Option<bool>,
    /// Whether the title itself names the position.
    pub position_tagged: bool,
    /// Whether `role` comes from the row's place in the file or from its
    /// band, not from its title.
    pub role_guessed: bool,
}

/// The IR one row holds, ready to record.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedIr {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub t0_s: f64,
    /// Decibels from the samples to the level REW draws; `None` when the
    /// format has none.
    pub spl_offset_db: Option<f64>,
    pub uuid: String,
    pub source_info: Option<SourceInfo>,
}

/// A format reader: the rows of a file and the IR of each row.
pub trait MeasurementReader {
    fn rows(&self) -> &[FileRow];
    /// The IR, its sample rate, t0 and the record's uuid and source info.
    fn take(&self, row: usize) -> Result<ImportedIr, MeasureError>;
}

/// The record's id for an imported response, made of what it holds. The same
/// response keeps its id, so importing a file again leaves results current;
/// another one at the same row, position and t0 gets a new id, which the curve
/// cache and the measurement signature (D37) go by.
pub(crate) fn content_uuid(samples: &[f32], sample_rate: u32, t0_s: f64) -> String {
    let mut hasher = Sha256::new();
    for sample in samples {
        hasher.update(sample.to_le_bytes());
    }
    hasher.update(sample_rate.to_le_bytes());
    hasher.update(t0_s.to_bits().to_le_bytes());
    let digest = hasher.finalize();
    let mut id = [0_u8; 16];
    id.copy_from_slice(&digest[..16]);
    id[6] = (id[6] & 0x0f) | 0x50;
    id[8] = (id[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        id[0],
        id[1],
        id[2],
        id[3],
        id[4],
        id[5],
        id[6],
        id[7],
        id[8],
        id[9],
        id[10],
        id[11],
        id[12],
        id[13],
        id[14],
        id[15]
    )
}

/// Reads `path` whole, refusing a file over `limit` bytes; `what` names
/// the format in that refusal.
pub(crate) fn read(path: &Path, what: &str, limit: u64) -> Result<Vec<u8>, MeasureError> {
    secs_project::read_bounded(path, limit, what).map_err(|error| match error {
        secs_project::ProjectError::Invalid(_) => MeasureError::File {
            reason: "file_too_large",
            detail: format!("{what} exceeds file budget"),
        },
        error => MeasureError::File {
            reason: "file_unreadable",
            detail: error.to_string(),
        },
    })
}

/// Reads a measurement file once and returns its format reader.
pub fn open(
    path: &Path,
    roles: &[String],
    position: Option<i64>,
    current: i64,
) -> Result<Box<dyn MeasurementReader>, MeasureError> {
    if dirac_import::is_liveproject(path) {
        Ok(Box::new(dirac_import::DiracReader::read(path, roles)?))
    } else {
        Ok(Box::new(mdat_import::MdatReader::read(
            path, roles, position, current,
        )?))
    }
}

/// One validated IR, converted and ready for the measurement store.
#[derive(Debug)]
pub(crate) struct PreparedRow {
    result: MeasurementResult,
}

/// Validates assignments and takes every selected IR without store access.
pub(crate) fn prepare(
    reader: &dyn MeasurementReader,
    file_name: &str,
    assignments: &[Assignment],
    roles: &[String],
    position_count: i64,
) -> Result<Vec<PreparedRow>, MeasureError> {
    let rows = reader.rows();
    if assignments.len() != rows.len() {
        return Err(MeasureError::Input(
            "assignment count does not match the file's measurement rows".into(),
        ));
    }
    let mut used = BTreeSet::new();
    let mut prepared = Vec::new();
    for (index, (row, assignment)) in rows.iter().zip(assignments).enumerate() {
        let Some(role) = assignment.role.as_ref().filter(|role| roles.contains(role)) else {
            continue;
        };
        if row.looks_like_sub.is_none() {
            return Err(MeasureError::InputField {
                field: "assignments",
                detail: format!("measurement row {} has no IR", row.title),
            });
        }
        let position = assignment.position.unwrap_or(row.position);
        if !(1..=position_count).contains(&position) || !used.insert((position, role.clone())) {
            continue;
        }
        let ir = reader.take(index)?;
        validate_samples(&ir.samples, &row.title)?;
        prepared.push(PreparedRow {
            result: MeasurementResult {
                role: role.clone(),
                pos: position,
                ir: ir.samples,
                sample_rate: ir.sample_rate,
                t0_s: ir.t0_s,
                spl_db: None,
                spl_offset_db: ir.spl_offset_db,
                snr_db: None,
                uuid: Some(ir.uuid),
                source: Some(file_name.to_owned()),
                source_info: ir.source_info,
            },
        });
    }
    Ok(prepared)
}

/// Records prepared rows, saving once per IR (C6), and returns the count.
pub(crate) fn record(
    store: &mut MeasurementStore,
    prepared: Vec<PreparedRow>,
    roles: &[String],
) -> Result<usize, MeasureError> {
    record_with(prepared, roles, |result, roles| {
        store.record(result, Some(roles)).map(drop)
    })
}

/// [`record`] through the caller's own record call, one row at a time. The
/// service passes `StoreEdit::record` so every row's change and save is seen
/// at the call that made it, including a row whose save failed.
pub(crate) fn record_with(
    prepared: Vec<PreparedRow>,
    roles: &[String],
    mut record: impl FnMut(MeasurementResult, &[String]) -> Result<(), secs_project::RecordError>,
) -> Result<usize, MeasureError> {
    let mut saved = 0;
    for row in prepared {
        record(row.result, roles)?;
        saved += 1;
    }
    Ok(saved)
}

/// Validates, prepares, and records selected rows from a measurement reader.
pub fn import(
    store: &mut MeasurementStore,
    reader: &dyn MeasurementReader,
    file_name: &str,
    assignments: &[Assignment],
) -> Result<usize, MeasureError> {
    let plan = plan_for(store.project(), &MeasurementSettings::default());
    let count = position_count(store.project());
    let prepared = prepare(reader, file_name, assignments, &plan.roles, count)?;
    record(store, prepared, &plan.roles)
}

/// The name a record keeps as its source: the file name of `path`.
pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use secs_project::Project;
    use serde_json::{Value, json};

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "secs-service-measurement-file-{}-{}",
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

    /// Rows without a file; `take` notes which rows the import asked for.
    struct FakeReader {
        rows: Vec<FileRow>,
        samples: Vec<Vec<f32>>,
        taken: RefCell<Vec<usize>>,
    }

    impl FakeReader {
        /// `(title, suggested position, has an IR)` per row.
        fn new(rows: &[(&str, i64, bool)]) -> Self {
            Self {
                rows: rows
                    .iter()
                    .map(|(title, position, has_ir)| FileRow {
                        title: (*title).into(),
                        position: *position,
                        role: None,
                        looks_like_sub: has_ir.then_some(false),
                        position_tagged: true,
                        role_guessed: false,
                    })
                    .collect(),
                samples: (0..rows.len())
                    .map(|row| vec![1.0, -0.5, row as f32 / 10.0])
                    .collect(),
                taken: RefCell::default(),
            }
        }

        fn with_samples(title: &str, samples: Vec<f32>) -> Self {
            Self {
                rows: vec![FileRow {
                    title: title.into(),
                    position: 1,
                    role: Some("L".into()),
                    looks_like_sub: Some(false),
                    position_tagged: true,
                    role_guessed: false,
                }],
                samples: vec![samples],
                taken: RefCell::default(),
            }
        }
    }

    impl MeasurementReader for FakeReader {
        fn rows(&self) -> &[FileRow] {
            &self.rows
        }

        fn take(&self, row: usize) -> Result<ImportedIr, MeasureError> {
            self.taken.borrow_mut().push(row);
            Ok(ImportedIr {
                samples: self.samples[row].clone(),
                sample_rate: 48_000,
                t0_s: -(row as f64) / 1000.0,
                spl_offset_db: None,
                uuid: format!("row-{row}"),
                source_info: None,
            })
        }
    }

    fn assign(role: Option<&str>, position: Option<i64>) -> Assignment {
        Assignment {
            role: role.map(str::to_owned),
            position,
        }
    }

    /// A 2.1 project (roles L, R, SW1) with the default nine positions.
    fn store(directory: &TempDir) -> MeasurementStore {
        let project = Project::from_preset("2.1").unwrap();
        let plan = plan_for(&project, &MeasurementSettings::default());
        assert_eq!(plan.roles, ["L", "R", "SW1"]);
        assert_eq!(position_count(&project), 9);
        MeasurementStore::new(directory.0.join("room.secs"), project)
    }

    #[test]
    fn import_skips_rows_outside_the_layout_the_plan_or_the_once_rule_f18() {
        let directory = TempDir::new();
        let mut store = store(&directory);
        let reader = FakeReader::new(&[
            ("L P1", 1, true),
            ("R P0", 1, true),
            ("R P10", 1, true),
            ("L again", 1, true),
            ("Z", 1, true),
            ("unassigned", 1, true),
            ("unreadable", 1, false),
            ("R P1", 1, true),
            ("SW1 P2", 2, true),
        ]);
        let assignments = [
            assign(Some("L"), Some(1)),
            // Below 1 (F18) and beyond the nine positions.
            assign(Some("R"), Some(0)),
            assign(Some("R"), Some(10)),
            // (1, L) is taken.
            assign(Some("L"), Some(1)),
            // Not a role of the plan.
            assign(Some("Z"), Some(1)),
            assign(None, Some(1)),
            // Unreadable rows have no suggested assignment.
            assign(None, Some(1)),
            assign(Some("R"), Some(1)),
            // No position: the row's suggestion.
            assign(Some("SW1"), None),
        ];

        let count = import(&mut store, &reader, "room.mdat", &assignments).unwrap();

        assert_eq!(count, 3);
        assert_eq!(*reader.taken.borrow(), [0, 7, 8]);
        assert_eq!(
            store
                .records()
                .iter()
                .map(|record| (record.pos, record.ir.keys().cloned().collect::<Vec<_>>()))
                .collect::<Vec<_>>(),
            [
                (1, vec!["L".to_owned(), "R".to_owned()]),
                (2, vec!["SW1".to_owned()])
            ]
        );
        assert_eq!(
            store.entry_for(1).unwrap().uuid["R"].as_deref(),
            Some("row-7")
        );
    }

    fn invalid_samples_error(samples: Vec<f32>, title: &str) -> secs_types::ipc::IpcError {
        let directory = TempDir::new();
        let mut store = store(&directory);
        let reader = FakeReader::with_samples(title, samples);
        let error = import(
            &mut store,
            &reader,
            "invalid.mdat",
            &[assign(Some("L"), Some(1))],
        )
        .unwrap_err();
        assert!(store.records().is_empty());
        crate::measurement::measure_error(error, "file", secs_audio::SharePreference::Auto)
    }

    #[test]
    fn import_rejects_a_row_with_non_finite_samples_naming_it_td263() {
        let error = invalid_samples_error(vec![0.25, f32::NAN], "NaN row");
        assert_eq!(error.code, secs_types::ipc::ErrorCode::MeasurementInput);
        assert_eq!(error.params.get("row").map(String::as_str), Some("NaN row"));
    }

    #[test]
    fn import_rejects_an_empty_row_td263() {
        let error = invalid_samples_error(Vec::new(), "empty row");
        assert_eq!(error.code, secs_types::ipc::ErrorCode::MeasurementInput);
        assert_eq!(
            error.params.get("row").map(String::as_str),
            Some("empty row")
        );
    }

    #[test]
    fn import_records_each_ir_with_its_source_and_saves_once_per_ir() {
        let directory = TempDir::new();
        let mut store = store(&directory);
        let reader = FakeReader::new(&[("L", 1, true), ("R", 1, true), ("SW1", 2, true)]);
        let assignments = [
            assign(Some("L"), Some(1)),
            assign(Some("R"), Some(1)),
            assign(Some("SW1"), Some(2)),
        ];
        let saves = store.save_count();

        assert_eq!(
            import(&mut store, &reader, "room.mdat", &assignments).unwrap(),
            3
        );

        assert_eq!(store.save_count(), saves + 3);
        let saved = MeasurementStore::open(directory.0.join("room.secs")).unwrap();
        assert_eq!(saved.project().save_text(), store.project().save_text());
        for (role, position, row) in [("L", 1, 0), ("R", 1, 1), ("SW1", 2, 2)] {
            let entry = saved.entry_for(position).unwrap();
            assert_eq!(entry.source[role], "room.mdat");
            assert_eq!(
                entry.uuid[role].as_deref(),
                Some(format!("row-{row}").as_str())
            );
            assert_eq!(entry.t0[role], -(row as f64) / 1000.0);
        }
    }

    #[test]
    fn import_refuses_an_assignment_count_that_does_not_match_the_rows() {
        let directory = TempDir::new();
        let mut store = store(&directory);
        let before = store.project().save_text();
        let reader = FakeReader::new(&[("L", 1, true), ("R", 1, true)]);

        for assignments in [
            vec![assign(Some("L"), Some(1))],
            vec![
                assign(Some("L"), Some(1)),
                assign(Some("R"), Some(1)),
                assign(Some("SW1"), Some(1)),
            ],
        ] {
            assert!(matches!(
                import(&mut store, &reader, "room.mdat", &assignments),
                Err(MeasureError::Input(_))
            ));
        }

        assert!(reader.taken.borrow().is_empty());
        assert_eq!(store.save_count(), 0);
        assert_eq!(store.project().save_text(), before);
        assert!(!directory.0.join("room.secs").exists());
    }

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn strings(value: &Value) -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn mdat_reader_rows_are_the_upstream_scan_of_every_sample_file() {
        let fixtures = secs_oracle::Fixture::all("service_mdat", "file_");
        assert_eq!(fixtures.len(), 5);
        for fixture in fixtures {
            let (input, out) = (fixture.inputs(), fixture.outputs());
            let source = root().join(input["path"].as_str().unwrap());
            let reader = open(&source, &strings(&input["roles"]), None, 1).unwrap();
            let rows = reader.rows();
            let id = &fixture.id;
            assert_eq!(
                json!(rows.iter().map(|row| &row.title).collect::<Vec<_>>()),
                out["titles"],
                "{id}"
            );
            assert_eq!(
                json!(rows.iter().map(|row| row.position).collect::<Vec<_>>()),
                json!(
                    out["split"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|split| &split[1])
                        .collect::<Vec<_>>()
                ),
                "{id}"
            );
            assert_eq!(
                json!(rows.iter().map(|row| &row.role).collect::<Vec<_>>()),
                out["assignment"],
                "{id}"
            );
            assert_eq!(
                json!(
                    rows.iter()
                        .map(|row| row.looks_like_sub)
                        .collect::<Vec<_>>()
                ),
                out["flags"],
                "{id}"
            );
            assert_eq!(
                json!(
                    rows.iter()
                        .map(|row| row.position_tagged)
                        .collect::<Vec<_>>()
                ),
                out["position_tagged"],
                "{id}"
            );
        }
    }

    #[test]
    fn dirac_reader_rows_are_the_scan_of_the_sample_project() {
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../secs-dirac/tests/data/minimal.liveproject");
        let roles = secs_types::role::ROLES.map(str::to_owned);
        let reader = open(&source, &roles, Some(5), 3).unwrap();
        let row = |title: &str, position, role: &str| FileRow {
            title: title.into(),
            position,
            role: Some(role.into()),
            looks_like_sub: Some(false),
            position_tagged: true,
            role_guessed: false,
        };
        assert_eq!(
            reader.rows(),
            [
                row("Left P1", 1, "L"),
                row("Subwoofer P1", 1, "SW1"),
                row("Left P2", 2, "L"),
            ]
        );
        let project =
            secs_dirac::parse(&std::fs::read(&source).unwrap(), &Default::default()).unwrap();
        let ir = reader.take(2).unwrap();
        assert_eq!(
            ir.samples,
            project
                .response(1, 0)
                .unwrap()
                .iter()
                .map(|sample| *sample as f32)
                .collect::<Vec<_>>()
        );
        assert_eq!((ir.sample_rate, ir.t0_s), (48_000, -0.25));
        assert_eq!(
            ir.source_info,
            Some(SourceInfo {
                strings: vec![("outputName".into(), "Left P2".into())],
                notes: Some("minimal.liveproject".into()),
                ..Default::default()
            })
        );
    }

    /// A Dirac project keeps every recording, so its size grows with
    /// channels times positions. The 14-channel, 9-position project whose
    /// import was refused on 2026-11-10 is 278 MB: over an mdat's budget,
    /// inside the Dirac one.
    #[test]
    fn dirac_projects_read_under_the_parsers_file_budget() {
        assert_eq!(
            dirac_file_limit(),
            secs_dirac::Limits::default().max_file_bytes as u64
        );
        let refused_project_bytes = 278_284_457;
        assert!(refused_project_bytes > MDAT_FILE_LIMIT);
        assert!(refused_project_bytes <= dirac_file_limit());
    }

    #[test]
    fn read_refuses_only_a_file_over_the_given_limit() {
        let directory = TempDir::new();
        let path = directory.0.join("five.bin");
        std::fs::write(&path, b"12345").unwrap();
        assert_eq!(read(&path, "test file", 5).unwrap(), b"12345");
        let refusal = read(&path, "test file", 4).unwrap_err();
        assert!(
            matches!(&refusal, MeasureError::File { reason: "file_too_large", detail } if detail == "test file exceeds file budget"),
            "{refusal:?}"
        );
    }
}
