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
}

impl Management {
    pub fn new(host: Arc<dyn ManagedHostAdapter>, settings: Arc<AppSettingsStore>) -> Self {
        Self {
            host,
            settings,
            turn: Arc::default(),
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
        let next = edited();
        let lowered = lowered(&self.settings.apply(), &next.apply);
        if lowered.is_empty() {
            return self.settings.set(next);
        }
        let _turn = lock(&self.turn);
        // Settings that would be refused end no management.
        self.settings.check(&next)?;
        self.release(&lowered)?;
        // Edited again: another client can store its change while the service lets go.
        self.settings.set(edited())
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
                HostRequest::StopManaging | HostRequest::ReleaseTarget { .. } => {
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
