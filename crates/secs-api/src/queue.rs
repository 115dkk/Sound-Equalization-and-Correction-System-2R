//! Non-blocking subscription producers and interruptible receivers.

use std::collections::VecDeque;
use std::sync::mpsc::{RecvError, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use crate::{DroppedEventCount, Event, JobEvent, JobId, Subscription, SubscriptionCloser};

pub(crate) const CAPACITY: usize = 1024;
/// How long a wait for a job goes on before it asks its caller again.
pub(crate) const WAIT_SLICE: Duration = Duration::from_millis(100);

/// One queued event: one this process made, or the JSON a running app sent, in
/// the shape an [`Event`] serializes to. The JSON is kept until it is read, so
/// that a reader of JSON gets the fields and kinds this crate does not know.
#[derive(Debug)]
pub(crate) enum Queued {
    Event(Event),
    Json(Value),
}

impl From<Event> for Queued {
    fn from(event: Event) -> Self {
        Self::Event(event)
    }
}

impl From<Value> for Queued {
    fn from(event: Value) -> Self {
        Self::Json(event)
    }
}

impl Queued {
    fn terminal(&self) -> bool {
        match self {
            Self::Event(event) => matches!(
                event,
                Event::Job(JobEvent::Finished { .. }) | Event::Lagged { .. } | Event::Closed { .. }
            ),
            Self::Json(event) => event["kind"] == "lagged" || event["event"]["event"] == "finished",
        }
    }

    fn into_event(self) -> Event {
        match self {
            Self::Event(event) => event,
            Self::Json(raw) => {
                Event::deserialize(&raw).unwrap_or_else(|_| Event::Unrecognized { raw })
            }
        }
    }

    fn into_json(self) -> Value {
        match self {
            Self::Event(event) => {
                serde_json::to_value(event).expect("events have string keys and serialize")
            }
            Self::Json(event) => event,
        }
    }
}

/// Whether an event, in the shape an [`Event`] serializes to, is the end of `job`.
pub(crate) fn ends(event: &Value, job: JobId) -> bool {
    event["event"]["event"] == "finished" && event["event"]["job"] == job.0
}

#[derive(Debug, Default)]
struct State {
    events: VecDeque<Queued>,
    closed: bool,
    receiver_gone: bool,
}

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    dropped: DroppedEventCount,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn enqueue(&self, state: &mut State, event: Queued) {
        if state.events.len() >= CAPACITY {
            if !event.terminal() {
                self.dropped.increment();
                return;
            }
            if let Some(index) = state.events.iter().position(|event| !event.terminal()) {
                state.events.remove(index);
                self.dropped.increment();
            }
        }
        state.events.push_back(event);
        self.changed.notify_all();
    }

    fn close(&self, reason: &str) {
        let mut state = self.lock();
        if !state.closed && !state.receiver_gone {
            self.enqueue(
                &mut state,
                Event::Closed {
                    reason: reason.into(),
                }
                .into(),
            );
        }
        state.closed = true;
        self.changed.notify_all();
    }
}

/// Receiving end of one subscription.
///
/// A full queue drops non-terminal events. Terminal events evict the oldest
/// non-terminal event, or exceed the capacity if only terminal events remain.
/// Closing queues a final [`Event::Closed`]; queued events drain before receives
/// report disconnection. No producer waits for the receiver to make room.
#[derive(Debug)]
pub struct EventReceiver {
    shared: Arc<Shared>,
    pub(crate) on_drop: Option<SubscriptionCloser>,
}

impl EventReceiver {
    /// Waits for the next event, or reports that the closed queue is empty.
    pub fn recv(&self) -> Result<Event, RecvError> {
        let mut state = self.shared.lock();
        loop {
            if let Some(event) = state.events.pop_front() {
                return Ok(event.into_event());
            }
            if state.closed {
                return Err(RecvError);
            }
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    /// Waits at most `timeout` for the next event.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<Event, RecvTimeoutError> {
        self.next(timeout).map(Queued::into_event)
    }

    /// Waits at most `timeout` for the next event, as JSON in the shape an
    /// [`Event`] serializes to: `{"kind": ..., "event": ...}`.
    ///
    /// An app of another version may send fields, kinds and codes this crate
    /// does not know. They all arrive here as the app sent them.
    pub fn recv_json_timeout(&self, timeout: Duration) -> Result<Value, RecvTimeoutError> {
        self.next(timeout).map(Queued::into_json)
    }

    fn next(&self, timeout: Duration) -> Result<Queued, RecvTimeoutError> {
        let started = Instant::now();
        let mut state = self.shared.lock();
        loop {
            if let Some(event) = state.events.pop_front() {
                return Ok(event);
            }
            if state.closed {
                return Err(RecvTimeoutError::Disconnected);
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(RecvTimeoutError::Timeout);
            }
            let (next, _) = self
                .shared
                .changed
                .wait_timeout(state, remaining)
                .unwrap_or_else(|error| error.into_inner());
            state = next;
        }
    }

    /// Returns the next event without waiting.
    pub fn try_recv(&self) -> Result<Event, TryRecvError> {
        let mut state = self.shared.lock();
        let next = state.events.pop_front().map(Queued::into_event);
        next.ok_or(if state.closed {
            TryRecvError::Disconnected
        } else {
            TryRecvError::Empty
        })
    }

    /// Iterates over events available without waiting.
    pub fn try_iter(&self) -> impl Iterator<Item = Event> + '_ {
        std::iter::from_fn(|| self.try_recv().ok())
    }

