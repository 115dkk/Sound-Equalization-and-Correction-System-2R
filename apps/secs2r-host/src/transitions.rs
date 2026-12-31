use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime};

use secs_types::ipc::{
    ErrorCode, HostLogLine, HostManaged, HostTarget, IncludeState, IpcError, ManagedCamilla,
    ManagedEqApo, ManagedProcessState,
};
use secs_types::rules::HostLogEvent;

use crate::rules::log_line;

const MAX_REPAIR_ATTEMPTS: u8 = 3;

const RESTART_DELAYS: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];
const RESTART_WINDOW: Duration = Duration::from_secs(5 * 60);
const MAX_RESTART_FAILURES: usize = 5;
const GIVE_UP_REASON: &str = "five exits within five minutes";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestartDecision {
    RestartAfter(Duration),
    GiveUp,
}

#[derive(Debug, Clone)]
struct Supervisor {
    failures: Vec<Instant>,
}

fn in_restart_window(failure: Instant, now: Instant) -> bool {
    now.checked_duration_since(failure)
        .is_none_or(|age| age < RESTART_WINDOW)
}

impl Supervisor {
    fn new() -> Self {
        Self {
            failures: Vec::new(),
        }
    }

    /// Exits inside the window at `now`.
    fn count(&self, now: Instant) -> usize {
        self.failures
            .iter()
            .filter(|failure| in_restart_window(**failure, now))
            .count()
    }

    fn on_exit(&mut self, now: Instant) -> RestartDecision {
        self.failures
            .retain(|failure| in_restart_window(*failure, now));
        self.failures.push(now);
        if self.failures.len() >= MAX_RESTART_FAILURES {
            return RestartDecision::GiveUp;
        }
        let index = self.failures.len().saturating_sub(1);
        let delay = RESTART_DELAYS
            .get(index)
            .or_else(|| RESTART_DELAYS.last())
            .copied()
            .unwrap_or(Duration::ZERO);
        RestartDecision::RestartAfter(delay)
    }

    fn on_stable(&mut self) {
        self.failures.clear();
    }
}
const REPAIR_DELAYS: [Duration; MAX_REPAIR_ATTEMPTS as usize - 1] =
    [Duration::from_secs(1), Duration::from_secs(2)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    Logon,
    Logoff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleEvent {
    Connect,
    Disconnect,
}

/// Who is signed in to the session a console event names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionUser {
    /// The user who started management.
    Owner,
    /// Somebody else.
    Other,
    /// Nobody yet: the logon screen, which is also what every boot starts with.
    Nobody,
}

#[derive(Debug, Clone)]
pub enum Input {
    SetManaged {
        update: HostManaged,
        requester_session: u32,
        requester_sid: String,
        managing_session: Option<u32>,
    },
    StopManaging,
    ReleaseTarget(HostTarget),
    Session {
        event: SessionEvent,
        session_id: u32,
        owner_matches: bool,
    },
    Console {
        event: ConsoleEvent,
        session_id: u32,
        user: SessionUser,
    },
    ConfigChanged {
        owner_session: Option<u32>,
    },
    ChildExited {
        pid: Option<u32>,
        /// Windows reports a `u32`; a crash is an NTSTATUS above `i32::MAX`.
        /// `None` when it could not be read.
        exit_code: Option<u32>,
        now: Instant,
    },
    PortBusy {
        reason: &'static str,
        detail: String,
        now: Instant,
    },
    /// CamillaDSP could not be started for a reason other than its port.
    LaunchFailed {
        detail: String,
        now: Instant,
    },
    TakeoverWorkFinished {
        pending: PendingTakeover,
        started_child: bool,
    },
    TakeoverFinished {
        session: Option<u32>,
    },
    RepairFinished {
        /// What the repair looked after; the target may have changed since.
        target: Option<ManagedEqApo>,
        result: Result<RepairWork, IpcError>,
    },
    WatcherFailed {
        detail: String,
    },
    RestartTick {
        owner_session: Option<u32>,
    },
    RepairRetry {
        managing_session: Option<u32>,
    },
}

