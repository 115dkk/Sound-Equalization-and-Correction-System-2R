//! Request completion shared by Rust callers and the CLI.

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::types::ipc::JobKind;
use crate::{
    Error, Event, JobEvent, JobId, Request, Response, Result, Secs, Subscription, queue, unreadable,
};

/// A response and the terminal event of any finite job it started.
#[derive(Debug)]
pub struct Completed {
    /// The immediate response to the request.
    pub response: Response,
    /// Terminal event of the started job (or of the save's side job).
    pub finished: Option<JobEvent>,
}

/// Sends a request and waits up to `timeout` for its finite job's terminal event,
/// with its result however soon the job ends.
/// A `ProjectSave` reply also waits for its side mdat job (TD-149).
/// The timeout bounds the wait after the synchronous request returns, not the call.
/// Failed and cancelled jobs are returned as terminal events, not API errors.
pub fn call_and_wait(
    secs: &(impl Secs + ?Sized),
    request: Request,
    timeout: Duration,
) -> Result<Completed> {
    let saves = matches!(request, Request::ProjectSave(_));
    // A short job can end before the answer has its number, and only its event
    // carries the result: a running app's job list keeps none (ADR 0009).
    let events = request
        .access()
        .mutates
        .then(|| secs.subscribe())
        .transpose()?;
    let response = secs.call(request)?;
    let finished = match (response.finite_job(), &events) {
        (Some(job), Some(events)) => Some(wait_on(secs, events, job, timeout)?),
        (Some(job), None) => Some(secs.wait_job(job, timeout)?),
        (None, Some(events)) if saves => Some(wait_side_mdat(events, timeout)?),
        (None, _) => None,
    };
    Ok(Completed { response, finished })
}

/// Waits for the end of `job` on a subscription that is older than the job.
fn wait_on(
    secs: &(impl Secs + ?Sized),
    events: &Subscription,
    job: JobId,
    timeout: Duration,
) -> Result<JobEvent> {
    let started = Instant::now();
    loop {
        let left = timeout.saturating_sub(started.elapsed());
        match events.receiver.recv_json_timeout(left) {
            Ok(event) if queue::ends(&event, job) => {
                return JobEvent::deserialize(&event["event"])
                    .map_err(|error| unreadable("job event", &error, secs.library_version()));
            }
            Ok(_) if !left.is_zero() => {}
            // The time is up or the stream broke off. The job is then finished,
            // unknown or still running, and `wait_job` tells which.
            _ => return secs.wait_job(job, left),
        }
    }
}

fn wait_side_mdat(events: &Subscription, timeout: Duration) -> Result<JobEvent> {
    let started = Instant::now();
    let mut side_job = None;
    loop {
        match events
            .receiver
            .recv_timeout(timeout.saturating_sub(started.elapsed()))
        {
            Ok(Event::Job(JobEvent::Started {
                job,
                kind: JobKind::Export,
            })) => {
                side_job = Some(job);
            }
            Ok(Event::Job(event @ JobEvent::Finished { job, .. }))
                if side_job.is_none_or(|side_job| side_job == job) =>
            {
                return Ok(event);
            }
            Ok(Event::Closed { reason }) => {
                return Err(Error::Transport(format!("event stream closed: {reason}")));
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => return Err(side_timeout(side_job)),
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::Transport("event stream closed".into()));
            }
        }
        // Unrelated events must not keep extending a save's wait.
        if started.elapsed() >= timeout {
            return Err(side_timeout(side_job));
        }
    }
}

fn side_timeout(job: Option<crate::JobId>) -> Error {
    job.map_or_else(
        || Error::Protocol("side mdat job did not publish its id before the timeout".into()),
        |job| Error::Timeout { job },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{JobId, queue};

    #[test]
    fn side_job_timeout_does_not_restart_for_each_event() {
        let (sender, subscription) = queue::subscription();
        sender.push(Event::Job(JobEvent::Started {
            job: JobId(7),
            kind: JobKind::Export,
        }));
        sender.push(Event::Changed {
            method: "other".into(),
        });
        assert_eq!(
            wait_side_mdat(&subscription, Duration::ZERO),
            Err(Error::Timeout { job: JobId(7) })
        );
        assert!(subscription.receiver.try_recv().is_ok());
    }
}
