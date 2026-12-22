//! Whose file `<project>.mdat` is.
//!
//! Saving a project writes its measurements beside it under the project's
//! name, which is also the name a user's own REW file often has. The save may
//! replace only a file that SECS wrote, so the labels SECS gives those
//! measurements and the check that recognises them live together here
//! (docs/DEVIATIONS.md F25).

use std::collections::BTreeSet;
use std::path::Path;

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
/// `path` as it is.
///
/// Three files are kept: one with a measurement SECS did not label (REW's own,
/// or a side mdat a sweep was added to), one that cannot be read as an mdat,
/// and a side mdat this project was imported from only in part, since moving
/// that one file is how measurements travel without their project. Nothing at
/// `path`, or a folder there, is not a file to keep; writing over a folder
/// fails by itself.
pub(crate) fn must_keep(path: &Path, records: &[MeasurementRecord]) -> bool {
    if !path.is_file() {
        return false;
    }
    let labels = secs_project::read_bounded(path, MDAT_FILE_LIMIT, "mdat")
        .ok()
        .and_then(|bytes| secs_mdat::measurement_labels(&bytes, &Default::default()).ok())
        .unwrap_or_default();
    if labels.is_empty() || !labels.iter().all(|(title, notes)| is_ours(title, notes)) {
        return true;
    }
    let file = crate::measurement_file::file_name(path);
    let imported = records
        .iter()
        .any(|record| record.source.values().any(|source| *source == file));
    let written = records
        .iter()
        .flat_map(|record| {
            let measured = record.ir.iter().filter(|(_, wav)| !wav.is_empty());
            measured.map(|(role, _)| title(role, record.pos))
        })
        .collect::<BTreeSet<_>>();
    imported && labels.iter().any(|(title, _)| !written.contains(title))
}

fn is_ours(measurement_title: &str, measurement_notes: &str) -> bool {
    let Some((role, position)) = measurement_title.rsplit_once("_P") else {
        return false;
    };
    let Ok(position) = position.parse::<i64>() else {
        return false;
    };
    // Exactly the text SECS writes: words added after it are the user's.
    measurement_title == title(role, position)
        && measurement_notes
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

    /// Whether an unrelated project's save keeps an mdat with these `(title, notes)`.
    fn kept(name: &str, labels: &[(&str, &str)]) -> bool {
        let items = labels
            .iter()
            .map(|(title, notes)| measurement(title, notes))
            .collect::<Vec<_>>();
        let bytes = secs_mdat::build(
            &items,
            secs_mdat::TEMPLATE,
            None,
            0,
            &mut || 1,
            &secs_compute::Context::serial(),
        )
        .unwrap();
        kept_bytes(name, &bytes)
    }

    fn kept_bytes(name: &str, bytes: &[u8]) -> bool {
        let path = std::env::temp_dir().join(format!(
            "secs-service-side-mdat-{name}-{}.mdat",
            std::process::id()
        ));
        std::fs::write(&path, bytes).unwrap();
        let kept = must_keep(&path, &[]);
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
