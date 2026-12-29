#![forbid(unsafe_code)]
//! Update-worker startup gate across launching app exit.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use secs_sys::host::{begin_app_start, begin_update_install, wait_for_installer};
use secs_sys::process::run_and_wait;

#[test]
fn installer_keeps_startup_closed_after_the_launching_app_exits() {
    const MOCK_INSTALLER: &str = "SECS_MOCK_INSTALLER";
    // The child receives only the installer pipe, no launcher handles.
    if std::env::var_os(MOCK_INSTALLER).is_some() {
        std::io::stdin().read_exact(&mut [0]).unwrap();
        return;
    }
    let config = std::env::temp_dir().join(format!("secs-worker-gate-{}", std::process::id()));
    let primary = begin_update_install(&config).unwrap();
    let (ready, received) = mpsc::channel();
    let (resume, mut release) = std::io::pipe().unwrap();
    let name = std::thread::current().name().unwrap().to_owned();
    std::thread::scope(|scope| {
        let path = &config;
        let task = scope.spawn(move || {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .arg("--exact")
                .arg(name)
                .env(MOCK_INSTALLER, "1")
                .stdin(resume)
                .stdout(Stdio::null());
            wait_for_installer(
                path,
                |on_started| run_and_wait(&mut command, on_started),
                || Ok(()),
                || {
                    ready.send(()).unwrap();
                    Err(std::io::ErrorKind::BrokenPipe.into())
                },
            )
        });
        received.recv_timeout(Duration::from_secs(10)).unwrap();
        drop(primary);
        assert!(begin_app_start(&config).is_err());
        assert!(begin_update_install(&config).is_err());
        release.write_all(&[1]).unwrap();
        task.join().unwrap().unwrap();
    });
    drop(begin_app_start(&config).unwrap());
    let mut missing = Command::new(config.join("missing"));
    assert!(
        wait_for_installer(
            &config,
            |on_started| run_and_wait(&mut missing, on_started),
            || Err(std::io::ErrorKind::BrokenPipe.into()),
            || panic!("no ack")
        )
        .is_err()
    );
    drop(begin_update_install(&config).unwrap());
    assert!(
        wait_for_installer(
            &config,
            |on_started| run_and_wait(&mut missing, on_started),
            || Ok(()),
            || panic!("no ack")
        )
        .is_err()
    );
    drop(begin_update_install(&config).unwrap());
    std::fs::remove_dir_all(config).unwrap();
}
