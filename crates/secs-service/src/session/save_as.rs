//! Save As: the open project under another path, with a copy of its
//! measurement folder.
//!
//! The folder can hold hundreds of megabytes and the destination can be a slow
//! disk, so it is copied without the session ([`SaveAs::copy`]) and only what
//! changed meanwhile is copied again with it ([`SaveAs::install`]). The project
//! file is written from the project as it is then, so nothing edited or
//! measured during the copy is lost (docs/DEVIATIONS.md F25).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use secs_project::{MeasurementStore, PyJson};

use super::OpenProject;
use crate::{LogLevel, LogSink, ServiceError};

/// The staged copy of a project at `source`, not yet under its new name.
/// Dropping it removes what is staged.
#[derive(Debug)]
pub(super) struct SaveAs {
    source: PathBuf,
    destination: PathBuf,
    staged_project: PathBuf,
    staged_irs: PathBuf,
    copied: Copied,
}

/// The files a [`sync_tree`] copied, with what they were then. `None` when a
/// later write could look the same, so the file is copied again.
type Copied = BTreeMap<PathBuf, Option<(u64, SystemTime)>>;

/// Some file systems keep modification times to two seconds (FAT).
const COARSEST_MODIFIED: Duration = Duration::from_secs(3);

impl SaveAs {
    /// Checks `destination` and copies the measurement folder of the project
    /// at `source` beside it.
    pub(super) fn copy(source: &Path, destination: &Path) -> Result<Self, ServiceError> {
        let failed = |error| write_failed(destination, error);
        let source_irs = source.with_extension("irs");
        let destination_irs = destination.with_extension("irs");
        if nests(source, &source_irs, &destination_irs).map_err(failed)? {
            return Err(ServiceError::InvalidRequest(
                "cannot save a project inside its own measurement folder".into(),
            ));
        }
        if destination.exists() && !destination.is_file() {
            return Err(failed(io::Error::new(
                io::ErrorKind::IsADirectory,
                "project destination is not a file",
            )));
        }
        check_destination(destination, &destination_irs)?;
        let parent = destination.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(failed)?;
        let staged_irs = unique_sibling(&destination_irs, "tmp").map_err(failed)?;
        fs::create_dir(&staged_irs).map_err(failed)?;
        let mut copy = Self {
            source: source.to_owned(),
            destination: destination.to_owned(),
            staged_project: PathBuf::new(),
            staged_irs,
            copied: Copied::new(),
        };
        copy.staged_project = unique_sibling(destination, "tmp").map_err(failed)?;
        sync_tree(&source_irs, &copy.staged_irs, &mut copy.copied)
            .map_err(|error| error.of_save(destination))?;
        Ok(copy)
    }

    /// The path the project had when it was copied.
    pub(super) fn source(&self) -> &Path {
        &self.source
    }

    /// Puts the copy in place and moves `open` to it. Returns the project and
    /// folder it replaced, set aside under other names, for the caller to
    /// remove with [`remove_replaced`] once it has let the session go.
    pub(super) fn install(self, open: &mut OpenProject) -> Result<Vec<PathBuf>, ServiceError> {
        self.install_using(open, |from, to| fs::rename(from, to))
    }