    /// Iterates over events, waiting until an event arrives or the queue closes.
    pub fn iter(&self) -> impl Iterator<Item = Event> + '_ {
        self.into_iter()
    }
}

impl<'a> IntoIterator for &'a EventReceiver {
    type Item = Event;
    type IntoIter = EventIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        EventIter(self)
    }
}

/// Blocking iterator over a subscription, ending after its closed queue drains.
#[derive(Debug)]
pub struct EventIter<'a>(&'a EventReceiver);

impl Iterator for EventIter<'_> {
    type Item = Event;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.recv().ok()
    }
}

impl Drop for EventReceiver {
    fn drop(&mut self) {
        {
            let mut state = self.shared.lock();
            state.receiver_gone = true;
            state.events.clear();
        }
        // Adapter cleanup must run outside the queue lock (observer -> queue).
        if let Some(closer) = &self.on_drop {
            closer.close();
        }
    }
}

#[derive(Debug)]
pub(crate) struct EventSender(Arc<Shared>);

impl EventSender {
    /// False means this subscription is closed or its receiver was dropped.
    pub(crate) fn push(&self, event: impl Into<Queued>) -> bool {
        let event = event.into();
        let mut state = self.0.lock();
        if state.closed || state.receiver_gone {
            return false;
        }
        let closed = matches!(event, Queued::Event(Event::Closed { .. }));
        self.0.enqueue(&mut state, event);
        state.closed = closed;
        true
    }
}

impl Drop for EventSender {
    fn drop(&mut self) {
        self.0.close("event source closed");
    }
}

pub(crate) fn subscription() -> (EventSender, Subscription) {
    let shared = Arc::new(Shared::default());
    let close = Arc::clone(&shared);
    let subscription = Subscription {
        receiver: EventReceiver {
            shared: Arc::clone(&shared),
            on_drop: None,
        },
        dropped: shared.dropped.clone(),
        closer: SubscriptionCloser::new(move || close.close("subscription closed")),
    };
    (EventSender(shared), subscription)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ipc::JobStatus;

    fn progress(id: u64) -> Event {
        Event::Job(JobEvent::Progress {
            job: crate::JobId(id),
            stage: "test".into(),
            done: 0,
            total: 1,
        })
    }

    fn finished() -> Event {
        Event::Job(JobEvent::Finished {
            job: crate::JobId(7),
            status: JobStatus::Succeeded,
            result: None,
            error: None,
        })
    }

    #[test]
    fn a_full_queue_drops_progress_and_counts_it() {
        let (sender, subscription) = subscription();
        for id in 0..=CAPACITY {
            assert!(sender.push(progress(id as u64)));
        }
        assert_eq!(subscription.dropped.get(), 1);
        assert_eq!(subscription.receiver.try_iter().count(), CAPACITY);
    }

    #[test]
    fn terminal_events_evict_the_oldest_non_terminal() {
        let (sender, subscription) = subscription();
        sender.push(finished());
        for id in 1..CAPACITY {
            sender.push(progress(id as u64));
        }
        let lagged = Event::Lagged { missed: 3 };
        sender.push(lagged.clone());
        assert_eq!(subscription.dropped.get(), 1);
        assert_eq!(subscription.receiver.try_recv(), Ok(finished()));
        assert_eq!(subscription.receiver.try_recv(), Ok(progress(2)));
        assert_eq!(subscription.receiver.try_iter().last(), Some(lagged));
    }

    #[test]
    fn an_all_terminal_queue_can_exceed_capacity() {
        let (sender, subscription) = subscription();
        for _ in 0..=CAPACITY {
            assert!(sender.push(finished()));
        }
        assert_eq!(subscription.dropped.get(), 0);
        assert_eq!(subscription.receiver.try_iter().count(), CAPACITY + 1);
    }

    #[test]
    fn a_dropped_receiver_is_reported_to_the_producer() {
        let (sender, subscription) = subscription();
        drop(subscription.receiver);
        assert!(!sender.push(progress(1)));
    }

    #[test]
    fn recv_timeout_times_out_on_an_empty_queue() {
        let (_sender, subscription) = subscription();
        assert_eq!(
            subscription
                .receiver
                .recv_timeout(Duration::from_millis(10)),
            Err(RecvTimeoutError::Timeout)
        );
    }

    #[test]
    fn close_wakes_a_blocked_recv() {
        let (_sender, subscription) = subscription();
        let (done, received) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            done.send(subscription.receiver.recv()).unwrap();
            assert_eq!(subscription.receiver.recv(), Err(RecvError));
        });
        subscription.closer.close();
        assert_eq!(
            received.recv_timeout(Duration::from_secs(1)).unwrap(),
            Ok(Event::Closed {
                reason: "subscription closed".into()
            })
        );
        reader.join().unwrap();
    }

    #[test]
    fn producer_drop_drains_events_then_disconnects() {
        let (sender, subscription) = subscription();
        sender.push(progress(1));
        drop(sender);
        assert_eq!(subscription.receiver.recv(), Ok(progress(1)));
        assert_eq!(
            subscription.receiver.recv(),
            Ok(Event::Closed {
                reason: "event source closed".into()
            })
        );
        assert_eq!(subscription.receiver.recv(), Err(RecvError));
        assert_eq!(
            subscription.receiver.try_recv(),
            Err(TryRecvError::Disconnected)
        );
        assert_eq!(
            subscription.receiver.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}
