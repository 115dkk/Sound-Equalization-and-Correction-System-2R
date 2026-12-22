use std::fs;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};

use secs_graph::{ExportGraph, LfeChoice};
use secs_types::chain::{MimoFilter, MimoPaths, SignalChain};
use secs_types::ipc::ExportKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fs::is_link_or_junction;
use crate::{APP_NAME, LogLevel, LogSink};

pub(crate) const MANIFEST_NAME: &str = "secs-design.json";
const INDEX_NAME: &str = "designs.json";
#[cfg(test)]
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, thiserror::Error)]
pub(crate) enum DesignExportError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Graph(#[from] secs_graph::GraphError),
    #[error(
        "could not install replacement: {install}; could not restore backup {backup}: {restore}"
    )]
    Rollback {
        backup: PathBuf,
        install: std::io::Error,
        restore: std::io::Error,
    },
    #[error("timestamp is outside the RFC 3339 range")]
    Timestamp,
}

#[derive(Debug, Clone)]
pub(crate) struct DesignMetadata {
    pub design_name: String,
    pub project_name: Option<String>,
    pub app_version: String,
    pub created_utc: String,
    pub export_kind: ExportKind,
    pub mode: String,
    pub latency_ms: f64,
    pub output_rate: u32,
    pub output_rate_auto: bool,
    pub graph: ExportGraph,
    pub bypass_config: Option<String>,
}

#[derive(Serialize)]
struct Manifest<'a> {
    schema: u32,
    design_id: &'a str,
    design_name: &'a str,
    project_name: Option<&'a str>,
    app: App<'a>,
    upstream: Upstream<'a>,
    created_utc: &'a str,
    export_kind: &'static str,
    mode: &'a str,
    latency_ms: f64,
    stages: Stages,
    sample_rate: u32,
    design_sample_rate: u32,
    output_rate_auto: bool,
    inputs: &'a [String],
    outputs: &'a [String],
    headroom_db: f64,
    bypass_config: Option<&'a str>,
    files: Vec<FileRecord>,
}

#[derive(Serialize)]
struct App<'a> {
    name: &'a str,
    version: &'a str,
}

#[derive(Serialize)]
struct Upstream<'a> {
    repository: &'a str,
    commit: &'a str,
}

#[derive(Serialize)]
struct Stages {
    rc: bool,
    ba: bool,
    xo: bool,
    mimo: &'static str,
}

#[derive(Serialize)]
struct FileRecord {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct DesignIndexEntry {
    design_name: String,
    design_id: String,
    export_kind: String,
    folder: String,
    created_utc: String,
    mode: String,
    mimo: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DesignManifest {
    pub design_id: String,
    design_name: Option<String>,
    export_kind: Option<String>,
    created_utc: Option<String>,
    mode: Option<String>,
    stages: Option<ManifestStages>,
}

#[derive(Debug)]
struct ManifestIndexFields {
    design_name: String,
    design_id: String,
    export_kind: String,
    created_utc: String,
    mode: String,
    stages: ManifestStages,
}

#[derive(Debug, Deserialize)]
struct ManifestStages {
    mimo: String,
}

impl DesignManifest {
    fn into_index_fields(self) -> Result<ManifestIndexFields, &'static str> {
        Ok(ManifestIndexFields {
            design_name: self.design_name.ok_or("missing design_name")?,
            design_id: self.design_id,
            export_kind: self.export_kind.ok_or("missing export_kind")?,
            created_utc: self.created_utc.ok_or("missing created_utc")?,
            mode: self.mode.ok_or("missing mode")?,
            stages: self.stages.ok_or("missing stages")?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DesignFolderState {
    Design,
    Missing,
    Unsafe,
    ManifestNotFile,
}

pub(crate) fn design_folder_state(folder: &Path) -> std::io::Result<DesignFolderState> {
    let metadata = match fs::symlink_metadata(folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DesignFolderState::Missing);
        }
        Err(error) => return Err(error),
    };
    if is_link_or_junction(&metadata) || !metadata.is_dir() {
        return Ok(DesignFolderState::Unsafe);
    }
    let manifest = folder.join(MANIFEST_NAME);
    let metadata = match fs::symlink_metadata(&manifest) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DesignFolderState::Missing);
        }
        Err(error) => return Err(error),
    };
    if is_link_or_junction(&metadata) {
        return Ok(DesignFolderState::Unsafe);
    }
    if !metadata.is_file() {
        return Ok(DesignFolderState::ManifestNotFile);
    }
    Ok(DesignFolderState::Design)
}