    fn install_using(
        mut self,
        open: &mut OpenProject,
        mut rename: impl FnMut(&Path, &Path) -> io::Result<()>,
    ) -> Result<Vec<PathBuf>, ServiceError> {
        let failed = |error| write_failed(&self.destination, error);
        let destination_irs = self.destination.with_extension("irs");
        let source_irs = self.source.with_extension("irs");
        sync_tree(&source_irs, &self.staged_irs, &mut self.copied)
            .map_err(|error| error.of_save(&self.destination))?;
        // Another program's project at the source path has other WAVs under the
        // names this project's entries use. Checked after the copy: a
        // replacement raises the generation before it moves any file.
        drop(
            super::ProjectLock::hold_unreplaced(&self.source, open.disk_generation)
                .map_err(|error| write_failed(&self.source, error))?,
        );
        let mut project = open.project().clone();
        check_destination(&self.destination, &destination_irs)?;
        let paths = IrPaths::new(&self.source, &self.destination);
        // Rewrite a copy so a failed save leaves the original Undo paths usable.
        let mut undo = open.undo.clone();
        let active = match &mut project.measurements {
            PyJson::Array(records) => records.as_mut_slice(),
            _ => &mut [],
        };
        let removed = undo.iter_mut().flat_map(|undo| undo.entries_mut());
        for entry in active.iter_mut().chain(removed) {
            for file in paths.rewrite(entry) {
                if !self.staged_irs.join(&file).is_file() {
                    return Err(ServiceError::ProjectRead {
                        path: source_irs.join(file),
                        source: io::ErrorKind::NotFound.into(),
                    });
                }
            }
        }
        // The name a new project gets from its file follows the file; one the
        // user chose stays.
        let stem = |path: &Path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        };
        if Some(&project.name) == stem(&self.source).as_ref()
            && let Some(name) = stem(&self.destination)
        {
            project.name = name;
        }
        MeasurementStore::new(&self.staged_project, project.clone())
            .save()
            .map_err(|source| ServiceError::ProjectWrite {
                path: self.destination.clone(),
                source,
            })?;

        let mut guard = super::ProjectLock::acquire(&self.destination).map_err(failed)?;
        check_destination(&self.destination, &destination_irs)?;
        let (generation, moved) = guard.replace(&self.destination, || {
            let mut moved = Vec::new();
            let swapped = (|| {
                for path in [&self.destination, &destination_irs] {
                    moved.push((path, set_aside(path, &mut rename)?));
                }
                rename(&self.staged_irs, &destination_irs)?;
                // Last, so the project file never appears without its measurements.
                rename(&self.staged_project, &self.destination)
            })();
            if let Err(source) = swapped {
                let mut backups = Vec::new();
                let mut restore = None;
                for (path, aside) in moved.into_iter().rev() {
                    // What is at `path` now is this copy or nothing.
                    let cleared = remove_path(path);
                    let Some(aside) = aside else { continue };
                    if let Err(error) = cleared.and_then(|()| rename(&aside, path)) {
                        backups.push(aside);
                        restore = Some(error);
                    }
                }
                return Err(match restore {
                    None => failed(source),
                    Some(restore) => ServiceError::SaveRollback {
                        path: self.destination.clone(),
                        source,
                        backups,
                        restore,
                    },
                });
            }
            Ok(moved)
        })?;
        let replaced = moved.into_iter().filter_map(|(_, aside)| aside).collect();
        open.undo = undo;
        open.store = open.store().relocated(self.destination.clone(), project);
        open.path = self.destination.clone();
        open.disk_generation = generation;
        open.mark_saved();
        Ok(replaced)
    }
}

impl Drop for SaveAs {
    fn drop(&mut self) {
        // Installed, both names are gone already.
        let _ = remove_path(&self.staged_project);
        let _ = remove_path(&self.staged_irs);
    }
}

/// Removes what a save replaced. The save is complete either way; what stays
/// is hidden and as large as the project, so the log names it.
pub(super) fn remove_replaced(paths: &[PathBuf], log: &LogSink) {
    remove_replaced_using(paths, log, remove_path);
}

fn remove_replaced_using(
    paths: &[PathBuf],
    log: &LogSink,
    remove: impl Fn(&Path) -> io::Result<()>,
) {
    for path in paths {
        if let Err(error) = remove(path) {
            log(
                LogLevel::Warn,
                "save",
                &format!(
                    "could not remove the replaced project file or folder {}: {error}",
                    path.display()
                ),
            );
        }
    }
}

/// A folder without a project beside it holds measurements that no question
/// about replacing `project` was asked for.
fn check_destination(project: &Path, folder: &Path) -> Result<(), ServiceError> {
    let failed = |error| write_failed(folder, error);
    if !project.try_exists().map_err(failed)?
        && folder.try_exists().map_err(failed)?
        && (!folder.is_dir() || fs::read_dir(folder).map_err(failed)?.next().is_some())
    {
        return Err(ServiceError::MeasurementFolderExists(folder.to_owned()));
    }
    Ok(())
}

