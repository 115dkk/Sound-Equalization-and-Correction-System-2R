use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use secs_project::{
    DspProfile, MeasurementStore, Project, PyJson, RemovedPosition, measured_positions,
};
use secs_types::ipc::{
    ErrorCode, IpcError, JobId, MigrationWarning, Notice, ProjectInfo, ProjectSaved,
};

use crate::jobs::JobContext;
use crate::measurement_load::LoadedOriginals;
use crate::results::CacheOwner;
use crate::{EventSink, Service, ServiceError, lock};

mod save_as;
use save_as::SaveAs;

#[derive(Debug, Default)]
pub(crate) struct Session {
    open: Option<OpenProject>,
    last_export: Option<secs_types::local_api::LastExport>,
}

#[derive(Debug)]
pub(crate) struct OpenProject {
    pub path: PathBuf,
    store: MeasurementStore,
    dirty: bool,
    pub tutorial: bool,
    /// A tutorial's private folder, removed with the session (TD-90).
    pub tutorial_folder: Option<TutorialFolder>,
    pub results: crate::results::ResultBook,
    /// Read only through [`Session::ticket`] and compared only by
    /// [`commit`] (ADR 0009).
    identity: u64,
    disk_generation: u64,
    undo: std::collections::VecDeque<UndoEntry>,
}

impl OpenProject {
    pub(crate) fn project(&self) -> &Project {
        self.store.project()
    }

    pub(crate) fn store(&self) -> &MeasurementStore {
        &self.store
    }

    pub(crate) fn edit<T>(&mut self, change: impl FnOnce(&mut Project) -> T) -> T {
        let value = change(self.store.project_mut());
        self.dirty = true;
        value
    }

    pub(crate) fn edit_if<T>(&mut self, change: impl FnOnce(&mut Project) -> (T, bool)) -> T {
        let (value, changed) = change(self.store.project_mut());
        if changed {
            self.dirty = true;
        }
        value
    }

    pub(crate) fn store_mut(&mut self) -> StoreEdit<'_> {
        let save_count = self.store.save_count();
        StoreEdit {
            path: &self.path,
            disk_generation: self.disk_generation,
            tutorial: self.tutorial,
            store: &mut self.store,
            dirty: &mut self.dirty,
            undo: &mut self.undo,
            save_count,
            pending_change: PendingStoreEdit::None,
            saved: false,
        }
    }

    pub(crate) fn record_undo(&mut self, payload: UndoPayload) -> String {
        static TOKEN: AtomicU64 = AtomicU64::new(1);
        let token = format!(
            "{}-{}",
            self.identity,
            TOKEN.fetch_add(1, Ordering::Relaxed)
        );
        self.undo.push_back(UndoEntry {
            token: token.clone(),
            payload,
        });
        if self.undo.len() > 16 {
            self.undo.pop_front();
        }
        token
    }

    /// The payload of a token that stays valid: an undo that is refused or
    /// cannot be saved must leave it for another try.
    pub(crate) fn undo_payload(&self, token: &str) -> Option<&UndoPayload> {
        self.undo
            .iter()
            .find(|entry| entry.token == token)
            .map(|entry| &entry.payload)
    }

    pub(crate) fn take_undo(&mut self, token: &str) -> Option<UndoPayload> {
        let index = self.undo.iter().position(|entry| entry.token == token)?;
        self.undo.remove(index).map(|entry| entry.payload)
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub(crate) fn mark_saved(&mut self) {
        self.dirty = false;
    }
}

/// A measurement-store edit and how its methods affect the project.
///
/// | Method | Changes project memory | Saves project file | Side file only |
/// | --- | --- | --- | --- |
/// | `record`, `record_position`, `replace_positions` | on `Ok` or `SaveFailed` | on `Ok` | no |
/// | `remove_position` | when it returns `Some` | no | no |
/// | `restore_position` | on `Ok` | no | no |
/// | `replace_source` | no persisted state | no | yes |
/// | `save` | no | on `Ok` | no |
///
/// `source_of` is a read. There is no method that runs a caller's closure on
/// the store: a closure could save and then change memory again, and the save
/// count alone cannot tell that order apart (Sol review on PR #233). Callers
/// make one of the calls above per step.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingStoreEdit {
    None,
    RemovedPosition(i64),
    RestoredPosition(i64),
    Other,
}

pub(crate) struct StoreEdit<'a> {
    path: &'a Path,
    disk_generation: u64,
    tutorial: bool,
    store: &'a mut MeasurementStore,
    dirty: &'a mut bool,
    undo: &'a mut std::collections::VecDeque<UndoEntry>,
    save_count: u64,
    pending_change: PendingStoreEdit,
    saved: bool,
}

impl StoreEdit<'_> {
    fn lock_disk(&self) -> Result<Option<ProjectLock>, secs_project::ProjectError> {
        if self.tutorial {
            return Ok(None);
        }
        let guard = ProjectLock::acquire(self.path)?;
        guard.check(self.path, self.disk_generation)?;
        Ok(Some(guard))
    }

    fn lock_record(&self) -> Result<Option<ProjectLock>, secs_project::ProjectError> {
        if self.tutorial {
            return Ok(None);
        }
        let guard = ProjectLock::acquire(self.path)?;
        guard.check_record(self.path, self.disk_generation)?;
        Ok(Some(guard))
    }

    fn sync_save_count(&mut self) {
        let save_count = self.store.save_count();
        if save_count > self.save_count {
            self.pending_change = PendingStoreEdit::None;
            self.saved = true;
        }
        self.save_count = save_count;
    }

    fn finish_call(&mut self, changed: bool) {
        if changed {
            self.pending_change = PendingStoreEdit::Other;
        }
        self.sync_save_count();
    }

    pub(crate) fn record(
        &mut self,
        result: secs_project::MeasurementResult,
        plan_roles: Option<&[String]>,
    ) -> Result<secs_project::MeasurementRecord, secs_project::RecordError> {
        let _guard = self
            .lock_record()
            .map_err(secs_project::RecordError::Invalid)?;
        let pos = result.pos;
        let result = self.store.record(result, plan_roles);
        let changed = matches!(
            &result,
            Ok(_) | Err(secs_project::RecordError::SaveFailed(_))
        );
        self.finish_record(&[pos], changed);
        result
    }

    pub(crate) fn record_position(
        &mut self,
        pos: i64,
        results: Vec<secs_project::MeasurementResult>,
        roles: &[String],
    ) -> Result<(), secs_project::RecordError> {
        let _guard = self
            .lock_record()
            .map_err(secs_project::RecordError::Invalid)?;
        let result = self.store.record_position(pos, results, roles);
        self.finish_record(
            &[pos],
            !matches!(result, Err(secs_project::RecordError::Invalid(_))),
        );
        result
    }

    pub(crate) fn replace_positions(
        &mut self,
        positions: Vec<(i64, Vec<secs_project::MeasurementResult>)>,
        roles: &[String],
    ) -> Result<(), secs_project::RecordError> {
        let _guard = self
            .lock_disk()
            .map_err(secs_project::RecordError::Invalid)?;
        let recorded = positions
            .iter()
            .filter(|(_, results)| !results.is_empty())
            .map(|(pos, _)| *pos)
            .collect::<Vec<_>>();
        let result = self.store.replace_positions(positions, roles);
        self.finish_record(
            &recorded,
            !matches!(result, Err(secs_project::RecordError::Invalid(_))),
        );
        result
    }

    fn finish_record(&mut self, recorded: &[i64], changed: bool) {
        if changed {
            // The new WAV is under the name the removed entry points at, so
            // its time and level must not come back.
            self.undo.retain(|entry| match &entry.payload {
                UndoPayload::Position(removed) => !recorded.contains(&removed.position()),
                UndoPayload::Measurements { .. } => recorded.is_empty(),
            });
        }
        self.finish_call(changed);
    }

    pub(crate) fn remove_position(&mut self, pos: i64) -> Option<RemovedPosition> {
        let removed = self.store.remove_position(pos);
        if removed.is_some() {
            self.pending_change = match self.pending_change {
                PendingStoreEdit::None => PendingStoreEdit::RemovedPosition(pos),
                PendingStoreEdit::RestoredPosition(restored) if restored == pos => {
                    PendingStoreEdit::None
                }
                _ => PendingStoreEdit::Other,
            };
        }
        self.sync_save_count();
        removed
    }

    pub(crate) fn restore_position(
        &mut self,
        removed: RemovedPosition,
    ) -> Result<(), secs_project::ProjectError> {
        let pos = removed.position();
        let result = self.store.restore_position(removed);
        if result.is_ok() {
            self.pending_change = match self.pending_change {
                PendingStoreEdit::None => PendingStoreEdit::RestoredPosition(pos),
                PendingStoreEdit::RemovedPosition(removed_pos) if removed_pos == pos => {
                    PendingStoreEdit::None
                }
                _ => PendingStoreEdit::Other,
            };
        }
        self.sync_save_count();
        result
    }

    pub(crate) fn replace_source(
        &mut self,
        role: &str,
        pos: i64,
        info: Option<&secs_mdat::SourceInfo>,
    ) -> Result<(), secs_project::ProjectError> {
        let _guard = self.lock_disk()?;
        let result = self.store.replace_source(role, pos, info);
        self.finish_call(false);
        result
    }

    pub(crate) fn source_of(&self, role: &str, pos: i64) -> Option<Arc<secs_mdat::SourceInfo>> {
        self.store.source_of(role, pos)
    }

    pub(crate) fn save(&mut self) -> Result<(), secs_project::ProjectError> {
        let _guard = self.lock_disk()?;
        let result = self.store.save();
        self.finish_call(false);
        result
    }
}

impl std::ops::Deref for StoreEdit<'_> {
    type Target = MeasurementStore;

    fn deref(&self) -> &Self::Target {
        self.store
    }
}

impl Drop for StoreEdit<'_> {
    fn drop(&mut self) {
        if self.pending_change != PendingStoreEdit::None {
            *self.dirty = true;
        } else if self.saved {
            *self.dirty = false;
        }
    }
}

/// The private folder a tutorial session writes its measurements and
/// results into instead of the given path (under the user's app-data folder).
/// Dropping it removes the folder, best effort, so closing, replacing or
/// opening another project cleans up (TD-90). A folder whose process ended
/// without that is removed by the next tutorial (TD-402).
#[derive(Debug)]
pub(crate) struct TutorialFolder {
    folder: PathBuf,
    /// The path the screen gave, reported back unchanged.
    requested: PathBuf,
    /// Beside the folder and locked while the session lives, which is how
    /// another running instance knows the folder is in use.
    lock_path: PathBuf,
    _lock: fs::File,
}

const TUTORIAL_PREFIX: &str = "secs2r-tutorial-";

fn tutorial_lock_path(base: &Path, name: &str) -> PathBuf {
    base.join(format!(".{name}.lock"))
}

