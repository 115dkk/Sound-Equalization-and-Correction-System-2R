//! Request completion shared by Rust callers and the CLI.

use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::{JobEvent, JobId, Request, Response, Result, Secs, Subscription, queue, unreadable};

/// A response and the terminal event of any finite job it started.
#[derive(Debug)]
pub struct Completed {
    /// The immediate response to the request.
    pub response: Response,
    /// Terminal event of the started job (or of the save's side mdat job).
    pub finished: Option<JobEvent>,
}

/// Sends a request and waits up to `timeout` for its finite job's terminal event,
/// with its result however soon the job ends.
/// For a `ProjectSave` that is the job which writes the side mdat (TD-149); an
/// app too old to name that job gives no event.
/// The timeout bounds the wait after the synchronous request returns, not the call.
/// Failed and cancelled jobs are returned as terminal events, not API errors.
pub fn call_and_wait(
    secs: &(impl Secs + ?Sized),
    request: Request,
    timeout: Duration,
) -> Result<Completed> {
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
