//! Filesystem discovery and child launch only. OS process lists belong to secs-sys.
use crate::RewError;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub const WINDOWS_PATHS: [&str; 4] = [
    r"C:\Program Files\REW\roomeqwizard.exe",
    r"C:\Program Files (x86)\REW\roomeqwizard.exe",
    r"C:\Program Files\REW\REW.exe",
    r"C:\Program Files (x86)\REW\REW.exe",
];
pub const MAC_PATH: &str = "/Applications/REW/REW.app";
pub const REW_PROCESS_NAMES: [&str; 3] = ["roomeqwizard.exe", "rew.exe", "rew.app"];
/// The application supplies secs-sys's process enumerator. Implementations must
/// treat unavailable enumeration as unknown, not attempt shell commands here.
pub trait ProcessProbe {
    fn process_names(&self) -> Result<Vec<String>, RewError>;
}

impl<T: crate::Transport + ?Sized> crate::Transport for Box<T> {
    fn request(&self, request: &crate::Request) -> Result<crate::Response, RewError> {
        (**self).request(request)
    }
}
pub fn rew_process_running(probe: &(impl ProcessProbe + ?Sized)) -> bool {
    probe
        .process_names()
        .unwrap_or_default()
        .iter()
        .any(|name| {
            REW_PROCESS_NAMES
                .iter()
                .any(|rew| name.eq_ignore_ascii_case(rew))
        })
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Mac,
    Other,
}
impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Other
        }
    }
}
pub fn find_rew_exe() -> Option<PathBuf> {
    find_rew_exe_for(Platform::current(), |p| {
        if Platform::current() == Platform::Mac {
            p.exists()
        } else {
            p.is_file()
        }
    })
}
/// Filesystem predicate permits testing standard paths on a different host OS.
pub fn find_rew_exe_for(platform: Platform, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let candidates: &[&str] = match platform {
        Platform::Windows => &WINDOWS_PATHS,
        Platform::Mac => &[MAC_PATH],
        Platform::Other => &[],
    };
    candidates.iter().map(PathBuf::from).find(|p| exists(p))
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
}
pub fn launch_command(exe: &Path, platform: Platform) -> LaunchCommand {
    if platform == Platform::Mac {
        LaunchCommand {
            program: "open".into(),
            args: vec![
                "-a".into(),
                exe.as_os_str().into(),
                "--args".into(),
                "-api".into(),
            ],
            cwd: None,
        }
    } else {
        LaunchCommand {
            program: exe.into(),
            args: vec!["-api".into()],
            cwd: exe
                .is_absolute()
                .then(|| exe.parent().map(Path::to_path_buf))
                .flatten(),
        }
    }
}
