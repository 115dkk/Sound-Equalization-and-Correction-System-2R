//! Keeps what the managed service looks after in step with the stored control
//! levels. The levels live in the app settings and the targets in the service,
//! so whatever lowers a level or hands a design over comes through here. Only
//! '관리 끄기' does not: it ends management and leaves the levels as they are.

use std::sync::{Arc, Mutex};

use secs_types::ipc::*;

use crate::app_settings::AppSettingsStore;
use crate::{ManagedHostAdapter, RevisedAppSettings, lock};

/// The [`HOST_PROTOCOL`] that brought [`HostRequest::ReleaseTarget`].
const RELEASE_PROTOCOL: u32 = 1;

#[derive(Debug, Clone)]
pub(crate) struct Management {
    host: Arc<dyn ManagedHostAdapter>,
    settings: Arc<AppSettingsStore>,
    /// Held from reading a level until the service has acted on it. An apply
    /// job hands its design over long after it started, so a level lowered
    /// meanwhile would otherwise be undone behind the user's back.
    turn: Arc<Mutex<()>>,
    /// Serializes read/edit/save, including edits that do not lower a level.
    /// A host call may itself cause an unrelated settings edit.
    publish: Arc<Mutex<()>>,
}

impl Management {
    pub fn new(host: Arc<dyn ManagedHostAdapter>, settings: Arc<AppSettingsStore>) -> Self {
        Self {
            host,
            settings,
            turn: Arc::default(),
            publish: Arc::default(),
        }
    }

    /// The service's status, `None` without a service. `Err` when one is
    /// installed but does not say.
    pub fn status(&self) -> Result<Option<Box<HostStatus>>, IpcError> {
        match self.host.service_state() {
            ServiceState::NotInstalled => Ok(None),
            ServiceState::Running => host_status(self.host.as_ref()).map(Some),
            state @ (ServiceState::Stopped | ServiceState::Unreachable) => Err(IpcError::new(
                ErrorCode::ApplyFailed,
                format!("the managed service is {state:?}"),
            )),
        }
    }

    /// Has the service look after the target in `update` from now on. `false`
    /// when its level left `manage` since the design was asked for: then the
    /// service hears nothing.
    pub fn hand_over(&self, update: HostManaged) -> Result<bool, IpcError> {
        let _turn = lock(&self.turn);
        let levels = self.settings.apply();
        if (update.camilla.is_some() && levels.camilla.level != ApplyLevel::Manage)
            || (update.eqapo.is_some() && levels.eqapo.level != ApplyLevel::Manage)
        {
            return Ok(false);
        }
        self.host
            .call(&HostRequest::SetManaged(update))
            .and_then(expect_host_ok)?;
        Ok(true)
    }

    /// Has the service let go of `targets`, and only of them. A service that
    /// cannot say what it manages is an error whatever the stored level is:
    /// the CLI keeps no settings, and the service brings its targets back when
    /// it starts again.
    pub fn release(&self, targets: &[HostTarget]) -> Result<(), IpcError> {
        let status = match self.status() {
            Ok(Some(status)) => status,
            Ok(None) => return Ok(()),
            Err(error) => {
                return Err(release_error("host_unreachable", targets, &error.detail));
            }
        };
        let (going, staying): (Vec<_>, Vec<_>) = [HostTarget::Camilla, HostTarget::Eqapo]
            .into_iter()
            .filter(|target| match target {
                HostTarget::Camilla => status.managed.camilla.is_some(),
                HostTarget::Eqapo => status.managed.eqapo.is_some(),
            })
            .partition(|target| targets.contains(target));
        let request = match (going.as_slice(), staying.as_slice()) {
            ([], _) => return Ok(()),
            // One target alone wherever the service can: the other one may come
            // under management between its status and this request.
            ([target], _) if status.protocol >= RELEASE_PROTOCOL => {
                HostRequest::ReleaseTarget { target: *target }
            }
            // One request for both, so that both go or neither does. Every
            // version of the service knows it.
            (_, []) => HostRequest::StopManaging,
            _ => {
                return Err(release_error(
                    "host_outdated",
                    targets,
                    &format!("version {} cannot release one target", status.version),
                ));
            }
        };
        self.host
            .call(&request)
            .and_then(expect_host_ok)
            .map_err(|error| release_error("host_release", targets, &error.detail))
    }