pub(crate) fn read_manifest(folder: &Path) -> Result<Option<DesignManifest>, DesignExportError> {
    if design_folder_state(folder)? != DesignFolderState::Design {
        return Ok(None);
    }
    let bytes = fs::read(folder.join(MANIFEST_NAME))?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

pub(crate) fn design_id(
    chain: &SignalChain,
    mimo: Option<&MimoPaths>,
) -> Result<String, serde_json::Error> {
    secs_graph::design::design_id(chain, mimo, LfeChoice::DOLBY)
}

pub(crate) fn validate_design_name(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(value) = value else { return Ok(None) };
    let value = value.trim();
    let count = value.chars().count();
    if !(1..=secs_types::rules::DESIGN_NAME_MAX_CHARS).contains(&count) {
        return Err("design_name_length".into());
    }
    if value.chars().any(char::is_control) {
        return Err("design_name_control".into());
    }
    if value
        .chars()
        .any(|ch| secs_types::rules::DESIGN_NAME_FORBIDDEN.contains(ch))
    {
        return Err("design_name_character".into());
    }
    if value.ends_with(['.', ' ']) {
        return Err("design_name_trailing".into());
    }
    let stem = value
        .split('.')
        .next()
        .unwrap_or(value)
        .to_ascii_uppercase();
    let reserved = secs_types::rules::DESIGN_NAME_RESERVED.contains(&stem.as_str());
    if reserved {
        return Err("design_name_reserved".into());
    }
    Ok(Some(value.to_owned()))
}

pub(crate) fn created_utc(unix_ms: i64) -> Result<String, DesignExportError> {
    crate::clock::utc_rfc3339_millis(unix_ms).ok_or(DesignExportError::Timestamp)
}

pub(crate) fn named_folder(base: &Path, kind: ExportKind, name: &str) -> PathBuf {
    base.join(format!(
        "SECS_{}_{}",
        crate::export_folder::kind_facts(kind).kind_name,
        name
    ))
}

pub(crate) fn staging_folder(destination: &Path) -> PathBuf {
    secs_graph::files::staging_folder(destination)
}

/// Owns a staging folder the service made for one export or apply. Installing
/// the bundle renames the folder away; what is still there when the job ends,
/// on whichever path, is removed (audit #266 TD-311).
pub(crate) struct StagingGuard {
    folder: PathBuf,
    log: LogSink,
}

impl StagingGuard {
    pub(crate) fn new(folder: PathBuf, log: LogSink) -> Self {
        Self { folder, log }
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        match fs::remove_dir_all(&self.folder) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => (self.log)(
                LogLevel::Warn,
                "export",
                &format!(
                    "could not remove staging folder {}: {error}",
                    self.folder.display()
                ),
            ),
        }
    }
}

#[cfg(test)]
pub(crate) fn replace_folder(staged: &Path, destination: &Path) -> Result<(), DesignExportError> {
    replace_folder_with_log(staged, destination, &crate::Deps::default().log)
}

pub(crate) fn replace_folder_with_log(
    staged: &Path,
    destination: &Path,
    log: &LogSink,
) -> Result<(), DesignExportError> {
    replace_folder_using(
        staged,
        destination,
        log,
        |from, to| fs::rename(from, to),
        |path| fs::remove_dir_all(path),
    )
}

fn replace_folder_using<R, D>(
    staged: &Path,
    destination: &Path,
    log: &LogSink,
    mut rename: R,
    mut remove: D,
) -> Result<(), DesignExportError>
where
    R: FnMut(&Path, &Path) -> std::io::Result<()>,
    D: FnMut(&Path) -> std::io::Result<()>,
{
    if !destination.exists() {
        rename(staged, destination)?;
        return Ok(());
    }
    let backup = secs_graph::files::backup_folder(destination);
    rename(destination, &backup)?;
    if let Err(install) = rename(staged, destination) {
        return match rename(&backup, destination) {
            Ok(()) => Err(install.into()),
            Err(restore) => Err(DesignExportError::Rollback {
                backup,
                install,
                restore,
            }),
        };
    }
    if let Err(error) = remove(&backup) {
        log(
            LogLevel::Warn,
            "export",
            &format!(
                "could not remove replaced design backup {}: {error}",
                backup.display()
            ),
        );
    }
    Ok(())
}

