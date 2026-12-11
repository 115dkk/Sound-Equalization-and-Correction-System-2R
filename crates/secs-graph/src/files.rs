//! File helpers every export writer shares: the FIR WAV bytes, the upstream
//! filename sanitiser and the staged bundle install (#92 TD-22, TD-45).
//!
//! Moved from `secs-camilla` so the filter writers no longer borrow them
//! from the CamillaDSP writer (#92 C11).

use crate::GraphError;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn sidecar_folder(destination: &Path, purpose: &str) -> PathBuf {
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let folder = destination
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let serial = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".{folder}.{purpose}-{}-{serial}",
        std::process::id()
    ))
}

/// Return a fresh staging-folder name beside `destination`.
#[must_use]
pub fn staging_folder(destination: &Path) -> PathBuf {
    sidecar_folder(destination, "stage")
}

/// Return a fresh backup-folder name beside `destination`.
#[must_use]
pub fn backup_folder(destination: &Path) -> PathBuf {
    sidecar_folder(destination, "backup")
}

/// Return whether metadata names a symbolic link or Windows reparse point.
#[must_use]
pub fn is_link_or_reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink() || is_reparse_point(metadata)
}

/// Return the byte length of one float32 WAV data chunk.
pub fn wav_data_len(samples: usize) -> Result<u32, GraphError> {
    let bytes = samples
        .checked_mul(4)
        .and_then(|bytes| u32::try_from(bytes).ok())
        .filter(|bytes| bytes.checked_add(36).is_some())
        .ok_or_else(|| GraphError::Invalid("FIR WAV exceeds RIFF limit".into()))?;
    Ok(bytes)
}

/// Serialize an IEEE-float, mono, 32-bit WAV exactly like upstream `write_wav`.
///
/// Fails when a tap is not finite once narrowed to `f32` (`1e100` is a finite
/// `f64` but an infinite `f32`), so every writer that shares it rejects the
/// coefficients before its first file.
pub fn wav_bytes(data: &[f64], rate: u32) -> Result<Vec<u8>, GraphError> {
    let data_len = wav_data_len(data.len())?;
    if let Some(index) = data.iter().position(|value| !(*value as f32).is_finite()) {
        return Err(GraphError::NonFinite(format!("fir[{index}] as f32")));
    }
    let mut out = Vec::with_capacity(44 + data.len() * 4);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&3_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 4).to_le_bytes());
    out.extend_from_slice(&4_u16.to_le_bytes());
    out.extend_from_slice(&32_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for value in data {
        out.extend_from_slice(&(*value as f32).to_le_bytes());
    }
    Ok(out)
}

/// Replace filename-unsafe or non-ASCII characters as upstream does.
pub fn safe_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii() && (ch.is_ascii_alphanumeric() || "-_.".contains(ch)) {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        "secs_calibration".into()
    } else {
        safe
    }
}

fn safe_bundle_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

fn reject_linked_parents(root: &Path, destination: &Path) -> Result<(), std::io::Error> {
    let relative = destination.strip_prefix(root).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "bundle destination is outside its root: {}",
                destination.display()
            ),
        )
    })?;
    let Some(parent) = relative.parent() else {
        return Ok(());
    };
    let mut current = root.to_path_buf();
    for component in parent.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if is_link_or_reparse(&metadata) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("bundle parent is a link: {}", current.display()),
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// A complete export bundle held in memory until installation starts.
#[derive(Debug)]
pub struct PreparedBundle {
    files: Vec<(PathBuf, Vec<u8>)>,
    entry: PathBuf,
    reported_files: Vec<PathBuf>,
}

impl PreparedBundle {
    /// Creates a bundle. `entry` is installed last, and `reported_files` keeps
    /// the writer's public result order (it may omit helper files such as input placeholders).
    #[must_use]
    pub fn new(
        files: Vec<(PathBuf, Vec<u8>)>,
        entry: PathBuf,
        reported_files: Vec<PathBuf>,
    ) -> Self {
        Self {
            files,
            entry,
            reported_files,
        }
    }

    /// Returns every relative path and its complete bytes in bundle order.
    #[must_use]
    pub fn files(&self) -> &[(PathBuf, Vec<u8>)] {
        &self.files
    }

    /// Returns the relative entry path, which installation switches last.
    #[must_use]
    pub fn entry(&self) -> &Path {
        &self.entry
    }
}

