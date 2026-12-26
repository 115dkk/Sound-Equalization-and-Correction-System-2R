//! The order in which the service's executable is replaced and the service runs
//! again. The steps themselves need Windows and administrator rights; what
//! happens when one of them fails does not.

use secs_types::ipc::IpcError;

use crate::rules::{InstallAction, install_action};

pub trait ServiceSetup {
    /// Asks a registered service to stop, `false` when there is none. After an
    /// error it was not asked and goes on running.
    fn request_stop(&mut self) -> Result<bool, IpcError>;
    /// Waits for the service that was asked to stop, and for its process.
    fn wait_until_stopped(&mut self) -> Result<(), IpcError>;
    fn forget_managed_state(&mut self) -> Result<(), IpcError>;
    fn replace_executable(&mut self) -> Result<(), IpcError>;
    fn register(&mut self, action: InstallAction) -> Result<(), IpcError>;
    /// Has Windows start the service again when it fails.
    fn set_recovery(&mut self) -> Result<(), IpcError>;
    fn recovery_failed(&mut self, error: &IpcError);
    fn start(&mut self) -> Result<(), IpcError>;
}

#[derive(Debug, PartialEq)]
pub enum UpdateError {
    /// The service did not stop, so nothing was replaced.
    Timeout,
    Failed(IpcError),
}

/// A step of `install` or `uninstall`, with the exit code it leaves when it
/// fails. The program that asked for administrator rights gets nothing else;
/// `secs-sys` (`SETUP_STEPS`) turns the code into words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SetupStep {
    StateFolder = 10,
    ServiceFolder = 11,
    Stop = 12,
    Replace = 13,
    Register = 14,
    Start = 15,
    Remove = 16,
    ForgetManagedState = 17,
}

/// Names the step that failed for [`exit_code`].
pub fn failed_at(step: SetupStep) -> impl FnOnce(IpcError) -> IpcError {
    move |error| error.with_param("exit_code", (step as u8).to_string())
}

/// What the elevated program leaves for the one that started it.
pub fn exit_code(error: &IpcError) -> u8 {
    error
        .params
        .get("exit_code")
        .and_then(|code| code.parse().ok())
        .unwrap_or(1)
}

/// Registers the service, or replaces the one that is there, and starts it.
pub fn install(setup: &mut impl ServiceSetup) -> Result<(), IpcError> {
    let existed = setup.request_stop().map_err(failed_at(SetupStep::Stop))?;
    let installed = replace_and_register(setup, existed);
    if existed && let Err(error) = installed {
        // Management goes on with the version that is there.
        return Err(match run_again(setup) {
            Ok(()) => error,
            Err(again) => IpcError {
                detail: format!("{}; start it again: {}", error.detail, again.detail),
                ..error
            },
        });
    }
    installed
}

/// Unregisters the service before cleaning up its state and executable. Both
/// cleanups are attempted once the service has stopped and been deleted.
pub fn uninstall(
    unregister: impl FnOnce() -> Result<(), IpcError>,
    forget_managed_state: impl FnOnce() -> Result<(), IpcError>,
    remove_executable: impl FnOnce() -> Result<(), IpcError>,
) -> Result<(), IpcError> {
    unregister().map_err(failed_at(SetupStep::Stop))?;
    let mut state = forget_managed_state().map_err(failed_at(SetupStep::ForgetManagedState));
    let executable = remove_executable().map_err(failed_at(SetupStep::Remove));
    if let (Err(state), Err(executable)) = (&mut state, &executable) {
        state.detail.push_str("; ");
        state.detail.push_str(&executable.detail);
    }
    state.and(executable)
}

fn replace_and_register(setup: &mut impl ServiceSetup, existed: bool) -> Result<(), IpcError> {
    if existed {
        setup
            .wait_until_stopped()
            .map_err(failed_at(SetupStep::Stop))?;
    } else {
        // An earlier uninstall may have removed the service while leaving its
        // state behind. Start a fresh registration only after clearing it.
        setup
            .forget_managed_state()
            .map_err(failed_at(SetupStep::ForgetManagedState))?;
    }
    setup
        .replace_executable()
        .map_err(failed_at(SetupStep::Replace))?;
    setup
        .register(install_action(existed))
        .map_err(failed_at(SetupStep::Register))?;
    start_with_recovery(setup).map_err(failed_at(SetupStep::Start))
}

