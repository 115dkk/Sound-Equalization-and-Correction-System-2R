use std::path::{Path, PathBuf};

use secs_service::{Host, RewLaunchError};
use secs_types::ipc::{ErrorCode, IpcError, LocalApiStatus, OpenFileKind, SaveFileKind};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};
use tauri_plugin_opener::OpenerExt;

#[derive(Clone)]
pub(crate) struct TauriHost {
    app: AppHandle,
}

impl std::fmt::Debug for TauriHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TauriHost").finish_non_exhaustive()
    }
}

impl TauriHost {
    pub(crate) fn new(app: AppHandle) -> Self {
        Self { app }
    }

    fn selected(path: Option<FilePath>) -> Result<Option<String>, IpcError> {
        path.map(|path| {
            path.into_path()
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(host_error)
        })
        .transpose()
    }

    fn filtered_dialog(
        &self,
        filters: &'static [(&'static str, &'static [&'static str])],
    ) -> FileDialogBuilder<Wry> {
        let mut dialog = self.app.dialog().file();
        for &(name, extensions) in filters {
            dialog = dialog.add_filter(name, extensions);
        }
        dialog
    }

    fn project_dialog(&self) -> FileDialogBuilder<Wry> {
        self.filtered_dialog(OpenFileKind::project_filters())
    }

    fn file_dialog(&self, kind: OpenFileKind) -> FileDialogBuilder<Wry> {
        self.filtered_dialog(kind.filters(std::env::consts::OS))
    }

    fn save_dialog(&self, kind: SaveFileKind) -> FileDialogBuilder<Wry> {
        match kind {
            SaveFileKind::PatchSheet => {
                self.app.dialog().file().add_filter("Patch sheet", &["csv"])
            }
            SaveFileKind::Target => self
                .app
                .dialog()
                .file()
                .add_filter("Target curve", &["json"]),
        }
    }
}

/// The folder a save dialog starts in and the name it offers.
fn project_suggestion(path: &Path) -> (Option<&Path>, &str) {
    (
        path.parent()
            .filter(|folder| !folder.as_os_str().is_empty()),
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default(),
    )
}

/// The GTK dialog returns the name as typed. Everything beside a project is
/// named by replacing its extension, so `room 7.1.4` and `room 7.1.2` would
/// share one measurement folder. Appended rather than replaced for that reason.
fn with_project_extension(chosen: PathBuf) -> PathBuf {
    if chosen
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("secs"))
    {
        return chosen;
    }
    let mut name = chosen.into_os_string();
    name.push(".secs");
    name.into()
}

/// Asks with `ask(folder, name)` until the answer names a project file. The
/// dialog has asked about replacing the name it returned; when the completed
/// name is another existing file, it asks once more about that one.
fn choose_project_path(
    suggested: &str,
    mut ask: impl FnMut(Option<&Path>, &str) -> Result<Option<String>, IpcError>,
) -> Result<Option<String>, IpcError> {
    let mut suggested = PathBuf::from(suggested);
    loop {
        let (folder, name) = project_suggestion(&suggested);
        let Some(chosen) = ask(folder, name)?.map(PathBuf::from) else {
            return Ok(None);
        };
        let path = with_project_extension(chosen.clone());
        if path == chosen || !path.exists() {
            return Ok(Some(path.to_string_lossy().into_owned()));
        }
        suggested = path;
    }
}

impl Host for TauriHost {
    fn dialog_open_project(&self) -> Result<Option<String>, IpcError> {
        Self::selected(self.project_dialog().blocking_pick_file())
    }

    fn dialog_save_project(&self, suggested: &str) -> Result<Option<String>, IpcError> {
        choose_project_path(suggested, |folder, name| {
            let mut dialog = self.project_dialog().set_file_name(name);
            if let Some(folder) = folder {
                dialog = dialog.set_directory(folder);
            }
            Self::selected(dialog.blocking_save_file())
        })
    }

    fn dialog_pick_mdat(&self) -> Result<Option<String>, IpcError> {
        Self::selected(
            self.filtered_dialog(OpenFileKind::measurement_filters())
                .blocking_pick_file(),
        )
    }

    fn dialog_pick_folder(&self, start: Option<&Path>) -> Result<Option<String>, IpcError> {
        let mut dialog = self.app.dialog().file();
        if let Some(start) = start {
            dialog = dialog.set_directory(start);
        }
        Self::selected(dialog.blocking_pick_folder())
    }

    fn dialog_save_file(
        &self,
        kind: SaveFileKind,
        suggested: &str,
    ) -> Result<Option<String>, IpcError> {
        Self::selected(
            self.save_dialog(kind)
                .set_file_name(suggested)
                .blocking_save_file(),
        )
    }

    fn dialog_open_file(&self, kind: OpenFileKind) -> Result<Option<String>, IpcError> {
        Self::selected(self.file_dialog(kind).blocking_pick_file())
    }

    fn open_gpu_help(&self) -> Result<(), IpcError> {
        let url = gpu_help_url(std::env::consts::OS).ok_or_else(|| {
            IpcError::new(
                ErrorCode::NotImplemented,
                "CUDA is not supported on this platform",
            )
        })?;
        self.app
            .opener()
            .open_url(url, None::<&str>)
            .map_err(host_error)
    }

