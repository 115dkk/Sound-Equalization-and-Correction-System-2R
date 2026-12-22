use std::path::{Path, PathBuf};

use secs_project::PyJson;
use secs_types::ipc::{ExportFolderResult, ExportFolderSetParams, ExportKind, IpcError};

const EXPORT_KINDS: [ExportKind; 6] = [
    ExportKind::CamillaDsp,
    ExportKind::StagedMdat,
    ExportKind::BeforeAfterMdat,
    ExportKind::FilterText,
    ExportKind::EqualizerApo,
    ExportKind::Convolution,
];

/// Facts that differ by export kind and are shared by planning, naming, and the CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExportKindFacts {
    /// The serialized `ExportKind` name and manifest value.
    pub(crate) kind_name: &'static str,
    /// The CLI spelling and deterministic-run folder name.
    pub(crate) cli_name: &'static str,
    /// Whether this kind exports a DSP filter design.
    pub(crate) is_filter: bool,
    /// Whether this kind has a design name, supplied or derived from the mode.
    pub(crate) needs_design_name: bool,
    /// Whether this kind writes `secs-design.json`.
    pub(crate) writes_manifest: bool,
    /// Whether this kind writes REW mdat at the design rate.
    pub(crate) is_mdat: bool,
    /// Whether `mdat_scope` is a valid request parameter.
    pub(crate) accepts_mdat_scope: bool,
    /// Whether CamillaDSP device parameters are valid.
    pub(crate) accepts_camilla_devices: bool,
    /// Whether extra output rates are valid.
    pub(crate) accepts_extra_rates: bool,
    /// Whether system-stage Equalizer APO outputs are collected.
    pub(crate) collects_eqapo_outputs: bool,
    /// Whether the timestamped folder contains a `camilladsp` child.
    pub(crate) nests_camilladsp: bool,
}

const CAMILLA_DSP: ExportKindFacts = ExportKindFacts {
    kind_name: "camilla_dsp",
    cli_name: "camilla-dsp",
    is_filter: true,
    needs_design_name: true,
    writes_manifest: true,
    is_mdat: false,
    accepts_mdat_scope: false,
    accepts_camilla_devices: true,
    accepts_extra_rates: false,
    collects_eqapo_outputs: false,
    nests_camilladsp: true,
};
const STAGED_MDAT: ExportKindFacts = ExportKindFacts {
    kind_name: "staged_mdat",
    cli_name: "staged-mdat",
    is_filter: false,
    needs_design_name: false,
    writes_manifest: false,
    is_mdat: true,
    accepts_mdat_scope: false,
    accepts_camilla_devices: false,
    accepts_extra_rates: false,
    collects_eqapo_outputs: false,
    nests_camilladsp: false,
};
const BEFORE_AFTER_MDAT: ExportKindFacts = ExportKindFacts {
    kind_name: "before_after_mdat",
    cli_name: "before-after-mdat",
    is_filter: false,
    needs_design_name: false,
    writes_manifest: false,
    is_mdat: true,
    accepts_mdat_scope: true,
    accepts_camilla_devices: false,
    accepts_extra_rates: false,
    collects_eqapo_outputs: false,
    nests_camilladsp: false,
};
const FILTER_TEXT: ExportKindFacts = ExportKindFacts {
    kind_name: "filter_text",
    cli_name: "filter-text",
    is_filter: true,
    needs_design_name: true,
    writes_manifest: true,
    is_mdat: false,
    accepts_mdat_scope: false,
    accepts_camilla_devices: false,
    accepts_extra_rates: false,
    collects_eqapo_outputs: false,
    nests_camilladsp: false,
};
const EQUALIZER_APO: ExportKindFacts = ExportKindFacts {
    kind_name: "equalizer_apo",
    cli_name: "equalizer-apo",
    is_filter: true,
    needs_design_name: true,
    writes_manifest: true,
    is_mdat: false,
    accepts_mdat_scope: false,
    accepts_camilla_devices: false,
    accepts_extra_rates: false,
    collects_eqapo_outputs: true,
    nests_camilladsp: false,
};
const CONVOLUTION: ExportKindFacts = ExportKindFacts {
    kind_name: "convolution",
    cli_name: "convolution",
    is_filter: true,
    needs_design_name: true,
    writes_manifest: true,
    is_mdat: false,
    accepts_mdat_scope: false,
    accepts_camilla_devices: false,
    accepts_extra_rates: true,
    collects_eqapo_outputs: false,
    nests_camilladsp: false,
};

pub(crate) fn kind_facts(kind: ExportKind) -> &'static ExportKindFacts {
    match kind {
        ExportKind::CamillaDsp => &CAMILLA_DSP,
        ExportKind::StagedMdat => &STAGED_MDAT,
        ExportKind::BeforeAfterMdat => &BEFORE_AFTER_MDAT,
        ExportKind::FilterText => &FILTER_TEXT,
        ExportKind::EqualizerApo => &EQUALIZER_APO,
        ExportKind::Convolution => &CONVOLUTION,
    }
}

