//! Whose file `<project>.mdat` is.
//!
//! Saving a project writes its measurements beside it under the project's
//! name, which is also the name a user's own REW file often has. The save may
//! replace only a file that SECS wrote, so the labels SECS gives those
//! measurements and the check that recognises them live together here
//! (docs/DEVIATIONS.md F25).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use secs_mdat::{MeasurementLabel, SourceDate, SourceInfo};
use secs_project::MeasurementRecord;

use crate::measurement_file::MDAT_FILE_LIMIT;

/// What the builder puts between a measurement's own notes and the notes its
/// source file had (secs-mdat `builder`, upstream `rew_mdat/builder.py`).
const SOURCE_NOTES: &str = "\n\n[원 측정 메모]\n";

/// An original measurement's title. Upstream `_write_side_mdat` writes the same.
pub(crate) fn title(role: &str, position: i64) -> String {
    format!("{role}_P{position}")
}

/// An original measurement's notes. Upstream `_write_side_mdat` writes the same.
pub(crate) fn notes(position: i64) -> String {
    format!("SECS · 위치 {position} · 원 측정")
}

/// Whether saving a project with these measurements must leave the file at
/// `path` as it is. `sources` is what the project kept of the files its
/// measurements were imported from, by position and role.
///
/// Three files are kept: one with a measurement SECS did not label (REW's own,
/// or a side mdat a sweep was added to), one that cannot be read as an mdat,
/// and a side mdat this project was imported from only in part, since moving
/// that one file is how measurements travel without their project. Nothing at
/// `path`, or a folder there, is not a file to keep; writing over a folder
/// fails by itself.
pub(crate) fn must_keep(
    path: &Path,
    records: &[MeasurementRecord],
    sources: &BTreeMap<u32, BTreeMap<String, Arc<SourceInfo>>>,
) -> bool {
    if !path.is_file() {
        return false;
    }
    let labels = secs_project::read_bounded(path, MDAT_FILE_LIMIT, "mdat")
        .ok()
        .and_then(|bytes| secs_mdat::measurement_labels(&bytes, &Default::default()).ok())
        .unwrap_or_default();
    if labels.is_empty() || !labels.iter().all(is_ours) {
        return true;
    }
    let imported = sources
        .values()
        .flat_map(BTreeMap::values)
        .any(|source| labels.iter().any(|label| is_source(label, source)));
    let written = records
        .iter()
        .flat_map(|record| {
            let measured = record.ir.iter().filter(|(_, wav)| !wav.is_empty());
            measured.map(|(role, _)| title(role, record.pos))
        })
        .collect::<BTreeSet<_>>();
    imported && labels.iter().any(|label| !written.contains(&label.title))
}

/// Whether an import read `source` from the measurement with this label. A
/// save puts the imported notes after SECS's own, so a file this project wrote
/// holds none of its imports as they were, wherever they came from. The date
/// is compared because SECS gives every measurement of a position the same
/// notes. An import whose sidecar is gone or was over the source budget is not
/// recognised, and the file is then rewritten like any other side mdat.
fn is_source(label: &MeasurementLabel, source: &SourceInfo) -> bool {
    source.notes.as_ref() == Some(&label.notes)
        && source.date.map(SourceDate::value) == label.date_ms.map(|date| date as f64)
}

