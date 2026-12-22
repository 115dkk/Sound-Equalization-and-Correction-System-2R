//! Child processes: enumeration through sysinfo's safe interface, and the one
//! way this crate starts them.

use std::path::Path;
use std::process::Command;

use secs_rew::{RewError, launch::ProcessProbe};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

/// Operating-system implementation of REW's process-list seam.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsProcessProbe;

impl ProcessProbe for OsProcessProbe {
    fn process_names(&self) -> Result<Vec<String>, RewError> {
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().without_tasks(),
        );
        Ok(system
            .processes()
            .values()
            .map(|process| process.name().to_string_lossy().into_owned())
            .collect())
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

#[cfg(test)]
mod tests {
    use super::*;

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