/// Iterates over every export kind and its CLI spelling in wire order.
pub fn export_kinds() -> impl ExactSizeIterator<Item = (ExportKind, &'static str)> {
    EXPORT_KINDS
        .into_iter()
        .map(|kind| (kind, kind_facts(kind).cli_name))
}

impl ExportKindFacts {
    /// The timestamped-folder tag from the generated service rules.
    pub(crate) fn folder_tag(self) -> &'static str {
        secs_types::rules::EXPORT_FOLDER_TAGS
            .iter()
            .find_map(|&(kind, tag)| (kind == self.kind_name).then_some(tag))
            .expect("every export kind has a folder tag")
    }
}

use crate::{LocalTime, Service, lock};

impl Service {
    pub(crate) fn export_folder_get(&self) -> Result<ExportFolderResult, IpcError> {
        let session = lock(&self.session);
        match session.require() {
            Ok(open) => self.shown_export_folder(Some(open)),
            Err(crate::ServiceError::ProjectNotOpen) => self.shown_export_folder(None),
            Err(error) => Err(error.into()),
        }
    }

    fn shown_export_folder(
        &self,
        open: Option<&crate::session::OpenProject>,
    ) -> Result<ExportFolderResult, IpcError> {
        if let Some(folder) = open.and_then(|open| stored_folder(open.project())) {
            return Ok(ExportFolderResult {
                folder: folder.to_owned(),
                stored: true,
            });
        }
        let folder = self.default_export_folder(open.map(|open| open.path.as_path()))?;
        Ok(ExportFolderResult {
            folder: folder.to_string_lossy().into_owned(),
            stored: false,
        })
    }

    pub(crate) fn export_folder_set(
        &self,
        params: ExportFolderSetParams,
    ) -> Result<ExportFolderResult, IpcError> {
        refuse_relative(&params.folder)?;
        let mut session = lock(&self.session);
        let open = session.require_mut()?;
        open.edit(|project| set_stored_folder(project, &params.folder));
        self.shown_export_folder(Some(open))
    }

    pub(crate) fn resolved_export_base_for(
        &self,
        open: &crate::session::OpenProject,
    ) -> Result<PathBuf, IpcError> {
        if let Some(folder) = stored_folder(open.project()) {
            return Ok(PathBuf::from(folder));
        }
        self.default_export_folder(Some(&open.path))
    }

    /// Beside the project, or below the user's documents without one.
    fn default_export_folder(&self, project_path: Option<&Path>) -> Result<PathBuf, IpcError> {
        let date = (self.deps.clock)().date();
        Ok(match project_path {
            Some(project) => project
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("SECS_export")
                .join(format!(
                    "{date} {}",
                    project
                        .file_stem()
                        .and_then(|value| value.to_str())
                        .unwrap_or("project")
                )),
            None => self
                .deps
                .host
                .home_dir()?
                .join("Documents")
                .join("SECS_export")
                .join(date),
        })
    }
}

/// Derives a kind's timestamped destination below an export base.
pub fn kind_folder(
    base: &Path,
    kind: ExportKind,
    mimo: bool,
    mode: &str,
    now: LocalTime,
) -> PathBuf {
    let facts = kind_facts(kind);
    let folder = timestamped_folder(base, facts.folder_tag(), mimo, mode, now);
    if facts.nests_camilladsp {
        folder.join("camilladsp")
    } else {
        folder
    }
}

/// Derives the timestamped mdat destination below an export base.
pub fn mdat_folder(base: &Path, mimo: bool, mode: &str, now: LocalTime) -> PathBuf {
    kind_folder(base, ExportKind::BeforeAfterMdat, mimo, mode, now)
}

/// Derives the timestamped original-measurement mdat destination below an export base.
pub fn measurement_mdat_folder(base: &Path, now: LocalTime) -> PathBuf {
    base.join(format!("SECS_mdat_measurements_{}", now.stamp()))
}

/// Derives the timestamped CamillaDSP destination below an export base.
pub fn camilladsp_folder(base: &Path, mimo: bool, mode: &str, now: LocalTime) -> PathBuf {
    kind_folder(base, ExportKind::CamillaDsp, mimo, mode, now)
}

/// Derives the timestamped filter-text destination below an export base.
pub fn text_folder(base: &Path, mimo: bool, mode: &str, now: LocalTime) -> PathBuf {
    kind_folder(base, ExportKind::FilterText, mimo, mode, now)
}

/// Derives the timestamped Equalizer APO destination below an export base.
pub fn eqapo_folder(base: &Path, mimo: bool, mode: &str, now: LocalTime) -> PathBuf {
    kind_folder(base, ExportKind::EqualizerApo, mimo, mode, now)
}