/// Starts a service that was asked to stop. An accepted stop takes effect even
/// after a wait for it gave up, so this waits once more.
fn run_again(setup: &mut impl ServiceSetup) -> Result<(), IpcError> {
    // What the wait says no longer matters: a service that is still running
    // refuses the start.
    let _ = setup.wait_until_stopped();
    setup.start()
}

/// The recovery only matters once the service fails, so the service starts
/// without it too.
fn start_with_recovery(setup: &mut impl ServiceSetup) -> Result<(), IpcError> {
    if let Err(error) = setup.set_recovery() {
        setup.recovery_failed(&error);
    }
    setup.start()
}

/// Puts the staged executable of an update in place. The service has answered
/// the update request and is stopping by itself.
pub fn finish_update(setup: &mut impl ServiceSetup) -> Result<(), UpdateError> {
    if setup.wait_until_stopped().is_err() {
        let _ = run_again(setup);
        return Err(UpdateError::Timeout);
    }
    let replaced = setup.replace_executable();
    // Without the new executable, the version that was there goes on.
    let started = start_with_recovery(setup);
    replaced.and(started).map_err(UpdateError::Failed)
}

#[cfg(test)]
mod tests {
    use secs_types::ipc::ErrorCode;

    use super::*;

    #[derive(Default)]
    struct FakeSetup {
        registered: bool,
        /// Fails the first time it is asked for.
        failing: Option<&'static str>,
        steps: Vec<String>,
    }

    impl FakeSetup {
        fn step(&mut self, name: &'static str) -> Result<(), IpcError> {
            self.steps.push(name.into());
            if self.failing == Some(name) {
                self.failing = None;
                return Err(IpcError::new(ErrorCode::ApplyFailed, name));
            }
            Ok(())
        }
    }

    impl ServiceSetup for FakeSetup {
        fn request_stop(&mut self) -> Result<bool, IpcError> {
            self.step("request stop").map(|()| self.registered)
        }

        fn wait_until_stopped(&mut self) -> Result<(), IpcError> {
            self.step("wait")
        }

        fn forget_managed_state(&mut self) -> Result<(), IpcError> {
            self.step("forget managed state")
        }

        fn replace_executable(&mut self) -> Result<(), IpcError> {
            self.step("replace")
        }

        fn register(&mut self, action: InstallAction) -> Result<(), IpcError> {
            self.step(match action {
                InstallAction::Register => "register",
                InstallAction::ReplaceAndUpdate => "update registration",
            })
        }

        fn set_recovery(&mut self) -> Result<(), IpcError> {
            self.step("set recovery")
        }

        fn recovery_failed(&mut self, error: &IpcError) {
            self.steps.push(format!("log {}", error.detail));
        }

        fn start(&mut self) -> Result<(), IpcError> {
            self.step("start")
        }
    }

    #[test]
    fn install_reports_the_failed_step_after_recovery() {
        for (step, code) in [
            ("request stop", "12"),
            ("wait", "12"),
            ("replace", "13"),
            ("update registration", "14"),
            ("start", "15"),
        ] {
            let mut setup = FakeSetup {
                registered: true,
                failing: Some(step),
                ..Default::default()
            };
            let error = install(&mut setup).unwrap_err();
            assert_eq!(
                error.params.get("exit_code").map(String::as_str),
                Some(code),
                "{step}"
            );
            assert_eq!(exit_code(&error).to_string(), code);
        }
        assert_eq!(
            exit_code(&IpcError::new(ErrorCode::ApplyFailed, "other")),
            1
        );
    }

    #[test]
    fn fresh_registration_waits_for_stale_state_cleanup() {
        let mut setup = FakeSetup {
            failing: Some("forget managed state"),
            ..Default::default()
        };
        let error = install(&mut setup).unwrap_err();
        assert_eq!(exit_code(&error), 17);
        assert_eq!(setup.steps, ["request stop", "forget managed state"]);

        setup.steps.clear();
        install(&mut setup).unwrap();
        assert_eq!(
            setup.steps,
            [
                "request stop",
                "forget managed state",
                "replace",
                "register",
                "set recovery",
                "start"
            ]
        );
    }