/// Outcome of installing one staged file bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleInstall {
    /// Writer-selected installed paths in their stable public result order.
    pub files: Vec<PathBuf>,
    /// A backup folder that could not be removed after a successful install.
    pub leftover_backup: Option<(PathBuf, String)>,
}

/// Stages a complete in-memory bundle beside `root`, then installs its entry
/// file last. The hook runs after each staged file has been synced and is kept
/// for failure-injection tests (ADR 0047).
pub fn install_bundle(
    root: &Path,
    bundle: PreparedBundle,
    ctx: &secs_compute::Context,
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
) -> Result<BundleInstall, std::io::Error> {
    install_bundle_using(root, bundle, ctx, after_stage_write, &|_, _| Ok(()))
}

fn install_bundle_using(
    root: &Path,
    bundle: PreparedBundle,
    ctx: &secs_compute::Context,
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
    before_install: &dyn Fn(usize, &Path) -> std::io::Result<()>,
) -> Result<BundleInstall, std::io::Error> {
    let PreparedBundle {
        files,
        entry,
        reported_files,
    } = bundle;
    if !safe_bundle_path(&entry)
        || !files.iter().any(|(path, _)| path == &entry)
        || files.iter().any(|(path, _)| !safe_bundle_path(path))
        || reported_files.iter().any(|path| !safe_bundle_path(path))
        || reported_files
            .iter()
            .any(|reported| !files.iter().any(|(path, _)| path == reported))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bundle paths must be relative file paths and include the entry",
        ));
    }
    let parent = root.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut staging = None;
    for _ in 0..100 {
        let candidate = staging_folder(root);
        match fs::create_dir(&candidate) {
            Ok(()) => {
                staging = Some(candidate);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let Some(staging) = staging else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not create export staging directory",
        ));
    };

    let write_total = files.iter().fold(0_u64, |total, (_, bytes)| {
        total
            .checked_add(u64::try_from(bytes.len()).expect("one file length fits in u64"))
            .expect("resident bundle bytes fit in u64")
    });
    let write_progress =
        (write_total != 0).then(|| ctx.stage(secs_types::rules::stage::EXPORT_WRITE, write_total));
    let stage_result = (|| {
        use std::io::Write as _;
        let mut done = 0_u64;
        for (index, (relative, bytes)) in files.iter().enumerate() {
            let path = staging.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            after_stage_write(index, &path)?;
            done = done
                .checked_add(u64::try_from(bytes.len()).expect("one file length fits in u64"))
                .expect("staged bundle bytes do not exceed the total");
            if let Some(progress) = &write_progress {
                progress.set(done);
            }
        }
        Ok::<(), std::io::Error>(())
    })();
    if let Err(error) = stage_result {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }

    if let Err(error) = fs::create_dir_all(root) {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    for (relative, _) in &files {
        let destination = root.join(relative);
        if let Err(error) = reject_linked_parents(root, &destination) {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        match fs::symlink_metadata(&destination) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                let _ = fs::remove_dir_all(&staging);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "bundle file destination is a directory: {}",
                        destination.display()
                    ),
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(error);
            }
        }
    }
    let mut backup = None;
    for _ in 0..100 {
        let candidate = backup_folder(root);
        match fs::create_dir(&candidate) {
            Ok(()) => {
                backup = Some(candidate);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(error);
            }
        }
    }
    let Some(backup) = backup else {
        let _ = fs::remove_dir_all(&staging);
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not create export backup directory",
        ));
    };

    let install_total = u64::try_from(files.len()).expect("bundle file count fits in u64");
    let install_progress = (install_total != 0)
        .then(|| ctx.stage(secs_types::rules::stage::EXPORT_INSTALL, install_total));
    let mut moved = Vec::<(PathBuf, bool, bool)>::new();
    let install_order = files
        .iter()
        .filter(|(path, _)| path != &entry)
        .map(|(path, _)| path.as_path())
        .chain(std::iter::once(entry.as_path()));
    let result = (|| {
        for (index, relative) in install_order.enumerate() {
            let destination = root.join(relative);
            reject_linked_parents(root, &destination)?;
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let backup_path = backup.join(relative);
            let had_old = fs::symlink_metadata(&destination).is_ok();
            if had_old {
                if let Some(parent) = backup_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(&destination, &backup_path)?;
            }
            moved.push((relative.to_path_buf(), had_old, false));
            before_install(index, &destination)?;
            fs::rename(staging.join(relative), &destination)?;
            moved.last_mut().expect("just pushed").2 = true;
            if let Some(progress) = &install_progress {
                progress.set(u64::try_from(index + 1).expect("installed file count fits in u64"));
            }
        }
        Ok::<(), std::io::Error>(())
    })();

    if let Err(error) = result {
        let mut rollback_errors = Vec::new();
        for (relative, had_old, installed) in moved.iter().rev() {
            let destination = root.join(relative);
            let removed_new = if *installed {
                match fs::remove_file(&destination) {
                    Ok(()) => true,
                    Err(remove) => {
                        rollback_errors.push(format!("remove {}: {remove}", destination.display()));
                        false
                    }
                }
            } else {
                true
            };
            if *had_old
                && removed_new
                && let Err(restore) = fs::rename(backup.join(relative), &destination)
            {
                rollback_errors.push(format!("restore {}: {restore}", destination.display()));
            }
        }
        let _ = fs::remove_dir_all(&staging);
        if rollback_errors.is_empty() {
            let _ = fs::remove_dir_all(&backup);
            return Err(error);
        }
        return Err(std::io::Error::other(format!(
            "install failed ({error}); restoring the previous files failed ({}); they are kept in {}",
            rollback_errors.join("; "),
            backup.display()
        )));
    }

    // Every destination now has its new bytes. Cleanup cannot undo the commit.
    let _ = fs::remove_dir_all(&staging);
    let leftover_backup = match fs::remove_dir_all(&backup) {
        Ok(()) => None,
        Err(error) => Some((backup, error.to_string())),
    };
    Ok(BundleInstall {
        files: reported_files
            .into_iter()
            .map(|relative| root.join(relative))
            .collect(),
        leftover_backup,
    })
}