/// Writes the design manifest of the bundle at `folder`: `files` are the paths
/// this export installed there, relative to it. An unnamed export can go to a
/// folder that holds other files, so the folder itself does not say what
/// belongs to the design. Reading every exported file back is where this
/// step's time goes, so non-empty work is reported as `export.manifest` through
/// the compute context.
pub(crate) fn write_manifest(
    folder: &Path,
    files: &[PathBuf],
    metadata: &DesignMetadata,
    ctx: &secs_compute::Context,
) -> Result<(PathBuf, String), DesignExportError> {
    let graph = &metadata.graph;
    let design_id = design_id(graph.chain(), graph.mimo())?;
    let headroom_db = (secs_graph::headroom_db(graph.plan())? * 2.0).ceil() / 2.0;
    let mimo = match graph.mimo() {
        None => "none",
        Some(paths) if paths.paths.is_empty() => "none",
        Some(paths)
            if paths.paths.iter().any(|path| {
                matches!(
                    path.filter,
                    MimoFilter::Fir { .. } | MimoFilter::FirLowRate { .. }
                )
            }) =>
        {
            "fir"
        }
        Some(_) => "iir",
    };
    let stages = Stages {
        rc: graph
            .chain()
            .mains
            .iter()
            .any(|main| !main.input_peq.is_empty() || main.fir.as_slice() != [1.0]),
        ba: !graph.chain().subs.is_empty(),
        xo: graph
            .chain()
            .mains
            .iter()
            .any(|main| main.xo_hz.is_some_and(|hz| hz != 0.0)),
        mimo,
    };
    let mut files = record_files(folder, files, ctx)?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let source = crate::upstream();
    let manifest = Manifest {
        schema: 1,
        design_id: &design_id,
        design_name: &metadata.design_name,
        project_name: metadata.project_name.as_deref(),
        app: App {
            name: APP_NAME,
            version: &metadata.app_version,
        },
        upstream: Upstream {
            repository: &source.repository,
            commit: &source.commit,
        },
        created_utc: &metadata.created_utc,
        export_kind: crate::export_folder::kind_facts(metadata.export_kind).kind_name,
        mode: &metadata.mode,
        latency_ms: metadata.latency_ms,
        stages,
        sample_rate: metadata.output_rate,
        design_sample_rate: 48_000,
        output_rate_auto: metadata.output_rate_auto,
        inputs: &graph.plan().inputs,
        outputs: &graph.plan().outputs,
        headroom_db,
        bypass_config: metadata.bypass_config.as_deref(),
        files,
    };
    let mut bytes = serde_json::to_vec_pretty(&manifest)?;
    bytes.push(b'\n');
    let path = folder.join(MANIFEST_NAME);
    secs_types::fs::write_atomic_bytes(&path, &bytes)?;
    Ok((path, design_id))
}

fn record_files(
    folder: &Path,
    files: &[PathBuf],
    ctx: &secs_compute::Context,
) -> Result<Vec<FileRecord>, DesignExportError> {
    let total = u64::try_from(files.len()).expect("manifest file count fits in u64");
    let progress =
        (total != 0).then(|| ctx.stage(secs_types::rules::stage::EXPORT_MANIFEST, total));
    let mut out = Vec::with_capacity(files.len());
    for (index, path) in files.iter().enumerate() {
        let bytes = fs::read(folder.join(path))?;
        out.push(FileRecord {
            path: path.to_string_lossy().replace('\\', "/"),
            bytes: bytes.len() as u64,
            sha256: Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        });
        if let Some(progress) = &progress {
            progress.set(u64::try_from(index + 1).expect("manifest file index fits in u64"));
        }
    }
    Ok(out)
}

/// The design index of the exports below `base`.
pub(crate) fn index_path(base: &Path) -> PathBuf {
    base.join(INDEX_NAME)
}

#[cfg(test)]
pub(crate) fn rebuild_index(base: &Path) -> Result<PathBuf, DesignExportError> {
    rebuild_index_with_log(base, &crate::Deps::default().log)
}

pub(crate) fn rebuild_index_with_log(
    base: &Path,
    log: &LogSink,
) -> Result<PathBuf, DesignExportError> {
    rebuild_index_from(base, None, log)
}

#[cfg(test)]
pub(crate) fn rebuild_index_selected(
    base: &Path,
    selected: &Path,
) -> Result<PathBuf, DesignExportError> {
    rebuild_index_selected_with_log(base, selected, &crate::Deps::default().log)
}

pub(crate) fn rebuild_index_selected_with_log(
    base: &Path,
    selected: &Path,
    log: &LogSink,
) -> Result<PathBuf, DesignExportError> {
    rebuild_index_from(base, Some(selected), log)
}