    /// Stores the app settings as `edit` changes them. The service first lets
    /// go of each target whose level leaves `manage`: otherwise it would go on
    /// with a design the screen no longer shows, and start it again after the
    /// next logon. When it does not let go, nothing is stored.
    pub fn store(&self, edit: impl Fn(&mut AppSettings)) -> Result<RevisedAppSettings, IpcError> {
        let edited = || {
            let mut settings = self.settings.get();
            edit(&mut settings);
            settings
        };
        let publish = lock(&self.publish);
        let next = edited();
        let stored = self.settings.apply();
        if next.apply.camilla != stored.camilla && next.apply.camilla.level == ApplyLevel::Manage {
            crate::apply::port_from_address(&next.apply.camilla.address, ApplyLevel::Manage)?;
        }
        let revised = if lowered(&stored, &next.apply).is_empty() {
            let revised = self.settings.save(next)?;
            drop(publish);
            revised
        } else {
            // Never wait for a host call while holding the publication lock.
            drop(publish);
            let _turn = lock(&self.turn);
            let publish = lock(&self.publish);
            let next = edited();
            let targets = lowered(&self.settings.apply(), &next.apply);
            if targets.is_empty() {
                self.settings.save(next)?
            } else {
                self.settings.check(&next)?;
                drop(publish);
                self.release(&targets)?;
                // Preserve edits made during release. No other hand-over or
                // lowering can pass until this revision is published.
                let _publish = lock(&self.publish);
                self.settings.save(edited())?
            }
        };
        // An effect can itself lower another target.
        self.settings.deliver(&revised);
        Ok(revised)
    }
}

/// The targets whose level leaves `manage`.
fn lowered(stored: &ApplySettings, next: &ApplySettings) -> Vec<HostTarget> {
    [
        (
            HostTarget::Camilla,
            stored.camilla.level,
            next.camilla.level,
        ),
        (HostTarget::Eqapo, stored.eqapo.level, next.eqapo.level),
    ]
    .into_iter()
    .filter(|(_, from, to)| *from == ApplyLevel::Manage && *to != ApplyLevel::Manage)
    .map(|(target, _, _)| target)
    .collect()
}

pub(crate) fn host_status(host: &dyn ManagedHostAdapter) -> Result<Box<HostStatus>, IpcError> {
    match host.call(&HostRequest::Status)? {
        HostResponse::Status(status) => Ok(status),
        HostResponse::Error(error) => Err(error),
        HostResponse::Ok | HostResponse::Log(_) => Err(IpcError::new(
            ErrorCode::ApplyFailed,
            "managed host returned the wrong response",
        )),
    }
}

pub(crate) fn expect_host_ok(response: HostResponse) -> Result<(), IpcError> {
    match response {
        HostResponse::Ok => Ok(()),
        HostResponse::Error(error) => Err(error),
        HostResponse::Status(_) | HostResponse::Log(_) => Err(IpcError::new(
            ErrorCode::ApplyFailed,
            "managed host returned the wrong response",
        )),
    }
}