#[cfg(test)]
fn write_bundle_observed(
    root: &Path,
    files: &[(PathBuf, Vec<u8>)],
    entry: &Path,
    after_stage_write: &dyn Fn(usize, &Path) -> std::io::Result<()>,
    before_install: &dyn Fn(usize, &Path) -> std::io::Result<()>,
) -> Result<BundleInstall, std::io::Error> {
    let bundle = PreparedBundle::new(
        files.to_vec(),
        entry.to_owned(),
        files.iter().map(|(path, _)| path.clone()).collect(),
    );
    install_bundle_using(
        root,
        bundle,
        &secs_compute::Context::serial(),
        after_stage_write,
        before_install,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("secs-graph-{name}-{}-{serial}", std::process::id()))
    }

    fn leftovers(parent: &Path, needle: &str) -> Vec<PathBuf> {
        fs::read_dir(parent)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .contains(needle)
            })
            .collect()
    }

    #[test]
    fn wav_data_len_refuses_riff_overflow_td225() {
        let samples = ((u32::MAX - 36) / 4 + 1) as usize;
        assert_eq!(
            wav_data_len(samples),
            Err(GraphError::Invalid("FIR WAV exceeds RIFF limit".into()))
        );
    }

    #[test]
    fn bundle_install_names_the_backup_when_restore_fails_td198() {
        let parent = temp_dir("rollback-failure");
        let root = parent.join("bundle");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.txt"), b"old a").unwrap();
        fs::write(root.join("config.txt"), b"old config").unwrap();
        let files = vec![
            (PathBuf::from("a.txt"), b"new a".to_vec()),
            (PathBuf::from("config.txt"), b"new config".to_vec()),
        ];

        let error = write_bundle_observed(
            &root,
            &files,
            Path::new("config.txt"),
            &|_, _| Ok(()),
            &|index, _| {
                if index == 1 {
                    fs::remove_file(root.join("a.txt"))?;
                    fs::create_dir(root.join("a.txt"))?;
                    fs::write(root.join("a.txt/held"), b"held")?;
                    Err(std::io::Error::other("injected install failure"))
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();

        assert_eq!(fs::read(root.join("config.txt")).unwrap(), b"old config");
        let backups = leftovers(&parent, ".backup-");
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(backups[0].join("a.txt")).unwrap(), b"old a");
        assert!(error.to_string().contains(
            "install failed (injected install failure); restoring the previous files failed"
        ));
        assert!(
            error
                .to_string()
                .contains(&format!("they are kept in {}", backups[0].display()))
        );
        fs::remove_dir_all(parent).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn leftover_backup_is_reported_when_it_cannot_be_removed_td198() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let parent = temp_dir("backup-removal-failure");
        let root = parent.join("bundle");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("config.txt"), b"old config").unwrap();
        let files = vec![(PathBuf::from("config.txt"), b"new config".to_vec())];
        let held = std::sync::Mutex::new(None);

        let installed = write_bundle_observed(
            &root,
            &files,
            Path::new("config.txt"),
            &|_, _| Ok(()),
            &|_, _| {
                let backup = leftovers(&parent, ".backup-")
                    .into_iter()
                    .next()
                    .expect("backup exists before install");
                let file = fs::OpenOptions::new()
                    .read(true)
                    .share_mode(1)
                    .open(backup.join("config.txt"))?;
                *held.lock().unwrap() = Some(file);
                Ok(())
            },
        )
        .unwrap();

        let (backup, error) = installed
            .leftover_backup
            .expect("an undeletable backup must be reported");
        assert!(backup.exists());
        assert!(!error.is_empty());
        drop(held.into_inner().unwrap());
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn directory_collision_is_refused_before_any_entry_moves() {
        let parent = temp_dir("directory-collision");
        let root = parent.join("bundle");
        fs::create_dir_all(root.join("a.txt")).unwrap();
        fs::write(root.join("a.txt/held"), b"held").unwrap();
        fs::write(root.join("config.txt"), b"old config").unwrap();
        let files = vec![
            (PathBuf::from("a.txt"), b"new a".to_vec()),
            (PathBuf::from("config.txt"), b"new config".to_vec()),
        ];

        assert!(
            write_bundle_observed(
                &root,
                &files,
                Path::new("config.txt"),
                &|_, _| Ok(()),
                &|_, _| Ok(()),
            )
            .is_err()
        );
        assert_eq!(fs::read(root.join("a.txt/held")).unwrap(), b"held");
        assert_eq!(fs::read(root.join("config.txt")).unwrap(), b"old config");
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn rollback_removes_a_new_only_file() {
        let parent = temp_dir("new-only");
        let root = parent.join("bundle");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("config.txt"), b"old config").unwrap();
        let files = vec![
            (PathBuf::from("new.txt"), b"new".to_vec()),
            (PathBuf::from("config.txt"), b"new config".to_vec()),
        ];
        write_bundle_observed(
            &root,
            &files,
            Path::new("config.txt"),
            &|_, _| Ok(()),
            &|index, _| {
                if index == 1 {
                    Err(std::io::Error::other("injected install failure"))
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();
        assert!(!root.join("new.txt").exists());
        assert_eq!(fs::read(root.join("config.txt")).unwrap(), b"old config");
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn destination_creation_failure_removes_completed_staging() {
        let parent = temp_dir("destination-create");
        fs::create_dir_all(&parent).unwrap();
        let root = parent.join("bundle");
        fs::write(&root, b"not a directory").unwrap();
        let files = vec![(PathBuf::from("config.txt"), b"new config".to_vec())];
        assert!(
            write_bundle_observed(
                &root,
                &files,
                Path::new("config.txt"),
                &|_, _| Ok(()),
                &|_, _| Ok(()),
            )
            .is_err()
        );
        assert!(leftovers(&parent, ".stage-").is_empty());
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn failed_second_install_restores_every_old_file() {
        let parent = temp_dir("install-rollback");
        let root = parent.join("bundle");
        fs::create_dir_all(root.join("coeffs")).unwrap();
        fs::write(root.join("coeffs/L.wav"), b"old coefficient").unwrap();
        fs::write(root.join("config.txt"), b"old config").unwrap();
        let files = vec![
            (PathBuf::from("coeffs/L.wav"), b"new coefficient".to_vec()),
            (PathBuf::from("config.txt"), b"new config".to_vec()),
        ];

        let error = write_bundle_observed(
            &root,
            &files,
            Path::new("config.txt"),
            &|_, _| Ok(()),
            &|index, _| {
                if index == 1 {
                    Err(std::io::Error::other("injected second install failure"))
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("injected second install failure")
        );
        assert_eq!(
            fs::read(root.join("coeffs/L.wav")).unwrap(),
            b"old coefficient"
        );
        assert_eq!(fs::read(root.join("config.txt")).unwrap(), b"old config");
        fs::remove_dir_all(parent).unwrap();
    }
}