    fn open_release_page(&self, url: &str) -> Result<(), IpcError> {
        self.app
            .opener()
            .open_url(url, None::<&str>)
            .map_err(host_error)
    }

    fn open_folder(&self, path: &Path) -> Result<(), IpcError> {
        self.app
            .opener()
            .open_path(path.to_string_lossy(), None::<&str>)
            .map_err(host_error)
    }

    fn home_dir(&self) -> Result<PathBuf, IpcError> {
        self.app.path().home_dir().map_err(host_error)
    }

    fn launch_rew(&self, executable: Option<&Path>) -> Result<(), RewLaunchError> {
        secs_sys::rew::launch_with(executable).map_err(|error| match error {
            secs_sys::rew::RewLaunchError::ExeNotFound
            | secs_sys::rew::RewLaunchError::ConfiguredExeMissing(_) => {
                RewLaunchError::ExeNotFound(error.to_string())
            }
            secs_sys::rew::RewLaunchError::CannotLaunch(_) => {
                RewLaunchError::CannotLaunch(error.to_string())
            }
            secs_sys::rew::RewLaunchError::LaunchFailed(_) => {
                RewLaunchError::LaunchFailed(error.to_string())
            }
        })
    }

    fn local_api_status(&self) -> Result<LocalApiStatus, IpcError> {
        self.app.state::<crate::local_api::Manager>().status()
    }

    fn local_api_regenerate_token(&self) -> Result<LocalApiStatus, IpcError> {
        self.app
            .state::<crate::local_api::Manager>()
            .regenerate_token()
    }
}

fn host_error(error: impl std::fmt::Display) -> IpcError {
    IpcError::new(ErrorCode::Internal, error.to_string())
}

// No URL is accepted from IPC. Only the operating system chooses a fixed guide.
fn gpu_help_url(os: &str) -> Option<&'static str> {
    match os {
        "windows" => Some(
            "https://docs.nvidia.com/cuda/cuda-installation-guide-microsoft-windows/index.html",
        ),
        "linux" => Some("https://docs.nvidia.com/cuda/cuda-installation-guide-linux/index.html"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_name_always_ends_in_secs() {
        for (input, expected) in [
            ("거실 7.1.4", "거실 7.1.4.secs"),
            ("room", "room.secs"),
            ("/a/b.c/room", "/a/b.c/room.secs"),
            ("room.secs", "room.secs"),
            ("room.SECS", "room.SECS"),
        ] {
            assert_eq!(with_project_extension(input.into()), Path::new(expected));
        }
    }

    #[test]
    fn a_suggested_project_path_is_split_into_folder_and_name() {
        assert_eq!(
            project_suggestion(Path::new("/a/b/room.secs")),
            (Some(Path::new("/a/b")), "room.secs")
        );
        assert_eq!(
            project_suggestion(Path::new("room.secs")),
            (None, "room.secs")
        );
        assert_eq!(project_suggestion(Path::new("")), (None, ""));
    }

    #[test]
    fn completing_a_name_asks_again_before_replacing_a_project() {
        let folder = std::env::temp_dir().join(format!("secs2r-save-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let existing = folder.join("room 7.1.4.secs");
        std::fs::write(&existing, "").unwrap();
        let typed = folder.join("room 7.1.4").to_string_lossy().into_owned();
        let full = existing.to_string_lossy().into_owned();

        let mut asked = Vec::new();
        let mut answers = [Some(typed.clone()), Some(full.clone())].into_iter();
        let chosen = choose_project_path("", |start, name| {
            asked.push((start.map(Path::to_path_buf), name.to_owned()));
            Ok(answers.next().unwrap())
        });
        assert_eq!(chosen.unwrap(), Some(full.clone()));
        assert_eq!(
            asked,
            [
                (None, String::new()),
                (Some(folder.clone()), "room 7.1.4.secs".to_owned())
            ]
        );

        // Cancelling the second question chooses nothing.
        let mut answers = [Some(typed.clone()), None].into_iter();
        let chosen = choose_project_path("", |_, _| Ok(answers.next().unwrap()));
        assert_eq!(chosen.unwrap(), None);

        // A free name needs no second question.
        std::fs::remove_file(&existing).unwrap();
        let mut answers = [Some(typed)].into_iter();
        let chosen = choose_project_path("", |_, _| Ok(answers.next().unwrap()));
        assert_eq!(chosen.unwrap(), Some(full));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn gpu_help_only_opens_the_two_fixed_official_platform_guides() {
        assert_eq!(
            gpu_help_url("windows"),
            Some(
                "https://docs.nvidia.com/cuda/cuda-installation-guide-microsoft-windows/index.html"
            )
        );
        assert_eq!(
            gpu_help_url("linux"),
            Some("https://docs.nvidia.com/cuda/cuda-installation-guide-linux/index.html")
        );
        assert_eq!(gpu_help_url("macos"), None);
        assert_eq!(gpu_help_url("https://example.com"), None);
    }
}
