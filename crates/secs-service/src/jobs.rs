// Adapted from Impulcifer-pip313 crates/impulcifer-jobs/src/registry.rs,
// commit cac2217 (MIT, ../THIRD_PARTY_LICENSES.txt). This port uses pushed events and one
// active job per group.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use secs_compute::{CancelToken, Progress, ProgressSink};
use secs_types::ipc::{
    ErrorCode, IpcError, JobEvent, JobId, JobKind, JobProgress, JobResult, JobSnapshot, JobStarted,
    JobStatus,
};

use crate::{EventSink, Service};

const TERMINAL_HISTORY_LIMIT: usize = secs_types::rules::JOB_HISTORY_MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobGroup {
    Device,
    Compute,
    Export,
    SideMdat,
    StatusWatch,
}
fn kind_name(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Measure => "measure",
        JobKind::SampleLoad => "sample_load",
        JobKind::MdatImport => "mdat_import",
        JobKind::LevelMonitor => "level_monitor",
        JobKind::Calibrate => "calibrate",
        JobKind::RecommendXo => "recommend_xo",
        JobKind::Mimo => "mimo",
        JobKind::Export => "export",
        JobKind::Apply => "apply",
        JobKind::StatusWatch => "status_watch",
    }
}

fn group(kind: JobKind) -> JobGroup {
    let name = kind_name(kind);
    let group = secs_types::rules::JOB_GROUPS
        .iter()
        .find_map(|(group, kinds)| kinds.contains(&name).then_some(*group))
        .expect("every foreground job kind belongs to an exported group");
    match group {
        "device" => JobGroup::Device,
        "compute" => JobGroup::Compute,
        "export" => JobGroup::Export,
        "status_watch" => JobGroup::StatusWatch,
        _ => unreachable!("rules.rs contains a known job group"),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct JobRegistry {
    inner: Arc<Mutex<Inner>>,
    changed: Arc<Condvar>,
    next_id: Arc<AtomicU64>,
}
#[derive(Debug, Default)]
struct Inner {
    jobs: Vec<JobRecord>,
    completed: VecDeque<JobId>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobPhase {
    Preparing,
    Running,
    Finishing,
}

#[derive(Debug)]
struct JobRecord {
    snapshot: JobSnapshot,
    group: JobGroup,
    phase: JobPhase,
    cancel: CancelToken,
    measurement_cancel: crate::measure::CancelToken,
    attached: Option<crate::measure::CancelToken>,
}

impl Default for JobRegistry {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
            changed: Arc::new(Condvar::new()),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }
}

#[derive(Clone)]
pub struct JobContext {
    id: JobId,
    registry: JobRegistry,
    events: Arc<dyn EventSink>,
    cancel: CancelToken,
    measurement_cancel: crate::measure::CancelToken,
    available_memory: u64,
    progress: Arc<secs_compute::Context>,
    sink: Arc<JobProgressSink>,
}
impl std::fmt::Debug for JobContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("JobContext")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
impl JobContext {
    pub fn cancel(&self) -> &CancelToken {
        &self.cancel
    }
    pub fn progress_sink(&self) -> Arc<dyn ProgressSink> {
        self.sink.clone()
    }

    /// Starts a declared stage, sharing the job's reporting interval and sink.
    pub fn stage(&self, id: &'static str, total: u64) -> secs_compute::StageProgress<'_> {
        debug_assert!(
            secs_types::rules::JOB_STAGES
                .iter()
                .any(|rule| rule.id == id),
            "undeclared job stage: {id}"
        );
        self.progress.stage(id, total)
    }

    /// Reports absolute progress, including dynamic measurement role ids.
    pub fn report_progress(&self, stage: &str, done: u64, total: u64) {
        self.sink.report_stage(stage, done, total);
    }

    pub fn measurement_cancel(&self) -> &crate::measure::CancelToken {
        &self.measurement_cancel
    }

    pub fn available_memory(&self) -> u64 {
        self.available_memory
    }

    pub fn attach_cancel(&self, token: crate::measure::CancelToken) {
        if let Some(job) = lock(&self.registry.inner)
            .jobs
            .iter_mut()
            .find(|job| job.snapshot.job == self.id && !job.snapshot.status.is_terminal())
        {
            if job.snapshot.status == JobStatus::CancelRequested {
                token.cancel();
            }
            job.attached = Some(token);
        }
    }

    pub fn log(&self, notice: secs_types::ipc::Notice) {
        self.events.send(JobEvent::Log {
            job: self.id,
            code: notice.code,
            params: notice.params,
        });
    }

    pub fn send(&self, event: JobEvent) {
        self.events.send(event);
    }

    pub fn id(&self) -> JobId {
        self.id
    }

    /// Closes job-specific input while keeping the job and its group active.
    pub(crate) fn close_input(&self) {
        self.registry.set_phase(self.id, JobPhase::Finishing);
    }

    pub fn begin_commit(&self) -> Result<(), IpcError> {
        let mut inner = lock(&self.registry.inner);
        let job = inner
            .jobs
            .iter_mut()
            .find(|job| job.snapshot.job == self.id)
            .ok_or_else(|| IpcError::new(ErrorCode::JobNotFound, "job not found"))?;
        if job.cancel.is_cancelled() {
            return Err(IpcError::new(ErrorCode::Cancelled, "cancelled"));
        }
        job.snapshot.cancellable = false;
        Ok(())
    }

    /// Lets the job be cancelled again after [`begin_commit`](Self::begin_commit),
    /// for a job that goes on to a piece of work of its own.
    pub(crate) fn end_commit(&self) {
        if let Some(job) = lock(&self.registry.inner)
            .jobs
            .iter_mut()
            .find(|job| job.snapshot.job == self.id)
        {
            job.snapshot.cancellable = true;
        }
    }
}
impl Service {
    pub(crate) fn start_job(
        &self,
        kind: JobKind,
        events: Arc<dyn EventSink>,
        body: impl FnOnce(JobContext) -> Result<JobResult, IpcError> + Send + 'static,
    ) -> Result<JobStarted, IpcError> {
        self.jobs
            .start(kind, events, self.deps.memory.clone(), body)
    }

    /// Starts the work of a side mdat job that [`JobRegistry::admit_side_mdat`]
    /// put on the job list.
    pub(crate) fn launch_side_mdat_job(
        &self,
        admitted: Admitted,
        events: Arc<dyn EventSink>,
        body: impl FnOnce(JobContext) -> Result<JobResult, IpcError> + Send + 'static,
    ) -> Result<JobStarted, IpcError> {
        let available_memory = self.deps.memory.available_bytes();
        self.jobs.launch(admitted, events, available_memory, body)
    }
}

struct JobProgressSink {
    id: JobId,
    registry: JobRegistry,
    events: Arc<dyn EventSink>,
}
impl std::fmt::Debug for JobProgressSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("JobProgressSink").field(&self.id).finish()
    }
}
impl JobProgressSink {
    fn report_stage(&self, stage: &str, done: u64, total: u64) {
        let value = JobProgress {
            stage: stage.into(),
            done,
            total,
        };
        self.registry.progress(self.id, value.clone());
        self.events.send(JobEvent::Progress {
            job: self.id,
            stage: value.stage,
            done,
            total,
        });
    }
}
impl ProgressSink for JobProgressSink {
    fn report(&self, progress: &Progress) {
        self.report_stage(progress.stage, progress.done, progress.total);
    }
}

/// A job that is on the list and has not started its work.
#[derive(Debug)]
pub(crate) struct Admitted {
    started: JobStarted,
    cancel: CancelToken,
    measurement_cancel: crate::measure::CancelToken,
}

impl Admitted {
    pub(crate) fn id(&self) -> JobId {
        self.started.job
    }

    pub(crate) fn cancel(&self) -> &CancelToken {
        &self.cancel
    }
}

impl JobRegistry {
    pub fn start(
        &self,
        kind: JobKind,
        events: Arc<dyn EventSink>,
        memory: Arc<dyn secs_compute::MemoryProbe>,
        body: impl FnOnce(JobContext) -> Result<JobResult, IpcError> + Send + 'static,
    ) -> Result<JobStarted, IpcError> {
        self.start_after_setup(kind, events, memory, || Ok(()), body)
    }

    /// Reserves the group before synchronous setup. The reservation is kept
    /// out of snapshots and cannot accept job-specific input.
    /// A setup error is returned directly, before any job events are sent.
    pub(crate) fn start_after_setup(
        &self,
        kind: JobKind,
        events: Arc<dyn EventSink>,
        memory: Arc<dyn secs_compute::MemoryProbe>,
        setup: impl FnOnce() -> Result<(), IpcError>,
        body: impl FnOnce(JobContext) -> Result<JobResult, IpcError> + Send + 'static,
    ) -> Result<JobStarted, IpcError> {
        let admitted = {
            let mut inner = lock(&self.inner);
            let group = group(kind);
            if inner
                .jobs
                .iter()
                .any(|job| job.group == group && !job.snapshot.status.is_terminal())
            {
                return Err(IpcError::new(
                    ErrorCode::JobBusy,
                    "another job in this group is running",
                )
                .with_param("kind", format!("{kind:?}")));
            }
            self.admit(&mut inner, kind, group, JobPhase::Preparing)
        };
        let setup =
            catch_unwind(AssertUnwindSafe(setup)).unwrap_or_else(|panic| Err(panic_error(panic)));
        if let Err(error) = setup {
            lock(&self.inner)
                .jobs
                .retain(|job| job.snapshot.job != admitted.id());
            self.changed.notify_all();
            return Err(error);
        }
        self.launch(admitted, events, memory.available_bytes(), body)
    }

    /// Puts a side mdat job on the list. The side mdat queue starts one job at a
    /// time, so there is no other to refuse it for.
    pub(crate) fn admit_side_mdat(&self) -> Admitted {
        self.admit(
            &mut lock(&self.inner),
            JobKind::Export,
            JobGroup::SideMdat,
            JobPhase::Running,
        )
    }

    fn admit(
        &self,
        inner: &mut Inner,
        kind: JobKind,
        group: JobGroup,
        phase: JobPhase,
    ) -> Admitted {
        let id = JobId(self.next_id.fetch_add(1, Ordering::Relaxed));
        let cancel = CancelToken::new();
        let measurement_cancel = crate::measure::CancelToken::default();
        inner.jobs.push(JobRecord {
            snapshot: JobSnapshot {
                job: id,
                kind,
                status: JobStatus::Running,
                cancellable: true,
                progress: None,
                error: None,
            },
            group,
            phase,
            cancel: cancel.clone(),
            measurement_cancel: measurement_cancel.clone(),
            attached: None,
        });
        Admitted {
            started: JobStarted { job: id, kind },
            cancel,
            measurement_cancel,
        }
    }

    fn launch(
        &self,
        admitted: Admitted,
        events: Arc<dyn EventSink>,
        available_memory: u64,
        body: impl FnOnce(JobContext) -> Result<JobResult, IpcError> + Send + 'static,
    ) -> Result<JobStarted, IpcError> {
        let Admitted {
            started,
            cancel,
            measurement_cancel,
        } = admitted;
        let JobStarted { job: id, kind } = started;
        let sink = Arc::new(JobProgressSink {
            id,
            registry: self.clone(),
            events: events.clone(),
        });
        // Serial service stages need only a tracker; work keeps its own memory
        // reservation and compute context. The sink does not own the context.
        let progress = Arc::new(secs_compute::Context::new(
            1,
            secs_compute::MemoryBudget::new(0),
            sink.clone(),
            cancel.clone(),
        ));
        let context = JobContext {
            id,
            registry: self.clone(),
            events: events.clone(),
            cancel,
            measurement_cancel,
            available_memory,
            progress,
            sink,
        };
        let registry = self.clone();
        let worker_events = events.clone();
        // Publish only once a worker exists, while still sending Started
        // before the worker can send progress or finish.
        let (start, wait_for_start) = std::sync::mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name(format!("secs-job-{}", id.0))
            .spawn(move || {
                if wait_for_start.recv().is_err() {
                    return;
                }
                let outcome = catch_unwind(AssertUnwindSafe(|| body(context.clone())))
                    .unwrap_or_else(|panic| Err(panic_error(panic)));
                registry.finish(id, outcome, worker_events);
            });
        if let Err(error) = spawn {
            let failure = IpcError::new(ErrorCode::Internal, error.to_string());
            events.send(JobEvent::Started { job: id, kind });
            self.finish(id, Err(failure.clone()), events);
            return Err(failure);
        }
        self.set_phase(id, JobPhase::Running);
        events.send(JobEvent::Started { job: id, kind });
        let _ = start.send(());
        Ok(JobStarted { job: id, kind })
    }

    fn set_phase(&self, id: JobId, phase: JobPhase) {
        if let Some(job) = lock(&self.inner)
            .jobs
            .iter_mut()
            .find(|job| job.snapshot.job == id)
        {
            job.phase = phase;
        }
    }

    pub fn cancel(&self, id: JobId) -> Result<JobSnapshot, IpcError> {
        let mut inner = lock(&self.inner);
        let job = inner
            .jobs
            .iter_mut()
            .find(|job| job.snapshot.job == id)
            .ok_or_else(|| {
                IpcError::new(ErrorCode::JobNotFound, "job not found")
                    .with_param("job", id.0.to_string())
            })?;
        if !job.snapshot.status.is_terminal() && job.snapshot.cancellable {
            job.snapshot.status = JobStatus::CancelRequested;
            job.cancel.cancel();
            job.measurement_cancel.cancel();
            if let Some(attached) = &job.attached {
                attached.cancel();
            }
        }
        Ok(job.snapshot.clone())
    }

    pub fn snapshots(&self) -> Vec<JobSnapshot> {
        lock(&self.inner)
            .jobs
            .iter()
            .filter(|job| job.phase != JobPhase::Preparing)
            .map(|job| job.snapshot.clone())
            .collect()
    }

    /// Returns a job that can still accept new work from its caller.
    pub(crate) fn accepting(&self, kind: JobKind) -> Option<JobId> {
        lock(&self.inner)
            .jobs
            .iter()
            .find(|job| {
                job.snapshot.kind == kind
                    && job.phase == JobPhase::Running
                    && job.snapshot.status == JobStatus::Running
            })
            .map(|job| job.snapshot.job)
    }

    pub fn running(&self, kind: JobKind) -> Option<JobId> {
        lock(&self.inner)
            .jobs
            .iter()
            .find(|job| job.snapshot.kind == kind && !job.snapshot.status.is_terminal())
            .map(|job| job.snapshot.job)
    }

    pub fn running_in_device_group(&self) -> bool {
        lock(&self.inner)
            .jobs
            .iter()
            .any(|job| job.group == JobGroup::Device && !job.snapshot.status.is_terminal())
    }

    /// The kind of a running measurement-group job other than the level
    /// monitor, which the screen restarts itself (TD-91).
    pub fn running_measurement(&self) -> Option<JobKind> {
        [JobKind::Measure, JobKind::SampleLoad, JobKind::MdatImport]
            .into_iter()
            .find(|kind| self.running(*kind).is_some())
    }

    pub fn cancel_all(&self) {
        self.cancel_where(|_| true);
    }

    /// [`Self::cancel_all`], but the status watch goes on.
    pub fn cancel_work(&self) {
        self.cancel_where(|kind| kind != JobKind::StatusWatch);
    }

    fn cancel_where(&self, wanted: impl Fn(JobKind) -> bool) {
        let mut inner = lock(&self.inner);
        for job in &mut inner.jobs {
            if job.group != JobGroup::SideMdat
                && wanted(job.snapshot.kind)
                && !job.snapshot.status.is_terminal()
                && job.snapshot.cancellable
            {
                job.snapshot.status = JobStatus::CancelRequested;
                job.cancel.cancel();
                job.measurement_cancel.cancel();
                if let Some(attached) = &job.attached {
                    attached.cancel();
                }
            }
        }
    }

    pub fn wait_for_device_and_side_mdat(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut inner = lock(&self.inner);
        while inner.jobs.iter().any(|job| {
            matches!(job.group, JobGroup::Device | JobGroup::SideMdat)
                && !job.snapshot.status.is_terminal()
        }) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (next, wait) = self
                .changed
                .wait_timeout(inner, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner = next;
            if wait.timed_out() {
                return false;
            }
        }
        true
    }

    fn progress(&self, id: JobId, progress: JobProgress) {
        if let Some(job) = lock(&self.inner)
            .jobs
            .iter_mut()
            .find(|job| job.snapshot.job == id)
        {
            job.snapshot.progress = Some(progress);
        }
    }

    fn finish(&self, id: JobId, outcome: Result<JobResult, IpcError>, events: Arc<dyn EventSink>) {
        let (status, result, error) = {
            let mut inner = lock(&self.inner);
            let Some(job) = inner.jobs.iter_mut().find(|job| job.snapshot.job == id) else {
                return;
            };
            let cancelled = || IpcError::new(ErrorCode::Cancelled, "cancelled");
            let (status, result, error) = match outcome {
                Ok(_) if job.cancel.is_cancelled() => {
                    (JobStatus::Cancelled, None, Some(cancelled()))
                }
                Ok(result) => (JobStatus::Succeeded, Some(result), None),
                Err(error) if error.code == ErrorCode::Cancelled || job.cancel.is_cancelled() => {
                    (JobStatus::Cancelled, None, Some(cancelled()))
                }
                Err(error) => (JobStatus::Failed, None, Some(error)),
            };
            job.phase = JobPhase::Finishing;
            job.snapshot.status = status;
            job.snapshot.cancellable = false;
            job.snapshot.error = error.clone();
            inner.completed.push_back(id);
            while inner.completed.len() > TERMINAL_HISTORY_LIMIT {
                let oldest = inner
                    .completed
                    .pop_front()
                    .expect("history exceeds its limit");
                inner.jobs.retain(|record| {
                    record.snapshot.job != oldest || !record.snapshot.status.is_terminal()
                });
            }
            (status, result, error)
        };
        self.changed.notify_all();
        events.send(JobEvent::Finished {
            job: id,
            status,
            result: result.map(Box::new),
            error,
        });
    }
}

pub(crate) fn panic_error(panic: Box<dyn std::any::Any + Send>) -> IpcError {
    let detail = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            panic
                .downcast_ref::<&str>()
                .map(|value| (*value).to_owned())
        })
        .unwrap_or_else(|| "job panicked".into());
    IpcError::new(ErrorCode::Internal, detail)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A job panic is caught above; poisoning must not make later IPC calls panic.
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use std::sync::{Condvar, mpsc};
    use std::time::{Duration, Instant};

    use super::*;
    use secs_types::ipc::ExportResult;

    #[derive(Debug, Default)]
    struct Events {
        values: Mutex<Vec<JobEvent>>,
        changed: Condvar,
    }
    impl EventSink for Events {
        fn send(&self, event: JobEvent) {
            lock(&self.values).push(event);
            self.changed.notify_all();
        }
    }
    fn memory() -> Arc<dyn secs_compute::MemoryProbe> {
        Arc::new(secs_compute::FixedMemory(u64::MAX))
    }

    #[test]
    fn job_groups_match_the_exported_table() {
        let kinds = [
            JobKind::Measure,
            JobKind::SampleLoad,
            JobKind::MdatImport,
            JobKind::LevelMonitor,
            JobKind::Calibrate,
            JobKind::RecommendXo,
            JobKind::Mimo,
            JobKind::Export,
            JobKind::Apply,
            JobKind::StatusWatch,
        ];
        for kind in kinds {
            let name = kind_name(kind);
            assert_eq!(
                secs_types::rules::JOB_GROUPS
                    .iter()
                    .filter(|(_, members)| members.contains(&name))
                    .count(),
                1,
                "{name}"
            );
            let _ = group(kind);
        }
    }

    impl Events {
        fn wait_finished(&self, timeout: Duration) -> Vec<JobEvent> {
            let deadline = Instant::now() + timeout;
            let mut values = lock(&self.values);
            while !values
                .iter()
                .any(|event| matches!(event, JobEvent::Finished { .. }))
            {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                values = self.changed.wait_timeout(values, remaining).unwrap().0;
            }
            values.clone()
        }
    }

    #[test]
    fn declared_stages_and_dynamic_roles_share_the_job_progress_sink() {
        let registry = JobRegistry::default();
        let events = Arc::new(Events::default());
        let started = registry
            .start(JobKind::Measure, events.clone(), memory(), |job| {
                let stage = job.stage(secs_types::rules::stage::READ_MEASUREMENTS, 2);
                stage.advance(2);
                job.report_progress(&String::from("L"), 1, 2);
                Ok(JobResult::Stopped)
            })
            .unwrap();
        let values = events.wait_finished(Duration::from_secs(2));
        let reports = values
            .iter()
            .filter_map(|event| match event {
                JobEvent::Progress {
                    stage, done, total, ..
                } => Some((stage.as_str(), *done, *total)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            reports,
            [
                (secs_types::rules::stage::READ_MEASUREMENTS, 0, 2),
                (secs_types::rules::stage::READ_MEASUREMENTS, 2, 2),
                ("L", 1, 2),
            ]
        );
        let snapshot = registry
            .snapshots()
            .into_iter()
            .find(|job| job.job == started.job)
            .unwrap();
        assert_eq!(snapshot.status, JobStatus::Succeeded);
        assert_eq!(
            snapshot.progress,
            Some(JobProgress {
                stage: "L".into(),
                done: 1,
                total: 2
            })
        );
    }

    #[test]
    fn job_context_reports_the_memory_available_at_start() {
        let registry = JobRegistry::default();
        let events = Arc::new(Events::default());
        registry
            .start(
                JobKind::Export,
                events.clone(),
                Arc::new(secs_compute::FixedMemory(123)),
                |job| {
                    assert_eq!(job.available_memory(), 123);
                    Ok(JobResult::Stopped)
                },
            )
            .unwrap();
        let values = events.wait_finished(Duration::from_secs(2));
        assert!(matches!(
            values.last(),
            Some(JobEvent::Finished {
                status: JobStatus::Succeeded,
                ..
            })
        ));
    }

    #[test]
    fn running_answers_the_live_job_of_a_kind_and_none_after_it_ends() {
        let registry = JobRegistry::default();
        let events = Arc::new(Events::default());
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_gate = gate.clone();
        let started = registry
            .start(JobKind::Export, events.clone(), memory(), move |_| {
                let mut released = lock(&worker_gate.0);
                while !*released {
                    released = worker_gate.1.wait(released).unwrap();
                }
                Ok(JobResult::Stopped)
            })
            .unwrap();
        assert_eq!(registry.running(JobKind::Export), Some(started.job));
        assert_eq!(registry.running(JobKind::Calibrate), None);
        *lock(&gate.0) = true;
        gate.1.notify_all();
        events.wait_finished(Duration::from_secs(2));
        assert_eq!(registry.running(JobKind::Export), None);
    }

    #[test]
    fn a_job_that_goes_on_after_a_commit_can_be_cancelled_again_td408() {
        let registry = JobRegistry::default();
        let events = Arc::new(Events::default());
        let (step, steps) = mpsc::channel();
        let (resume, resumed) = mpsc::channel::<()>();
        let started = registry
            .start(JobKind::Export, events.clone(), memory(), move |job| {
                job.begin_commit()?;
                step.send(()).unwrap();
                resumed.recv().unwrap();
                job.end_commit();
                step.send(()).unwrap();
                resumed.recv().unwrap();
                job.begin_commit()?;
                Ok(JobResult::Stopped)
            })
            .unwrap();
        let cancelled = || {
            steps.recv_timeout(Duration::from_secs(2)).unwrap();
            let status = registry.cancel(started.job).unwrap().status;
            resume.send(()).unwrap();
            status == JobStatus::CancelRequested
        };
        assert!(!cancelled(), "a commit must not be cancelled");
        assert!(cancelled(), "the work after it must be");
        let values = events.wait_finished(Duration::from_secs(2));
        assert!(matches!(
            values.last(),
            Some(JobEvent::Finished {
                status: JobStatus::Cancelled,
                ..
            })
        ));
    }

    #[test]
    fn attach_cancel_is_cancelled_with_the_job_and_only_the_last_attached_token_counts() {
        let registry = JobRegistry::default();
        let events = Arc::new(Events::default());
        let first = crate::measure::CancelToken::default();
        let second = crate::measure::CancelToken::default();
        let worker_first = first.clone();
        let worker_second = second.clone();
        let (ready, waiting) = mpsc::channel();
        let started = registry
            .start(
                JobKind::LevelMonitor,
                events.clone(),
                memory(),
                move |job| {
                    job.attach_cancel(worker_first);
                    job.attach_cancel(worker_second);
                    ready.send(()).unwrap();
                    while !job.cancel().is_cancelled() {
                        std::thread::yield_now();
                    }
                    Ok(JobResult::Stopped)
                },
            )
            .unwrap();
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        registry.cancel(started.job).unwrap();
        events.wait_finished(Duration::from_secs(2));
        assert!(!first.is_cancelled());
        assert!(second.is_cancelled());
    }

    #[test]
    fn a_token_attached_after_the_cancel_request_is_cancelled_immediately() {
        let registry = JobRegistry::default();
        let events = Arc::new(Events::default());
        let token = crate::measure::CancelToken::default();
        let worker_token = token.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (attach_tx, attach_rx) = mpsc::channel();
        let (attached_tx, attached_rx) = mpsc::channel();
        let started = registry
            .start(
                JobKind::LevelMonitor,
                events.clone(),
                memory(),
                move |job| {
                    ready_tx.send(()).unwrap();
                    attach_rx.recv().unwrap();
                    job.attach_cancel(worker_token);
                    attached_tx.send(()).unwrap();
                    Ok(JobResult::Stopped)
                },
            )
            .unwrap();
        ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        registry.cancel(started.job).unwrap();
        attach_tx.send(()).unwrap();
        attached_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        assert!(token.is_cancelled());
        events.wait_finished(Duration::from_secs(2));
    }

    #[test]
    fn jobs_push_ordered_events_and_exclude_the_same_group() {
        let registry = JobRegistry::default();
        let events = Arc::new(Events::default());
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_gate = gate.clone();
        registry
            .start(JobKind::Calibrate, events.clone(), memory(), move |ctx| {
                ctx.progress_sink().report(&Progress {
                    stage: "test",
                    done: 1,
                    total: 1,
                    eta: None,
                });
                let (open, changed) = &*worker_gate;
                let mut open = lock(open);
                while !*open {
                    open = changed.wait(open).unwrap();
                }
                Ok(JobResult::Export(ExportResult {
                    files: vec![],
                    folder: String::new(),
                    stale: false,
                    output_rate: 48_000,
                    notes: Vec::new(),
                }))
            })
            .unwrap();
        let error = registry
            .start(JobKind::Mimo, events.clone(), memory(), |_| {
                unreachable!("busy jobs do not start")
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::JobBusy);
        *lock(&gate.0) = true;
        gate.1.notify_all();
        let values = events.wait_finished(Duration::from_secs(2));
        assert!(matches!(values.first(), Some(JobEvent::Started { .. })));
        assert!(matches!(values.get(1), Some(JobEvent::Progress { .. })));
        assert!(matches!(
            values.last(),
            Some(JobEvent::Finished {
                status: JobStatus::Succeeded,
                ..
            })
        ));
    }

    #[test]
    fn terminal_history_is_bounded_by_completion_and_active_jobs_keep_their_events() {
        let registry = JobRegistry::default();
        let active_events = Arc::new(Events::default());
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_gate = gate.clone();
        let active = registry
            .start(
                JobKind::Calibrate,
                active_events.clone(),
                memory(),
                move |_| {
                    let mut ready = lock(&worker_gate.0);
                    while !*ready {
                        ready = worker_gate.1.wait(ready).unwrap();
                    }
                    Ok(JobResult::Calibration)
                },
            )
            .unwrap();
        let mut completed = Vec::new();
        for index in 0..96 {
            let events = Arc::new(Events::default());
            let folder = format!("export-{index}");
            let expected = folder.clone();
            let job = registry
                .start(JobKind::Export, events.clone(), memory(), move |_| {
                    Ok(JobResult::Export(ExportResult {
                        folder,
                        files: vec!["filter.wav".into()],
                        stale: false,
                        output_rate: 48_000,
                        notes: Vec::new(),
                    }))
                })
                .unwrap();
            let values = events.wait_finished(Duration::from_secs(2));
            let Some(JobEvent::Finished {
                status: JobStatus::Succeeded,
                result: Some(result),
                ..
            }) = values.last()
            else {
                panic!("finish must be delivered")
            };
            assert!(
                matches!(result.as_ref(), JobResult::Export(value) if value.folder == expected)
            );
            completed.push(job.job);
            let snapshots = registry.snapshots();
            assert!(
                snapshots
                    .iter()
                    .any(|snapshot| snapshot.job == active.job && !snapshot.status.is_terminal())
            );
            assert_eq!(
                snapshots
                    .iter()
                    .filter(|snapshot| snapshot.status.is_terminal())
                    .count(),
                completed.len().min(TERMINAL_HISTORY_LIMIT)
            );
            assert!(
                serde_json::to_value(snapshots)
                    .unwrap()
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|snapshot| snapshot.get("result").is_none())
            );
        }
        assert_eq!(
            registry.cancel(completed[0]).unwrap_err().code,
            ErrorCode::JobNotFound
        );
        *lock(&gate.0) = true;
        gate.1.notify_all();
        let values = active_events.wait_finished(Duration::from_secs(2));
        assert!(
            matches!(values.last(), Some(JobEvent::Finished { result: Some(result), .. }) if **result == JobResult::Calibration)
        );
        let snapshots = registry.snapshots();
        assert_eq!(snapshots.len(), TERMINAL_HISTORY_LIMIT);
        assert!(snapshots.iter().any(|snapshot| snapshot.job == active.job));
        for id in &completed[completed.len() - (TERMINAL_HISTORY_LIMIT - 1)..] {
            assert!(snapshots.iter().any(|snapshot| snapshot.job == *id));
        }
    }

    #[test]
    fn a_body_that_returns_cancelled_finishes_like_an_external_cancel_td165() {
        fn cancelled_error(events: &Events) -> IpcError {
            let values = events.wait_finished(Duration::from_secs(2));
            let Some(JobEvent::Finished {
                status,
                result,
                error,
                ..
            }) = values.last()
            else {
                panic!("job did not finish")
            };
            assert_eq!(*status, JobStatus::Cancelled);
            assert!(result.is_none());
            let error = error.clone().expect("cancelled jobs carry one error");
            assert_eq!(error.code, ErrorCode::Cancelled);
            assert_eq!(error.detail, "cancelled");
            assert!(error.params.is_empty());
            error
        }

        let registry = JobRegistry::default();
        let external_events = Arc::new(Events::default());
        let external = registry
            .start(
                JobKind::Calibrate,
                external_events.clone(),
                memory(),
                |ctx| {
                    while !ctx.cancel().is_cancelled() {
                        std::thread::yield_now();
                    }
                    Ok(JobResult::Calibration)
                },
            )
            .unwrap();
        registry.cancel(external.job).unwrap();
        let external_error = cancelled_error(&external_events);

        let body_events = Arc::new(Events::default());
        registry
            .start(JobKind::Calibrate, body_events.clone(), memory(), |_| {
                Err(IpcError::new(ErrorCode::Cancelled, "cancelled"))
            })
            .unwrap();
        let body_error = cancelled_error(&body_events);
        assert_eq!(external_error, body_error);
    }

    #[test]
    fn cancellation_finishes_within_one_second() {
        let registry = JobRegistry::default();
        let events = Arc::new(Events::default());
        let started = registry
            .start(JobKind::Calibrate, events.clone(), memory(), |ctx| {
                loop {
                    ctx.cancel()
                        .check()
                        .map_err(|_| IpcError::new(ErrorCode::Cancelled, "cancelled"))?;
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
            .unwrap();
        let start = Instant::now();
        registry.cancel(started.job).unwrap();
        let values = events.wait_finished(Duration::from_secs(1));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(matches!(
            values.last(),
            Some(JobEvent::Finished {
                status: JobStatus::Cancelled,
                ..
            })
        ));
    }
}