    #[test]
    fn uninstall_attempts_both_cleanups_after_unregistering() {
        let steps = ["unregister", "forget managed state", "remove executable"];
        for (failed, expected_code, expected_calls) in [
            (&[][..], None, 3),
            (&steps[..1], Some(12), 1),
            (&steps[1..2], Some(17), 3),
            (&steps[2..], Some(16), 3),
            (&steps[1..], Some(17), 3),
        ] {
            let calls = std::cell::RefCell::new(Vec::new());
            let call = |step| {
                calls.borrow_mut().push(step);
                if failed.contains(&step) {
                    return Err(IpcError::new(ErrorCode::ApplyFailed, step));
                }
                Ok(())
            };
            let result = uninstall(|| call(steps[0]), || call(steps[1]), || call(steps[2]));
            assert_eq!(result.as_ref().err().map(exit_code), expected_code);
            assert_eq!(*calls.borrow(), steps[..expected_calls]);
            if failed.len() == 2 {
                let detail = result.unwrap_err().detail;
                assert!(detail.contains(steps[1]));
                assert!(detail.contains(steps[2]));
            }
        }
    }

    #[test]
    fn installation_and_update_both_set_the_recovery_td295() {
        let mut new = FakeSetup::default();
        install(&mut new).unwrap();
        assert_eq!(
            new.steps,
            [
                "request stop",
                "forget managed state",
                "replace",
                "register",
                "set recovery",
                "start"
            ]
        );

        let mut reinstalled = FakeSetup {
            registered: true,
            ..FakeSetup::default()
        };
        install(&mut reinstalled).unwrap();
        assert_eq!(
            reinstalled.steps,
            [
                "request stop",
                "wait",
                "replace",
                "update registration",
                "set recovery",
                "start"
            ]
        );

        let mut updated = FakeSetup::default();
        finish_update(&mut updated).unwrap();
        assert_eq!(updated.steps, ["wait", "replace", "set recovery", "start"]);
    }

    #[test]
    fn a_service_without_recovery_still_starts_td295() {
        for registered in [false, true] {
            let mut setup = FakeSetup {
                registered,
                failing: Some("set recovery"),
                ..FakeSetup::default()
            };
            install(&mut setup).unwrap();
            assert!(
                setup.steps.ends_with(&[
                    "set recovery".into(),
                    "log set recovery".into(),
                    "start".into()
                ]),
                "{:?}",
                setup.steps
            );
        }
    }

    #[test]
    fn a_failed_reinstall_leaves_no_step_with_the_service_stopped_td384() {
        for failing in ["wait", "replace", "update registration", "start"] {
            let mut setup = FakeSetup {
                registered: true,
                failing: Some(failing),
                ..FakeSetup::default()
            };
            let error = install(&mut setup).unwrap_err();
            assert_eq!(error.detail, failing);
            // The stop was accepted, so it takes effect after a wait gave up too.
            assert!(
                setup.steps.ends_with(&["wait".into(), "start".into()]),
                "{failing}: {:?}",
                setup.steps
            );
        }
    }

    #[test]
    fn a_service_that_was_not_asked_to_stop_is_left_alone_td384() {
        let mut setup = FakeSetup {
            registered: true,
            failing: Some("request stop"),
            ..FakeSetup::default()
        };
        assert!(install(&mut setup).is_err());
        assert_eq!(setup.steps, ["request stop"]);
    }

    #[test]
    fn a_failed_update_starts_the_version_that_was_there_td384() {
        let mut setup = FakeSetup {
            failing: Some("replace"),
            ..FakeSetup::default()
        };
        assert!(matches!(
            finish_update(&mut setup),
            Err(UpdateError::Failed(error)) if error.detail == "replace"
        ));
        assert_eq!(setup.steps, ["wait", "replace", "set recovery", "start"]);

        let mut setup = FakeSetup {
            failing: Some("wait"),
            ..FakeSetup::default()
        };
        assert_eq!(finish_update(&mut setup), Err(UpdateError::Timeout));
        assert_eq!(setup.steps, ["wait", "wait", "start"]);
    }
}