fn write_failed(destination: &Path, error: io::Error) -> ServiceError {
    ServiceError::ProjectWrite {
        path: destination.to_owned(),
        source: error.into(),
    }
}

/// Which side of a copy failed: what to look at is another file, and a denied
/// one lacks another permission.
#[derive(Debug)]
enum CopyError {
    Read(PathBuf, io::Error),
    Write(io::Error),
}

impl CopyError {
    fn read(path: &Path) -> impl Fn(io::Error) -> Self {
        move |error| Self::Read(path.to_owned(), error)
    }

    fn of_save(self, destination: &Path) -> ServiceError {
        match self {
            Self::Read(path, source) => ServiceError::ProjectRead { path, source },
            Self::Write(error) => write_failed(destination, error),
        }
    }
}

/// Whether the source and destination folders of a save would contain one
/// another, or the destination folder the project itself.
fn nests(project: &Path, source: &Path, destination: &Path) -> io::Result<bool> {
    let source_exists = source.is_dir();
    let project = normalised_path(project)?;
    let source = normalised_path(source)?;
    let destination = normalised_path(destination)?;
    Ok((destination == source && source_exists)
        || destination.starts_with(&source) && destination != source
        || source.starts_with(&destination) && source != destination
        || project.starts_with(&destination))
}

fn normalised_path(path: &Path) -> io::Result<PathBuf> {
    // A save destination may not exist yet. Resolve its deepest existing
    // ancestor, then append the missing components without following links.
    let mut existing = path;
    let mut rest = Vec::new();
    let resolved = loop {
        match existing.canonicalize() {
            Ok(path) => break path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                rest.push(existing.file_name().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "invalid measurement folder")
                })?);
                existing = existing
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
            }
            Err(error) => return Err(error),
        }
    };
    Ok(rest
        .iter()
        .rev()
        .fold(resolved, |resolved, part| resolved.join(part)))
}

fn unique_sibling(path: &Path, kind: &str) -> io::Result<PathBuf> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project");
    static TEMP: AtomicU64 = AtomicU64::new(0);
    for _ in 0..100 {
        let id = TEMP.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{name}.{kind}-{}-{id}", std::process::id()));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not reserve a project staging path",
    ))
}

fn set_aside(
    path: &Path,
    rename: &mut impl FnMut(&Path, &Path) -> io::Result<()>,
) -> io::Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    let aside = unique_sibling(path, "old")?;
    rename(path, &aside)?;
    Ok(Some(aside))
}