/// Removes the tutorial folders below `base` that no process holds, best
/// effort. One without a lock file is from a version that wrote none.
fn remove_abandoned_tutorials(base: &Path) {
    for entry in fs::read_dir(base).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name
            .to_str()
            .filter(|name| name.starts_with(TUTORIAL_PREFIX))
        else {
            continue;
        };
        let lock_path = tutorial_lock_path(base, name);
        let abandoned = match fs::File::open(&lock_path) {
            Ok(lock) => lock.try_lock().is_ok(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        if abandoned {
            let _ = fs::remove_dir_all(entry.path());
            let _ = fs::remove_file(lock_path);
        }
    }
}

impl TutorialFolder {
    fn create(requested: PathBuf, app_data: &Path) -> Result<Self, ServiceError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = app_data.join("tutorial");
        fs::create_dir_all(&base)?;
        remove_abandoned_tutorials(&base);
        loop {
            let name = format!(
                "{TUTORIAL_PREFIX}{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let lock_path = tutorial_lock_path(&base, &name);
            let lock = match fs::File::create_new(&lock_path) {
                Ok(lock) => lock,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            };
            // Locked before the folder exists, so no other instance sees the
            // folder without its lock. Where files cannot be locked, nobody
            // else can take the lock either and the folder stays.
            let _ = lock.lock();
            let folder = base.join(name);
            match fs::create_dir(&folder) {
                Ok(()) => {
                    return Ok(Self {
                        folder,
                        requested,
                        lock_path,
                        _lock: lock,
                    });
                }
                Err(error) => {
                    let _ = fs::remove_file(&lock_path);
                    if error.kind() != std::io::ErrorKind::AlreadyExists {
                        return Err(error.into());
                    }
                }
            }
        }
    }

    fn project(&self) -> PathBuf {
        self.folder.join("tutorial.secs")
    }
}

impl Drop for TutorialFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
        let _ = fs::remove_file(&self.lock_path);
    }
}

#[derive(Debug, Clone)]
pub(crate) struct UndoEntry {
    pub token: String,
    pub payload: UndoPayload,
}

#[derive(Debug, Clone)]
pub(crate) enum UndoPayload {
    Position(RemovedPosition),
    /// What a preset, subwoofer count or arrangement change replaces.
    Measurements {
        measurements: PyJson,
        config: secs_project::SpeakerConfig,
        /// The project's `array` entry, `None` when it had none.
        array: Option<PyJson>,
        /// The change left the speakers alone, so edits to them since are not
        /// part of what the undo takes back.
        arrangement_only: bool,
    },
}

impl UndoEntry {
    /// The measurement entries the undo would bring back.
    fn entries_mut(&mut self) -> Box<dyn Iterator<Item = &mut PyJson> + '_> {
        match &mut self.payload {
            UndoPayload::Position(removed) => Box::new(removed.entries_mut()),
            UndoPayload::Measurements { measurements, .. } => match measurements {
                PyJson::Array(entries) => Box::new(entries.iter_mut()),
                _ => Box::new(std::iter::empty()),
            },
        }
    }
}

/// A fully written sibling awaiting a short, guarded publication. Drop also
/// cleans up a cancelled job or a stale project ticket.
pub(crate) struct StagedFile(PathBuf);

impl StagedFile {
    pub(crate) fn write(
        sibling: &Path,
        write: impl FnOnce(&mut fs::File) -> io::Result<()>,
    ) -> io::Result<Self> {
        fs::create_dir_all(sibling.parent().unwrap_or_else(|| Path::new(".")))?;
        let temporary = secs_graph::files::staging_folder(sibling);
        let mut file = fs::File::create_new(&temporary)?;
        let stage = Self(temporary);
        let result = write(&mut file).and_then(|()| file.sync_all());
        drop(file);
        result.map(|()| stage)
    }