/// Derives the timestamped complete-convolution destination below an export base.
pub fn convolution_folder(base: &Path, mimo: bool, mode: &str, now: LocalTime) -> PathBuf {
    kind_folder(base, ExportKind::Convolution, mimo, mode, now)
}

fn timestamped_folder(base: &Path, kind: &str, mimo: bool, mode: &str, now: LocalTime) -> PathBuf {
    let what = if mimo { "RC_BA_MIMO" } else { "RC_BA" };
    base.join(format!("SECS_{kind}_{what}_{mode}_{}", now.stamp()))
}

/// Refuses an export folder that would be read against the process's working
/// directory. An empty one stands for the default folder.
pub(crate) fn refuse_relative(folder: &str) -> Result<(), IpcError> {
    if folder.is_empty() || Path::new(folder).is_absolute() {
        return Ok(());
    }
    Err(
        IpcError::invalid("folder", "export folder must be an absolute path")
            .with_param("reason", "relative_folder"),
    )
}

/// The project's own export folder. One that is not absolute here, such as
/// `D:\exports` in a project opened on Linux, counts as none stored.
fn stored_folder(project: &secs_project::Project) -> Option<&str> {
    project
        .extra
        .iter()
        .find(|(key, _)| key == "export")
        .and_then(|(_, value)| value.get("folder"))
        .and_then(|value| match value {
            PyJson::Str(value) if Path::new(value).is_absolute() => Some(value.as_str()),
            _ => None,
        })
}

fn set_stored_folder(project: &mut secs_project::Project, folder: &str) {
    let export = if let Some((_, value)) = project.extra.iter_mut().find(|(key, _)| key == "export")
    {
        value
    } else {
        project
            .extra
            .push(("export".into(), PyJson::Object(Vec::new())));
        &mut project.extra.last_mut().expect("just inserted").1
    };
    if !matches!(export, PyJson::Object(_)) {
        *export = PyJson::Object(Vec::new());
    }
    let PyJson::Object(fields) = export else {
        unreachable!()
    };
    if let Some((_, value)) = fields.iter_mut().find(|(key, _)| key == "folder") {
        *value = PyJson::Str(folder.to_owned());
    } else {
        fields.push(("folder".into(), PyJson::Str(folder.to_owned())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_uses_the_rule_folder_tag_and_its_single_fact_row() {
        let expected = [
            (
                ExportKind::CamillaDsp,
                "camilla_dsp",
                "camilla-dsp",
                true,
                true,
            ),
            (
                ExportKind::StagedMdat,
                "staged_mdat",
                "staged-mdat",
                false,
                false,
            ),
            (
                ExportKind::BeforeAfterMdat,
                "before_after_mdat",
                "before-after-mdat",
                false,
                false,
            ),
            (
                ExportKind::FilterText,
                "filter_text",
                "filter-text",
                true,
                true,
            ),
            (
                ExportKind::EqualizerApo,
                "equalizer_apo",
                "equalizer-apo",
                true,
                true,
            ),
            (
                ExportKind::Convolution,
                "convolution",
                "convolution",
                true,
                true,
            ),
        ];
        // A variant left out of `EXPORT_KINDS` would be missing from the results
        // summary and the CLI without an error. serde names every variant when
        // it meets one it does not know.
        let unknown = serde_json::from_str::<ExportKind>("\"\"")
            .unwrap_err()
            .to_string();
        let variants = unknown.split('`').skip(3).step_by(2).collect::<Vec<_>>();
        assert_eq!(
            EXPORT_KINDS.map(|kind| kind_facts(kind).kind_name)[..],
            variants
        );
        assert_eq!(EXPORT_KINDS, expected.map(|(kind, ..)| kind));
        for (kind, kind_name, cli_name, is_filter, writes_manifest) in expected {
            let facts = kind_facts(kind);
            assert_eq!(facts.kind_name, kind_name);
            assert_eq!(facts.cli_name, cli_name);
            assert_eq!(facts.is_filter, is_filter);
            assert_eq!(facts.needs_design_name, is_filter);
            assert_eq!(facts.writes_manifest, writes_manifest);
            assert!(
                secs_types::rules::EXPORT_FOLDER_TAGS.contains(&(kind_name, facts.folder_tag()))
            );
        }
    }

    #[test]
    fn measurement_mdat_folder_uses_its_own_timestamped_name() {
        let now = LocalTime {
            year: 2024,
            month: 1,
            day: 2,
            hour: 3,
            minute: 4,
            second: 5,
        };
        assert_eq!(
            measurement_mdat_folder(Path::new("exports"), now),
            PathBuf::from("exports/SECS_mdat_measurements_20240102-030405")
        );
    }
}