fn remove_path(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// Makes `destination` hold the files of `source`, copying those that are not
/// in `copied` as they are now: everything the first time, and after that only
/// what was written, added or removed since. Files may come and go meanwhile,
/// as the temporary files of a running job do.
fn sync_tree(source: &Path, destination: &Path, copied: &mut Copied) -> Result<(), CopyError> {
    if !source.is_dir() {
        return Ok(());
    }
    let mut present = BTreeSet::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        fs::create_dir_all(destination.join(&folder)).map_err(CopyError::Write)?;
        let from = source.join(&folder);
        for entry in fs::read_dir(&from).map_err(CopyError::read(&from))? {
            let entry = entry.map_err(CopyError::read(&from))?;
            let relative = folder.join(entry.file_name());
            let kind = entry.file_type().map_err(CopyError::read(&entry.path()))?;
            if kind.is_dir() {
                folders.push(relative);
                continue;
            }
            match copy_changed(
                &entry.path(),
                &destination.join(&relative),
                &relative,
                copied,
            ) {
                Ok(()) => {
                    present.insert(relative);
                }
                Err(CopyError::Read(_, error)) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    for gone in copied.extract_if(.., |path, _| !present.contains(path)) {
        remove_path(&destination.join(gone.0)).map_err(CopyError::Write)?;
    }
    Ok(())
}

fn copy_changed(
    from: &Path,
    to: &Path,
    relative: &Path,
    copied: &mut Copied,
) -> Result<(), CopyError> {
    // Read before copying: a write during the copy then shows as a change.
    let metadata = fs::metadata(from).map_err(CopyError::read(from))?;
    let modified = metadata.modified().map_err(CopyError::read(from))?;
    let now = (metadata.len(), modified);
    if copied.get(relative) == Some(&Some(now)) {
        return Ok(());
    }
    let settled = modified.elapsed().is_ok_and(|age| age > COARSEST_MODIFIED);
    copied.insert(relative.to_owned(), settled.then_some(now));
    // Not `fs::copy`: on Windows it can keep a job from replacing the file
    // while it is copied, and it would carry a read-only mark along. Not
    // `io::copy`: its error does not say which side failed.
    let mut source = fs::File::open(from).map_err(CopyError::read(from))?;
    let mut copy = fs::File::create(to).map_err(CopyError::Write)?;
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        match source.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(length) => copy
                .write_all(&buffer[..length])
                .map_err(CopyError::Write)?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(CopyError::read(from)(error)),
        }
    }
}

/// Finds the WAV paths of measurement entries that lead into the source's
/// folder and gives them the destination's.
struct IrPaths {
    old: PathBuf,
    /// The folder as the reader sees it: on a disk that ignores case or
    /// Unicode form, an entry may name it another way.
    resolved: Option<PathBuf>,
    new_name: String,
}

impl IrPaths {
    fn new(source: &Path, destination: &Path) -> Self {
        let old = source.with_extension("irs");
        let resolved = normalised_path(&old).ok();
        let new_name = destination
            .with_extension("irs")
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Self {
            old,
            resolved,
            new_name,
        }
    }

    fn relative(&self, path: &str) -> Option<PathBuf> {
        self.relative_using(path, cfg!(windows), normalised_path)
    }

    fn relative_using(
        &self,
        path: &str,
        windows: bool,
        resolve: impl FnOnce(&Path) -> io::Result<PathBuf>,
    ) -> Option<PathBuf> {
        // Both separators, as the prefix below reads them on every system.
        let text = path.replace('\\', "/");
        if path.is_empty()
            || MeasurementStore::reject_before_io(&self.old, Path::new(&text), windows)
        {
            return None;
        }
        let name = self.old.file_name()?.to_str()?;
        if let Some(rest) = path
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix(['/', '\\']))
        {
            // Only names inside the folder: joined to one, a rest that starts
            // with a separator or a drive would replace it.
            let mut inside = PathBuf::new();
            for part in rest.split(['/', '\\']) {
                match part {
                    "" | "." => {}
                    _ if part == ".." || part.contains(':') => return None,
                    _ => inside.push(part),
                }
            }
            return (!inside.as_os_str().is_empty()).then_some(inside);
        }
        resolve(&self.old.parent()?.join(path))
            .ok()?
            .strip_prefix(self.resolved.as_ref()?)
            .ok()
            .map(Path::to_owned)
    }

    /// Points the WAV paths of a measurement entry at the new folder. Returns
    /// the files they name, relative to it; a path outside the old folder
    /// stays as it is and is not among them.
    fn rewrite(&self, record: &mut PyJson) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let irs = record.object_mut().and_then(|fields| {
            let (_, irs) = fields.iter_mut().find(|(key, _)| key == "ir")?;
            irs.object_mut()
        });
        for (_, value) in irs.into_iter().flatten() {
            let PyJson::Str(path) = value else { continue };
            let Some(rest) = self.relative(path) else {
                continue;
            };
            *path = format!(
                "{}/{}",
                self.new_name,
                rest.to_string_lossy().replace('\\', "/")
            );
            files.push(rest);
        }
        files
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Session;
    use secs_project::MeasurementResult;

    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "secs-service-save-as-{name}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        /// An open project at `<root>/<name>.secs` with one measurement.
        fn project(&self, name: &str) -> Session {
            let mut session = Session::default();
            session
                .create(
                    self.0.join(format!("{name}.secs")),
                    "2.0",
                    0,
                    false,
                    false,
                    &self.0,
                )
                .unwrap();
            record(session.require_mut().unwrap(), "L", 1.0);
            session
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn record(open: &mut OpenProject, role: &str, first: f32) {
        open.store
            .record(
                MeasurementResult {
                    role: role.into(),
                    pos: 1,
                    ir: vec![first, 0.5, 0.25],
                    sample_rate: 48_000,
                    t0_s: 0.0,
                    spl_db: None,
                    spl_offset_db: None,
                    snr_db: None,
                    uuid: Some(format!("{role}-{first}")),
                    source: None,
                    source_info: None,
                },
                None,
            )
            .unwrap();
    }

    fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                (
                    path.file_name().unwrap().into(),
                    fs::read(&path).unwrap_or_default(),
                )
            })
            .collect()
    }

    #[test]
    fn what_changed_during_the_copy_is_in_the_saved_project_td409() {
        let root = Root::new("changes");
        let mut session = root.project("room");
        let source = root.0.join("room.secs");
        let source_irs = root.0.join("room.irs");
        fs::write(source_irs.join("old.wav"), b"removed meanwhile").unwrap();
        // Settled long ago, so only its new size and time show the rewrite.
        let cache = source_irs.join("secs_run_cache.json");
        fs::write(&cache, b"before").unwrap();
        fs::File::options()
            .write(true)
            .open(&cache)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        let target = root.0.join("copy/moved.secs");

        let copy = SaveAs::copy(&source, &target).unwrap();
        let open = session.require_mut().unwrap();
        // The same length and, on a coarse clock, the same time as the copied one.
        record(open, "L", 2.0);
        record(open, "R", 3.0);
        fs::remove_file(source_irs.join("old.wav")).unwrap();
        fs::write(&cache, b"after").unwrap();
        open.edit(|project| project.name = "renamed during the copy".into());
        copy.install(open).unwrap();

        assert_eq!(open.path, target);
        assert!(!open.is_dirty());
        let saved = MeasurementStore::open(&target).unwrap();
        assert_eq!(saved.project().name, "renamed during the copy");
        assert_eq!(
            saved.entry_for(1).unwrap().uuid,
            BTreeMap::from([
                ("L".to_owned(), Some("L-2".to_owned())),
                ("R".to_owned(), Some("R-3".to_owned()))
            ])
        );
        let copied = files(&root.0.join("copy/moved.irs"));
        assert_eq!(copied, files(&source_irs));
        assert_eq!(copied[Path::new("secs_run_cache.json")], b"after");
        let mut installed = files(&root.0.join("copy"));
        assert!(installed.remove(Path::new(".moved.secs2r.lock")).is_some());
        assert_eq!(installed.len(), 2, "staging was left");
    }

    #[test]
    fn a_file_copied_once_is_not_copied_again_td409() {
        let root = Root::new("once");
        let (source, destination) = (root.0.join("from"), root.0.join("to"));
        fs::create_dir_all(&source).unwrap();
        let path = source.join("L_P1.wav");
        fs::write(&path, b"measurement").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        let mut copied = Copied::new();
        sync_tree(&source, &destination, &mut copied).unwrap();
        let there = destination.join("L_P1.wav");
        fs::write(&there, b"untouched").unwrap();
        sync_tree(&source, &destination, &mut copied).unwrap();
        assert_eq!(fs::read(&there).unwrap(), b"untouched");
    }

    #[cfg(unix)]
    #[test]
    fn a_measurement_that_cannot_be_read_is_named_not_the_destination_td208() {
        let root = Root::new("unreadable");
        drop(root.project("room"));
        // Unreadable for every user, root included: a link to itself.
        let broken = root.0.join("room.irs/R_P1.wav");
        std::os::unix::fs::symlink(&broken, &broken).unwrap();

        let copied = SaveAs::copy(&root.0.join("room.secs"), &root.0.join("copy.secs"));

        let error = secs_types::ipc::IpcError::from(copied.unwrap_err());
        assert_eq!(error.code, secs_types::ipc::ErrorCode::ProjectIo);
        assert_eq!(error.params["path"], broken.to_string_lossy());
    }

    #[test]
    fn a_failed_save_puts_the_previous_project_back_or_says_where_it_is_td410() {
        for restore_fails in [false, true] {
            let root = Root::new("rollback");
            drop(root.project("taken"));
            let taken = root.0.join("taken.secs");
            let previous = fs::read(&taken).unwrap();
            let previous_irs = files(&root.0.join("taken.irs"));
            let mut session = root.project("room");
            let source = root.0.join("room.secs");
            let open = session.require_mut().unwrap();
            let staged_irs = std::cell::RefCell::new(None);

            let error = SaveAs::copy(&source, &taken)
                .unwrap()
                .install_using(open, |from, to| {
                    let name = from.file_name().unwrap().to_string_lossy();
                    if name.starts_with(".taken.irs.tmp") {
                        *staged_irs.borrow_mut() = Some(from.to_owned());
                        return Err(io::Error::other("the folder is in use"));
                    }
                    if restore_fails && name.starts_with(".taken.secs.old") {
                        return Err(io::Error::other("the file is in use"));
                    }
                    fs::rename(from, to)
                })
                .unwrap_err();

            assert_eq!(open.path, source, "the open project moved");
            assert!(!staged_irs.into_inner().unwrap().exists());
            assert_eq!(files(&root.0.join("taken.irs")), previous_irs);
            let error = secs_types::ipc::IpcError::from(error);
            assert_eq!(error.code, secs_types::ipc::ErrorCode::ProjectIo);
            assert_eq!(error.params["path"], taken.to_string_lossy());
            if restore_fails {
                assert_eq!(error.params["reason"], "save_rollback");
                assert_eq!(fs::read(&error.params["backup"]).unwrap(), previous);
            } else {
                assert!(!error.params.contains_key("backup"));
                assert_eq!(fs::read(&taken).unwrap(), previous);
            }
        }
    }

    #[test]
    fn a_replaced_project_that_cannot_be_removed_is_logged_td410() {
        let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log: LogSink = std::sync::Arc::new(move |level, _, line| {
            sink.lock().unwrap().push((level, line.to_owned()));
        });
        remove_replaced_using(&["kept.old".into(), "gone.old".into()], &log, |path| {
            if path == Path::new("kept.old") {
                return Err(io::Error::other("in use"));
            }
            Ok(())
        });
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].0, LogLevel::Warn);
        assert!(lines[0].1.contains("kept.old"));
    }

    #[test]
    fn save_as_keeps_a_measurement_folder_without_a_project() {
        let root = Root::new("unowned");
        let session = root.project("room");
        let folder = root.0.join("living.irs");
        fs::create_dir(&folder).unwrap();
        let wav = folder.join("L_P1.wav");
        fs::write(&wav, b"original").unwrap();
        let destination = root.0.join("living.secs");
        let source = &session.require().unwrap().path;
        let err = secs_types::ipc::IpcError::from(SaveAs::copy(source, &destination).unwrap_err());
        assert_eq!(err.code, secs_types::ipc::ErrorCode::ProjectIo);
        assert_eq!(err.params["path"], folder.to_string_lossy());
        assert_eq!(fs::read(wav).unwrap(), b"original");
        fs::remove_file(folder.join("L_P1.wav")).unwrap();
        SaveAs::copy(source, &destination).unwrap();
    }

    #[test]
    fn a_missing_measurement_keeps_the_project_it_would_replace() {
        for whole in [false, true] {
            let root = Root::new("missing");
            drop(root.project("taken"));
            let mut session = root.project("room");
            let open = session.require_mut().unwrap();
            let source = open.path.clone();
            let target = root.0.join("taken.secs");
            let old = fs::read(&target).unwrap();
            let before = files(&target.with_extension("irs"));
            let wav = source.with_extension("irs").join("L_P1.wav");
            if whole {
                fs::remove_dir_all(source.with_extension("irs")).unwrap();
            } else {
                fs::remove_file(&wav).unwrap();
            }
            let original = files(&root.0);
            let result = SaveAs::copy(&source, &target).unwrap().install(open);
            let error = secs_types::ipc::IpcError::from(result.unwrap_err());
            assert_eq!(error.params["path"], wav.to_string_lossy());
            assert_eq!(open.path, source);
            assert_eq!(fs::read(&target).unwrap(), old);
            assert_eq!(files(&target.with_extension("irs")), before);
            assert_eq!(files(&root.0), original);
        }
    }

    #[test]
    fn save_as_refuses_the_wavs_of_a_project_that_replaced_the_open_one() {
        for gone in [false, true] {
            let root = Root::new("replaced");
            let mut session = root.project("room");
            let open = session.require_mut().unwrap();
            let source = open.path.clone();
            // Another running instance; its WAV has the same file name.
            drop(root.project("room"));
            if gone {
                fs::remove_file(super::super::ProjectLock::path(&source)).unwrap();
            }
            let target = root.0.join("copy.secs");
            let result = SaveAs::copy(&source, &target).unwrap().install(open);
            if gone {
                // Nothing tells of a replacement: the edits must stay savable.
                result.unwrap();
                assert_eq!(open.path, target);
                continue;
            }
            let error = secs_types::ipc::IpcError::from(result.unwrap_err());
            assert_eq!(error.code, secs_types::ipc::ErrorCode::ProjectIo);
            assert_eq!(error.params["path"], source.to_string_lossy());
            assert_eq!(open.path, source);
            assert!(!target.exists());
            assert!(!target.with_extension("irs").exists());
        }
    }

    #[test]
    fn a_wav_removed_after_copy_is_still_required_by_undo() {
        let root = Root::new("undo-during-copy");
        let mut session = root.project("room");
        let open = session.require_mut().unwrap();
        let target = root.0.join("copy.secs");
        let copy = SaveAs::copy(&open.path, &target).unwrap();

        let removed = open.store_mut().remove_position(1).unwrap();
        let token = crate::session::push_position_undo(open, removed);
        let wav = open.path.with_extension("irs").join("L_P1.wav");
        fs::remove_file(&wav).unwrap();

        let error = secs_types::ipc::IpcError::from(copy.install(open).unwrap_err());
        assert_eq!(error.params["path"], wav.to_string_lossy());
        assert!(!target.exists());
        assert!(open.undo_payload(&token).is_some());
    }

    #[test]
    fn an_undo_after_save_as_reads_from_the_new_folder() {
        let root = Root::new("undo-copy");
        let mut session = root.project("room");
        let open = session.require_mut().unwrap();
        let removed = open.store_mut().remove_position(1).unwrap();
        let token = crate::session::push_position_undo(open, removed);
        SaveAs::copy(&open.path, &root.0.join("copy.secs"))
            .unwrap()
            .install(open)
            .unwrap();
        let crate::session::UndoPayload::Position(removed) = open.take_undo(&token).unwrap() else {
            panic!()
        };
        open.store_mut().restore_position(removed).unwrap();
        assert_eq!(
            open.store.entry_for(1).unwrap().ir["L"],
            "copy.irs/L_P1.wav"
        );
        open.store.ir_of("L", 1).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn save_as_follows_an_entry_that_names_the_folder_another_way() {
        let root = Root::new("alias");
        let mut session = root.project("Room");
        let open = session.require_mut().unwrap();
        let alias = root.0.join("room.irs");
        if !alias.exists() {
            std::os::unix::fs::symlink(root.0.join("Room.irs"), alias).unwrap();
        }
        let text = open.project().save_text().replace("Room.irs/", "room.irs/");
        open.edit(|p| *p = secs_project::Project::load_text(&text).unwrap());
        SaveAs::copy(&open.path, &root.0.join("copy.secs"))
            .unwrap()
            .install(open)
            .unwrap();
        assert_eq!(
            open.store.entry_for(1).unwrap().ir["L"],
            "copy.irs/L_P1.wav"
        );
        open.store.ir_of("L", 1).unwrap();
    }

    /// Paths that name another computer, a device or a parent folder.
    const OUTSIDE: [&str; 11] = [
        r"\\server\share\x.wav",
        "//server/share/x.wav",
        r"\\?\UNC\server\share\x.wav",
        "//?/UNC/server/share/x.wav",
        r"\??\UNC\server\share\x.wav",
        r"\\.\pipe\x",
        "../other.irs/x.wav",
        "room.irs/../x.wav",
        r"room.irs\..\x.wav",
        "room.irs/C:/x.wav",
        r"room.irs\sub\C:\x.wav",
    ];

    #[test]
    fn a_path_outside_the_project_is_never_resolved() {
        let paths = IrPaths {
            old: "/p/room.irs".into(),
            resolved: Some("/p/room.irs".into()),
            new_name: "copy.irs".into(),
        };
        for path in OUTSIDE {
            let relative = paths.relative_using(path, true, |asked| {
                panic!("{path} was looked up as {}", asked.display())
            });
            assert_eq!(relative, None, "{path}");
        }
        // What the folder holds is still found, by its name or by looking.
        for path in ["room.irs/L_P1.wav", r"room.irs\L_P1.wav"] {
            let relative = paths.relative_using(path, true, |_| panic!("{path}"));
            assert_eq!(relative, Some("L_P1.wav".into()), "{path}");
        }
        // Joined to a folder, the rest must not replace it: `//server/share`
        // after the folder's name is a folder in it, not another computer.
        for path in [
            "room.irs///server/share/x.wav",
            r"room.irs/\\server\share\x.wav",
            r"room.irs\.\server//share\x.wav",
        ] {
            let relative = paths.relative_using(path, true, |_| panic!("{path}"));
            assert_eq!(relative, Some("server/share/x.wav".into()), "{path}");
        }
        for path in ["room.irs/", "room.irs//./"] {
            let relative = paths.relative_using(path, true, |_| panic!("{path}"));
            assert_eq!(relative, None, "{path}");
        }
        let relative = paths.relative_using("ROOM.irs/L_P1.wav", true, |_| {
            Ok("/p/room.irs/L_P1.wav".into())
        });
        assert_eq!(relative, Some("L_P1.wav".into()));
    }

    #[test]
    fn save_as_leaves_the_paths_outside_the_project_as_they_are() {
        let root = Root::new("outside");
        let mut session = root.project("room");
        let open = session.require_mut().unwrap();
        let mut expected = BTreeMap::from([("L".to_owned(), "copy.irs/L_P1.wav".to_owned())]);
        open.edit(|project| {
            let PyJson::Array(records) = &mut project.measurements else {
                panic!()
            };
            let fields = records[0].object_mut().unwrap();
            let (_, irs) = fields.iter_mut().find(|(key, _)| key == "ir").unwrap();
            for (index, path) in OUTSIDE.into_iter().enumerate() {
                let role = format!("X{index}");
                irs.object_mut()
                    .unwrap()
                    .push((role.clone(), PyJson::Str(path.into())));
                expected.insert(role, path.into());
            }
        });
        let copy = root.0.join("copy.secs");
        SaveAs::copy(&open.path, &copy)
            .unwrap()
            .install(open)
            .unwrap();
        assert_eq!(open.store.entry_for(1).unwrap().ir, expected);
        let saved = MeasurementStore::open(&copy).unwrap();
        assert_eq!(saved.entry_for(1).unwrap().ir, expected);
    }

    #[test]
    fn save_as_takes_the_new_name_unless_the_user_chose_one() {
        for (name, expected) in [("room", "copy"), ("My room", "My room")] {
            let root = Root::new("name");
            let mut session = root.project("room");
            let open = session.require_mut().unwrap();
            open.edit(|project| project.name = name.into());
            let copy = root.0.join("copy.secs");
            SaveAs::copy(&open.path, &copy)
                .unwrap()
                .install(open)
                .unwrap();
            assert_eq!(open.project().name, expected);
            let saved = MeasurementStore::open(&copy).unwrap();
            assert_eq!(saved.project().name, expected);
        }
    }
}