fn rebuild_index_from(
    base: &Path,
    selected: Option<&Path>,
    log: &LogSink,
) -> Result<PathBuf, DesignExportError> {
    const MAX_DEPTH: usize = 4;

    fn warn(log: &LogSink, line: String) {
        log(LogLevel::Warn, "export", &line);
    }

    fn manifest_entry(
        base: &Path,
        at: &Path,
        skip_unreadable: bool,
        log: &LogSink,
    ) -> Result<Option<DesignIndexEntry>, DesignExportError> {
        let manifest = match read_manifest(at) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => return Ok(None),
            Err(DesignExportError::Json(error)) => {
                warn(
                    log,
                    format!(
                        "could not parse design manifest {}; skipping it: {error}",
                        at.join(MANIFEST_NAME).display()
                    ),
                );
                return Ok(None);
            }
            Err(error) if skip_unreadable => {
                warn(
                    log,
                    format!(
                        "could not read design folder {}; skipping it: {error}",
                        at.display()
                    ),
                );
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let fields = match manifest.into_index_fields() {
            Ok(fields) => fields,
            Err(error) => {
                warn(
                    log,
                    format!(
                        "could not parse design manifest {}; skipping it: {error}",
                        at.join(MANIFEST_NAME).display()
                    ),
                );
                return Ok(None);
            }
        };
        let folder = at.strip_prefix(base).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "selected index folder is outside its base",
            )
        })?;
        Ok(Some(DesignIndexEntry {
            design_name: fields.design_name,
            design_id: fields.design_id,
            export_kind: fields.export_kind,
            folder: folder.to_string_lossy().replace('\\', "/"),
            created_utc: fields.created_utc,
            mode: fields.mode,
            mimo: fields.stages.mimo,
        }))
    }

    fn scan(
        base: &Path,
        at: &Path,
        depth: usize,
        out: &mut Vec<DesignIndexEntry>,
        skip_unreadable: bool,
        log: &LogSink,
    ) -> Result<(), DesignExportError> {
        let metadata = match fs::symlink_metadata(at) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) if skip_unreadable => {
                warn(
                    log,
                    format!(
                        "could not inspect design index folder {}; skipping it: {error}",
                        at.display()
                    ),
                );
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        if is_link_or_junction(&metadata) || !metadata.is_dir() {
            return Ok(());
        }
        if let Some(entry) = manifest_entry(base, at, skip_unreadable, log)? {
            out.push(entry);
            return Ok(());
        }
        if depth >= MAX_DEPTH {
            return Ok(());
        }
        let children = match fs::read_dir(at) {
            Ok(children) => children,
            Err(error) if skip_unreadable => {
                warn(
                    log,
                    format!(
                        "could not read design index folder {}; skipping it: {error}",
                        at.display()
                    ),
                );
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        for child in children {
            let child = match child {
                Ok(child) => child,
                Err(error) if skip_unreadable => {
                    warn(
                        log,
                        format!(
                            "could not read an entry under {}; skipping it: {error}",
                            at.display()
                        ),
                    );
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let path = child.path();
            if path
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.starts_with('.'))
            {
                continue;
            }
            scan(base, &path, depth + 1, out, skip_unreadable, log)?;
        }
        Ok(())
    }

    enum IndexedManifest {
        Current(DesignIndexEntry),
        Missing,
        Unsafe,
        Unreadable(String),
    }

    fn indexed_manifest(base: &Path, folder: &str) -> IndexedManifest {
        let relative = Path::new(folder);
        if relative.as_os_str().is_empty()
            || !relative
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
        {
            return IndexedManifest::Unsafe;
        }
        let mut at = base.to_owned();
        let mut components = relative.components().peekable();
        while let Some(component) = components.next() {
            let std::path::Component::Normal(component) = component else {
                return IndexedManifest::Unsafe;
            };
            at.push(component);
            if components.peek().is_none() {
                break;
            }
            let metadata = match fs::symlink_metadata(&at) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return IndexedManifest::Missing;
                }
                Err(error) => {
                    return IndexedManifest::Unreadable(format!(
                        "cannot inspect {}: {error}",
                        at.display()
                    ));
                }
            };
            if is_link_or_junction(&metadata) || !metadata.is_dir() {
                return IndexedManifest::Unsafe;
            }
        }
        let manifest_path = at.join(MANIFEST_NAME);
        match design_folder_state(&at) {
            Ok(DesignFolderState::Design) => {}
            Ok(DesignFolderState::Missing) => return IndexedManifest::Missing,
            Ok(DesignFolderState::Unsafe) => return IndexedManifest::Unsafe,
            Ok(DesignFolderState::ManifestNotFile) => {
                return IndexedManifest::Unreadable(format!(
                    "manifest is not a regular file: {}",
                    manifest_path.display()
                ));
            }
            Err(error) => {
                return IndexedManifest::Unreadable(format!(
                    "cannot inspect {}: {error}",
                    at.display()
                ));
            }
        }
        let manifest = match read_manifest(&at) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => return IndexedManifest::Missing,
            Err(error) => {
                return IndexedManifest::Unreadable(format!(
                    "cannot read {}: {error}",
                    manifest_path.display()
                ));
            }
        };
        let fields = match manifest.into_index_fields() {
            Ok(fields) => fields,
            Err(error) => {
                return IndexedManifest::Unreadable(format!(
                    "cannot parse {}: {error}",
                    manifest_path.display()
                ));
            }
        };
        IndexedManifest::Current(DesignIndexEntry {
            design_name: fields.design_name,
            design_id: fields.design_id,
            export_kind: fields.export_kind,
            folder: folder.replace('\\', "/"),
            created_utc: fields.created_utc,
            mode: fields.mode,
            mimo: fields.stages.mimo,
        })
    }

    fs::create_dir_all(base)?;
    let mut entries = Vec::new();
    if let Some(selected) = selected {
        if let Ok(bytes) = fs::read(index_path(base))
            && let Ok(existing) = serde_json::from_slice::<Vec<DesignIndexEntry>>(&bytes)
        {
            for entry in existing {
                match indexed_manifest(base, &entry.folder) {
                    IndexedManifest::Current(current) => entries.push(current),
                    IndexedManifest::Unreadable(error) => {
                        warn(
                            log,
                            format!(
                                "could not refresh indexed design {}; keeping its existing entry: {error}",
                                entry.folder
                            ),
                        );
                        entries.push(entry);
                    }
                    IndexedManifest::Missing | IndexedManifest::Unsafe => {}
                }
            }
        }
        let mut selected_entries = Vec::new();
        scan(base, selected, 0, &mut selected_entries, false, log)?;
        for selected in selected_entries {
            entries.retain(|entry| entry.folder != selected.folder);
            entries.push(selected);
        }
    } else {
        scan(base, base, 0, &mut entries, true, log)?;
    }
    entries.sort_by(|left, right| {
        right
            .created_utc
            .cmp(&left.created_utc)
            .then_with(|| left.folder.cmp(&right.folder))
    });
    let mut bytes = serde_json::to_vec_pretty(&entries)?;
    bytes.push(b'\n');
    let path = index_path(base);
    secs_types::fs::write_atomic_bytes(&path, &bytes)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use secs_types::chain::MainChannel;

    fn chain() -> SignalChain {
        SignalChain {
            sample_rate: 48_000,
            mains: vec![MainChannel {
                role: "L".into(),
                input_peq: vec![(80.0, 1.0, -2.0)],
                fir: vec![1.0, 0.25],
                gain_db: 0.0,
                polarity: None,
                delay_ms: 1.0,
                xo_hz: None,
                top_peq: Vec::new(),
                align_delay_ms: 0.0,
            }],
            subs: Vec::new(),
            sub_bus_peq: Vec::new(),
            main_extra_ms: 0.0,
            lift_ms: 0.0,
            latency_ms: 1.0,
        }
    }

    fn metadata() -> DesignMetadata {
        DesignMetadata {
            design_name: "Cinema".into(),
            project_name: Some("Room".into()),
            app_version: "test-version".into(),
            created_utc: "2024-01-02T03:04:05.000Z".into(),
            export_kind: ExportKind::EqualizerApo,
            mode: "mixed".into(),
            latency_ms: 1.0,
            output_rate: 48_000,
            output_rate_auto: false,
            graph: ExportGraph::build(&chain(), None, LfeChoice::DOLBY).unwrap(),
            bypass_config: None,
        }
    }

    #[test]
    fn design_folder_requires_a_real_folder_and_regular_manifest() {
        let root = std::env::temp_dir().join(format!(
            "secs-design-folder-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let real = root.join("real");
        let missing = root.join("missing");
        let manifest_directory = root.join("manifest-directory");
        let linked = root.join("linked");
        let linked_manifest = root.join("linked-manifest");
        let outside = root.join("outside");
        let outside_manifest = root.join("outside.json");
        fs::create_dir_all(&real).unwrap();
        fs::create_dir_all(&missing).unwrap();
        fs::create_dir_all(manifest_directory.join(MANIFEST_NAME)).unwrap();
        fs::create_dir_all(&linked_manifest).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(real.join(MANIFEST_NAME), br#"{"design_id":"real"}"#).unwrap();
        fs::write(outside.join(MANIFEST_NAME), br#"{"design_id":"outside"}"#).unwrap();
        fs::write(&outside_manifest, br#"{"design_id":"outside-file"}"#).unwrap();

        assert_eq!(
            design_folder_state(&real).unwrap(),
            DesignFolderState::Design
        );
        assert_eq!(read_manifest(&real).unwrap().unwrap().design_id, "real");
        assert_eq!(
            design_folder_state(&missing).unwrap(),
            DesignFolderState::Missing
        );
        assert_eq!(
            design_folder_state(&manifest_directory).unwrap(),
            DesignFolderState::ManifestNotFile
        );

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, &linked).unwrap();
            std::os::unix::fs::symlink(&outside_manifest, linked_manifest.join(MANIFEST_NAME))
                .unwrap();
            assert_eq!(
                design_folder_state(&linked).unwrap(),
                DesignFolderState::Unsafe
            );
            assert_eq!(
                design_folder_state(&linked_manifest).unwrap(),
                DesignFolderState::Unsafe
            );
        }
        #[cfg(windows)]
        {
            match std::os::windows::fs::symlink_dir(&outside, &linked) {
                Ok(()) => assert_eq!(
                    design_folder_state(&linked).unwrap(),
                    DesignFolderState::Unsafe
                ),
                Err(error) => eprintln!("skipping Windows directory-link half: {error}"),
            }
            match std::os::windows::fs::symlink_file(
                &outside_manifest,
                linked_manifest.join(MANIFEST_NAME),
            ) {
                Ok(()) => assert_eq!(
                    design_folder_state(&linked_manifest).unwrap(),
                    DesignFolderState::Unsafe
                ),
                Err(error) => eprintln!("skipping Windows manifest-link half: {error}"),
            }
        }

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rollback_failure_names_the_backup_folder_td198() {
        let root = std::env::temp_dir().join(format!(
            "secs-design-rollback-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let staged = root.join("staged");
        let destination = root.join("bundle");
        fs::create_dir_all(&staged).unwrap();
        fs::create_dir_all(&destination).unwrap();
        let mut calls = 0;
        let mut rollback_from = None;

        let result = replace_folder_using(
            &staged,
            &destination,
            &crate::Deps::default().log,
            |from, _to| {
                calls += 1;
                match calls {
                    1 => Ok(()),
                    2 => Err(std::io::Error::other("install failed")),
                    3 => {
                        rollback_from = Some(from.to_path_buf());
                        Err(std::io::Error::other("restore failed"))
                    }
                    _ => unreachable!(),
                }
            },
            |_| Ok(()),
        );
        let detail = result.err().map(|error| error.to_string());
        let backup = rollback_from.clone();
        let _ = fs::remove_dir_all(&root);

        let backup = backup.expect("rollback must use the backup folder");
        assert!(
            detail
                .unwrap()
                .contains(backup.file_name().unwrap().to_string_lossy().as_ref())
        );
    }

    #[test]
    fn backup_removal_failure_is_a_warning_not_a_job_error_td198() {
        let root = std::env::temp_dir().join(format!(
            "secs-design-backup-warning-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let staged = root.join("staged");
        let destination = root.join("bundle");
        fs::create_dir_all(&staged).unwrap();
        fs::create_dir_all(&destination).unwrap();
        let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log: LogSink = std::sync::Arc::new(move |level, scope, line| {
            sink.lock()
                .unwrap()
                .push((level, scope.to_owned(), line.to_owned()));
        });
        let mut removed = None;

        let result = replace_folder_using(
            &staged,
            &destination,
            &log,
            |_, _| Ok(()),
            |path| {
                removed = Some(path.to_path_buf());
                Err(std::io::Error::other("backup is busy"))
            },
        );
        let lines = lines.lock().unwrap().clone();
        let removed = removed.clone();
        let _ = fs::remove_dir_all(&root);

        assert!(result.is_ok());
        assert_eq!(lines.len(), 1);
        assert_eq!(
            (lines[0].0, lines[0].1.as_str()),
            (LogLevel::Warn, "export")
        );
        assert!(lines[0].2.contains(&removed.unwrap().display().to_string()));
    }

    #[test]
    fn named_design_manifest_replaces_bundle_hashes_files_and_rebuilds_index() {
        let base = std::env::temp_dir().join(format!(
            "secs-design-manifest-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&base).unwrap();
        let destination = named_folder(&base, ExportKind::EqualizerApo, "Cinema");
        let first = staging_folder(&destination);
        fs::create_dir_all(first.join("nested")).unwrap();
        fs::write(first.join("nested/a.txt"), b"first").unwrap();
        let (_, first_id) = write_manifest(
            &first,
            &["nested/a.txt".into()],
            &metadata(),
            &secs_compute::Context::serial(),
        )
        .unwrap();
        replace_folder(&first, &destination).unwrap();
        fs::write(base.join(INDEX_NAME), b"corrupt").unwrap();
        rebuild_index(&base).unwrap();

        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(destination.join(MANIFEST_NAME)).unwrap()).unwrap();
        assert_eq!(manifest["design_id"], first_id);
        assert_eq!(manifest["files"].as_array().unwrap().len(), 1);
        assert_eq!(manifest["files"][0]["path"], "nested/a.txt");
        assert_eq!(manifest["files"][0]["bytes"], 5);
        assert_eq!(
            manifest["files"][0]["sha256"],
            "a7937b64b8caa58f03721bb6bacf5c78cb235febe0e70b1b84cd99541461a08e"
        );

        let second = staging_folder(&destination);
        fs::create_dir_all(&second).unwrap();
        fs::write(second.join("new.txt"), b"second").unwrap();
        let (_, second_id) = write_manifest(
            &second,
            &["new.txt".into()],
            &metadata(),
            &secs_compute::Context::serial(),
        )
        .unwrap();
        assert_eq!(first_id, second_id);
        replace_folder(&second, &destination).unwrap();
        rebuild_index(&base).unwrap();
        assert!(!destination.join("nested/a.txt").exists());
        let index: Vec<DesignIndexEntry> =
            serde_json::from_slice(&fs::read(base.join(INDEX_NAME)).unwrap()).unwrap();
        assert_eq!(index.len(), 1);
        assert_eq!(index[0].design_name, "Cinema");
        assert_eq!(index[0].design_id, second_id);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn index_scan_reaches_a_named_design_below_four_container_folders() {
        let base = std::env::temp_dir().join(format!(
            "secs-design-index-depth-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let destination = base.join("exports/equalizer/room/current");
        fs::create_dir_all(&destination).unwrap();
        fs::write(
            destination.join(MANIFEST_NAME),
            br#"{
                "design_name":"Cinema","design_id":"depth","export_kind":"equalizer_apo",
                "created_utc":"2024-01-01T00:00:00.000Z","mode":"mixed","stages":{"mimo":"none"}
            }"#,
        )
        .unwrap();

        rebuild_index(&base).unwrap();
        let index: Vec<DesignIndexEntry> =
            serde_json::from_slice(&fs::read(base.join(INDEX_NAME)).unwrap()).unwrap();
        assert_eq!(index.len(), 1);
        assert_eq!(index[0].folder, "exports/equalizer/room/current");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn full_index_scan_skips_an_unreadable_sibling_manifest() {
        let base = std::env::temp_dir().join(format!(
            "secs-design-index-unreadable-full-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let readable = base.join("readable");
        let blocked = base.join("blocked");
        fs::create_dir_all(&readable).unwrap();
        fs::create_dir_all(&blocked).unwrap();
        let manifest = br#"{
            "design_name":"Cinema","design_id":"readable","export_kind":"equalizer_apo",
            "created_utc":"2024-01-01T00:00:00.000Z","mode":"mixed","stages":{"mimo":"none"}
        }"#;
        fs::write(readable.join(MANIFEST_NAME), manifest).unwrap();
        let blocked_manifest = blocked.join(MANIFEST_NAME);
        fs::write(&blocked_manifest, manifest).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&blocked_manifest, fs::Permissions::from_mode(0o000)).unwrap();
        }
        #[cfg(windows)]
        let locked = {
            use std::os::windows::fs::OpenOptionsExt as _;
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&blocked_manifest)
                .unwrap()
        };

        let rebuilt = rebuild_index(&base);

        #[cfg(windows)]
        drop(locked);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&blocked_manifest, fs::Permissions::from_mode(0o600)).unwrap();
        }
        rebuilt.unwrap();
        let index: Vec<DesignIndexEntry> =
            serde_json::from_slice(&fs::read(base.join(INDEX_NAME)).unwrap()).unwrap();
        assert_eq!(index.len(), 1);
        assert_eq!(index[0].folder, "readable");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn index_scan_does_not_follow_a_manifest_file_link() {
        let base = std::env::temp_dir().join(format!(
            "secs-design-index-manifest-link-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let destination = base.join("linked-manifest");
        let outside = base.with_extension("outside.json");
        fs::create_dir_all(&destination).unwrap();
        fs::write(
            &outside,
            br#"{
                "design_name":"Foreign","design_id":"outside","export_kind":"filter_text",
                "created_utc":"2024-01-01T00:00:00.000Z","mode":"mixed","stages":{"mimo":"none"}
            }"#,
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, destination.join(MANIFEST_NAME)).unwrap();
        #[cfg(windows)]
        if let Err(error) =
            std::os::windows::fs::symlink_file(&outside, destination.join(MANIFEST_NAME))
        {
            eprintln!("skipping Windows manifest link test: {error}");
            fs::remove_file(outside).unwrap();
            fs::remove_dir_all(base).unwrap();
            return;
        }

        rebuild_index(&base).unwrap();
        let index: Vec<DesignIndexEntry> =
            serde_json::from_slice(&fs::read(base.join(INDEX_NAME)).unwrap()).unwrap();
        assert!(index.is_empty());
        fs::remove_file(outside).unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn selected_rebuild_preserves_an_unreadable_existing_entry() {
        let base = std::env::temp_dir().join(format!(
            "secs-design-index-unreadable-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let old = base.join("old");
        let selected = base.join("selected");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&selected).unwrap();
        let old_manifest = old.join(MANIFEST_NAME);
        fs::write(
            &old_manifest,
            br#"{
                "design_name":"Changed","design_id":"new","export_kind":"filter_text",
                "created_utc":"2025-01-01T00:00:00.000Z","mode":"changed","stages":{"mimo":"changed"}
            }"#,
        )
        .unwrap();
        fs::write(
            selected.join(MANIFEST_NAME),
            br#"{
                "design_name":"Selected","design_id":"selected","export_kind":"filter_text",
                "created_utc":"2025-02-01T00:00:00.000Z","mode":"mixed","stages":{"mimo":"none"}
            }"#,
        )
        .unwrap();
        let indexed = DesignIndexEntry {
            design_name: "Original".into(),
            design_id: "original".into(),
            export_kind: "filter_text".into(),
            folder: "old".into(),
            created_utc: "2024-01-01T00:00:00.000Z".into(),
            mode: "mixed".into(),
            mimo: "none".into(),
        };
        fs::write(
            base.join(INDEX_NAME),
            serde_json::to_vec(&vec![indexed.clone()]).unwrap(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&old_manifest, fs::Permissions::from_mode(0o000)).unwrap();
        }
        #[cfg(windows)]
        {
            fs::remove_file(&old_manifest).unwrap();
            fs::create_dir(&old_manifest).unwrap();
            eprintln!(
                "Windows uses an unopenable manifest directory because mode bits are unavailable"
            );
        }

        let rebuilt = rebuild_index_selected(&base, &selected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&old_manifest, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let path = rebuilt.unwrap();
        let entries: Vec<DesignIndexEntry> =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            entries.iter().find(|entry| entry.folder == "old").unwrap(),
            &indexed
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn selected_rebuild_skips_an_indexed_path_with_an_intermediate_link() {
        let base = std::env::temp_dir().join(format!(
            "secs-design-index-intermediate-link-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let outside = base.with_extension("outside");
        let outside_design = outside.join("design");
        let selected = base.join("selected");
        fs::create_dir_all(&outside_design).unwrap();
        fs::create_dir_all(&selected).unwrap();
        fs::write(
            outside_design.join(MANIFEST_NAME),
            br#"{
                "design_name":"Outside","design_id":"outside","export_kind":"filter_text",
                "created_utc":"2024-01-01T00:00:00.000Z","mode":"mixed","stages":{"mimo":"none"}
            }"#,
        )
        .unwrap();
        fs::write(
            selected.join(MANIFEST_NAME),
            br#"{
                "design_name":"Selected","design_id":"selected","export_kind":"filter_text",
                "created_utc":"2025-01-01T00:00:00.000Z","mode":"mixed","stages":{"mimo":"none"}
            }"#,
        )
        .unwrap();
        fs::write(
            base.join(INDEX_NAME),
            br#"[{
                "design_name":"Outside","design_id":"outside","export_kind":"filter_text",
                "folder":"linked/design","created_utc":"2024-01-01T00:00:00.000Z",
                "mode":"mixed","mimo":"none"
            }]"#,
        )
        .unwrap();
        let link = base.join("linked");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_dir(&outside, &link) {
            eprintln!("skipping Windows intermediate-link test: {error}");
            fs::remove_dir_all(base).unwrap();
            fs::remove_dir_all(outside).unwrap();
            return;
        }

        let path = rebuild_index_selected(&base, &selected).unwrap();
        let entries: Vec<DesignIndexEntry> =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].folder, "selected");
        fs::remove_dir_all(base).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn invalid_design_names_are_rejected_before_a_folder_is_chosen() {
        for (name, reason) in [
            (" ", "design_name_length"),
            ("bad/name", "design_name_character"),
            ("line\nfeed", "design_name_control"),
            ("trailing.", "design_name_trailing"),
            ("CON.txt", "design_name_reserved"),
        ] {
            assert_eq!(validate_design_name(Some(name)).unwrap_err(), reason);
        }
        assert_eq!(
            validate_design_name(Some("  Cinema  ")).unwrap(),
            Some("Cinema".into())
        );
    }
}
