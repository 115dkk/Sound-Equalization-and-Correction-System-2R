//! Child processes: enumeration through sysinfo's safe interface, and the one
//! way this crate starts them.

use std::path::Path;
use std::process::Command;

use secs_rew::{RewError, launch::ProcessProbe};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

/// Operating-system implementation of REW's process-list seam.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsProcessProbe;

#[cfg(any(target_os = "macos", test))]
fn bundle_name(exe: &Path) -> Option<String> {
    let bundle = exe.ancestors().skip(1).find(|p| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    })?;
    Some(bundle.file_name()?.to_string_lossy().into_owned())
}

impl ProcessProbe for OsProcessProbe {
    fn process_names(&self) -> Result<Vec<String>, RewError> {
        let mut system = System::new();
        let refresh = ProcessRefreshKind::nothing().without_tasks();
        #[cfg(target_os = "macos")]
        let refresh = refresh.with_exe(sysinfo::UpdateKind::OnlyIfNotSet);
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh);
        let names = system
            .processes()
            .values()
            .map(|process| process.name().to_string_lossy().into_owned());
        // REW uses the generic JavaApplicationStub executable on macOS.
        #[cfg(target_os = "macos")]
        let names = names.chain(
            system
                .processes()
                .values()
                .filter_map(|p| p.exe().and_then(bundle_name)),
        );
        Ok(names.collect())
    }
}

/// A command whose console window stays hidden. The release apps are GUI
/// programs without a console, so Windows would open a window for every
/// console program they start, however short it runs (audit #266 TD-296).
pub(crate) fn hidden_command(program: &Path) -> Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Spawns `command`, notifies `on_started` once the child exists, and waits for
/// it to exit successfully.
#[doc(hidden)]
pub fn run_and_wait(command: &mut Command, on_started: impl FnOnce()) -> std::io::Result<()> {
    let mut child = command.spawn()?;
    on_started();
    let status = child.wait()?;
    if !status.success() {
        return Err(std::io::Error::other(format!(
            "installer exited with {status}"
        )));
    }
    Ok(())
}

/// Runs a hidden executable with `args` and null stdout, notifies `on_started`
/// once spawned, and waits for it to exit successfully.
#[cfg(windows)]
pub(crate) fn run_hidden_and_wait(
    program: &Path,
    args: &[&str],
    on_started: impl FnOnce(),
) -> std::io::Result<()> {
    let mut command = hidden_command(program);
    command.args(args).stdout(std::process::Stdio::null());
    run_and_wait(&mut command, on_started)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_name_uses_the_enclosing_application() {
        let exe = Path::new("/Applications/REW/REW.app/Contents/MacOS/JavaApplicationStub");
        assert_eq!(bundle_name(exe).as_deref(), Some("REW.app"));
        assert_eq!(bundle_name(Path::new("/usr/bin/java")), None);
    }

    #[test]
    fn process_probe_contains_the_test_process() {
        let names = OsProcessProbe.process_names().unwrap();
        let current = std::env::current_exe()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            names
                .iter()
                .any(|name| !name.is_empty() && (name == &current || current.starts_with(name))),
            "{current:?} not in {names:?}"
        );
    }
}