fn release_error(reason: &str, targets: &[HostTarget], detail: &str) -> IpcError {
    IpcError::new(
        ErrorCode::ApplyFailed,
        format!("could not end management of {targets:?}: {detail}"),
    )
    .with_param("reason", reason)
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Duration;

    use super::*;

    /// Records what it was told, and runs `during` while it takes a target over.
    #[derive(Default)]
    struct FakeHost {
        managed: Mutex<HostManaged>,
        releases: Mutex<Vec<HostTarget>>,
        during: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl std::fmt::Debug for FakeHost {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("FakeHost")
        }
    }

    impl ManagedHostAdapter for FakeHost {
        fn service_state(&self) -> ServiceState {
            ServiceState::Running
        }

        fn call(&self, request: &HostRequest) -> Result<HostResponse, IpcError> {
            match request {
                HostRequest::Status => Ok(HostResponse::Status(Box::new(HostStatus {
                    version: "test".into(),
                    protocol: HOST_PROTOCOL,
                    managed: lock(&self.managed).clone(),
                    camilla: ManagedProcess::default(),
                    eqapo_include: IncludeState::Absent,
                    last_repair: None,
                    eqapo_error: None,
                }))),
                HostRequest::SetManaged(update) => {
                    let during = lock(&self.during).take();
                    if let Some(during) = during {
                        during();
                    }
                    *lock(&self.managed) = update.clone();
                    Ok(HostResponse::Ok)
                }
                HostRequest::ReleaseTarget { target } => {
                    lock(&self.releases).push(*target);
                    match target {
                        HostTarget::Camilla => lock(&self.managed).camilla = None,
                        HostTarget::Eqapo => lock(&self.managed).eqapo = None,
                    }
                    Ok(HostResponse::Ok)
                }
                HostRequest::StopManaging => {
                    *lock(&self.managed) = HostManaged::default();
                    Ok(HostResponse::Ok)
                }
                request => panic!("unexpected {request:?}"),
            }
        }

        fn install(&self) -> Result<(), IpcError> {
            unreachable!()
        }

        fn uninstall(&self) -> Result<(), IpcError> {
            unreachable!()
        }
    }

    fn managing() -> (Management, Arc<FakeHost>) {
        let host = Arc::new(FakeHost::default());
        let settings = Arc::new(AppSettingsStore::open(None).store);
        let management = Management::new(host.clone(), settings);
        set_levels(&management, ApplyLevel::Manage);
        (management, host)
    }

    fn set_levels(management: &Management, level: ApplyLevel) {
        management
            .store(|settings| {
                settings.apply.camilla.level = level;
                settings.apply.eqapo.level = level;
            })
            .unwrap();
    }

    fn camilla() -> HostManaged {
        HostManaged {
            camilla: Some(ManagedCamilla {
                exe_path: "camilladsp.exe".into(),
                config_path: "room.yml".into(),
                port: 1234,
                design_id: "design".into(),
            }),
            ..HostManaged::default()
        }
    }

    fn eqapo() -> HostManaged {
        HostManaged {
            eqapo: Some(ManagedEqApo {
                config_path: "apo".into(),
                design_id: "design".into(),
            }),
            ..HostManaged::default()
        }
    }

    #[test]
    fn a_level_raised_while_a_lowering_waits_is_let_go_too() {
        let (management, host) = managing();
        management
            .store(|s| s.apply.eqapo.level = ApplyLevel::Apply)
            .unwrap();
        let turn = lock(&management.turn);
        let (send, started) = std::sync::mpsc::channel();
        let lowering = management.clone();
        let worker = thread::spawn(move || {
            lowering
                .store(|s| {
                    s.apply.camilla.level = ApplyLevel::Files;
                    s.apply.eqapo.level = ApplyLevel::Files;
                    send.send(()).unwrap();
                })
                .unwrap();
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        set_levels(&management, ApplyLevel::Manage);
        *lock(&host.managed) = HostManaged {
            camilla: camilla().camilla,
            ..eqapo()
        };
        drop(turn);
        worker.join().unwrap();
        assert_eq!(management.settings.apply().eqapo.level, ApplyLevel::Files);
        assert_eq!(*lock(&host.managed), HostManaged::default());
    }

    #[test]
    fn an_ordinary_edit_cannot_overwrite_an_interleaved_handover() {
        let (management, host) = managing();
        set_levels(&management, ApplyLevel::Files);
        let (entered, editing) = std::sync::mpsc::channel();
        let (resume, paused) = std::sync::mpsc::channel();
        let editor = management.clone();
        let edit = thread::spawn(move || {
            editor
                .store(|s| {
                    entered.send(()).unwrap();
                    paused.recv_timeout(Duration::from_secs(5)).unwrap();
                    s.last_window_size = Some((800, 600));
                })
                .unwrap();
        });
        editing.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(management.publish.try_lock().is_err());
        let raising = management.clone();
        let handover = thread::spawn(move || {
            set_levels(&raising, ApplyLevel::Manage);
            assert!(raising.hand_over(camilla()).unwrap());
        });
        resume.send(()).unwrap();
        edit.join().unwrap();
        handover.join().unwrap();
        let settings = management.settings.get();
        assert_eq!(settings.last_window_size, Some((800, 600)));
        assert_eq!(settings.apply.camilla.level, ApplyLevel::Manage);
        assert_eq!(*lock(&host.managed), camilla());
    }

    #[test]
    fn an_effect_that_lowers_the_other_target_does_not_deadlock() {
        #[derive(Debug)]
        struct LowerOther(std::sync::Weak<Management>);
        impl crate::SettingsEffect for LowerOther {
            fn changed(&self, previous: &AppSettings, next: &AppSettings) {
                if previous.apply.camilla.level != next.apply.camilla.level {
                    self.0
                        .upgrade()
                        .unwrap()
                        .store(|s| s.apply.eqapo.level = ApplyLevel::Files)
                        .unwrap();
                }
            }
        }
        let (management, host) = managing();
        let management = Arc::new(management);
        *lock(&host.managed) = HostManaged {
            camilla: camilla().camilla,
            ..eqapo()
        };
        management
            .settings
            .register(Arc::new(LowerOther(Arc::downgrade(&management))));
        let (send, done) = std::sync::mpsc::channel();
        let lowering = management.clone();
        thread::spawn(move || {
            lowering
                .store(|s| s.apply.camilla.level = ApplyLevel::Files)
                .unwrap();
            send.send(()).unwrap();
        });
        done.recv_timeout(Duration::from_secs(5))
            .expect("nested settings change blocked");
        let levels = management.settings.apply();
        assert_eq!(levels.camilla.level, ApplyLevel::Files);
        assert_eq!(levels.eqapo.level, ApplyLevel::Files);
        assert_eq!(
            *lock(&host.releases),
            [HostTarget::Camilla, HostTarget::Eqapo]
        );
    }

    #[test]
    fn a_design_is_not_handed_over_once_its_level_left_manage_td291() {
        for update in [camilla(), eqapo()] {
            let (management, host) = managing();
            assert!(management.hand_over(update.clone()).unwrap());
            assert_eq!(*lock(&host.managed), update);

            for level in [ApplyLevel::Apply, ApplyLevel::Files] {
                set_levels(&management, ApplyLevel::Manage);
                set_levels(&management, level);
                assert!(!management.hand_over(update.clone()).unwrap(), "{level:?}");
                assert_eq!(*lock(&host.managed), HostManaged::default(), "{level:?}");
            }
        }
    }

    #[test]
    fn a_level_lowered_during_the_handover_releases_the_target_after_it_td291() {
        let (management, host) = managing();
        let (done, lowered) = std::sync::mpsc::channel();
        *lock(&host.during) = Some(Box::new({
            let management = management.clone();
            move || {
                let lowering = management.clone();
                thread::spawn(move || {
                    set_levels(&lowering, ApplyLevel::Files);
                    done.send(()).unwrap();
                });
                // Time for the other thread to go wrong; right, it only waits.
                thread::sleep(Duration::from_millis(100));
                assert_eq!(
                    management.settings.apply().camilla.level,
                    ApplyLevel::Manage
                );
            }
        }));

        assert!(management.hand_over(camilla()).unwrap());

        lowered.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(*lock(&host.managed), HostManaged::default());
        assert_eq!(management.settings.apply().camilla.level, ApplyLevel::Files);
    }
}