    pub(crate) fn publish(self, path: &Path) -> io::Result<()> {
        fs::rename(&self.0, path)
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// A stable sibling of both the project and its replaceable IR directory.
/// Never unlink it: a waiting process must lock the same file. The disk
/// generation distinguishes even byte-identical CLI replacements. Ordinary
/// saves retain the generation, as do legacy projects until replaced.
struct ProjectLock(fs::File);

impl ProjectLock {
    fn path(project: &Path) -> PathBuf {
        let mut name = std::ffi::OsString::from(".");
        name.push(project.file_stem().unwrap_or_default());
        name.push(".secs2r.lock");
        project.with_file_name(name)
    }

    /// `is_file` is false for links and junctions, yet true for the ordinary
    /// files that OneDrive marks as reparse points.
    fn check_lock_file(path: &Path) -> io::Result<()> {
        if let Ok(metadata) = fs::symlink_metadata(path)
            && !metadata.is_file()
        {
            return Err(io::Error::other("invalid project lock"));
        }
        Ok(())
    }

    fn acquire(project: &Path) -> io::Result<Self> {
        let path = Self::path(project);
        Self::check_lock_file(&path)?;
        let file = fs::File::options()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        Self::locked(file.lock())?;
        Ok(Self(file))
    }

    /// Some network shares take no file locks. Projects on them were saved
    /// before there was a lock, and the generation is still compared.
    fn locked(result: io::Result<()>) -> io::Result<()> {
        match result {
            Err(error) if error.kind() == io::ErrorKind::Unsupported => Ok(()),
            result => result,
        }
    }

    fn open_shared(project: &Path) -> io::Result<Option<Self>> {
        let path = Self::path(project);
        Self::check_lock_file(&path)?;
        match fs::File::open(path) {
            Ok(file) => {
                Self::locked(file.lock_shared())?;
                Ok(Some(Self(file)))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    const MAGIC: &[u8; 8] = b"SECS2R01";

    fn generation(&self) -> io::Result<u64> {
        let mut file = &self.0;
        let len = file.metadata()?.len();
        if len == 0 {
            return Ok(0);
        }
        file.rewind()?;
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        if len != 16 || &magic != Self::MAGIC {
            return Err(io::Error::other("invalid project lock record"));
        }
        let mut bytes = [0; 8];
        file.read_exact(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn write_generation(&mut self, generation: u64) -> io::Result<()> {
        self.0.rewind()?;
        self.0.write_all(Self::MAGIC)?;
        self.0.write_all(&generation.to_le_bytes())?;
        self.0.sync_data()
    }

    /// Invalidate old publishers before the swap. Roll back only when the
    /// original project and cache were both left intact.
    fn replace<T>(
        &mut self,
        project: &Path,
        install: impl FnOnce() -> Result<T, ServiceError>,
    ) -> Result<(u64, T), ServiceError> {
        let failed = |source: io::Error| ServiceError::ProjectWrite {
            path: project.to_owned(),
            source: source.into(),
        };
        let previous = self.generation().map_err(failed)?;
        let next = previous
            .checked_add(1)
            .ok_or_else(|| failed(io::Error::other("project generation exhausted")))?;
        self.write_generation(next).map_err(failed)?;
        match install() {
            Ok(value) => Ok((next, value)),
            Err(error @ ServiceError::SaveRollback { .. }) => Err(error),
            Err(error) => {
                self.write_generation(previous).map_err(failed)?;
                Err(error)
            }
        }
    }

    fn check(&self, project: &Path, expected: u64) -> io::Result<()> {
        if self.generation()? != expected || !project.is_file() {
            return Err(io::Error::other("project replaced on disk"));
        }
        Ok(())
    }

    /// Holds off a replacement of `project`, and refuses when one happened
    /// after the project was opened at `generation`. A lock file that is gone
    /// tells nothing, so it does not refuse.
    fn hold_unreplaced(project: &Path, generation: u64) -> io::Result<Option<Self>> {
        let guard = Self::open_shared(project)?;
        if let Some(guard) = &guard
            && guard.generation()? > generation
        {
            return Err(io::Error::other("project replaced on disk"));
        }
        Ok(guard)
    }

    /// Refuses replaced or deleted projects before touching recordings, while
    /// still letting an unwritable target path (such as a directory obstacle)
    /// reach `MeasurementStore`'s save-failure and dirty/rollback handling.
    fn check_record(&self, project: &Path, expected: u64) -> io::Result<()> {
        if self.generation()? != expected || !project.try_exists()? {
            return Err(io::Error::other("project replaced on disk"));
        }
        Ok(())
    }
}

/// The cache belongs to the replaced project. Keep a recoverable copy until
/// the atomic project write succeeds, without disturbing the other IR files.
fn install_project(
    path: &Path,
    store: &mut MeasurementStore,
    overwrite: bool,
) -> Result<u64, ServiceError> {
    let failed = |source: io::Error| ServiceError::ProjectWrite {
        path: path.to_owned(),
        source: source.into(),
    };
    let cache = crate::cache::path(path);
    let check_collision = || {
        if !overwrite
            && (path.try_exists().map_err(failed)? || cache.try_exists().map_err(failed)?)
        {
            return Err(failed(io::ErrorKind::AlreadyExists.into()));
        }
        Ok(())
    };
    // Avoid even creating the lock beside an existing user file on refusal.
    check_collision()?;
    fs::create_dir_all(path.parent().unwrap_or_else(|| Path::new("."))).map_err(failed)?;
    let mut guard = ProjectLock::acquire(path).map_err(failed)?;
    check_collision()?;
    if !overwrite {
        let stage = StagedFile::write(path, |file| {
            file.write_all(store.project().save_text().as_bytes())
        })
        .map_err(failed)?;
        // Creating the file claims the name even across processes; the complete
        // file then replaces it. A hard link would do both at once, but exFAT
        // and FAT drives have none.
        return guard
            .replace(path, || {
                fs::File::create_new(path).map_err(failed)?;
                stage.publish(path).map_err(|error| {
                    let _ = fs::remove_file(path);
                    failed(error)
                })
            })
            .map(|(generation, ())| generation);
    }
    guard
        .replace(path, || {
            let backup = match fs::symlink_metadata(&cache) {
                Ok(metadata) if metadata.is_file() => {
                    let backup = secs_graph::files::backup_folder(&cache);
                    if backup.try_exists().map_err(failed)? {
                        return Err(failed(io::ErrorKind::AlreadyExists.into()));
                    }
                    fs::rename(&cache, &backup).map_err(failed)?;
                    Some(backup)
                }
                Ok(_) => return Err(failed(io::Error::other("cache is not a regular file"))),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(failed(error)),
            };
            if let Err(source) = store.save() {
                if let Some(backup) = backup
                    && let Err(restore) = fs::rename(&backup, &cache)
                {
                    return Err(ServiceError::SaveRollback {
                        path: path.to_owned(),
                        source: io::Error::other(source),
                        backups: vec![backup],
                        restore,
                    });
                }
                return Err(ServiceError::ProjectWrite {
                    path: path.to_owned(),
                    source,
                });
            }
            if let Some(backup) = backup {
                let _ = fs::remove_file(backup);
            }
            Ok(())
        })
        .map(|(generation, ())| generation)
}

impl Session {
    pub fn create(
        &mut self,
        path: PathBuf,
        preset: &str,
        sub_count: u8,
        sample: bool,
        tutorial: bool,
        app_data: &Path,
    ) -> Result<ProjectInfo, ServiceError> {
        self.create_with(
            path,
            preset,
            sub_count,
            sample,
            tutorial.then_some(app_data),
            true,
        )
    }

    fn create_with(
        &mut self,
        path: PathBuf,
        preset: &str,
        sub_count: u8,
        sample: bool,
        tutorial_data: Option<&Path>,
        overwrite: bool,
    ) -> Result<ProjectInfo, ServiceError> {
        let tutorial = tutorial_data.is_some();
        // A tutorial writes into its own folder and only reports `path` back.
        if !tutorial {
            refuse_empty_path(&path)?;
        }
        let sample = sample || tutorial;
        let selected_preset = if sample { "7.1.4" } else { preset };
        let mut project = Project::from_preset(selected_preset)?;
        project.name = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("프로젝트")
            .to_owned();
        project.dsp = DspProfile::presets()
            .remove("camilla")
            .expect("the built-in CamillaDSP profile exists");
        let requested_subs = if sample { 3 } else { sub_count };
        if project.config.sub_count() != usize::from(requested_subs) {
            project.config.set_sub_count(i64::from(requested_subs));
        }
        if sample {
            let (subs, mut rest): (Vec<_>, Vec<_>) = project
                .config
                .speakers
                .drain(..)
                .partition(|speaker| speaker.role.starts_with("SW"));
            let at = rest
                .iter()
                .position(|speaker| matches!(speaker.role.as_str(), "Ls" | "Lb" | "Tfl"))
                .unwrap_or(rest.len());
            rest.splice(at..at, subs);
            project.config.speakers = rest;
            project.config.renumber();
            project.config.preset = "7.1.4".into();
            project
                .extra
                .push(("array".into(), PyJson::Int("1".into())));
        }
        project.curtain = (20.0, 20_000.0);
        if project.dsp.fir_taps_max > 0
            && let PyJson::Object(settings) = &mut project.bc
            && let Some((_, phase)) = settings.iter_mut().find(|(key, _)| key == "phase")
        {
            *phase = PyJson::Str("mixed".into());
        }
        crate::measure::store_devices(
            &mut project,
            vec![("method".into(), PyJson::Str("none".into()))],
        );
        secs_project::store_calibration(
            &mut project,
            &secs_types::calibration::CalibrationSettings::new_project(),
        );
        let tutorial_folder = if let Some(app_data) = tutorial_data {
            Some(TutorialFolder::create(path.clone(), app_data)?)
        } else {
            None
        };
        let path = tutorial_folder
            .as_ref()
            .map_or(path, TutorialFolder::project);
        let mut store = MeasurementStore::new(&path, project);
        let disk_generation = if tutorial {
            0
        } else {
            install_project(&path, &mut store, overwrite)?
        };
        self.open = Some(OpenProject {
            disk_generation,
            path,
            store,
            dirty: false,
            tutorial,
            tutorial_folder,
            results: crate::results::ResultBook::from_cache(None),
            identity: next_identity(),
            undo: Default::default(),
        });
        self.info()
    }

    pub fn open(&mut self, path: PathBuf) -> Result<ProjectInfo, ServiceError> {
        let open_failed = |source: io::Error| ServiceError::ProjectOpen {
            path: path.clone(),
            source: source.into(),
        };
        // Old/read-only projects without a lock remain readable. A writer
        // creating one meanwhile advances past generation zero.
        let guard = ProjectLock::open_shared(&path).map_err(open_failed)?;
        let disk_generation = guard
            .as_ref()
            .map_or(Ok(0), ProjectLock::generation)
            .map_err(open_failed)?;
        let mut store =
            MeasurementStore::open(&path).map_err(|source| ServiceError::ProjectOpen {
                path: path.clone(),
                source,
            })?;
        // As upstream's wizard does while it has no bi-amp screens. Not an
        // unsaved change: the next opening does the same.
        store.project_mut().single_amp();
        let cached = crate::cache::load(&path);
        if guard.is_none() && ProjectLock::path(&path).try_exists().map_err(open_failed)? {
            // A first writer may have installed a new project while we were
            // reading a legacy one. Reopen under its now persistent lock.
            return self.open(path);
        }
        self.open = Some(OpenProject {
            disk_generation,
            path,
            store,
            dirty: false,
            tutorial: false,
            tutorial_folder: None,
            results: crate::results::ResultBook::from_cache(cached),
            identity: next_identity(),
            undo: Default::default(),
        });
        self.info()
    }

    /// Saves the project under the path it has.
    pub fn save(&mut self) -> Result<(), ServiceError> {
        let open = self.require_mut()?;
        let failed = |source: io::Error| ServiceError::ProjectWrite {
            path: open.path.clone(),
            source: source.into(),
        };
        let guard = ProjectLock::acquire(&open.path).map_err(failed)?;
        guard
            .check(&open.path, open.disk_generation)
            .map_err(failed)?;
        open.store
            .save()
            .map_err(|source| ServiceError::ProjectWrite {
                path: open.path.clone(),
                source,
            })?;
        open.mark_saved();
        Ok(())
    }

    /// Closes an open tutorial, which removes its folder.
    pub(crate) fn end_tutorial(&mut self) {
        self.open.take_if(|open| open.tutorial);
    }

    pub fn info(&self) -> Result<ProjectInfo, ServiceError> {
        let open = self.require()?;
        Ok(info(open))
    }

    pub(crate) fn last_export(&self) -> Option<secs_types::local_api::LastExport> {
        self.last_export.clone()
    }

    pub(crate) fn record_export(&mut self, export: secs_types::local_api::LastExport) {
        self.last_export = Some(export);
    }

    pub fn require(&self) -> Result<&OpenProject, ServiceError> {
        crate::ipc::check_generation(self.open.as_ref().map(|p| p.identity))?;
        self.open.as_ref().ok_or(ServiceError::ProjectNotOpen)
    }
    pub fn require_mut(&mut self) -> Result<&mut OpenProject, ServiceError> {
        crate::ipc::check_generation(self.open.as_ref().map(|p| p.identity))?;
        self.open.as_mut().ok_or(ServiceError::ProjectNotOpen)
    }

    pub(crate) fn snapshot(&self) -> Result<ProjectSnapshot, ServiceError> {
        let open = self.require()?;
        Ok(ProjectSnapshot::of(ProjectTicket(open.identity), open))
    }

    /// The open project's ticket; `ProjectNotOpen` when none is open.
    pub(crate) fn ticket(&self) -> Result<ProjectTicket, IpcError> {
        Ok(ProjectTicket(self.require()?.identity))
    }

    /// The open project if it is still the one `ticket` was taken from.
    fn holding(&mut self, ticket: ProjectTicket) -> Result<&mut OpenProject, IpcError> {
        let open = self.require_mut()?;
        if open.identity != ticket.0 {
            return Err(IpcError::new(
                ErrorCode::StaleInputs,
                "project changed while computing",
            ));
        }
        Ok(open)
    }
}

impl Service {
    /// Creates a project for an embedder. With `overwrite == false` a name
    /// collision returns `ConfirmRequired` without replacing the file.
    /// The existing ProjectNew IPC keeps its save-dialog overwrite semantics.
    pub fn create_project(
        &self,
        params: secs_types::ipc::ProjectNewParams,
        overwrite: bool,
    ) -> Result<ProjectInfo, IpcError> {
        lock(&self.scanned_file).take();
        lock(&self.session)
            .create_with(
                params.path.into(),
                &params.preset,
                params.sub_count,
                params.sample,
                params.tutorial.then_some(self.deps.app_data_path.as_path()),
                overwrite,
            )
            .map_err(|error| match error {
                ServiceError::ProjectWrite {
                    path,
                    source: secs_project::ProjectError::Io(source),
                } if !overwrite && source.kind() == io::ErrorKind::AlreadyExists => IpcError::new(
                    ErrorCode::ConfirmRequired,
                    "project or result cache already exists",
                )
                .with_param("path", path.to_string_lossy()),
                other => other.into(),
            })
    }

    pub(crate) fn with_open_ticket<T>(
        &self,
        ticket: ProjectTicket,
        change: impl FnOnce(&mut OpenProject, &crate::compute::ComputeIdentity) -> Result<T, IpcError>,
    ) -> Result<T, IpcError> {
        let compute = crate::compute::ComputeIdentity::from(&self.acceleration().status);
        let mut session = lock(&self.session);
        let open = session.holding(ticket)?;
        change(open, &compute)
    }

    pub(crate) fn read_open<T>(
        &self,
        read: impl FnOnce(&OpenProject, &crate::compute::ComputeIdentity) -> T,
    ) -> Result<T, IpcError> {
        let compute = crate::compute::ComputeIdentity::from(&self.acceleration().status);
        let session = lock(&self.session);
        let open = session.require().map_err(IpcError::from)?;
        Ok(read(open, &compute))
    }

    /// Saves the open project, under `path` when that is another one. Returns
    /// the session still locked, and what the save replaced.
    fn save_open(
        &self,
        path: Option<PathBuf>,
    ) -> Result<(MutexGuard<'_, Session>, Vec<PathBuf>), IpcError> {
        let mut session = lock(&self.session);
        let open = session.require()?;
        if open.tutorial {
            return Err(ServiceError::TutorialBlocked.into());
        }
        let Some(destination) = path.filter(|path| *path != open.path) else {
            session.save()?;
            return Ok((session, Vec::new()));
        };
        refuse_empty_path(&destination)?;
        let source = open.path.clone();
        let ticket = session.ticket()?;
        drop(session);

        let copy = SaveAs::copy(&source, &destination)?;

        let mut session = lock(&self.session);
        let open = session.holding(ticket)?;
        if open.path != copy.source() {
            return Err(IpcError::new(
                ErrorCode::StaleInputs,
                "the project was saved under another path meanwhile",
            ));
        }
        let replaced = copy.install(open)?;
        Ok((session, replaced))
    }

    pub(crate) fn project_save(
        &self,
        params: secs_types::ipc::ProjectSaveParams,
        events: Arc<dyn EventSink>,
    ) -> Result<ProjectSaved, IpcError> {
        let (session, replaced) = self.save_open(params.path.map(PathBuf::from))?;
        let info = session.info()?;
        let originals = session.snapshot().map_err(IpcError::from)?;
        let destination = originals.path.with_extension("mdat");
        let work = SideMdatWork {
            originals,
            destination,
            session: self.session.clone(),
            uuid: self.deps.uuid.clone(),
            now_ms: (self.deps.unix_ms)(),
        };
        let queue = self.side_mdat_queue.clone();
        // With the session still locked: the queue takes the last save for the
        // newest, so saves have to reach it in the order they were made.
        let (side_mdat_job, admitted) = lock(&queue).add(work, || self.jobs.admit_side_mdat());
        drop(session);
        let launched = admitted.map_or(Ok(()), |admitted| {
            let worker_queue = queue.clone();
            self.launch_side_mdat_job(admitted, events, move |job| {
                write_side_mdat_queue(worker_queue, job)
            })
            .map(|_| ())
            .inspect_err(|_| lock(&queue).job_ended(side_mdat_job))
        });
        // Last, because it can take long on a slow disk.
        save_as::remove_replaced(&replaced, &self.deps.log);
        launched?;
        Ok(ProjectSaved {
            project: info,
            side_mdat_job: Some(side_mdat_job),
        })
    }
}

/// The open project a request started from (ADR 0009). A job takes one when
/// its handler starts and changes the project only through [`commit`], so a
/// late result of an earlier project never lands in a newer one.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct ProjectTicket(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Finality {
    Final,
    Phase,
    Streaming,
}

/// Commits a job change after checking the project ticket and the selected
/// cancellation policy. Only a final commit makes the job non-cancellable.
pub(crate) fn commit<T>(
    session: &Mutex<Session>,
    ticket: ProjectTicket,
    job: &JobContext,
    finality: Finality,
    change: impl FnOnce(&mut OpenProject) -> Result<(T, bool), IpcError>,
) -> Result<T, IpcError> {
    let mut session = lock(session);
    let open = session.holding(ticket)?;
    match finality {
        Finality::Final => job.begin_commit()?,
        Finality::Phase => job
            .cancel()
            .check()
            .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?,
        Finality::Streaming => {}
    }
    run_change(open, change)
}

const CACHE_SAVE_FAILED: &str = "cache_save_failed";

pub(crate) fn commit_results<T>(
    session: &Arc<Mutex<Session>>,
    ticket: ProjectTicket,
    job: &JobContext,
    finality: Finality,
    owner: CacheOwner,
    change: impl FnOnce(&mut OpenProject) -> Result<(T, bool), IpcError>,
) -> Result<T, IpcError> {
    let (value, path, cached) = commit(session, ticket, job, finality, |open| {
        let (value, changed) = change(open)?;
        Ok((
            (value, open.path.clone(), open.results.cache_snapshot()),
            changed,
        ))
    })?;
    let Some(cached) = cached else {
        return Ok(value);
    };

    let staged = crate::cache::stage(&path, &cached);
    publish_results(session, ticket, job, owner, &path, cached, staged);
    Ok(value)
}

fn publish_results(
    session: &Mutex<Session>,
    ticket: ProjectTicket,
    job: &JobContext,
    owner: CacheOwner,
    path: &Path,
    cached: crate::cache::CachedResults,
    staged: io::Result<StagedFile>,
) {
    let _ = commit(session, ticket, job, Finality::Streaming, |open| {
        if open.path != path {
            return Ok(((), false));
        }
        // Serialization and sync ran outside the lock. Only the current
        // ticket and path may publish the prepared file and update ResultBook.
        match staged.and_then(|stage| {
            let guard = ProjectLock::acquire(path)?;
            guard.check(path, open.disk_generation)?;
            stage.publish(&crate::cache::path(path))
        }) {
            Ok(()) => {
                open.results.replace_cache(cached);
                for notes in open.results.all_notes_mut() {
                    notes.retain(|notice| notice.code != CACHE_SAVE_FAILED);
                }
            }
            Err(error) => {
                if let Some(notes) = open.results.owner_notes_mut(owner) {
                    notes.retain(|notice| notice.code != CACHE_SAVE_FAILED);
                    notes.push(Notice {
                        code: CACHE_SAVE_FAILED.into(),
                        params: [("error".into(), error.to_string())].into(),
                    });
                }
            }
        }
        Ok(((), false))
    });
}

fn run_change<T>(
    open: &mut OpenProject,
    change: impl FnOnce(&mut OpenProject) -> Result<(T, bool), IpcError>,
) -> Result<T, IpcError> {
    let (value, changed) = change(open)?;
    Ok(open.edit_if(|_| (value, changed)))
}

fn next_identity() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn push_position_undo(open: &mut OpenProject, removed: RemovedPosition) -> String {
    open.record_undo(UndoPayload::Position(removed))
}

pub(crate) fn push_measurements_undo(
    open: &mut OpenProject,
    measurements: PyJson,
    arrangement_only: bool,
) -> String {
    let project = open.project();
    open.record_undo(UndoPayload::Measurements {
        measurements,
        config: project.config.clone(),
        array: project
            .extra
            .iter()
            .find(|(name, _)| name == "array")
            .map(|(_, value)| value.clone()),
        arrangement_only,
    })
}

pub(crate) fn info(open: &OpenProject) -> ProjectInfo {
    let project = open.project();
    let path = open
        .tutorial_folder
        .as_ref()
        .map_or(&open.path, |folder| &folder.requested);
    ProjectInfo {
        generation: Some(open.identity),
        path: path.to_string_lossy().into_owned(),
        name: project.name.clone(),
        preset: project.config.preset.clone(),
        sub_count: project.config.sub_count(),
        positions: measured_positions(project),
        dirty: open.is_dirty(),
        tutorial: open.tutorial,
        migration_warnings: open
            .store()
            .warnings()
            .iter()
            .map(|warning| MigrationWarning {
                code: warning.code.into(),
                entry: warning.entry.clone(),
            })
            .collect(),
    }
}

/// An empty path fails only at the final rename, as a missing file, after the
/// project was already prepared.
fn refuse_empty_path(path: &Path) -> Result<(), ServiceError> {
    if path.as_os_str().is_empty() {
        return Err(ServiceError::InvalidField {
            field: "path",
            detail: "a project needs a file path".into(),
        });
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectSnapshot {
    pub ticket: ProjectTicket,
    pub path: PathBuf,
    pub project: Project,
    pub sources: BTreeMap<u32, BTreeMap<String, Arc<secs_mdat::SourceInfo>>>,
    recording_generation: secs_project::RecordingGeneration,
    disk_generation: u64,
    source_warnings: Vec<Notice>,
}

impl ProjectSnapshot {
    pub(crate) fn of(ticket: ProjectTicket, open: &OpenProject) -> Self {
        Self {
            ticket,
            path: open.path.clone(),
            project: open.project().clone(),
            sources: open.store().sources_by_position(),
            recording_generation: open.store().recording_generation(),
            disk_generation: open.disk_generation,
            source_warnings: open
                .store()
                .warnings()
                .iter()
                .filter(|warning| warning.code.starts_with("measurement.source."))
                .map(|warning| Notice {
                    code: warning.code.into(),
                    params: [("entry".into(), warning.entry.clone())].into(),
                })
                .collect(),
        }
    }
}

impl ProjectSnapshot {
    /// WAV readers run without the session lock. The generation also covers a
    /// transient replacement that left identical metadata after rollback.
    pub(crate) fn recorded_again(&self, session: &Mutex<Session>) -> Option<Self> {
        self.changed_recordings(&lock(session))
    }

    fn changed_recordings(&self, session: &Session) -> Option<Self> {
        let open = session.require().ok()?;
        // A save may finish in the previous directory after Save As, provided
        // those recordings were untouched before the move. A layout edit can
        // also clear the measurement list without going through StoreEdit.
        (!self.recording_generation.is_current()
            || (open.path == self.path
                && (open.identity != self.ticket.0
                    || open.project().measurements != self.project.measurements)))
            .then(|| Self::of(ProjectTicket(open.identity), open))
    }

    pub(crate) fn log_source_warnings(&self, job: &JobContext) {
        for warning in &self.source_warnings {
            job.log(warning.clone());
        }
    }
}

#[derive(Clone)]
struct SideMdatWork {
    originals: ProjectSnapshot,
    destination: PathBuf,
    session: Arc<Mutex<Session>>,
    uuid: crate::UuidSource,
    now_ms: i64,
}

/// A save whose side mdat is to be written.
struct SideMdatSave {
    generation: u64,
    /// The job the save answered with. `None` once that job ended without
    /// being able to write the file.
    job: Option<JobId>,
    work: SideMdatWork,
}

#[derive(Default)]
pub(crate) struct SideMdatQueue {
    pending: BTreeMap<PathBuf, SideMdatSave>,
    next_generation: u64,
    /// The generation of the last save to each path.
    newest: BTreeMap<PathBuf, u64>,
    /// The job that writes the pending files, while there is one.
    running: Option<(JobId, secs_compute::CancelToken)>,
}

impl SideMdatQueue {
    /// Adds a save for the running job, or for the one `admit` puts on the job
    /// list. A job that was cancelled writes nothing more, so a save made after
    /// that needs another one.
    fn add(
        &mut self,
        work: SideMdatWork,
        admit: impl FnOnce() -> crate::jobs::Admitted,
    ) -> (JobId, Option<crate::jobs::Admitted>) {
        let (job, admitted) = match &self.running {
            Some((job, cancel)) if !cancel.is_cancelled() => (*job, None),
            running => {
                if let Some((cancelled, _)) = running {
                    let cancelled = *cancelled;
                    self.forget_saves_of(cancelled);
                }
                // On the job list before the lock goes, so that a save which
                // joins this job answers with a number its caller can wait for.
                let admitted = admit();
                self.running = Some((admitted.id(), admitted.cancel().clone()));
                (admitted.id(), Some(admitted))
            }
        };
        self.next_generation = self.next_generation.saturating_add(1);
        let generation = self.next_generation;
        let destination = work.destination.clone();
        self.newest.insert(destination.clone(), generation);
        self.pending.insert(
            destination,
            SideMdatSave {
                generation,
                job: Some(job),
                work,
            },
        );
        (job, admitted)
    }

    /// The user cancelled `job`, and with it the files it had yet to write.
    fn forget_saves_of(&mut self, job: JobId) {
        self.pending.retain(|_, save| save.job != Some(job));
    }

    /// `job` takes no more saves. A newer job may have taken its place already.
    fn job_ended(&mut self, job: JobId) {
        self.running.take_if(|(running, _)| *running == job);
    }
}

impl std::fmt::Debug for SideMdatQueue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SideMdatQueue")
            .field("pending", &self.pending.keys().collect::<Vec<_>>())
            .field("next_generation", &self.next_generation)
            .field("running", &self.running.as_ref().map(|(job, _)| job))
            .finish()
    }
}

/// One job's turn at the queue. It ends in one step with finding the queue
/// empty, so a save made after that finds no job running and starts its own.
struct SideMdatRun {
    queue: Arc<Mutex<SideMdatQueue>>,
    job: JobId,
    /// Saves whose file could not be written. They go back only when the run
    /// ends, for the next job to try again: back in the queue at once, a file
    /// that cannot be written would keep this job from ever ending.
    failed: BTreeMap<PathBuf, (SideMdatSave, IpcError)>,
    errors: Vec<IpcError>,
    ended: bool,
}

impl SideMdatRun {
    fn new(queue: Arc<Mutex<SideMdatQueue>>, job: JobId) -> Self {
        Self {
            queue,
            job,
            failed: BTreeMap::new(),
            errors: Vec::new(),
            ended: false,
        }
    }

    /// Takes the next save to write, or ends the run when there is none or the
    /// job was cancelled.
    fn next(&mut self) -> Option<(PathBuf, SideMdatSave)> {
        let queue = self.queue.clone();
        let mut queue = lock(&queue);
        let owns_queue = queue
            .running
            .as_ref()
            .is_some_and(|(job, cancel)| *job == self.job && !cancel.is_cancelled());
        if !owns_queue {
            queue.forget_saves_of(self.job);
        } else if let Some((destination, save)) = queue.pending.pop_first() {
            // A save made after one that failed replaces it: how the newest
            // version ends is what the job reports.
            self.failed.remove(&destination);
            return Some((destination, save));
        }
        self.end(&mut queue);
        None
    }

    fn end(&mut self, queue: &mut SideMdatQueue) {
        if self.ended {
            return;
        }
        self.ended = true;
        for (destination, (save, error)) in std::mem::take(&mut self.failed) {
            // A later save of this file is waiting, written or cancelled.
            if queue.newest.get(&destination) == Some(&save.generation) {
                queue
                    .pending
                    .insert(destination, SideMdatSave { job: None, ..save });
            }
            self.errors.push(error);
        }
        queue.job_ended(self.job);
    }

    /// What the ended run could not write. A job reports one error, so the
    /// details of the others follow the first one's.
    fn into_error(mut self) -> Option<IpcError> {
        let mut errors = std::mem::take(&mut self.errors).into_iter();
        let mut first = errors.next()?;
        for error in errors {
            first.detail.push_str("; ");
            first.detail.push_str(&error.detail);
        }
        Some(first)
    }
}

impl Drop for SideMdatRun {
    /// A job that panicked must not keep the next save from starting one.
    fn drop(&mut self) {
        let queue = self.queue.clone();
        self.end(&mut lock(&queue));
    }
}

fn write_side_mdat_queue(
    queue: Arc<Mutex<SideMdatQueue>>,
    job: JobContext,
) -> Result<secs_types::ipc::JobResult, IpcError> {
    let mut run = SideMdatRun::new(queue, job.id());
    let mut completed = None;
    while let Some((destination, save)) = run.next() {
        job.end_commit();
        match write_side_mdat_entry(&run.queue, save.generation, &save.work, &job) {
            Ok(Some(result)) => completed = Some(result),
            Ok(None) => {}
            // Not to be tried again: only the next save of the project writes it.
            Err(error) if error.code == ErrorCode::Cancelled => {}
            // This snapshot no longer owns the destination. A later job
            // might be saving a different project and cannot revalidate it.
            Err(error) if error.code == ErrorCode::StaleInputs => run.errors.push(error),
            Err(error) => {
                run.failed.insert(destination, (save, error));
            }
        }
    }
    if job.cancel().is_cancelled() {
        return Err(IpcError::new(ErrorCode::Cancelled, "cancelled"));
    }
    if let Some(error) = run.into_error() {
        return Err(error);
    }
    completed
        .ok_or_else(|| IpcError::new(ErrorCode::Internal, "side mdat queue finished without work"))
}

fn write_side_mdat_entry(
    queue: &Mutex<SideMdatQueue>,
    generation: u64,
    work: &SideMdatWork,
    job: &JobContext,
) -> Result<Option<secs_types::ipc::JobResult>, IpcError> {
    let mut project = work.originals.clone();
    let context = super::calibration::compute_context(job, false);
    let failed = |error: io::Error| side_mdat_error(&work.destination, error);
    let refresh = |newer: ProjectSnapshot| {
        if newer.ticket != work.originals.ticket || newer.path != work.originals.path {
            return Err(IpcError::new(
                ErrorCode::StaleInputs,
                "project replaced during save",
            ));
        }
        Ok(newer)
    };
    for _ in 0..3 {
        // An empty project leaves the user's file alone (F25), including
        // when PositionClear removed the last record during a previous read.
        let records = project.records();
        if records
            .iter()
            .all(|record| record.ir.values().all(String::is_empty))
        {
            return Ok(Some(side_mdat_result(
                &work.destination,
                Vec::new(),
                Vec::new(),
            )));
        }
        let must_keep =
            || crate::side_mdat::must_keep(&work.destination, &records, &project.sources);
        if must_keep() {
            return Ok(Some(side_mdat_kept(&work.destination, job)));
        }
        let loaded = project.load_originals(job, context.budget());
        if let Some(newer) = project.recorded_again(&work.session) {
            project = refresh(newer)?;
            continue;
        }
        let LoadedOriginals { values, _permit } = loaded?;
        let inputs = values
            .into_iter()
            .map(|original| original.item)
            .collect::<Vec<_>>();
        let bytes = crate::export::mdat_bytes(&inputs, None, work.now_ms, &work.uuid, &context)
            .map_err(|error| side_mdat_error(&work.destination, error))?;
        let stage =
            StagedFile::write(&work.destination, |file| file.write_all(&bytes)).map_err(failed)?;

        // A partial import changes ownership even if the file itself did not
        // change. Recheck both the destination and the final snapshot, keeping
        // slow reads and writes outside the session and queue locks.
        let checked = crate::fs::file_identity(&work.destination);
        if must_keep() {
            return Ok(Some(side_mdat_kept(&work.destination, job)));
        }
        let session = lock(&work.session);
        if let Some(newer) = project.changed_recordings(&session) {
            project = refresh(newer)?;
            continue;
        }
        if lock(queue)
            .newest
            .get(&work.destination)
            .is_some_and(|newest| *newest > generation)
        {
            return Ok(None);
        }
        if checked != crate::fs::file_identity(&work.destination) {
            drop(session);
            continue;
        }
        // The queue and the session know only this program's saves.
        let _guard = ProjectLock::hold_unreplaced(&project.path, project.disk_generation).map_err(
            |error| match error.kind() {
                io::ErrorKind::Other => IpcError::new(ErrorCode::StaleInputs, error.to_string()),
                _ => failed(error),
            },
        )?;
        job.begin_commit()?;
        stage.publish(&work.destination).map_err(failed)?;
        return Ok(Some(side_mdat_result(
            &work.destination,
            vec![work.destination.to_string_lossy().into_owned()],
            Vec::new(),
        )));
    }
    Err(side_mdat_error(
        &work.destination,
        "the measurements kept changing while they were read",
    ))
}

/// Reports a file the save left alone because it is not this project's.
fn side_mdat_kept(destination: &Path, job: &JobContext) -> secs_types::ipc::JobResult {
    let kept = Notice {
        code: "side_mdat_kept".into(),
        params: [("path".into(), destination.to_string_lossy().into_owned())].into(),
    };
    job.log(kept.clone());
    side_mdat_result(destination, Vec::new(), vec![kept])
}

fn side_mdat_result(
    destination: &Path,
    files: Vec<String>,
    notes: Vec<Notice>,
) -> secs_types::ipc::JobResult {
    secs_types::ipc::JobResult::Export(secs_types::ipc::ExportResult {
        files,
        folder: destination
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_string_lossy()
            .into_owned(),
        stale: false,
        output_rate: 48_000,
        notes,
    })
}

fn side_mdat_error(destination: &Path, error: impl std::fmt::Display) -> IpcError {
    IpcError::new(
        ErrorCode::ProjectIo,
        format!(
            "could not save side mdat {}: {error}",
            destination.display()
        ),
    )
    .with_param("path", destination.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;
    use secs_mdat::{Boxed, SourceDate, SourceInfo};
    use secs_project::MeasurementResult;

    fn root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("secs-service-{name}-{}", std::process::id()))
    }

    #[test]
    fn project_session_create_open_save_and_save_as() {
        let root = root("session");
        let source = root.join("source.secs");
        let target = root.join("saved-as.secs");
        fs::create_dir_all(&root).unwrap();
        let mut session = Session::default();
        let created = session
            .create(source.clone(), "2.1", 1, false, false, &root)
            .unwrap();
        assert_eq!(created.path, source.to_string_lossy());
        assert_eq!(created.sub_count, 1);

        let mut roles: Vec<_> = session
            .require()
            .unwrap()
            .store
            .project()
            .config
            .speakers
            .iter()
            .map(|speaker| speaker.role.clone())
            .collect();
        roles.push("Z".into());
        let open = session.require_mut().unwrap();
        open.store.start_position(1);
        for pos in [2, 1] {
            open.store.start_position(pos);
            for role in roles.iter().rev() {
                open.store
                    .record(
                        MeasurementResult {
                            role: role.clone(),
                            pos,
                            ir: vec![0.0, 1.0, 0.0],
                            sample_rate: 48_000,
                            t0_s: -(pos as f64) / 1000.0,
                            spl_db: None,
                            spl_offset_db: (role == "L").then_some(116.25),
                            snr_db: Some(30.0),
                            uuid: Some(format!("{role}-{pos}")),
                            source: Some("test".into()),
                            source_info: (pos == 1 && role == "L").then(|| SourceInfo {
                                strings: vec![("outputName".into(), "장치, out 1".into())],
                                boxed: vec![("usesEmbeddedCalData".into(), Boxed::Boolean(true))],
                                date: Some(SourceDate::Int(1_704_164_645_000)),
                                ..SourceInfo::default()
                            }),
                        },
                        Some(&roles),
                    )
                    .unwrap();
            }
        }
        open.dirty = true;
        let sources_before_save_as = session.require().unwrap().store().sources_by_position();
        assert!(!sources_before_save_as.is_empty());
        let copy = SaveAs::copy(&source, &target).unwrap();
        let replaced = copy.install(session.require_mut().unwrap()).unwrap();
        assert!(replaced.is_empty());
        let saved = session.info().unwrap();
        assert_eq!(saved.path, target.to_string_lossy());
        assert!(!saved.dirty);
        assert_eq!(
            session.require().unwrap().store().sources_by_position(),
            sources_before_save_as
        );
        assert_eq!(session.snapshot().unwrap().sources, sources_before_save_as);
        assert!(target.exists());
        assert!(target.with_extension("irs").is_dir());
        assert!(target.with_extension("irs").join("L_P1.src.json").exists());
        assert!(!target.with_extension("irs").join("R_P1.src.json").exists());

        let reopened = session.open(target.clone()).unwrap();
        assert_eq!(reopened.positions, vec![1, 2]);
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod commit_tests {
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::mpsc;
    use std::sync::{Arc, Condvar};
    use std::time::{Duration, Instant};

    use secs_project::MeasurementResult;
    use secs_types::ipc::{JobEvent, JobId, JobKind, JobResult, JobStatus};

    use super::*;
    use crate::EventSink;
    use crate::jobs::JobRegistry;

    #[derive(Debug, Default)]
    struct Finished {
        values: Mutex<Vec<(JobId, JobStatus, Option<IpcError>)>>,
        changed: Condvar,
    }
    impl EventSink for Finished {
        fn send(&self, event: JobEvent) {
            if let JobEvent::Finished {
                job, status, error, ..
            } = event
            {
                lock(&self.values).push((job, status, error));
                self.changed.notify_all();
            }
        }
    }
    #[derive(Debug)]
    struct CancelOnFirstRead {
        registry: JobRegistry,
        finished: Finished,
        reads: AtomicU64,
    }

    impl EventSink for CancelOnFirstRead {
        fn send(&self, event: JobEvent) {
            if let JobEvent::Progress {
                job, stage, done, ..
            } = &event
                && stage == "read_measurements"
            {
                self.reads.store(*done, Ordering::SeqCst);
                if *done == 0 {
                    // StageProgress reports a middle value only after 100 ms since
                    // its last report; waiting past that here makes the report after
                    // the first file certain, so the cancel lands between files.
                    std::thread::sleep(Duration::from_millis(150));
                }
                if *done == 1 {
                    self.registry.cancel(*job).unwrap();
                }
            }
            self.finished.send(event);
        }
    }

    impl Finished {
        fn wait(&self, job: JobId) -> (JobStatus, Option<IpcError>) {
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut values = lock(&self.values);
            loop {
                if let Some((_, status, error)) = values.iter().find(|(id, ..)| *id == job) {
                    return (*status, error.clone());
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                assert!(!remaining.is_zero(), "job {job:?} did not finish");
                values = self.changed.wait_timeout(values, remaining).unwrap().0;
            }
        }
    }

    /// An open, unsaved project with its own identity; nothing touches the disk.
    fn project() -> OpenProject {
        let path = PathBuf::from("commit-test.secs");
        OpenProject {
            disk_generation: 0,
            store: MeasurementStore::new(&path, Project::default()),
            path,
            dirty: false,
            tutorial: false,
            tutorial_folder: None,
            results: crate::results::ResultBook::default(),
            identity: next_identity(),
            undo: Default::default(),
        }
    }

    fn opened() -> Arc<Mutex<Session>> {
        Arc::new(Mutex::new(Session {
            open: Some(project()),
            last_export: None,
        }))
    }

    #[test]
    fn edit_marks_dirty_and_edit_if_marks_only_when_told() {
        let mut open = project();
        open.edit(|project| project.name = "edited".into());
        assert!(open.is_dirty());
        assert_eq!(open.project().name, "edited");

        open.mark_saved();
        assert!(!open.is_dirty());
        open.edit_if(|_| ((), false));
        assert!(!open.is_dirty());
    }

    struct StoreEditFixture {
        open: OpenProject,
        root: PathBuf,
    }

    impl StoreEditFixture {
        fn new(name: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "secs-service-store-edit-{}-{name}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).unwrap();
            let path = root.join("room.secs");
            let mut store = MeasurementStore::new(&path, Project::default());
            store.save().unwrap();
            Self {
                open: OpenProject {
                    disk_generation: 0,
                    store,
                    path,
                    dirty: false,
                    tutorial: false,
                    tutorial_folder: None,
                    results: crate::results::ResultBook::default(),
                    identity: next_identity(),
                    undo: Default::default(),
                },
                root,
            }
        }

        fn record_direct(&mut self, role: &str, pos: i64) {
            self.open
                .store
                .record(measurement(role, pos), None)
                .unwrap();
        }
    }

    impl Drop for StoreEditFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn measurement(role: &str, pos: i64) -> MeasurementResult {
        MeasurementResult {
            role: role.into(),
            pos,
            ir: vec![0.0, 1.0, 0.0],
            sample_rate: 48_000,
            t0_s: 0.0,
            spl_db: None,
            spl_offset_db: None,
            snr_db: None,
            uuid: None,
            source: None,
            source_info: None,
        }
    }

    #[test]
    fn failed_rerecord_invalidates_readers_despite_identical_restored_records() {
        let mut fixture = StoreEditFixture::new("failed-rerecord");
        fixture.record_direct("L", 1);
        let path = fixture.open.path.clone();
        let wav = secs_project::ir_file(&path, "L", 1);
        let previous = fs::read(&wav).unwrap();
        let session = Mutex::new(Session::default());
        lock(&session).open(path.clone()).unwrap();
        let snapshot = lock(&session).snapshot().unwrap();
        assert!(snapshot.recorded_again(&session).is_none());

        // A refusal before any WAV is replaced must not invalidate this read.
        let sidecar = secs_project::source_path(&wav);
        fs::create_dir(&sidecar).unwrap();
        assert!(
            lock(&session)
                .require_mut()
                .unwrap()
                .store_mut()
                .record(measurement("L", 1), None)
                .is_err()
        );
        assert!(snapshot.recorded_again(&session).is_none());
        fs::remove_dir(sidecar).unwrap();

        fs::rename(&path, path.with_extension("bak")).unwrap();
        fs::create_dir(&path).unwrap();
        let mut replacement = measurement("L", 1);
        replacement.ir[0] = 0.75;
        replacement.t0_s = 1.0;
        let result = lock(&session)
            .require_mut()
            .unwrap()
            .store_mut()
            .record(replacement, None);
        assert!(matches!(result, Err(secs_project::RecordError::Invalid(_))));
        assert_eq!(fs::read(wav).unwrap(), previous);
        let restored = snapshot
            .recorded_again(&session)
            .expect("discard the in-flight read");
        assert_eq!(restored.project.measurements, snapshot.project.measurements);
        assert!(restored.recorded_again(&session).is_none());
    }

    #[test]
    fn rerecord_with_equal_metadata_and_clear_both_invalidate_a_snapshot() {
        let mut fixture = StoreEditFixture::new("clear-after-rerecord");
        fixture.record_direct("R", 1);
        let session = Mutex::new(Session::default());
        lock(&session).open(fixture.open.path.clone()).unwrap();
        let before = lock(&session).snapshot().unwrap();
        let mut replacement = measurement("R", 1);
        replacement.ir[0] = 0.25;
        lock(&session)
            .require_mut()
            .unwrap()
            .store_mut()
            .record(replacement, None)
            .unwrap();
        let after = before.recorded_again(&session).unwrap();
        lock(&session)
            .require_mut()
            .unwrap()
            .store_mut()
            .remove_position(1)
            .unwrap();
        assert!(
            before
                .recorded_again(&session)
                .unwrap()
                .records()
                .is_empty()
        );
        assert!(after.recorded_again(&session).unwrap().records().is_empty());
    }

    #[test]
    fn cancelled_side_worker_cannot_take_the_new_owners_save() {
        let registry = JobRegistry::default();
        let queue = Arc::new(Mutex::new(SideMdatQueue::default()));
        let session = opened();
        let work = SideMdatWork {
            originals: lock(&session).snapshot().unwrap(),
            session: session.clone(),
            destination: "queue.mdat".into(),
            now_ms: 0,
            uuid: crate::Deps::default().uuid,
        };
        let (old, _) = lock(&queue).add(work.clone(), || registry.admit_side_mdat());
        let mut stale = SideMdatRun::new(queue.clone(), old);
        // The old worker is about to lock the queue. Cancel and re-admit first.
        registry.cancel(old).unwrap();
        let (new, _) = lock(&queue).add(work, || registry.admit_side_mdat());
        assert_ne!(new, old);
        assert!(stale.next().is_none());
        assert_eq!(lock(&queue).running.as_ref().unwrap().0, new);
        let mut current = SideMdatRun::new(queue, new);
        assert_eq!(current.next().unwrap().1.job, Some(new));
        assert!(current.next().is_none());
    }

    #[test]
    fn partial_import_during_mdat_build_protects_an_unchanged_destination() {
        let mut fixture = StoreEditFixture::new("original-after-import");
        fixture.record_direct("L", 1);
        let session = Arc::new(Mutex::new(Session::default()));
        lock(&session).open(fixture.open.path.clone()).unwrap();
        let destination = fixture.open.path.with_extension("mdat");
        let notes = crate::side_mdat::notes(1);
        let items = ["L", "R"].map(|role| secs_mdat::MeasurementInput {
            title: crate::side_mdat::title(role, 1),
            notes: notes.clone(),
            sample_rate_hz: 48_000,
            samples: vec![0.5, 0.25],
            start_time_s: 0.0,
            spl_offset_db: None,
            source_info: None,
            computed: false,
        });
        let now_ms = 1_704_164_645_000;
        let bytes = secs_mdat::build(
            &items,
            secs_mdat::TEMPLATE,
            None,
            now_ms,
            &mut || 1,
            &secs_compute::Context::serial(),
        )
        .unwrap();
        fs::write(&destination, &bytes).unwrap();
        let during_build = session.clone();
        let imported = Arc::new(AtomicBool::new(false));
        let injected = imported.clone();
        let work = SideMdatWork {
            originals: lock(&session).snapshot().unwrap(),
            session: session.clone(),
            destination: destination.clone(),
            now_ms,
            uuid: Arc::new(Mutex::new(Box::new(move || {
                if !injected.swap(true, Ordering::SeqCst) {
                    let mut result = measurement("L", 1);
                    result.source_info = Some(secs_mdat::SourceInfo {
                        notes: Some(notes.clone()),
                        date: Some(secs_mdat::SourceDate::Int(now_ms)),
                        ..Default::default()
                    });
                    lock(&during_build)
                        .require_mut()
                        .unwrap()
                        .store_mut()
                        .record(result, None)
                        .unwrap();
                }
                Ok(2)
            }))),
        };
        let (status, error) = run(
            &JobRegistry::default(),
            |_| {},
            move |job| {
                let queue = Mutex::new(SideMdatQueue::default());
                let Some(JobResult::Export(result)) =
                    write_side_mdat_entry(&queue, 1, &work, &job)?
                else {
                    panic!("expected notice")
                };
                assert!(result.files.is_empty());
                assert_eq!(result.notes[0].code, "side_mdat_kept");
                Ok(JobResult::Stopped)
            },
        );
        assert_eq!((status, error), (JobStatus::Succeeded, None));
        assert!(imported.load(Ordering::SeqCst));
        assert!(fs::read(destination).unwrap() == bytes);
    }

    #[test]
    fn prepared_cache_cannot_land_in_a_new_project_at_the_same_path() {
        let fixture = StoreEditFixture::new("cache-ticket");
        let path = fixture.open.path.clone();
        let session = Arc::new(Mutex::new(Session::default()));
        lock(&session)
            .create(path.clone(), "2.0", 0, false, false, &fixture.root)
            .unwrap();
        let ticket = lock(&session).ticket().unwrap();
        let cached = crate::cache::tests::sample();
        let stage = crate::cache::stage(&path, &cached).unwrap();
        let stale = session.clone();
        let target = path.clone();
        let (status, error) = run(
            &JobRegistry::default(),
            |_| {
                lock(&session)
                    .create(path.clone(), "2.1", 1, false, false, &fixture.root)
                    .unwrap();
            },
            move |job| {
                publish_results(
                    &stale,
                    ticket,
                    &job,
                    CacheOwner::Calibration,
                    &target,
                    cached,
                    Ok(stage),
                );
                Ok(JobResult::Stopped)
            },
        );
        assert_eq!((status, error), (JobStatus::Succeeded, None));
        assert!(!crate::cache::path(&path).exists());
        assert!(ProjectLock::path(&path).is_file());
        assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 3);
    }

    #[test]
    fn a_side_mdat_never_lands_beside_a_project_another_program_put_there() {
        let fixture = StoreEditFixture::new("side-mdat-replaced");
        let path = fixture.open.path.clone();
        let session = Arc::new(Mutex::new(Session::default()));
        lock(&session)
            .create(path.clone(), "2.0", 0, false, false, &fixture.root)
            .unwrap();
        lock(&session)
            .require_mut()
            .unwrap()
            .store_mut()
            .record(measurement("L", 1), None)
            .unwrap();
        let destination = path.with_extension("mdat");
        let work = SideMdatWork {
            originals: lock(&session).snapshot().unwrap(),
            session: session.clone(),
            destination: destination.clone(),
            now_ms: 0,
            uuid: crate::Deps::default().uuid,
        };
        let (status, error) = run(
            &JobRegistry::default(),
            |_| {
                Session::default()
                    .create(path.clone(), "2.1", 1, false, false, &fixture.root)
                    .unwrap();
            },
            move |job| {
                let queue = Mutex::new(SideMdatQueue::default());
                write_side_mdat_entry(&queue, 1, &work, &job).map(|_| JobResult::Stopped)
            },
        );
        assert_eq!(status, JobStatus::Failed);
        assert_eq!(error.unwrap().code, ErrorCode::StaleInputs);
        assert!(!destination.exists());
    }

    #[test]
    fn failed_replacement_keeps_the_previous_disk_generation() {
        let fixture = StoreEditFixture::new("replacement-rollback");
        let path = fixture.open.path.clone();
        let mut session = Session::default();
        session
            .create(path.clone(), "2.0", 0, false, false, &fixture.root)
            .unwrap();
        let generation = session.require().unwrap().disk_generation;
        // The directory cannot be set aside as a regular cache file.
        fs::create_dir_all(crate::cache::path(&path)).unwrap();
        assert!(
            Session::default()
                .create(path.clone(), "2.1", 1, false, false, &fixture.root)
                .is_err()
        );
        let guard = ProjectLock::acquire(&path).unwrap();
        guard.check(&path, generation).unwrap();
        assert!(
            fs::File::open(ProjectLock::path(&path))
                .unwrap()
                .try_lock_shared()
                .is_err()
        );
        drop(guard);
        session.save().unwrap();
    }

    #[test]
    fn store_edit_replace_positions_changes_the_project_only_when_it_saves() {
        let mut fixture = StoreEditFixture::new("replace-positions");
        for pos in [1, 2, 3] {
            fixture.record_direct("L", pos);
        }
        let mut tokens = Vec::new();
        for pos in [1, 3] {
            let removed = fixture.open.store.remove_position(pos).unwrap();
            tokens.push(push_position_undo(&mut fixture.open, removed));
        }
        fixture.open.mark_saved();
        let samples = || vec![(1, vec![measurement("L", 1)])];
        let path = fixture.open.path.clone();
        let backup = path.with_extension("bak");
        fs::rename(&path, &backup).unwrap();
        fs::create_dir(&path).unwrap();
        let error = fixture
            .open
            .store_mut()
            .replace_positions(samples(), &["L".into()])
            .unwrap_err();
        assert!(matches!(error, secs_project::RecordError::Invalid(_)));
        assert!(!fixture.open.is_dirty());
        assert!(
            tokens
                .iter()
                .all(|token| fixture.open.undo_payload(token).is_some())
        );

        fs::remove_dir(&path).unwrap();
        fs::rename(backup, &path).unwrap();
        fixture.open.edit(|project| project.name = "pending".into());
        fixture
            .open
            .store_mut()
            .replace_positions(samples(), &["L".into()])
            .unwrap();
        assert!(!fixture.open.is_dirty());
        assert_eq!(fixture.open.store.done_positions(None), [1]);
        // The WAV of position 1 is another one now; that of 3 is still there.
        assert!(fixture.open.undo_payload(&tokens[0]).is_none());
        assert!(fixture.open.undo_payload(&tokens[1]).is_some());
    }

    #[test]
    fn store_edit_record_saves_the_project_and_leaves_it_clean() {
        let mut fixture = StoreEditFixture::new("record-saved");
        fixture.open.edit(|project| project.name = "pending".into());
        fixture
            .open
            .store_mut()
            .record(measurement("L", 1), None)
            .unwrap();
        assert!(!fixture.open.is_dirty());
    }

    #[test]
    fn store_edit_record_save_failure_leaves_the_project_dirty() {
        let mut fixture = StoreEditFixture::new("record-save-failed");
        fs::remove_file(&fixture.open.path).unwrap();
        fs::create_dir(&fixture.open.path).unwrap();

        let error = fixture
            .open
            .store_mut()
            .record(measurement("L", 1), None)
            .unwrap_err();
        assert!(matches!(error, secs_project::RecordError::SaveFailed(_)));
        assert!(fixture.open.is_dirty());
    }

    #[test]
    fn store_edit_remove_position_marks_the_project_dirty() {
        let mut fixture = StoreEditFixture::new("remove-position");
        fixture.record_direct("L", 1);

        assert!(fixture.open.store_mut().remove_position(1).is_some());
        assert!(fixture.open.is_dirty());
        fixture.open.mark_saved();
        assert!(fixture.open.store_mut().remove_position(99).is_none());
        assert!(!fixture.open.is_dirty());
    }

    #[test]
    fn store_edit_restore_position_marks_the_project_dirty() {
        let mut fixture = StoreEditFixture::new("restore-position");
        fixture.record_direct("L", 1);
        let removed = fixture.open.store.remove_position(1).unwrap();

        fixture.open.store_mut().restore_position(removed).unwrap();
        assert!(fixture.open.is_dirty());
    }

    #[test]
    fn store_edit_failed_save_rollback_preserves_original_dirty_flag() {
        let mut fixture = StoreEditFixture::new("rollback-dirty");
        fixture.record_direct("L", 1);
        let mut guard = ProjectLock::acquire(&fixture.open.path).unwrap();
        guard.write_generation(1).unwrap();
        drop(guard);

        for initially_dirty in [false, true] {
            if initially_dirty {
                fixture.open.edit(|project| project.name = "edited".into());
            } else {
                fixture.open.mark_saved();
            }
            {
                let mut store = fixture.open.store_mut();
                let removed = store.remove_position(1).unwrap();
                assert!(store.save().is_err());
                store.restore_position(removed).unwrap();
            }
            assert_eq!(fixture.open.is_dirty(), initially_dirty);
        }

        let removed = fixture.open.store.remove_position(1).unwrap();
        for initially_dirty in [false, true] {
            if initially_dirty {
                fixture.open.edit(|project| project.name = "edited".into());
            } else {
                fixture.open.mark_saved();
            }
            {
                let mut store = fixture.open.store_mut();
                store.restore_position(removed.clone()).unwrap();
                assert!(store.save().is_err());
                assert!(store.remove_position(1).is_some());
            }
            assert_eq!(fixture.open.is_dirty(), initially_dirty);
        }
    }

    #[test]
    fn store_edit_replace_source_leaves_the_dirty_flag_unchanged() {
        let mut fixture = StoreEditFixture::new("replace-source");
        fixture.record_direct("L", 1);
        let source = secs_mdat::SourceInfo::default();

        fixture
            .open
            .store_mut()
            .replace_source("L", 1, Some(&source))
            .unwrap();
        assert!(!fixture.open.is_dirty());

        fixture.open.edit(|project| project.name = "pending".into());
        fixture
            .open
            .store_mut()
            .replace_source("L", 1, None)
            .unwrap();
        assert!(fixture.open.is_dirty());
    }

    #[test]
    fn store_edit_saved_records_then_a_failed_save_leave_the_project_dirty() {
        // The mdat import records row by row through StoreEdit::record. An
        // earlier row saves the file; a later row reaches memory but its save
        // fails, so the project must stay dirty although the save count grew.
        let mut fixture = StoreEditFixture::new("records-then-save-failed");
        let path = fixture.open.path.clone();
        {
            let mut store = fixture.open.store_mut();
            store.record(measurement("L", 1), None).unwrap();
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            let error = store.record(measurement("R", 1), None).unwrap_err();
            assert!(matches!(error, secs_project::RecordError::SaveFailed(_)));
        }
        assert!(fixture.open.is_dirty());
    }

    #[test]
    fn store_edit_disk_writes_refuse_stale_disk_generation_without_changing_disk_or_memory() {
        let mut fixture = StoreEditFixture::new("stale-generation");
        fixture.record_direct("L", 1);
        let path = fixture.open.path.clone();
        let mut guard = ProjectLock::acquire(&path).unwrap();
        guard.write_generation(1).unwrap();
        drop(guard);

        let secs_before = fs::read(&path).unwrap();
        let wav = secs_project::ir_file(&path, "L", 1);
        let wav_before = fs::read(&wav).unwrap();
        let records_before = fixture.open.project().measurements.clone();

        let mut replacement = measurement("L", 1);
        replacement.ir[0] = 0.75;
        let err = fixture
            .open
            .store_mut()
            .record(replacement.clone(), None)
            .unwrap_err();
        assert!(matches!(
            err,
            secs_project::RecordError::Invalid(secs_project::ProjectError::Io(_))
        ));

        let err = fixture
            .open
            .store_mut()
            .record_position(1, vec![replacement.clone()], &["L".into()])
            .unwrap_err();
        assert!(matches!(
            err,
            secs_project::RecordError::Invalid(secs_project::ProjectError::Io(_))
        ));

        let err = fixture
            .open
            .store_mut()
            .replace_positions(vec![(1, vec![replacement])], &["L".into()])
            .unwrap_err();
        assert!(matches!(
            err,
            secs_project::RecordError::Invalid(secs_project::ProjectError::Io(_))
        ));

        let err = fixture
            .open
            .store_mut()
            .replace_source("L", 1, Some(&secs_mdat::SourceInfo::default()))
            .unwrap_err();
        assert!(matches!(err, secs_project::ProjectError::Io(_)));

        let err = fixture.open.store_mut().save().unwrap_err();
        assert!(matches!(err, secs_project::ProjectError::Io(_)));

        assert!(!fixture.open.is_dirty());
        assert_eq!(fixture.open.project().measurements, records_before);
        assert_eq!(fs::read(&path).unwrap(), secs_before);
        assert_eq!(fs::read(&wav).unwrap(), wav_before);
        assert!(!secs_project::source_path(&wav).exists());
    }

    #[test]
    fn open_rejects_invalid_lock_entries_like_acquire() {
        let fixture = StoreEditFixture::new("open-invalid-lock");
        let path = fixture.open.path.clone();
        let lock_path = ProjectLock::path(&path);
        fs::create_dir(&lock_path).unwrap();
        let err = Session::default().open(path.clone()).unwrap_err();
        assert!(matches!(err, ServiceError::ProjectOpen { .. }));
        fs::remove_dir(&lock_path).unwrap();

        #[cfg(unix)]
        {
            let target = fixture.root.join("missing.lock");
            std::os::unix::fs::symlink(&target, &lock_path).unwrap();
            let err = Session::default().open(path.clone()).unwrap_err();
            assert!(matches!(err, ServiceError::ProjectOpen { .. }));
            fs::remove_file(&lock_path).unwrap();
        }
    }

    #[test]
    fn store_edit_save_clears_earlier_changes_but_not_later_ones() {
        let mut fixture = StoreEditFixture::new("save-order");
        fixture.record_direct("L", 1);
        fixture.record_direct("L", 2);
        {
            let mut store = fixture.open.store_mut();
            store.remove_position(1).unwrap();
            store.save().unwrap();
        }
        assert!(!fixture.open.is_dirty());

        {
            let mut store = fixture.open.store_mut();
            store.save().unwrap();
            store.remove_position(2).unwrap();
        }
        assert!(fixture.open.is_dirty());
    }

    #[test]
    fn store_edit_reads_leave_the_dirty_flag_unchanged() {
        let mut fixture = StoreEditFixture::new("reads");
        fixture.record_direct("L", 1);

        {
            let store = fixture.open.store_mut();
            assert!(store.source_of("L", 1).is_none());
        }
        assert!(!fixture.open.is_dirty());

        fixture.open.edit(|project| project.name = "pending".into());
        assert!(fixture.open.store_mut().source_of("L", 1).is_none());
        assert!(fixture.open.is_dirty());
    }

    #[test]
    fn project_snapshot_load_originals_checks_cancel_between_files_and_keeps_plan_order() {
        let root = std::env::temp_dir().join(format!(
            "secs-service-project-snapshot-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("room.secs");
        let mut store = MeasurementStore::new(&path, Project::from_preset("2.0").unwrap());
        for role in ["A", "R", "L"] {
            store
                .record(
                    MeasurementResult {
                        role: role.into(),
                        pos: 1,
                        ir: vec![0.0, 1.0, 0.0],
                        sample_rate: 48_000,
                        t0_s: 0.0,
                        spl_db: None,
                        spl_offset_db: None,
                        snr_db: None,
                        uuid: None,
                        source: None,
                        source_info: None,
                    },
                    None,
                )
                .unwrap();
        }
        let session = Arc::new(Mutex::new(Session {
            open: Some(OpenProject {
                disk_generation: 0,
                path,
                store,
                dirty: false,
                tutorial: false,
                tutorial_folder: None,
                results: crate::results::ResultBook::default(),
                identity: next_identity(),
                undo: Default::default(),
            }),
            last_export: None,
        }));
        let snapshot = lock(&session).snapshot().unwrap();
        let roles = Arc::new(Mutex::new(Vec::new()));
        let captured = roles.clone();
        let registry = JobRegistry::default();
        let finished = Arc::new(Finished::default());
        let started = registry
            .start(
                JobKind::Export,
                finished.clone(),
                Arc::new(secs_compute::FixedMemory(u64::MAX)),
                move |job| {
                    let budget = secs_compute::MemoryBudget::new(u64::MAX);
                    let loaded = snapshot.load_originals(&job, &budget)?;
                    *lock(&captured) = loaded.values.into_iter().map(|value| value.role).collect();
                    Ok(JobResult::Stopped)
                },
            )
            .unwrap();
        assert_eq!(finished.wait(started.job), (JobStatus::Succeeded, None));
        assert_eq!(&*lock(&roles), &["L", "R", "A"]);

        let snapshot = lock(&session).snapshot().unwrap();
        let registry = JobRegistry::default();
        let events = Arc::new(CancelOnFirstRead {
            registry: registry.clone(),
            finished: Finished::default(),
            reads: AtomicU64::new(0),
        });
        let started = registry
            .start(
                JobKind::Export,
                events.clone(),
                Arc::new(secs_compute::FixedMemory(u64::MAX)),
                move |job| {
                    let budget = secs_compute::MemoryBudget::new(u64::MAX);
                    snapshot.load_originals(&job, &budget)?;
                    Ok(JobResult::Stopped)
                },
            )
            .unwrap();
        let (status, error) = events.finished.wait(started.job);
        assert_eq!(status, JobStatus::Cancelled);
        assert_eq!(error.unwrap().code, ErrorCode::Cancelled);
        assert_eq!(events.reads.load(Ordering::SeqCst), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_recording_ends_the_undo_of_its_own_position_only() {
        let folder = std::env::temp_dir().join(format!("secs-undo-record-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut open = project();
        open.path = folder.join("room.secs");
        open.store = MeasurementStore::new(&open.path, Project::default());
        open.store.save().unwrap();
        let result = |pos| secs_project::MeasurementResult {
            role: "L".into(),
            pos,
            ir: vec![1.0, 0.5],
            sample_rate: 48_000,
            t0_s: 0.0,
            spl_db: None,
            spl_offset_db: None,
            snr_db: None,
            uuid: None,
            source: None,
            source_info: None,
        };
        let token = |open: &mut OpenProject, pos| {
            open.store_mut().record(result(pos), None).unwrap();
            let removed = open.store_mut().remove_position(pos).unwrap();
            push_position_undo(open, removed)
        };
        let second = token(&mut open, 2);
        assert!(open.undo_payload(&second).is_some());
        let first = token(&mut open, 1);
        let layout = push_measurements_undo(&mut open, PyJson::Array(Vec::new()), true);
        open.store_mut().record(result(1), None).unwrap();
        assert!(open.undo_payload(&second).is_some());
        assert!(open.undo_payload(&first).is_none());
        assert!(open.undo_payload(&layout).is_none());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn record_undo_hands_the_payload_back_once_and_caps_at_sixteen() {
        let mut open = project();
        let first = push_measurements_undo(&mut open, PyJson::Int("0".into()), true);
        assert!(first.starts_with(&format!("{}-", open.identity)));
        for value in 1..=16 {
            push_measurements_undo(&mut open, PyJson::Int(value.to_string()), true);
        }
        assert!(open.take_undo(&first).is_none());

        let token = push_measurements_undo(&mut open, PyJson::Int("once".into()), true);
        assert!(matches!(
            open.take_undo(&token),
            Some(UndoPayload::Measurements { measurements: PyJson::Int(value), .. }) if value == "once"
        ));
        assert!(open.take_undo(&token).is_none());
    }

    /// Opens another project, as `project_new` or `project_open` would.
    fn replace(session: &Mutex<Session>) {
        lock(session).open = Some(project());
    }

    fn dirty(session: &Mutex<Session>) -> bool {
        lock(session).require().unwrap().dirty
    }

    fn cancellable(registry: &JobRegistry, job: JobId) -> bool {
        registry
            .snapshots()
            .into_iter()
            .find(|snapshot| snapshot.job == job)
            .expect("the job is listed")
            .cancellable
    }

    /// Starts `body` as a real job, lets the test act before it commits,
    /// and waits for its finish.
    fn run(
        registry: &JobRegistry,
        before_commit: impl FnOnce(JobId),
        body: impl FnOnce(JobContext) -> Result<JobResult, IpcError> + Send + 'static,
    ) -> (JobStatus, Option<IpcError>) {
        let events = Arc::new(Finished::default());
        let (release, gate) = mpsc::channel::<()>();
        let started = registry
            .start(
                JobKind::Calibrate,
                events.clone(),
                Arc::new(secs_compute::FixedMemory(u64::MAX)),
                move |job| {
                    gate.recv().expect("the test releases the job");
                    body(job)
                },
            )
            .unwrap();
        before_commit(started.job);
        release.send(()).unwrap();
        events.wait(started.job)
    }

    #[test]
    fn ticket_needs_an_open_project() {
        let error = Session::default().ticket().unwrap_err();
        assert_eq!(error.code, ErrorCode::ProjectNotOpen);
        let session = opened();
        let ticket = lock(&session).ticket().unwrap();
        assert_eq!(lock(&session).ticket().unwrap(), ticket);
        replace(&session);
        assert_ne!(lock(&session).ticket().unwrap(), ticket);
    }

    #[test]
    fn final_commit_refuses_a_stale_ticket_before_begin_commit() {
        let registry = JobRegistry::default();
        let session = opened();
        let ticket = lock(&session).ticket().unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let still_cancellable = Arc::new(AtomicBool::new(false));
        let (job_session, job_ran, job_cancellable, job_registry) = (
            session.clone(),
            ran.clone(),
            still_cancellable.clone(),
            registry.clone(),
        );
        let (status, error) = run(
            &registry,
            |_| replace(&session),
            move |job| {
                let outcome = commit(&job_session, ticket, &job, Finality::Final, |_| {
                    job_ran.store(true, Ordering::SeqCst);
                    Ok(((), true))
                });
                job_cancellable.store(cancellable(&job_registry, job.id()), Ordering::SeqCst);
                outcome.map(|()| JobResult::Stopped)
            },
        );
        let error = error.expect("a stale commit fails");
        assert_eq!(status, JobStatus::Failed);
        assert_eq!(error.code, ErrorCode::StaleInputs);
        assert_eq!(error.detail, "project changed while computing");
        assert!(!ran.load(Ordering::SeqCst));
        assert!(still_cancellable.load(Ordering::SeqCst));
        assert!(!dirty(&session));
    }

    #[test]
    fn final_commit_reports_cancelled_before_running_the_change() {
        let registry = JobRegistry::default();
        let session = opened();
        let ticket = lock(&session).ticket().unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let (job_session, job_ran) = (session.clone(), ran.clone());
        let (status, error) = run(
            &registry,
            |job| {
                registry.cancel(job).unwrap();
            },
            move |job| {
                commit(&job_session, ticket, &job, Finality::Final, |_| {
                    job_ran.store(true, Ordering::SeqCst);
                    Ok(((), true))
                })
                .map(|()| JobResult::Stopped)
            },
        );
        assert_eq!(status, JobStatus::Cancelled);
        assert_eq!(
            error.expect("a cancelled commit fails").code,
            ErrorCode::Cancelled
        );
        assert!(!ran.load(Ordering::SeqCst));
        assert!(!dirty(&session));
    }

    #[test]
    fn a_cancelled_stale_ticket_finishes_with_the_canonical_cancelled_error() {
        let registry = JobRegistry::default();
        let session = opened();
        let ticket = lock(&session).ticket().unwrap();
        let job_session = session.clone();
        let (status, error) = run(
            &registry,
            |job| {
                registry.cancel(job).unwrap();
                replace(&session);
            },
            move |job| {
                commit(
                    &job_session,
                    ticket,
                    &job,
                    Finality::Final,
                    |_| -> Result<((), bool), IpcError> {
                        unreachable!("change runs only for the current project")
                    },
                )
                .map(|()| JobResult::Stopped)
            },
        );
        assert_eq!(status, JobStatus::Cancelled);
        assert_eq!(
            error.expect("the cancelled job has one error shape").code,
            ErrorCode::Cancelled
        );
    }

    #[test]
    fn final_commit_runs_the_change_after_begin_commit_and_dirty_follows_the_return_value() {
        for changed in [false, true] {
            let registry = JobRegistry::default();
            let session = opened();
            let ticket = lock(&session).ticket().unwrap();
            let seen = Arc::new(Mutex::new(None));
            let (job_session, job_seen, job_registry) =
                (session.clone(), seen.clone(), registry.clone());
            let (status, error) = run(
                &registry,
                |_| {},
                move |job| {
                    let id = job.id();
                    let value = commit(&job_session, ticket, &job, Finality::Final, |open| {
                        // `begin_commit` already made the job non-cancellable.
                        let cancellable = cancellable(&job_registry, id);
                        Ok(((open.path.clone(), cancellable), changed))
                    })?;
                    *lock(&job_seen) = Some(value);
                    Ok(JobResult::Stopped)
                },
            );
            assert_eq!((status, error), (JobStatus::Succeeded, None));
            assert_eq!(
                lock(&seen).take(),
                Some((PathBuf::from("commit-test.secs"), false))
            );
            assert_eq!(dirty(&session), changed);
        }
    }

    #[test]
    fn a_failing_change_leaves_dirty_alone_for_final_and_phase_commits() {
        for finality in [Finality::Final, Finality::Phase] {
            let registry = JobRegistry::default();
            let session = opened();
            let ticket = lock(&session).ticket().unwrap();
            let job_session = session.clone();
            let (status, error) = run(
                &registry,
                |_| {},
                move |job| {
                    commit(
                        &job_session,
                        ticket,
                        &job,
                        finality,
                        |_| -> Result<((), bool), IpcError> {
                            Err(IpcError::new(ErrorCode::ProjectIo, "disk full"))
                        },
                    )
                    .map(|()| JobResult::Stopped)
                },
            );
            assert_eq!(status, JobStatus::Failed);
            assert_eq!(error.unwrap().code, ErrorCode::ProjectIo);
            assert!(!dirty(&session));
        }
    }

    #[test]
    fn phase_commit_after_cancel_is_cancelled_and_leaves_the_job_cancellable() {
        let registry = JobRegistry::default();
        let session = opened();
        let ticket = lock(&session).ticket().unwrap();
        let still_cancellable = Arc::new(AtomicBool::new(false));
        let (job_session, job_cancellable, job_registry) =
            (session.clone(), still_cancellable.clone(), registry.clone());
        let (status, error) = run(
            &registry,
            |job| {
                registry.cancel(job).unwrap();
            },
            move |job| {
                let outcome = commit(&job_session, ticket, &job, Finality::Phase, |_| {
                    Ok(((), true))
                });
                job_cancellable.store(cancellable(&job_registry, job.id()), Ordering::SeqCst);
                outcome.map(|()| JobResult::Stopped)
            },
        );
        assert_eq!(status, JobStatus::Cancelled);
        assert_eq!(error.unwrap().code, ErrorCode::Cancelled);
        assert!(still_cancellable.load(Ordering::SeqCst));
        assert!(!dirty(&session));
    }

    #[test]
    fn phase_commit_survives_a_later_cancel_and_the_next_phase_fails() {
        let registry = JobRegistry::default();
        let session = opened();
        let ticket = lock(&session).ticket().unwrap();
        let job_session = session.clone();
        let (status, error) = run(
            &registry,
            |_| {},
            move |job| {
                commit(&job_session, ticket, &job, Finality::Phase, |open| {
                    open.edit(|project| project.name = "phase one".into());
                    Ok(((), true))
                })?;
                job.cancel().cancel();
                commit(&job_session, ticket, &job, Finality::Phase, |_| {
                    Ok(((), true))
                })?;
                Ok(JobResult::Stopped)
            },
        );
        assert_eq!(status, JobStatus::Cancelled);
        assert_eq!(error.unwrap().code, ErrorCode::Cancelled);
        assert_eq!(
            lock(&session).require().unwrap().project().name,
            "phase one"
        );
        assert!(dirty(&session));
    }

    #[test]
    fn streaming_commit_returns_its_value_keeps_clean_and_stays_cancellable() {
        let registry = JobRegistry::default();
        let session = opened();
        let ticket = lock(&session).ticket().unwrap();
        let seen = Arc::new(Mutex::new(None));
        let (job_session, job_registry, job_seen) =
            (session.clone(), registry.clone(), seen.clone());
        let (status, error) = run(
            &registry,
            |_| {},
            move |job| {
                let value = commit(&job_session, ticket, &job, Finality::Streaming, |_| {
                    Ok((7, false))
                })?;
                *lock(&job_seen) = Some((value, cancellable(&job_registry, job.id())));
                Ok(JobResult::Stopped)
            },
        );
        assert_eq!((status, error), (JobStatus::Succeeded, None));
        assert_eq!(lock(&seen).take(), Some((7, true)));
        assert!(!dirty(&session));
    }

    #[test]
    fn streaming_commit_checks_only_the_ticket_even_when_cancelled() {
        let registry = JobRegistry::default();
        let stale_session = opened();
        let stale = lock(&stale_session).ticket().unwrap();
        let stale_ran = Arc::new(AtomicBool::new(false));
        let (job_session, job_ran) = (stale_session.clone(), stale_ran.clone());
        let (_, error) = run(
            &registry,
            |_| replace(&stale_session),
            move |job| {
                commit(&job_session, stale, &job, Finality::Streaming, |_| {
                    job_ran.store(true, Ordering::SeqCst);
                    Ok(((), true))
                })
                .map(|()| JobResult::Stopped)
            },
        );
        assert_eq!(error.unwrap().code, ErrorCode::StaleInputs);
        assert!(!stale_ran.load(Ordering::SeqCst));

        let registry = JobRegistry::default();
        let session = opened();
        let ticket = lock(&session).ticket().unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let (job_session, job_ran) = (session.clone(), ran.clone());
        let (status, error) = run(
            &registry,
            |job| {
                registry.cancel(job).unwrap();
            },
            move |job| {
                commit(&job_session, ticket, &job, Finality::Streaming, |_| {
                    job_ran.store(true, Ordering::SeqCst);
                    Ok(((), true))
                })
                .map(|()| JobResult::Stopped)
            },
        );
        assert_eq!(status, JobStatus::Cancelled);
        assert_eq!(error.unwrap().code, ErrorCode::Cancelled);
        assert!(ran.load(Ordering::SeqCst));
        assert!(dirty(&session));
    }
}
