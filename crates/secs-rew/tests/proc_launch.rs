#![forbid(unsafe_code)]
use secs_rew::{RewError, launch::*};
use std::{ffi::OsString, path::Path};
#[test]
fn test_launch_external_runs_in_the_programs_own_folder() {
    let exe = std::env::current_dir()
        .unwrap()
        .join("REW/roomeqwizard.exe");
    let c = launch_command(&exe, Platform::Windows);
    assert_eq!(c.program, exe);
    assert_eq!(c.args, [OsString::from("-api")]);
    assert_eq!(c.cwd, exe.parent().map(Path::to_path_buf));
    let mac = launch_command(Path::new(MAC_PATH), Platform::Mac);
    assert_eq!(mac.program, Path::new("open"));
    assert_eq!(
        mac.args,
        vec![
            OsString::from("-a"),
            MAC_PATH.into(),
            "--args".into(),
            "-api".into()
        ]
    );
}
#[test]
fn test_find_rew_exe_searches_standard_install_locations() {
    assert_eq!(
        find_rew_exe_for(Platform::Windows, |p| p == Path::new(WINDOWS_PATHS[2])).unwrap(),
        Path::new(WINDOWS_PATHS[2])
    );
    assert_eq!(
        find_rew_exe_for(Platform::Mac, |_| true).unwrap(),
        Path::new(MAC_PATH)
    );
    assert_eq!(find_rew_exe_for(Platform::Other, |_| true), None);
    assert_eq!(find_rew_exe_for(Platform::Windows, |_| false), None);
}
#[derive(Debug)]
struct Probe(Result<Vec<String>, RewError>);
impl ProcessProbe for Probe {
    fn process_names(&self) -> Result<Vec<String>, RewError> {
        self.0.clone()
    }
}
#[test]
fn test_rew_process_running_uses_injected_probe() {
    assert!(rew_process_running(&Probe(Ok(vec![
        "ROOMeqWizard.exe".into()
    ]))));
    assert!(rew_process_running(&Probe(Ok(vec!["REW.app".into()]))));
    assert!(!rew_process_running(&Probe(Ok(vec![
        "JavaApplicationStub".into()
    ]))));
    assert!(!rew_process_running(&Probe(Ok(vec!["not-rew.exe".into()]))));
    assert!(!rew_process_running(&Probe(Err(RewError::Connection {
        path: "processes".into(),
        message: "unavailable".into()
    }))));
}