#[derive(Debug, Clone)]
pub enum Effect {
    SaveState(HostManaged),
    /// Saves a state that manages less. When the save fails, `previous` comes
    /// back and nothing after it runs: a target still in the state file would
    /// return at the next start of the service.
    SaveRelease {
        managed: HostManaged,
        previous: Box<State>,
    },
    ReplaceWatcher(Option<ManagedEqApo>),
    RepairEqapo {
        session: u32,
        target: ManagedEqApo,
    },
    StopChild,
    SetCamillaState(ManagedProcessState),
    ClearCamillaStatus,
    FinishCurrentTakeover,
    StopStartedChild,
    LaunchChild {
        session: u32,
        target: ManagedCamilla,
    },
    Log(HostLogLine),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTakeover {
    pub session: u32,
    pub target: ManagedCamilla,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairRecord {
    pub path: String,
    pub design_id: String,
    pub timestamp: String,
    pub helper_pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairWork {
    pub include_state: IncludeState,
    pub repaired: Option<RepairRecord>,
}

#[derive(Debug, Clone)]
pub struct State {
    pub managed: HostManaged,
    running_child_session: Option<u32>,
    pub restart_due: Option<Instant>,
    restart: Supervisor,
    pub eqapo_include: IncludeState,
    pub last_repair: Option<String>,
    repair_error: Option<String>,
    /// Set while no watcher reports changes of `config.txt`.
    watcher_error: Option<String>,
    pub pending_takeover: Option<PendingTakeover>,
    pub other_user: bool,
    /// One repair runs at a time: saving `config.txt` raises several events.
    repair_running: bool,
    /// The session of a check that came up while a repair ran.
    repair_again: Option<u32>,
    repair_attempts: u8,
    repair_retry_after: Option<Duration>,
    repair_retry_pending: bool,
}

impl State {
    pub fn new(managed: HostManaged, running_child_session: Option<u32>) -> Self {
        Self {
            managed,
            running_child_session,
            restart_due: None,
            restart: Supervisor::new(),
            eqapo_include: IncludeState::Absent,
            last_repair: None,
            repair_error: None,
            watcher_error: None,
            pending_takeover: None,
            other_user: false,
            repair_running: false,
            repair_again: None,
            repair_attempts: 0,
            repair_retry_after: None,
            repair_retry_pending: false,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn running_child_session(&self) -> Option<u32> {
        self.running_child_session
    }

    pub fn sync_repair_retry_deadline(&mut self, deadline: &mut Option<Instant>, now: Instant) {
        if !self.repair_retry_pending {
            *deadline = None;
        } else if deadline.is_none()
            && let Some(delay) = self.repair_retry_after.take()
        {
            *deadline = Some(now + delay);
        }
    }

    /// Exits inside the five-minute window that decides when to give up.
    pub fn restarts_in_window(&self, now: Instant) -> u32 {
        u32::try_from(self.restart.count(now)).unwrap_or(u32::MAX)
    }

    /// Why the Equalizer APO lines are not looked after now.
    pub fn eqapo_error(&self) -> Option<&str> {
        self.repair_error
            .as_deref()
            .or(self.watcher_error.as_deref())
    }

    fn clear_repair_retry(&mut self) {
        self.repair_retry_after = None;
        self.repair_retry_pending = false;
    }
}

pub trait Platform {
    fn save_state(&mut self, managed: &HostManaged) -> Result<(), IpcError>;
    fn replace_watcher(&mut self, target: Option<&ManagedEqApo>) -> Result<(), IpcError>;
    fn repair_eqapo(&mut self, session: u32, target: &ManagedEqApo) -> Result<(), IpcError>;
    fn stop_child(&mut self) -> Result<(), IpcError>;
    fn set_camilla_state(&mut self, state: ManagedProcessState);
    fn clear_camilla_status(&mut self);
    fn launch_child(&mut self, session: u32, target: &ManagedCamilla) -> Result<(), IpcError>;
    fn log(&mut self, line: &HostLogLine);
}

pub fn managed_after_update(
    state: &State,
    update: &HostManaged,
    requester_session: u32,
    requester_sid: &str,
) -> HostManaged {
    let owner_changed = state.managed.owner_user_sid.as_deref() != Some(requester_sid);
    let mut managed = if owner_changed {
        HostManaged::default()
    } else {
        state.managed.clone()
    };
    if update.camilla.is_some() {
        managed.camilla.clone_from(&update.camilla);
    }
    if update.eqapo.is_some() {
        managed.eqapo.clone_from(&update.eqapo);
    }
    managed.owner_session_id = Some(requester_session);
    managed.owner_user_sid = Some(requester_sid.to_owned());
    managed
}

fn schedule_takeover(
    state: &mut State,
    effects: &mut Vec<Effect>,
    session: u32,
    target: ManagedCamilla,
) {
    let pending = PendingTakeover {
        session,
        target: target.clone(),
    };
    // This launch is the restart a backoff was waiting for: a deadline left
    // standing would launch a second time and end the child it just started.
    state.restart_due = None;
    if state.pending_takeover.as_ref() != Some(&pending) {
        state.pending_takeover = Some(pending);
        effects.push(Effect::LaunchChild { session, target });
    }
}

fn schedule_repair(state: &mut State, effects: &mut Vec<Effect>, session: u32) {
    let Some(target) = state.managed.eqapo.clone() else {
        return;
    };
    if state.repair_running {
        state.repair_again = Some(session);
    } else {
        state.repair_running = true;
        effects.push(Effect::RepairEqapo { session, target });
    }
}

fn finish_repair(
    state: &mut State,
    effects: &mut Vec<Effect>,
    result: Result<RepairWork, IpcError>,
) {
    match result {
        Ok(work) => {
            state.eqapo_include = work.include_state;
            state.repair_error = None;
            state.repair_attempts = 0;
            state.clear_repair_retry();
            if state.watcher_error.is_some() {
                // The folder is readable again, so it can be watched again too.
                effects.push(Effect::ReplaceWatcher(state.managed.eqapo.clone()));
            }
            if let Some(repaired) = work.repaired {
                state.last_repair = Some(repaired.timestamp.clone());
                effects.push(Effect::Log(repair_succeeded_line(repaired)));
            }
        }
        Err(error) => {
            state.repair_attempts = state.repair_attempts.saturating_add(1);
            state.eqapo_include = IncludeState::Damaged;
            state.repair_error = Some(error.detail.clone());
            state.repair_retry_after = if state.repair_attempts < MAX_REPAIR_ATTEMPTS {
                Some(REPAIR_DELAYS[usize::from(state.repair_attempts - 1)])
            } else {
                None
            };
            state.repair_retry_pending = state.repair_retry_after.is_some();
            effects.push(Effect::Log(repair_failed_line(
                &error,
                state.repair_attempts,
            )));
        }
    }
}

fn schedule_restart(state: &mut State, effects: &mut Vec<Effect>, now: Instant) {
    match state.restart.on_exit(now) {
        RestartDecision::RestartAfter(delay) => {
            state.restart_due = Some(now + delay);
            let until = secs_service::utc_rfc3339(
                SystemTime::now()
                    .checked_add(delay)
                    .unwrap_or_else(SystemTime::now),
            );
            effects.push(Effect::SetCamillaState(ManagedProcessState::BackingOff {
                until,
            }));
            effects.push(Effect::Log(log_line(
                HostLogEvent::Restart,
                [("after_ms".into(), delay.as_millis().to_string())],
            )));
        }
        RestartDecision::GiveUp => {
            state.restart_due = None;
            effects.push(Effect::SetCamillaState(ManagedProcessState::GivenUp {
                reason: GIVE_UP_REASON.into(),
            }));
            effects.push(Effect::Log(log_line(
                HostLogEvent::GivenUp,
                [("reason".into(), GIVE_UP_REASON.into())],
            )));
        }
    }
}

/// Stops looking after `targets`. Nothing happens unless the state file is
/// written first, see [`Effect::SaveRelease`].
fn release(state: &mut State, effects: &mut Vec<Effect>, targets: &[HostTarget]) {
    let previous = Box::new(state.clone());
    let mut after_save = Vec::new();
    for target in targets {
        match target {
            HostTarget::Camilla => {
                state.managed.camilla = None;
                state.restart_due = None;
                state.restart.on_stable();
                state.pending_takeover = None;
                after_save.extend([Effect::ClearCamillaStatus, Effect::StopChild]);
            }
            HostTarget::Eqapo => {
                state.managed.eqapo = None;
                state.eqapo_include = IncludeState::Absent;
                state.repair_error = None;
                state.watcher_error = None;
                state.repair_attempts = 0;
                state.clear_repair_retry();
                after_save.push(Effect::ReplaceWatcher(None));
            }
        }
    }
    if state.managed.camilla.is_none() && state.managed.eqapo.is_none() {
        state.managed = HostManaged::default();
    }
    effects.push(Effect::SaveRelease {
        managed: state.managed.clone(),
        previous,
    });
    effects.append(&mut after_save);
}

/// The user who started management is back at this computer.
fn resume_for_owner(state: &mut State, effects: &mut Vec<Effect>, session_id: u32) {
    state.other_user = false;
    state.restart.on_stable();
    if state.managed.owner_session_id != Some(session_id) {
        state.managed.owner_session_id = Some(session_id);
        effects.push(Effect::SaveState(state.managed.clone()));
    }
    if let Some(target) = state.managed.camilla.clone()
        && state.running_child_session.is_none()
    {
        schedule_takeover(state, effects, session_id, target);
    }
    if state.managed.eqapo.is_some() {
        // Always renewed: a watched folder that was deleted and made again
        // ends its watcher without an error (audit #266 TD-377).
        effects.push(Effect::ReplaceWatcher(state.managed.eqapo.clone()));
    }
    schedule_repair(state, effects, session_id);
}

/// Another user took the session over: the managed CamillaDSP waits, logged once
/// per takeover.
fn yield_to_other_user(state: &mut State, effects: &mut Vec<Effect>, session_id: u32) {
    // Nothing waits. Without management there is no owner either, so the only
    // user of the computer would look like another one at every logon.
    if state.managed.camilla.is_none() {
        return;
    }
    if !state.other_user {
        state.other_user = true;
        effects.push(Effect::Log(log_line(
            HostLogEvent::OtherUser,
            [("session".into(), session_id.to_string())],
        )));
    }
    if state.running_child_session.take().is_some() || state.pending_takeover.is_some() {
        effects.push(Effect::StopChild);
    }
    state.pending_takeover = None;
    state.restart_due = None;
    effects.push(Effect::SetCamillaState(ManagedProcessState::OtherUser));
}

pub fn decide(state: &State, input: Input) -> (State, Vec<Effect>) {
    let mut next = state.clone();
    let mut effects = Vec::new();
    match input {
        Input::SetManaged {
            update,
            requester_session,
            requester_sid,
            managing_session,
        } => {
            let previous_camilla = next.managed.camilla.clone();
            let previous_eqapo = next.managed.eqapo.clone();
            next.managed = managed_after_update(state, &update, requester_session, &requester_sid);
            // Only the console's user may ask, and that user is the owner now.
            next.other_user = false;
            next.repair_error = None;
            next.repair_attempts = 0;
            next.clear_repair_retry();
            effects.push(Effect::SaveState(next.managed.clone()));
            effects.push(Effect::ReplaceWatcher(next.managed.eqapo.clone()));
            if previous_camilla.is_some() && next.managed.camilla.is_none() {
                next.restart.on_stable();
            }
            if previous_eqapo.is_some() && next.managed.eqapo.is_none() {
                next.eqapo_include = IncludeState::Absent;
            }
            if managing_session == Some(requester_session) {
                schedule_repair(&mut next, &mut effects, requester_session);
            }
            let replaced = previous_camilla != next.managed.camilla;
            if replaced && (next.running_child_session.is_some() || next.pending_takeover.is_some())
            {
                effects.push(Effect::StopChild);
                next.pending_takeover = None;
            }
            // The old process has ended, or its failure is being tried again:
            // until the takeover reports, neither describes this design.
            if replaced
                || (managing_session == Some(requester_session)
                    && next.managed.camilla.is_some()
                    && next.running_child_session.is_none()
                    && next.pending_takeover.is_none())
            {
                effects.push(Effect::ClearCamillaStatus);
            }
            if managing_session == Some(requester_session)
                && let Some(target) = next.managed.camilla.clone()
                && (next.running_child_session.is_none() || replaced)
            {
                // The user looked at the cause and asked again: earlier exits
                // must not make the first new one give up at once.
                next.restart.on_stable();
                schedule_takeover(&mut next, &mut effects, requester_session, target);
            } else if managing_session != Some(requester_session) {
                next.pending_takeover = None;
            }
        }
        Input::ReleaseTarget(target) => {
            let managed = match target {
                HostTarget::Camilla => next.managed.camilla.is_some(),
                HostTarget::Eqapo => next.managed.eqapo.is_some(),
            };
            if managed {
                release(&mut next, &mut effects, &[target]);
            }
        }
        Input::StopManaging => {
            release(
                &mut next,
                &mut effects,
                &[HostTarget::Eqapo, HostTarget::Camilla],
            );
            next.other_user = false;
        }
        Input::Session {
            event,
            session_id,
            owner_matches,
        } => {
            effects.push(Effect::Log(log_line(
                match event {
                    SessionEvent::Logon => HostLogEvent::SessionLogon,
                    SessionEvent::Logoff => HostLogEvent::SessionLogoff,
                },
                [("session".into(), session_id.to_string())],
            )));
            match event {
                SessionEvent::Logon if owner_matches => {
                    resume_for_owner(&mut next, &mut effects, session_id);
                }
                SessionEvent::Logon => yield_to_other_user(&mut next, &mut effects, session_id),
                SessionEvent::Logoff if owner_matches => {
                    next.other_user = false;
                    if next.running_child_session.is_some()
                        || next.restart_due.is_some()
                        || next.pending_takeover.is_some()
                    {
                        effects.push(Effect::StopChild);
                    }
                    next.pending_takeover = None;
                    next.restart_due = None;
                    effects.push(Effect::SetCamillaState(ManagedProcessState::NoSession));
                }
                SessionEvent::Logoff => {
                    let child_ended = next.running_child_session == Some(session_id)
                        || next.pending_takeover.as_ref().map(|work| work.session)
                            == Some(session_id);
                    if child_ended {
                        effects.push(Effect::StopChild);
                        next.pending_takeover = None;
                        next.restart_due = None;
                    }
                    if child_ended {
                        effects.push(Effect::SetCamillaState(ManagedProcessState::NoSession));
                    }
                }
            }
        }
        Input::Console {
            event,
            session_id,
            user,
        } => {
            effects.push(Effect::Log(log_line(
                match event {
                    ConsoleEvent::Connect => HostLogEvent::ConsoleConnect,
                    ConsoleEvent::Disconnect => HostLogEvent::ConsoleDisconnect,
                },
                [("session".into(), session_id.to_string())],
            )));
            match (event, user) {
                (ConsoleEvent::Connect, SessionUser::Owner) => {
                    resume_for_owner(&mut next, &mut effects, session_id);
                }
                (ConsoleEvent::Connect, SessionUser::Other) => {
                    yield_to_other_user(&mut next, &mut effects, session_id);
                }
                // The logon screen took the console, or the owner left it.
                (ConsoleEvent::Connect, SessionUser::Nobody)
                | (ConsoleEvent::Disconnect, SessionUser::Owner) => {
                    next.other_user = false;
                    if next.running_child_session.take().is_some()
                        || next.restart_due.is_some()
                        || next.pending_takeover.is_some()
                    {
                        effects.push(Effect::StopChild);
                    }
                    next.pending_takeover = None;
                    next.restart_due = None;
                    effects.push(Effect::SetCamillaState(ManagedProcessState::NoSession));
                }
                (ConsoleEvent::Disconnect, SessionUser::Other | SessionUser::Nobody) => {
                    next.other_user = false;
                    if next.running_child_session == Some(session_id)
                        || next.pending_takeover.as_ref().map(|work| work.session)
                            == Some(session_id)
                    {
                        next.running_child_session = None;
                        next.pending_takeover = None;
                        next.restart_due = None;
                        effects.push(Effect::StopChild);
                    }
                    effects.push(Effect::SetCamillaState(ManagedProcessState::NoSession));
                }
            }
        }
        Input::ChildExited {
            pid,
            exit_code,
            now,
        } => {
            let had_session = next.running_child_session.take().is_some();
            next.pending_takeover = None;
            effects.push(Effect::Log(log_line(
                HostLogEvent::Exit,
                [
                    (
                        "pid".into(),
                        pid.map_or_else(String::new, |pid| pid.to_string()),
                    ),
                    (
                        "code".into(),
                        exit_code.map_or_else(|| "unknown".into(), |code| code.to_string()),
                    ),
                ],
            )));
            if had_session {
                schedule_restart(&mut next, &mut effects, now);
            }
        }
        Input::PortBusy {
            reason,
            detail,
            now,
        } => {
            if let Some(camilla) = &next.managed.camilla {
                effects.push(Effect::Log(log_line(
                    HostLogEvent::PortBusy,
                    [
                        ("port".into(), camilla.port.to_string()),
                        ("reason".into(), reason.into()),
                        ("detail".into(), detail),
                    ],
                )));
                schedule_restart(&mut next, &mut effects, now);
            }
        }
        Input::LaunchFailed { detail, now } => {
            next.pending_takeover = None;
            effects.push(Effect::Log(log_line(
                HostLogEvent::LaunchFailed,
                [("detail".into(), detail)],
            )));
            if next.managed.camilla.is_some() {
                schedule_restart(&mut next, &mut effects, now);
            }
        }
        Input::TakeoverWorkFinished {
            pending,
            started_child,
        } => {
            if next.pending_takeover.as_ref() == Some(&pending) {
                next.pending_takeover = None;
                effects.push(Effect::FinishCurrentTakeover);
            } else if started_child {
                effects.push(Effect::StopStartedChild);
            }
        }
        Input::TakeoverFinished { session } => {
            next.running_child_session = session;
            effects.push(Effect::SetCamillaState(if session.is_some() {
                ManagedProcessState::Running
            } else {
                ManagedProcessState::NoSession
            }));
        }
        Input::ConfigChanged { owner_session } => {
            next.repair_attempts = 0;
            next.clear_repair_retry();
            if let Some(session) = owner_session {
                schedule_repair(&mut next, &mut effects, session);
            }
        }
        Input::RepairFinished { target, result } => {
            next.repair_running = false;
            // A target replaced or released meanwhile: only its turn is over.
            if target == next.managed.eqapo {
                finish_repair(&mut next, &mut effects, result);
            }
            if let Some(session) = next.repair_again.take() {
                next.clear_repair_retry();
                schedule_repair(&mut next, &mut effects, session);
            }
        }
        Input::WatcherFailed { detail } => {
            next.eqapo_include = IncludeState::Damaged;
            next.watcher_error = Some(detail.clone());
            effects.push(Effect::Log(log_line(
                HostLogEvent::WatcherFailed,
                [("detail".into(), detail)],
            )));
        }
        Input::RestartTick { owner_session } => {
            next.restart_due = None;
            if next.running_child_session.is_none()
                && let (Some(session), Some(target)) = (owner_session, next.managed.camilla.clone())
            {
                schedule_takeover(&mut next, &mut effects, session, target);
            }
        }
        Input::RepairRetry { managing_session } => {
            next.clear_repair_retry();
            if let Some(session) = managing_session {
                schedule_repair(&mut next, &mut effects, session);
            }
        }
    }
    (next, effects)
}

fn failure_line(event: HostLogEvent, error: &IpcError) -> HostLogLine {
    log_line(event, [("detail".into(), error.detail.clone())])
}

fn repair_succeeded_line(repaired: RepairRecord) -> HostLogLine {
    log_line(
        HostLogEvent::Repair,
        [
            ("path".into(), repaired.path),
            ("design_id".into(), repaired.design_id),
            ("timestamp".into(), repaired.timestamp),
            ("helper_pid".into(), repaired.helper_pid.to_string()),
        ],
    )
}

fn repair_failed_line(error: &IpcError, attempt: u8) -> HostLogLine {
    log_line(
        HostLogEvent::RepairFailed,
        [
            ("attempt".into(), attempt.to_string()),
            ("detail".into(), error.detail.clone()),
        ],
    )
}

/// Runs every effect in order. A failed one is logged and the ones after it
/// still run, so a full disk or a locked file never leaves a target half
/// managed. Returns the first failure for the client whose request caused it;
/// the service itself goes on (audit #266 TD-294). Once a release is saved it
/// has taken place: what fails after it is only logged.
pub fn drive(
    state: &mut State,
    effects: Vec<Effect>,
    platform: &mut impl Platform,
) -> Result<(), IpcError> {
    let mut effects = VecDeque::from(effects);
    let mut first_failure = None;
    let mut released = false;
    while let Some(effect) = effects.pop_front() {
        let mut follow_up = |state: &mut State, input: Input| {
            let (next, follow_up) = decide(state, input);
            *state = next;
            for effect in follow_up.into_iter().rev() {
                effects.push_front(effect);
            }
        };
        let result = match effect {
            Effect::SaveState(managed) => platform.save_state(&managed).inspect_err(|error| {
                platform.log(&failure_line(HostLogEvent::StateSaveFailed, error))
            }),
            Effect::SaveRelease { managed, previous } => {
                if let Err(error) = platform.save_state(&managed) {
                    *state = *previous;
                    platform.log(&failure_line(HostLogEvent::StateSaveFailed, &error));
                    return Err(error);
                }
                released = true;
                Ok(())
            }
            Effect::ReplaceWatcher(target) => {
                match platform.replace_watcher(target.as_ref()) {
                    Ok(()) => state.watcher_error = None,
                    Err(error) => {
                        let detail = error.detail;
                        follow_up(state, Input::WatcherFailed { detail });
                    }
                }
                Ok(())
            }
            Effect::RepairEqapo { session, target } => {
                if let Err(error) = platform.repair_eqapo(session, &target) {
                    let target = Some(target);
                    let result = Err(error);
                    follow_up(state, Input::RepairFinished { target, result });
                }
                Ok(())
            }
            Effect::SetCamillaState(state) => {
                platform.set_camilla_state(state);
                Ok(())
            }
            Effect::StopChild => {
                // The real adapter takes ownership of the child before stop can
                // fail, so the transition must forget it on both outcomes.
                state.running_child_session = None;
                platform.stop_child().inspect_err(|error| {
                    platform.log(&failure_line(HostLogEvent::StopFailed, error))
                })
            }
            Effect::ClearCamillaStatus => {
                platform.clear_camilla_status();
                Ok(())
            }
            Effect::FinishCurrentTakeover | Effect::StopStartedChild => Err(IpcError::new(
                ErrorCode::ApplyFailed,
                "takeover work effects require the completed work result",
            )),
            Effect::LaunchChild { session, target } => platform
                .launch_child(session, &target)
                .inspect_err(|error| {
                    let detail = error.detail.clone();
                    let now = Instant::now();
                    follow_up(state, Input::LaunchFailed { detail, now });
                }),
            Effect::Log(line) => {
                platform.log(&line);
                Ok(())
            }
        };
        if let Err(error) = result {
            first_failure.get_or_insert(error);
        }
    }
    match first_failure {
        Some(error) if !released => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use secs_types::ipc::{ErrorCode, HostResponse, ManagedCamilla, ManagedEqApo};

    use super::*;

    #[derive(Default)]
    struct FakePlatform {
        saved_states: Vec<HostManaged>,
        launches: Vec<(u32, String)>,
        watchers: Vec<Option<ManagedEqApo>>,
        repair_calls: usize,
        repair_sessions: Vec<u32>,
        stops: usize,
        fail_save: bool,
        fail_stop: bool,
        fail_launch: bool,
        fail_watcher: bool,
        logs: Vec<HostLogLine>,
        camilla_states: Vec<ManagedProcessState>,
        camilla_status_clears: usize,
    }

    impl Platform for FakePlatform {
        fn save_state(&mut self, managed: &HostManaged) -> Result<(), IpcError> {
            if self.fail_save {
                return Err(IpcError::new(ErrorCode::ApplyFailed, "save failed"));
            }
            self.saved_states.push(managed.clone());
            Ok(())
        }

        fn replace_watcher(&mut self, target: Option<&ManagedEqApo>) -> Result<(), IpcError> {
            self.watchers.push(target.cloned());
            if self.fail_watcher {
                Err(IpcError::new(ErrorCode::ApplyFailed, "watcher failed"))
            } else {
                Ok(())
            }
        }

        fn repair_eqapo(&mut self, session: u32, _target: &ManagedEqApo) -> Result<(), IpcError> {
            self.repair_calls += 1;
            self.repair_sessions.push(session);
            Ok(())
        }

        fn stop_child(&mut self) -> Result<(), IpcError> {
            self.stops += 1;
            if self.fail_stop {
                Err(IpcError::new(ErrorCode::ApplyFailed, "stop failed"))
            } else {
                Ok(())
            }
        }

        fn set_camilla_state(&mut self, state: ManagedProcessState) {
            self.camilla_states.push(state);
        }

        fn clear_camilla_status(&mut self) {
            self.camilla_status_clears += 1;
        }

        fn launch_child(&mut self, session: u32, target: &ManagedCamilla) -> Result<(), IpcError> {
            if self.fail_launch {
                return Err(IpcError::new(ErrorCode::ApplyFailed, "launch failed"));
            }
            self.launches.push((session, target.exe_path.clone()));
            Ok(())
        }

        fn log(&mut self, line: &HostLogLine) {
            self.logs.push(line.clone());
        }
    }

    fn camilla(exe: &str) -> ManagedCamilla {
        ManagedCamilla {
            exe_path: exe.into(),
            config_path: "room.yml".into(),
            port: 1234,
            design_id: "camilla-design".into(),
        }
    }

    fn eqapo() -> ManagedEqApo {
        ManagedEqApo {
            config_path: "apo".into(),
            design_id: "apo-design".into(),
        }
    }

    fn managed_camilla() -> HostManaged {
        HostManaged {
            camilla: Some(camilla("camilladsp.exe")),
            owner_session_id: Some(7),
            owner_user_sid: Some("sid-a".into()),
            ..HostManaged::default()
        }
    }

    fn exited(now: Instant) -> Input {
        Input::ChildExited {
            pid: Some(42),
            exit_code: Some(1),
            now,
        }
    }

    /// The fields of the one `event` line among `effects`.
    fn logged<'a>(effects: &'a [Effect], event: &str) -> &'a BTreeMap<String, String> {
        let lines = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Log(line) if line.event == event => Some(&line.fields),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(lines.len(), 1, "{event} lines in {effects:?}");
        lines[0]
    }

    fn launches(effects: &[Effect]) -> bool {
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::LaunchChild { .. }))
    }

    #[test]
    fn one_child_exit_schedules_the_first_backoff_and_counts_it() {
        let now = Instant::now();
        let state = State::new(managed_camilla(), Some(7));

        let (next, effects) = decide(
            &state,
            Input::ChildExited {
                pid: Some(42),
                exit_code: Some(7),
                now,
            },
        );

        assert_eq!(next.restart_due, Some(now + Duration::from_secs(1)));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::SetCamillaState(ManagedProcessState::BackingOff { .. })
        )));
        assert_eq!(next.restarts_in_window(now), 1);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Log(line)
                if line.event == "exit"
                    && line.fields.get("pid").map(String::as_str) == Some("42")
                    && line.fields.get("code").map(String::as_str) == Some("7")
        )));
    }

    #[test]
    fn exit_line_keeps_a_crash_code_as_windows_reports_it_td390() {
        for (exit_code, expected) in [
            (Some(0xC000_0005), "3221225477"),
            (Some(1), "1"),
            (None, "unknown"),
        ] {
            let (_, effects) = decide(
                &State::new(managed_camilla(), Some(7)),
                Input::ChildExited {
                    pid: Some(42),
                    exit_code,
                    now: Instant::now(),
                },
            );
            assert_eq!(logged(&effects, "exit")["code"], expected, "{exit_code:?}");
        }
    }

    #[test]
    fn five_exits_within_five_minutes_give_up() {
        let now = Instant::now();
        let mut state = State::new(managed_camilla(), Some(7));
        let mut effects = Vec::new();
        for second in 0_u32..5 {
            state.running_child_session = Some(7);
            (state, effects) = decide(
                &state,
                Input::ChildExited {
                    pid: Some(40 + second),
                    exit_code: Some(1),
                    now: now + Duration::from_secs(u64::from(second)),
                },
            );
        }

        assert_eq!(state.restart_due, None);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::SetCamillaState(ManagedProcessState::GivenUp { reason })
                if reason == "five exits within five minutes"
        )));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Log(line) if line.event == "given_up"
        )));
    }

    #[test]
    fn starting_after_giving_up_begins_a_new_backoff_td379() {
        let now = Instant::now();
        let mut state = State::new(managed_camilla(), None);
        for second in 0_u32..5 {
            state.running_child_session = Some(7);
            (state, _) = decide(&state, exited(now + Duration::from_secs(u64::from(second))));
        }
        assert_eq!(state.restart_due, None, "five exits must give up");

        (state, _) = decide(
            &state,
            Input::SetManaged {
                update: managed_camilla(),
                requester_session: 7,
                requester_sid: "sid-a".into(),
                managing_session: Some(7),
            },
        );
        state.running_child_session = Some(7);
        let later = now + Duration::from_secs(10);
        (state, _) = decide(&state, exited(later));

        assert_eq!(state.restart_due, Some(later + Duration::from_secs(1)));
    }

    #[test]
    fn restart_count_covers_the_last_five_minutes_only_td379() {
        let now = Instant::now();
        let mut state = State::new(managed_camilla(), Some(7));
        (state, _) = decide(&state, exited(now));
        assert_eq!(state.restarts_in_window(now), 1);

        let later = now + Duration::from_secs(6 * 60);
        assert_eq!(state.restarts_in_window(later), 0);
        state.running_child_session = Some(7);
        (state, _) = decide(&state, exited(later));
        assert_eq!(state.restarts_in_window(later), 1);

        let (stopped, _) = decide(&state, Input::StopManaging);
        assert_eq!(stopped.restarts_in_window(later), 0);
        let (other_owner, _) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged::default(),
                requester_session: 8,
                requester_sid: "sid-b".into(),
                managing_session: Some(8),
            },
        );
        assert_eq!(other_owner.restarts_in_window(later), 0);
    }

    #[test]
    fn exit_without_a_session_schedules_nothing() {
        let state = State::new(managed_camilla(), None);

        let (next, effects) = decide(
            &state,
            Input::ChildExited {
                pid: Some(42),
                exit_code: Some(0),
                now: Instant::now(),
            },
        );

        assert_eq!(next.restart_due, None);
        assert_eq!(next.restarts_in_window(Instant::now()), 0);
        assert!(!effects.iter().any(|effect| matches!(
            effect,
            Effect::SetCamillaState(ManagedProcessState::BackingOff { .. })
        )));
    }

    #[test]
    fn restart_tick_after_restart_due_launches() {
        let mut state = State::new(managed_camilla(), None);
        state.restart_due = Some(Instant::now());

        let (next, effects) = decide(
            &state,
            Input::RestartTick {
                owner_session: Some(7),
            },
        );

        assert_eq!(next.restart_due, None);
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::LaunchChild { session: 7, .. }))
        );
    }

    #[test]
    fn a_launch_during_backoff_cancels_the_scheduled_restart_td293() {
        let now = Instant::now();
        let mut state = State::new(managed_camilla(), None);
        state.restart_due = Some(now + Duration::from_secs(8));
        let set_managed = Input::SetManaged {
            update: managed_camilla(),
            requester_session: 7,
            requester_sid: "sid-a".into(),
            managing_session: Some(7),
        };
        let logon = Input::Session {
            event: SessionEvent::Logon,
            session_id: 7,
            owner_matches: true,
        };
        let connect = Input::Console {
            event: ConsoleEvent::Connect,
            session_id: 7,
            user: SessionUser::Owner,
        };

        for input in [set_managed, logon, connect] {
            let (next, effects) = decide(&state, input.clone());

            assert!(launches(&effects), "{input:?} did not launch");
            assert_eq!(next.restart_due, None, "{input:?} kept the old restart");
        }
    }

    #[test]
    fn restart_tick_leaves_a_running_child_alone_td293() {
        let mut state = State::new(managed_camilla(), Some(7));
        state.restart_due = Some(Instant::now());

        let (next, effects) = decide(
            &state,
            Input::RestartTick {
                owner_session: Some(7),
            },
        );

        assert_eq!(next.restart_due, None);
        assert_eq!(next.pending_takeover, None);
        assert!(!launches(&effects));
    }

    #[test]
    fn fake_platform_records_no_session_after_owner_logoff() {
        let mut state = State::new(managed_camilla(), Some(7));
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::Session {
                event: SessionEvent::Logoff,
                session_id: 7,
                owner_matches: true,
            },
        );
        state = next;

        drive(&mut state, effects, &mut platform).unwrap();

        assert!(
            platform
                .camilla_states
                .contains(&ManagedProcessState::NoSession)
        );
    }

    #[test]
    fn owner_logoff_and_stop_managing_clear_restart_due_and_stop() {
        let mut state = State::new(managed_camilla(), None);
        state.restart_due = Some(Instant::now());
        let (logged_off, logoff_effects) = decide(
            &state,
            Input::Session {
                event: SessionEvent::Logoff,
                session_id: 7,
                owner_matches: true,
            },
        );
        assert_eq!(logged_off.restart_due, None);
        assert!(
            logoff_effects
                .iter()
                .any(|effect| matches!(effect, Effect::StopChild))
        );

        state.restart_due = Some(Instant::now());
        let (stopped, stop_effects) = decide(&state, Input::StopManaging);
        assert_eq!(stopped.restart_due, None);
        assert!(
            stop_effects
                .iter()
                .any(|effect| matches!(effect, Effect::StopChild))
        );
    }

    #[test]
    fn port_busy_backs_off_and_gives_up_on_the_fifth() {
        let now = Instant::now();
        let mut state = State::new(managed_camilla(), None);
        let mut effects = Vec::new();
        for second in 0_u32..5 {
            (state, effects) = decide(
                &state,
                Input::PortBusy {
                    reason: "not_camilla",
                    detail: "port 1234 is busy".into(),
                    now: now + Duration::from_secs(u64::from(second)),
                },
            );
            if second == 0 {
                assert_eq!(state.restart_due, Some(now + Duration::from_secs(1)));
                let line = logged(&effects, "port_busy");
                assert_eq!(line["port"], "1234");
                assert_eq!(line["reason"], "not_camilla");
            }
        }

        assert_eq!(state.restart_due, None);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::SetCamillaState(ManagedProcessState::GivenUp { reason })
                if reason == "five exits within five minutes"
        )));
    }

    #[test]
    fn a_failed_launch_backs_off_without_blaming_the_port_td382() {
        let now = Instant::now();
        let mut state = State::new(managed_camilla(), None);
        state.pending_takeover = Some(PendingTakeover {
            session: 7,
            target: camilla("camilladsp.exe"),
        });

        let (next, effects) = decide(
            &state,
            Input::LaunchFailed {
                detail: "camilladsp.exe is missing".into(),
                now,
            },
        );

        assert_eq!(
            logged(&effects, "launch_failed")["detail"],
            "camilladsp.exe is missing"
        );
        assert!(!effects.iter().any(|effect| matches!(
            effect,
            Effect::Log(line) if line.event == "port_busy"
        )));
        assert_eq!(next.restart_due, Some(now + Duration::from_secs(1)));
        assert_eq!(next.pending_takeover, None);
    }

    #[test]
    fn changing_owner_discards_the_previous_users_targets() {
        let mut state = State::new(HostManaged::default(), None);
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged {
                    camilla: Some(camilla("A-camilladsp.exe")),
                    ..HostManaged::default()
                },
                requester_session: 7,
                requester_sid: "sid-a".into(),
                managing_session: Some(7),
            },
        );
        state = next;
        drive(&mut state, effects, &mut platform).unwrap();
        state.running_child_session = None;
        platform.launches.clear();

        let (next, effects) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged {
                    eqapo: Some(eqapo()),
                    ..HostManaged::default()
                },
                requester_session: 8,
                requester_sid: "sid-b".into(),
                managing_session: Some(8),
            },
        );
        state = next;
        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(state.managed.camilla, None);
        assert_eq!(state.managed.eqapo, Some(eqapo()));
        assert!(platform.launches.is_empty());
    }

    #[test]
    fn same_owner_keeps_targets_omitted_from_an_update() {
        let target = camilla("A-camilladsp.exe");
        let state = State::new(
            HostManaged {
                camilla: Some(target.clone()),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            Some(7),
        );

        let (next, _effects) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged {
                    eqapo: Some(eqapo()),
                    ..HostManaged::default()
                },
                requester_session: 9,
                requester_sid: "sid-a".into(),
                managing_session: Some(9),
            },
        );

        assert_eq!(next.managed.camilla, Some(target));
        assert_eq!(next.managed.eqapo, Some(eqapo()));
    }

    #[test]
    fn set_managed_clears_stale_status_before_takeover() {
        // A running design replaced, one that gave up replaced, and one that
        // gave up asked for again; then a running one asked for again.
        for (session, exe, clears) in [
            (Some(7), "new.exe", 1),
            (None, "new.exe", 1),
            (None, "camilladsp.exe", 1),
            (Some(7), "camilladsp.exe", 0),
        ] {
            let mut platform = FakePlatform::default();
            let (mut next, effects) = decide(
                &State::new(managed_camilla(), session),
                Input::SetManaged {
                    update: HostManaged {
                        camilla: Some(camilla(exe)),
                        ..HostManaged::default()
                    },
                    requester_session: 7,
                    requester_sid: "sid-a".into(),
                    managing_session: Some(7),
                },
            );
            drive(&mut next, effects.clone(), &mut platform).unwrap();
            assert_eq!(platform.camilla_status_clears, clears, "{session:?} {exe}");
            assert_eq!(platform.launches.len(), clears);
            assert_eq!(
                effects.windows(2).any(|pair| matches!(
                    pair,
                    [Effect::ClearCamillaStatus, Effect::LaunchChild { .. }]
                )),
                clears == 1
            );
        }
    }

    #[test]
    fn owner_change_clears_status_for_every_dropped_target() {
        let mut state = State::new(
            HostManaged {
                camilla: Some(camilla("A-camilladsp.exe")),
                eqapo: Some(eqapo()),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
            },
            None,
        );
        state.eqapo_include = IncludeState::Present;
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged::default(),
                requester_session: 8,
                requester_sid: "sid-b".into(),
                managing_session: Some(8),
            },
        );
        state = next;

        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(platform.camilla_status_clears, 1);
        assert_eq!(state.eqapo_include, IncludeState::Absent);
    }

    #[test]
    fn set_managed_does_not_launch_or_repair_without_a_managing_session() {
        let mut state = State::new(
            HostManaged {
                camilla: Some(camilla("camilladsp.exe")),
                eqapo: Some(eqapo()),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
            },
            None,
        );
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged::default(),
                requester_session: 7,
                requester_sid: "sid-a".into(),
                managing_session: None,
            },
        );
        state = next;

        drive(&mut state, effects, &mut platform).unwrap();

        assert!(platform.launches.is_empty());
        assert_eq!(platform.repair_calls, 0);
    }

    #[test]
    fn set_managed_accepts_takeover_and_logoff_while_work_is_pending() {
        let state = State::new(
            HostManaged {
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            None,
        );
        let target = camilla("camilladsp.exe");

        let (pending, effects) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged {
                    camilla: Some(target.clone()),
                    ..HostManaged::default()
                },
                requester_session: 7,
                requester_sid: "sid-a".into(),
                managing_session: Some(7),
            },
        );

        let immediate_response = HostResponse::Ok;
        assert_eq!(immediate_response, HostResponse::Ok);
        assert_eq!(
            pending.pending_takeover,
            Some(PendingTakeover { session: 7, target })
        );
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::LaunchChild { session: 7, .. }))
        );

        let (logged_off, effects) = decide(
            &pending,
            Input::Session {
                event: SessionEvent::Logoff,
                session_id: 7,
                owner_matches: true,
            },
        );
        assert_eq!(logged_off.pending_takeover, None);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Log(line) if line.event == "session_logoff"
        )));
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::StopChild))
        );
    }

    #[test]
    fn stop_managing_calls_platform_stop_without_a_tracked_child() {
        let mut state = State::new(HostManaged::default(), None);
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(&state, Input::StopManaging);
        state = next;

        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(platform.stops, 1);
    }

    #[test]
    fn scheduled_launch_is_not_recorded_as_running_before_completion() {
        let mut state = State::new(
            HostManaged {
                camilla: Some(camilla("camilladsp.exe")),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            None,
        );
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::RestartTick {
                owner_session: Some(7),
            },
        );
        state = next;

        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(state.running_child_session(), None);
        assert_eq!(
            state.pending_takeover.as_ref().map(|work| work.session),
            Some(7)
        );

        let (next, effects) = decide(&state, Input::TakeoverFinished { session: Some(7) });
        state = next;
        drive(&mut state, effects, &mut platform).unwrap();
        assert_eq!(state.running_child_session(), Some(7));
        assert!(
            platform
                .camilla_states
                .contains(&ManagedProcessState::Running)
        );
    }

    #[test]
    fn failed_stop_still_clears_the_tracked_child() {
        let mut state = State::new(HostManaged::default(), Some(7));
        let mut platform = FakePlatform {
            fail_stop: true,
            ..FakePlatform::default()
        };
        let (next, effects) = decide(&state, Input::StopManaging);
        state = next;

        // Management ended when the state was saved, and dropping the child's
        // job ends the process: an error would say that nothing changed.
        drive(&mut state, effects, &mut platform).unwrap();
        assert_eq!(state.running_child_session, None);
        assert!(platform.logs.iter().any(|line| line.event == "stop_failed"));
    }

    fn manage(exe: &str) -> Input {
        Input::SetManaged {
            update: HostManaged {
                camilla: Some(camilla(exe)),
                ..HostManaged::default()
            },
            requester_session: 7,
            requester_sid: "sid-a".into(),
            managing_session: Some(7),
        }
    }

    #[test]
    fn a_failed_save_is_reported_and_the_target_still_starts_td294() {
        let mut platform = FakePlatform {
            fail_save: true,
            ..FakePlatform::default()
        };
        let (mut state, effects) = decide(
            &State::new(HostManaged::default(), None),
            manage("camilladsp.exe"),
        );

        let error = drive(&mut state, effects, &mut platform).unwrap_err();

        assert_eq!(error.detail, "save failed");
        assert_eq!(platform.launches.len(), 1);
        assert!(platform.logs.iter().any(
            |line| line.event == "state_save_failed" && line.fields["detail"] == "save failed"
        ));
    }

    #[test]
    fn a_failed_stop_does_not_keep_the_new_target_from_starting_td294() {
        let mut platform = FakePlatform {
            fail_stop: true,
            ..FakePlatform::default()
        };
        let (mut state, effects) =
            decide(&State::new(managed_camilla(), Some(7)), manage("newer.exe"));

        assert!(drive(&mut state, effects, &mut platform).is_err());

        assert_eq!(platform.launches, [(7, "newer.exe".to_owned())]);
        assert!(platform.logs.iter().any(|line| line.event == "stop_failed"));
    }

    #[test]
    fn a_launch_that_never_ran_can_be_asked_for_again_td294() {
        let mut platform = FakePlatform {
            fail_launch: true,
            ..FakePlatform::default()
        };
        let (mut state, effects) = decide(
            &State::new(HostManaged::default(), None),
            manage("camilladsp.exe"),
        );
        assert!(drive(&mut state, effects, &mut platform).is_err());
        assert_eq!(state.pending_takeover, None);
        assert!(state.restart_due.is_some(), "the service must try again");

        platform.fail_launch = false;
        let (next, effects) = decide(&state, manage("camilladsp.exe"));
        state = next;
        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(platform.launches.len(), 1);
    }

    #[test]
    fn management_that_cannot_be_forgotten_on_disk_goes_on_td294() {
        let mut platform = FakePlatform {
            fail_save: true,
            ..FakePlatform::default()
        };
        let before = State::new(managed_camilla(), Some(7));
        let (mut state, effects) = decide(&before, Input::StopManaging);

        assert!(drive(&mut state, effects, &mut platform).is_err());

        assert_eq!(state.managed, managed_camilla());
        assert_eq!(state.running_child_session(), Some(7));
        assert_eq!(platform.stops, 0);
        assert_eq!(platform.camilla_status_clears, 0);
    }

    fn managed_both() -> HostManaged {
        HostManaged {
            eqapo: Some(eqapo()),
            ..managed_camilla()
        }
    }

    #[test]
    fn releasing_equalizer_apo_leaves_camilla_running_td290() {
        let mut platform = FakePlatform::default();
        let (state, _) = decide(
            &State::new(managed_both(), Some(7)),
            Input::ConfigChanged {
                owner_session: Some(7),
            },
        );
        let (mut state, effects) = decide(&state, Input::ReleaseTarget(HostTarget::Eqapo));
        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(state.managed, managed_camilla());
        assert_eq!(platform.saved_states, [managed_camilla()]);
        assert_eq!(platform.watchers, [None]);
        assert_eq!(state.running_child_session(), Some(7));
        assert_eq!(platform.stops, 0);

        // The line the user takes out next must stay out.
        let (_, effects) = decide(
            &state,
            Input::ConfigChanged {
                owner_session: Some(7),
            },
        );
        assert_eq!(repairs(&effects), 0);
        let (_, effects) = decide(
            &state,
            Input::RepairFinished {
                target: Some(eqapo()),
                result: Err(IpcError::new(ErrorCode::ApplyFailed, "late")),
            },
        );
        assert_eq!(repairs(&effects), 0);
    }

    #[test]
    fn releasing_camilla_ends_it_for_good_and_keeps_the_equalizer_apo_lines_td291() {
        let mut platform = FakePlatform::default();
        let mut before = State::new(managed_both(), Some(7));
        before.restart_due = Some(Instant::now());
        let (mut state, effects) = decide(&before, Input::ReleaseTarget(HostTarget::Camilla));
        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(state.managed, managed_eqapo());
        assert_eq!(platform.saved_states, [managed_eqapo()]);
        assert_eq!(state.running_child_session(), None);
        assert_eq!(platform.stops, 1);
        assert_eq!(platform.camilla_status_clears, 1);
        assert!(
            platform.watchers.is_empty(),
            "the other target is untouched"
        );
        assert_eq!(state.restart_due, None);
    }

    #[test]
    fn releasing_the_last_target_forgets_the_owner_and_an_unmanaged_one_is_no_change_td290() {
        let state = State::new(managed_eqapo(), None);
        let (released, _) = decide(&state, Input::ReleaseTarget(HostTarget::Eqapo));
        assert_eq!(released.managed, HostManaged::default());

        let (same, effects) = decide(&state, Input::ReleaseTarget(HostTarget::Camilla));
        assert_eq!(same.managed, managed_eqapo());
        assert!(effects.is_empty(), "{effects:?}");
    }

    #[test]
    fn a_release_that_cannot_be_saved_changes_nothing_td290() {
        for target in [HostTarget::Camilla, HostTarget::Eqapo] {
            let mut platform = FakePlatform {
                fail_save: true,
                ..FakePlatform::default()
            };
            let (mut state, effects) = decide(
                &State::new(managed_both(), Some(7)),
                Input::ReleaseTarget(target),
            );

            assert!(drive(&mut state, effects, &mut platform).is_err());

            assert_eq!(state.managed, managed_both());
            assert_eq!(state.running_child_session(), Some(7));
            assert_eq!(platform.stops, 0);
            assert!(platform.watchers.is_empty());
        }
    }

    #[test]
    fn owner_console_disconnect_stops_the_child_and_marks_no_session() {
        let state = State::new(managed_camilla(), Some(7));

        let (next, effects) = decide(
            &state,
            Input::Console {
                event: ConsoleEvent::Disconnect,
                session_id: 7,
                user: SessionUser::Owner,
            },
        );

        assert_eq!(next.running_child_session(), None);
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::StopChild))
        );
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::SetCamillaState(ManagedProcessState::NoSession)
        )));
    }

    #[test]
    fn owner_console_connect_launches_and_repairs() {
        let state = State::new(
            HostManaged {
                camilla: Some(camilla("camilladsp.exe")),
                eqapo: Some(eqapo()),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
            },
            None,
        );

        let (next, effects) = decide(
            &state,
            Input::Console {
                event: ConsoleEvent::Connect,
                session_id: 7,
                user: SessionUser::Owner,
            },
        );

        assert!(!next.other_user);
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::LaunchChild { session: 7, .. }))
        );
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::RepairEqapo { session: 7, .. }))
        );
    }

    #[test]
    fn other_users_console_connect_marks_other_user() {
        let state = State::new(managed_camilla(), Some(7));

        let (next, effects) = decide(
            &state,
            Input::Console {
                event: ConsoleEvent::Connect,
                session_id: 8,
                user: SessionUser::Other,
            },
        );

        assert!(next.other_user);
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::StopChild))
        );
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::SetCamillaState(ManagedProcessState::OtherUser)
        )));
    }

    #[test]
    fn another_user_is_logged_once_until_the_owner_returns_td300() {
        let connect = |state: &State, session_id, user| {
            decide(
                state,
                Input::Console {
                    event: ConsoleEvent::Connect,
                    session_id,
                    user,
                },
            )
        };
        let logs_other_user = |effects: &[Effect]| {
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::Log(line) if line.event == "other_user"))
        };

        let state = State::new(managed_camilla(), Some(7));
        let (other, effects) = connect(&state, 8, SessionUser::Other);
        assert_eq!(logged(&effects, "other_user")["session"], "8");

        let (other, effects) = decide(
            &other,
            Input::Session {
                event: SessionEvent::Logon,
                session_id: 8,
                owner_matches: false,
            },
        );
        assert!(!logs_other_user(&effects), "{effects:?}");

        let (owner, effects) = connect(&other, 7, SessionUser::Owner);
        assert!(!logs_other_user(&effects), "{effects:?}");
        let (_, effects) = decide(
            &owner,
            Input::Session {
                event: SessionEvent::Logon,
                session_id: 9,
                owner_matches: false,
            },
        );
        assert_eq!(logged(&effects, "other_user")["session"], "9");
    }

    #[test]
    fn a_user_who_keeps_no_camilla_waiting_is_not_another_user_td300() {
        // Without management no user owns it, so nobody matches the owner.
        for managed in [HostManaged::default(), managed_eqapo()] {
            for input in [
                Input::Session {
                    event: SessionEvent::Logon,
                    session_id: 8,
                    owner_matches: false,
                },
                Input::Console {
                    event: ConsoleEvent::Connect,
                    session_id: 8,
                    user: SessionUser::Other,
                },
            ] {
                let (next, effects) = decide(&State::new(managed.clone(), None), input);

                assert!(!next.other_user);
                assert!(
                    !effects.iter().any(|effect| matches!(
                        effect,
                        Effect::Log(line) if line.event == "other_user"
                    )),
                    "{effects:?}"
                );
                assert!(
                    !effects
                        .iter()
                        .any(|effect| matches!(effect, Effect::SetCamillaState(_))),
                    "{effects:?}"
                );
            }
        }
    }

    #[test]
    fn a_new_owner_is_no_longer_the_other_user_td300() {
        let take_console = |state: &State, session_id| {
            decide(
                state,
                Input::Console {
                    event: ConsoleEvent::Connect,
                    session_id,
                    user: SessionUser::Other,
                },
            )
        };
        let (state, _) = take_console(&State::new(managed_camilla(), Some(7)), 8);
        assert!(state.other_user);
        let (state, _) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged {
                    camilla: Some(camilla("camilladsp.exe")),
                    ..HostManaged::default()
                },
                requester_session: 8,
                requester_sid: "sid-b".into(),
                managing_session: Some(8),
            },
        );
        assert!(!state.other_user);

        let (_, effects) = take_console(&state, 7);
        assert_eq!(logged(&effects, "other_user")["session"], "7");
    }

    #[test]
    fn the_logon_screen_waits_for_a_logon_instead_of_naming_another_user_td300() {
        let (next, effects) = decide(
            &State::new(managed_camilla(), Some(7)),
            Input::Console {
                event: ConsoleEvent::Connect,
                session_id: 8,
                user: SessionUser::Nobody,
            },
        );

        assert!(!next.other_user);
        assert_eq!(next.running_child_session(), None);
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::StopChild))
        );
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::SetCamillaState(ManagedProcessState::NoSession)
        )));
        assert!(!effects.iter().any(|effect| matches!(
            effect,
            Effect::Log(line) if line.event == "other_user"
        )));
    }

    #[test]
    fn logoff_only_stops_a_child_running_in_that_session() {
        let mut state = State::new(
            HostManaged {
                camilla: Some(camilla("camilladsp.exe")),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            Some(7),
        );
        state.restart_due = Some(Instant::now());
        let mut platform = FakePlatform::default();

        let (next, effects) = decide(
            &state,
            Input::Session {
                event: SessionEvent::Logoff,
                session_id: 8,
                owner_matches: false,
            },
        );
        state = next;
        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(state.running_child_session(), Some(7));
        assert!(state.restart_due.is_some());
        assert_eq!(platform.stops, 0);

        let (next, effects) = decide(
            &state,
            Input::Session {
                event: SessionEvent::Logoff,
                session_id: 7,
                owner_matches: true,
            },
        );
        state = next;
        drive(&mut state, effects, &mut platform).unwrap();
        assert_eq!(state.running_child_session, None);
        assert_eq!(state.restart_due, None);
        assert_eq!(platform.stops, 1);
    }

    #[test]
    fn owner_logoff_cancels_backoff_without_a_running_child() {
        let mut state = State::new(
            HostManaged {
                camilla: Some(camilla("camilladsp.exe")),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            None,
        );
        state.restart_due = Some(Instant::now());
        let mut platform = FakePlatform::default();

        let (next, effects) = decide(
            &state,
            Input::Session {
                event: SessionEvent::Logoff,
                session_id: 7,
                owner_matches: true,
            },
        );
        state = next;
        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(state.restart_due, None);
        assert_eq!(platform.stops, 1);
    }

    #[test]
    fn owner_logon_persists_a_changed_session_id() {
        let mut state = State::new(
            HostManaged {
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            None,
        );
        let mut platform = FakePlatform::default();

        let (next, effects) = decide(
            &state,
            Input::Session {
                event: SessionEvent::Logon,
                session_id: 9,
                owner_matches: true,
            },
        );
        state = next;
        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(state.managed.owner_session_id, Some(9));
        assert_eq!(platform.saved_states.len(), 1);
        assert_eq!(platform.saved_states[0].owner_session_id, Some(9));
    }

    #[test]
    fn watcher_failure_keeps_the_loop_and_later_effects() {
        let mut state = State::new(
            HostManaged {
                camilla: Some(camilla("camilladsp.exe")),
                eqapo: Some(eqapo()),
                ..HostManaged::default()
            },
            None,
        );
        let mut platform = FakePlatform {
            fail_watcher: true,
            ..FakePlatform::default()
        };
        let effects = vec![
            Effect::ReplaceWatcher(state.managed.eqapo.clone()),
            Effect::LaunchChild {
                session: 7,
                target: state.managed.camilla.clone().unwrap(),
            },
        ];

        let result = drive(&mut state, effects, &mut platform);

        assert!(result.is_ok(), "watcher failure ended drive: {result:?}");
        assert_eq!(state.eqapo_error(), Some("watcher failed"));
        assert!(
            platform
                .logs
                .iter()
                .any(|line| line.event == "watcher_failed")
        );
        assert_eq!(platform.launches.len(), 1);
    }

    #[test]
    fn watcher_failure_damages_eqapo_and_still_accepts_stop_managing() {
        let state = State::new(
            HostManaged {
                eqapo: Some(eqapo()),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            None,
        );

        let (failed, effects) = decide(
            &state,
            Input::WatcherFailed {
                detail: "Equalizer APO machine configuration is not registered".into(),
            },
        );

        assert_eq!(
            failed.eqapo_error(),
            Some("Equalizer APO machine configuration is not registered")
        );
        assert_eq!(failed.eqapo_include, IncludeState::Damaged);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Log(line) if line.event == "watcher_failed"
        )));

        let (stopped, _) = decide(&failed, Input::StopManaging);
        assert_eq!(stopped.managed, HostManaged::default());
        assert_eq!(stopped.eqapo_error(), None);
        assert_eq!(stopped.eqapo_include, IncludeState::Absent);
    }

    #[test]
    fn repair_success_clears_failure_state_and_records_include_and_timestamp() {
        let state = State::new(managed_camilla(), Some(7));
        let (failed, _) = decide(
            &state,
            Input::RepairFinished {
                target: None,
                result: Err(IpcError::new(ErrorCode::ApplyFailed, "repair failed")),
            },
        );
        let repaired = RepairRecord {
            path: "config.txt".into(),
            design_id: "design".into(),
            timestamp: "2026-12-10T00:00:00Z".into(),
            helper_pid: 42,
        };

        let (next, effects) = decide(
            &failed,
            Input::RepairFinished {
                target: None,
                result: Ok(RepairWork {
                    include_state: IncludeState::Present,
                    repaired: Some(repaired.clone()),
                }),
            },
        );

        assert_eq!(next.eqapo_error(), None);
        assert_eq!(next.repair_attempts, 0);
        assert_eq!(next.eqapo_include, IncludeState::Present);
        assert_eq!(
            next.last_repair.as_deref(),
            Some(repaired.timestamp.as_str())
        );
        assert!(!next.repair_retry_pending);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Log(line)
                if line.event == "repair"
                    && line.fields.get("path").map(String::as_str) == Some("config.txt")
        )));
    }

    #[test]
    fn repair_failure_damages_include_schedules_retry_and_logs() {
        let state = State::new(managed_camilla(), Some(7));

        let (next, effects) = decide(
            &state,
            Input::RepairFinished {
                target: None,
                result: Err(IpcError::new(ErrorCode::ApplyFailed, "repair failed")),
            },
        );

        assert_eq!(next.eqapo_error(), Some("repair failed"));
        assert_eq!(next.repair_attempts, 1);
        assert_eq!(next.eqapo_include, IncludeState::Damaged);
        assert_eq!(next.repair_retry_after, Some(Duration::from_secs(1)));
        assert!(next.repair_retry_pending);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Log(line)
                if line.event == "repair_failed"
                    && line.fields.get("attempt").map(String::as_str) == Some("1")
        )));
    }

    #[test]
    fn stale_takeover_result_stops_started_child_and_keeps_current_pending_work() {
        let current = PendingTakeover {
            session: 7,
            target: camilla("current.exe"),
        };
        let stale = PendingTakeover {
            session: 8,
            target: camilla("stale.exe"),
        };
        let mut state = State::new(managed_camilla(), None);
        state.pending_takeover = Some(current.clone());

        let (next, effects) = decide(
            &state,
            Input::TakeoverWorkFinished {
                pending: stale,
                started_child: true,
            },
        );

        assert_eq!(next.pending_takeover, Some(current));
        assert!(matches!(effects.as_slice(), [Effect::StopStartedChild]));
    }

    #[test]
    fn current_takeover_result_clears_pending_work() {
        let pending = PendingTakeover {
            session: 7,
            target: camilla("current.exe"),
        };
        let mut state = State::new(managed_camilla(), None);
        state.pending_takeover = Some(pending.clone());

        let (next, effects) = decide(
            &state,
            Input::TakeoverWorkFinished {
                pending,
                started_child: false,
            },
        );

        assert_eq!(next.pending_takeover, None);
        assert!(matches!(
            effects.as_slice(),
            [Effect::FinishCurrentTakeover]
        ));
    }

    #[test]
    fn failed_eqapo_repair_does_not_stop_camilla_or_the_driver() {
        let mut state = State::new(
            HostManaged {
                camilla: Some(camilla("camilladsp.exe")),
                eqapo: Some(eqapo()),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
            },
            Some(7),
        );
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::ConfigChanged {
                owner_session: Some(7),
            },
        );
        state = next;

        drive(&mut state, effects, &mut platform).unwrap();
        for attempt in 0..3 {
            let (next, effects) = decide(
                &state,
                Input::RepairFinished {
                    target: Some(eqapo()),
                    result: Err(IpcError::new(ErrorCode::ApplyFailed, "repair failed")),
                },
            );
            state = next;
            drive(&mut state, effects, &mut platform).unwrap();
            if attempt < 2 {
                let mut deadline = None;
                state.sync_repair_retry_deadline(&mut deadline, std::time::Instant::now());
                assert!(deadline.is_some());
                let (next, effects) = decide(
                    &state,
                    Input::RepairRetry {
                        managing_session: Some(7),
                    },
                );
                state = next;
                drive(&mut state, effects, &mut platform).unwrap();
            }
        }

        assert_eq!(state.running_child_session, Some(7));
        assert_eq!(state.eqapo_error(), Some("repair failed"));
        assert_eq!(platform.repair_calls, 3);
        assert_eq!(platform.stops, 0);
    }

    fn managed_eqapo() -> HostManaged {
        HostManaged {
            eqapo: Some(eqapo()),
            owner_session_id: Some(7),
            owner_user_sid: Some("sid-a".into()),
            ..HostManaged::default()
        }
    }

    fn repairs(effects: &[Effect]) -> usize {
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::RepairEqapo { .. }))
            .count()
    }

    fn unchanged() -> Result<RepairWork, IpcError> {
        Ok(RepairWork {
            include_state: IncludeState::Present,
            repaired: None,
        })
    }

    #[test]
    fn changes_during_a_repair_are_checked_once_after_it_td381() {
        let changed = Input::ConfigChanged {
            owner_session: Some(7),
        };
        let finished = Input::RepairFinished {
            target: Some(eqapo()),
            result: unchanged(),
        };
        let (state, effects) = decide(&State::new(managed_eqapo(), None), changed.clone());
        assert_eq!(repairs(&effects), 1);

        let (state, effects) = decide(&state, changed.clone());
        assert_eq!(repairs(&effects), 0, "a repair is already running");
        let (state, effects) = decide(&state, changed);
        assert_eq!(repairs(&effects), 0);

        let (state, effects) = decide(&state, finished.clone());
        assert_eq!(repairs(&effects), 1, "the later change was never checked");
        let (_, effects) = decide(&state, finished);
        assert_eq!(repairs(&effects), 0);
    }

    #[test]
    fn a_repair_of_a_replaced_target_only_makes_way_for_the_new_one_td381() {
        let (state, _) = decide(
            &State::new(managed_eqapo(), None),
            Input::ConfigChanged {
                owner_session: Some(7),
            },
        );
        let newer = ManagedEqApo {
            config_path: "other-apo".into(),
            design_id: "apo-design".into(),
        };
        let (state, effects) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged {
                    eqapo: Some(newer),
                    ..HostManaged::default()
                },
                requester_session: 7,
                requester_sid: "sid-a".into(),
                managing_session: Some(7),
            },
        );
        assert_eq!(repairs(&effects), 0);

        let (state, effects) = decide(
            &state,
            Input::RepairFinished {
                target: Some(eqapo()),
                result: Err(IpcError::new(ErrorCode::ApplyFailed, "old folder")),
            },
        );

        assert_eq!(
            state.eqapo_error(),
            None,
            "an old target's failure is not news"
        );
        assert_eq!(repairs(&effects), 1);
    }

    #[test]
    fn the_owners_return_renews_the_watcher_before_the_repair_td377() {
        let logon = Input::Session {
            event: SessionEvent::Logon,
            session_id: 7,
            owner_matches: true,
        };
        let connect = Input::Console {
            event: ConsoleEvent::Connect,
            session_id: 7,
            user: SessionUser::Owner,
        };
        for input in [logon, connect] {
            let (_, effects) = decide(&State::new(managed_eqapo(), None), input.clone());

            let watch = effects.iter().position(
                |effect| matches!(effect, Effect::ReplaceWatcher(Some(target)) if *target == eqapo()),
            );
            let repair = effects
                .iter()
                .position(|effect| matches!(effect, Effect::RepairEqapo { .. }));
            assert!(watch.is_some() && watch < repair, "{input:?}: {effects:?}");
        }
    }

    #[test]
    fn a_repair_without_a_watcher_builds_one_and_keeps_the_error_until_then_td377() {
        let (state, _) = decide(
            &State::new(managed_eqapo(), None),
            Input::WatcherFailed {
                detail: "the config folder is missing".into(),
            },
        );
        let repaired = Input::RepairFinished {
            target: Some(eqapo()),
            result: unchanged(),
        };

        let mut platform = FakePlatform {
            fail_watcher: true,
            ..FakePlatform::default()
        };
        let (mut state, effects) = decide(&state, repaired.clone());
        assert_eq!(state.eqapo_error(), Some("the config folder is missing"));
        drive(&mut state, effects, &mut platform).unwrap();
        assert_eq!(state.eqapo_error(), Some("watcher failed"));

        platform.fail_watcher = false;
        let (mut state, effects) = decide(&state, repaired);
        drive(&mut state, effects, &mut platform).unwrap();
        assert_eq!(state.eqapo_error(), None);
        assert_eq!(state.eqapo_include, IncludeState::Present);
    }

    #[test]
    fn repair_retry_uses_the_current_managing_session() {
        let mut state = State::new(
            HostManaged {
                eqapo: Some(eqapo()),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            None,
        );
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::RepairRetry {
                managing_session: Some(9),
            },
        );
        state = next;

        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(platform.repair_sessions, vec![9]);
    }

    #[test]
    fn repair_retry_is_cancelled_without_a_managing_session() {
        let mut state = State::new(
            HostManaged {
                eqapo: Some(eqapo()),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            None,
        );
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::RepairRetry {
                managing_session: None,
            },
        );
        state = next;

        drive(&mut state, effects, &mut platform).unwrap();

        assert!(platform.repair_sessions.is_empty());
    }

    #[test]
    fn resetting_repair_state_clears_the_production_deadline() {
        let mut state = State::new(
            HostManaged {
                eqapo: Some(eqapo()),
                owner_session_id: Some(7),
                owner_user_sid: Some("sid-a".into()),
                ..HostManaged::default()
            },
            None,
        );
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::ConfigChanged {
                owner_session: Some(7),
            },
        );
        state = next;
        drive(&mut state, effects, &mut platform).unwrap();
        let (next, _effects) = decide(
            &state,
            Input::RepairFinished {
                target: Some(eqapo()),
                result: Err(IpcError::new(ErrorCode::ApplyFailed, "repair failed")),
            },
        );
        state = next;

        let mut deadline = None;
        state.sync_repair_retry_deadline(&mut deadline, std::time::Instant::now());
        assert!(deadline.is_some());

        let (next, _effects) = decide(&state, Input::StopManaging);
        state = next;
        state.sync_repair_retry_deadline(&mut deadline, std::time::Instant::now());

        assert_eq!(deadline, None);
    }

    #[test]
    fn set_managed_accepts_before_repair_finishes_and_schedules_takeover() {
        let mut state = State::new(HostManaged::default(), None);
        let mut platform = FakePlatform::default();
        let (next, effects) = decide(
            &state,
            Input::SetManaged {
                update: HostManaged {
                    camilla: Some(camilla("camilladsp.exe")),
                    eqapo: Some(eqapo()),
                    ..HostManaged::default()
                },
                requester_session: 7,
                requester_sid: "sid-a".into(),
                managing_session: Some(7),
            },
        );
        state = next;

        drive(&mut state, effects, &mut platform).unwrap();

        assert_eq!(platform.repair_calls, 1);
        assert_eq!(platform.launches.len(), 1);
        assert_eq!(
            state.pending_takeover.as_ref().map(|work| work.session),
            Some(7)
        );
    }
}