fn is_ours(label: &MeasurementLabel) -> bool {
    let Some((role, position)) = label.title.rsplit_once("_P") else {
        return false;
    };
    let Ok(position) = position.parse::<i64>() else {
        return false;
    };
    // Exactly the text SECS writes: words added after it are the user's.
    label.title == title(role, position)
        && label
            .notes
            .strip_prefix(&notes(position))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(SOURCE_NOTES))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measurement(title: &str, notes: &str) -> secs_mdat::MeasurementInput {
        secs_mdat::MeasurementInput {
            title: title.into(),
            notes: notes.into(),
            sample_rate_hz: 48_000,
            samples: vec![1.0, 0.5, 0.25],
            start_time_s: 0.0,
            spl_offset_db: None,
            source_info: None,
            computed: false,
        }
    }

    const MEASURED_MS: i64 = 1_704_164_645_000;

    /// An mdat with these `(title, notes)`, measured at [`MEASURED_MS`].
    fn mdat(labels: &[(&str, &str)]) -> Vec<u8> {
        let items = labels
            .iter()
            .map(|(title, notes)| measurement(title, notes))
            .collect::<Vec<_>>();
        secs_mdat::build(
            &items,
            secs_mdat::TEMPLATE,
            None,
            MEASURED_MS,
            &mut || 1,
            &secs_compute::Context::serial(),
        )
        .unwrap()
    }

    /// Whether an unrelated project's save keeps an mdat with these `(title, notes)`.
    fn kept(name: &str, labels: &[(&str, &str)]) -> bool {
        kept_bytes(name, &mdat(labels))
    }

    fn kept_bytes(name: &str, bytes: &[u8]) -> bool {
        kept_after_import(name, bytes, None)
    }

    /// The same for a project whose L at position 3 was imported with `source`.
    fn kept_after_import(name: &str, bytes: &[u8], source: Option<SourceInfo>) -> bool {
        let path = std::env::temp_dir().join(format!(
            "secs-service-side-mdat-{name}-{}.mdat",
            std::process::id()
        ));
        std::fs::write(&path, bytes).unwrap();
        let sources = source
            .map(|source| (3, BTreeMap::from([("L".to_owned(), Arc::new(source))])))
            .into_iter()
            .collect();
        let kept = must_keep(&path, &[], &sources);
        std::fs::remove_file(path).unwrap();
        kept
    }

    #[test]
    fn only_a_file_whose_every_measurement_secs_labelled_is_a_side_mdat_td274() {
        let own = ("L_P1", "SECS · 위치 1 · 원 측정");
        let with_source = (
            "SW1_P12",
            "SECS · 위치 12 · 원 측정\n\n[원 측정 메모]\nmic at the sofa",
        );
        assert!(!kept("own", &[own, with_source]));

        // A sweep added to the file in REW.
        assert!(kept("added", &[own, ("Sub sweep", "")]));
        // A measurement of the file renamed or annotated in REW.
        assert!(kept("renamed", &[own, ("sofa left", own.1)]));
        assert!(kept(
            "annotated",
            &[("L_P1", "SECS · 위치 1 · 원 측정, door open")]
        ));
        assert!(kept("moved", &[("L_P2", own.1)]));
        // SECS's own correction export is not the project's side mdat.
        assert!(kept(
            "export",
            &[(
                "01_L_1 보정 전(원 측정)",
                "SECS · 청취 위치 1 · 원 측정 그대로(필터 없음)"
            )]
        ));
        assert!(kept_bytes("not-an-mdat", b"not an mdat"));
    }

    /// Every measurement SECS makes at a position carries the same notes, so
    /// notes alone would take any side mdat for the one that was imported.
    #[test]
    fn only_the_file_a_measurement_came_from_is_its_source_td274() {
        let notes = "SECS · 위치 1 · 원 측정";
        let bytes = mdat(&[("L_P1", notes), ("R_P1", notes)]);
        let imported = |date| SourceInfo {
            notes: Some(notes.into()),
            date: Some(SourceDate::Int(date)),
            ..SourceInfo::default()
        };
        assert!(kept_after_import(
            "source",
            &bytes,
            Some(imported(MEASURED_MS))
        ));
        let another = imported(MEASURED_MS - 1);
        assert!(!kept_after_import("not-the-source", &bytes, Some(another)));
    }

    #[test]
    fn every_side_mdat_upstream_wrote_is_recognised_td274() {
        let mut fixtures = secs_oracle::Fixture::all("service_mdat", "file_");
        fixtures.push(secs_oracle::Fixture::load(
            "service_mdat",
            "side_multi_unplanned",
        ));
        for fixture in fixtures {
            let bytes = fixture.blob(&fixture.outputs()["side_mdat"]);
            assert!(!kept_bytes("upstream", &bytes), "{}", fixture.id);
        }
    }
}
