#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Supported Rust API for [SECS 2R](https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R),
//! a room-correction system designed from loudspeaker measurements.
//!
//! Add the crate under the short name used in these examples:
//!
//! ```text
//! cargo add sound-equalization-and-correction-system-rust-api --rename secs
//! ```
//!
//! # Features
//!
//! * `engine` (default) embeds the file-based correction and export service.
//! * `client` controls a running SECS 2R desktop app through its authenticated
//!   loopback HTTP and WebSocket API.
//!
//! Both implementations accept the same [`Request`] values through [`Secs`].
//!
//! | Included in this public API | Not included |
//! | --- | --- |
//! | Project files, imported measurements, calibration, MIMO, results, and exports | Native audio-device measurement |
//! | CPU calculation | GPU acceleration |
//! | An injectable [`secs_audio::AudioBackend`] with `engine` (unstable) | SECS 2R's operating-system audio adapters |
//! | A client for the running app with `client` | Desktop screens and dialogs |
//!
//! # Licence
//!
//! This crate and the internal `secs-*` crates it depends on are
//! AGPL-3.0-only. A program that links this crate forms a combined work and
//! must be distributed under AGPL-3.0-only-compatible terms when it is conveyed
//! to others, and a modified version that users interact with over a network
//! must offer those users its source code (AGPL section 13). The SECS 2R
//! desktop app remains GPL-3.0-only.
//!
//! # Embedded engine example
//!
//! ```no_run
//! # use sound_equalization_and_correction_system_rust_api as secs;
//! use std::time::Duration;
//! use secs::types::ipc::{
//!     CalibrateParams, ExportKind, ExportParams, JobEvent, ProjectPathParams,
//! };
//! use secs::{Engine, Request, Response, Secs};
//!
//! # fn main() -> secs::Result<()> {
//! let engine = Engine::new();
//! engine.call(Request::ProjectOpen(ProjectPathParams {
//!     path: "room.secs".into(),
//! }))?;
//!
//! let Response::Calibrate(started) =
//!     engine.call(Request::Calibrate(CalibrateParams::default()))?
//! else {
//!     unreachable!("calibrate has one response variant")
//! };
//! let JobEvent::Finished { .. } =
//!     engine.wait_job(started.job, Duration::from_secs(120))?
//! else {
//!     unreachable!("wait_job returns a terminal event")
//! };
//!
//! let Response::Results(results) = engine.call(Request::Results)? else {
//!     unreachable!("results has one response variant")
//! };
//! assert!(results.calibration.is_some());
//!
//! // The engine refuses a relative export folder.
//! let folder = std::path::absolute("camilladsp").expect("a working folder");
//! let Response::Export(started) = engine.call(Request::Export(ExportParams {
//!     kind: ExportKind::CamillaDsp,
//!     folder: folder.to_string_lossy().into_owned(),
//!     mdat_scope: None,
//!     design_name: Some("Living room".into()),
//!     camilla_devices: None,
//!     extra_rates: Vec::new(),
//! }))? else {
//!     unreachable!("export has one response variant")
//! };
//! engine.wait_job(started.job, Duration::from_secs(120))?;
//! # Ok(())
//! # }
//! ```
//!
//! # Running-app client example
//!
//! ```no_run
//! # use sound_equalization_and_correction_system_rust_api as secs;
//! # #[cfg(feature = "client")]
//! # fn main() -> secs::Result<()> {
//! use secs::types::local_api::DEFAULT_PORT;
//! use secs::{Client, Event};
//!
//! let client = Client::from_token_file(DEFAULT_PORT, Client::default_token_path())?;
//! let status = client.status()?;
//! println!("{} {}", status.app_name, status.app_version);
//!
//! let subscription = client.subscribe()?;
//! for event in subscription.receiver.iter().take(10) {
//!     match event {
//!         Event::Job(event) => println!("job: {event:?}"),
//!         Event::Changed { method } => println!("changed: {method}"),
//!         Event::Lagged { missed } => println!("missed: {missed}"),
//!         Event::Unrecognized { raw } => println!("from another app version: {raw}"),
//!         Event::Closed { reason } => println!("closed: {reason}"),
//!     }
//! }
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "client"))]
//! # fn main() {}
//! ```
//!
//! # An app of another version
//!
//! The desktop app updates itself, so a program with a fixed version of this
//! crate meets newer apps. [`Secs::call_json`], [`Secs::wait_job_json`],
//! `Client::status_json` and [`EventReceiver::recv_json_timeout`] give the
//! app's JSON unchanged and work with any app. [`Secs::call`] and the other
//! typed functions need every part of an answer to fit this crate's types; an
//! answer that does not fit is an [`Error::Protocol`] that names both
//! versions, and the request has run by then.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;

mod queue;
mod run;
pub use queue::{EventIter, EventReceiver};
pub use run::{Completed, call_and_wait};

pub use secs_types as types;
pub use secs_types::ipc::{ErrorCode, IpcError, JobEvent, JobId, Request, Response};

/// An error returned by the embedded engine or local-API client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A structured error returned by the SECS service, or by the running app
    /// when it refuses a request before the service sees it. A refusal carries
    /// the HTTP status in `params["http_status"]`: `401` is a wrong token.
    Api(ApiError),
    /// A structured error of a running app whose [`ErrorCode`] this crate does
    /// not know, because the app has another version.
    UnknownApi(WireError),
    /// An HTTP, WebSocket, file, or socket operation failed, for example
    /// because the app is not running.
    Transport(String),
    /// A peer returned data that does not follow the local-API protocol.
    Protocol(String),
    /// A job did not finish before the requested deadline.
    Timeout {
        /// Job whose wait expired.
        job: JobId,
    },
    /// A job is neither running nor retained by the adapter.
    JobNotFound {
        /// Job absent from the adapter's running and retained jobs.
        job: JobId,
    },
}

/// The content of [`Error::Api`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    /// Stable error code.
    pub code: ErrorCode,
    /// Diagnostic detail.
    pub detail: String,
    /// Structured error parameters.
    pub params: BTreeMap<String, String>,
    /// Whether retrying the same operation can succeed.
    pub retryable: bool,
    /// The whole error object as the service sent it. An app of another version
    /// may have put more in it than the fields above can hold.
    pub raw: Box<Value>,
}

impl From<IpcError> for ApiError {
    fn from(error: IpcError) -> Self {
        let raw = serde_json::to_value(&error).expect("an error has string keys and serializes");
        Self {
            code: error.code,
            detail: error.detail,
            params: error.params,
            retryable: error.retryable,
            raw: Box::new(raw),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&WireError::from(self).message)
    }
}

/// Serializable error shared by the language bindings.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WireError {
    /// Stable snake-case error code.
    pub code: String,
    /// Single-line diagnostic message, beginning with the code.
    pub message: String,
    /// Original diagnostic detail; `message` has it on one line.
    pub detail: String,
    /// Structured error parameters. One that is not a string is its JSON text.
    pub params: BTreeMap<String, String>,
    /// Whether retrying the same operation can succeed.
    pub retryable: bool,
    /// The error object of the service as it was sent, with the fields this
    /// crate does not know. Absent when the error is this side's own, such as a
    /// timeout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<Box<Value>>,
}

impl WireError {
    fn new(
        code: String,
        detail: String,
        params: BTreeMap<String, String>,
        retryable: bool,
        raw: Option<Box<Value>>,
    ) -> Self {
        let message = format!(
            "{code}: {}",
            detail.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        Self {
            code,
            message,
            detail,
            params,
            retryable,
            raw,
        }
    }
}

impl From<&Error> for WireError {
    fn from(error: &Error) -> Self {
        let (code, detail) = match error {
            Error::UnknownApi(error) => return error.clone(),
            Error::Api(error) => {
                return Self::new(
                    serde_json::to_value(error.code)
                        .expect("error code serialization")
                        .as_str()
                        .expect("string error code")
                        .to_owned(),
                    error.detail.clone(),
                    error.params.clone(),
                    error.retryable,
                    Some(error.raw.clone()),
                );
            }
            Error::Transport(detail) => ("transport_error", detail.clone()),
            Error::Protocol(detail) => ("protocol_error", detail.clone()),
            Error::Timeout { job } => ("timeout", format!("job {}", job.0)),
            Error::JobNotFound { job } => ("job_not_found", format!("job {}", job.0)),
        };
        Self::new(code.into(), detail, BTreeMap::new(), false, None)
    }
}

impl std::error::Error for Error {}

impl From<IpcError> for Error {
    fn from(error: IpcError) -> Self {
        Self::Api(error.into())
    }
}

/// Result type used by this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// One event delivered by either public API adapter.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "event", rename_all = "snake_case")]
pub enum Event {
    /// A service job event.
    Job(JobEvent),
    /// A request through the running app's local API changed its observable
    /// state, whichever client sent it. Only a client delivers this.
    Changed {
        /// Stable IPC method name.
        method: String,
    },
    /// Events were lost before this subscriber could receive them. Only a client
    /// delivers this; the running app then closes the subscription.
    Lagged {
        /// Number of events no longer available.
        missed: u64,
    },
    /// An event of a running app that does not fit this crate's types, because
    /// the app has another version. The subscription goes on.
    Unrecognized {
        /// The event as [`EventReceiver::recv_json_timeout`] gives it.
        raw: serde_json::Value,
    },
    /// The event source ended the subscription.
    Closed {
        /// Peer-provided or local close reason.
        reason: String,
    },
}

/// Shared count of events dropped from one bounded subscription queue.
#[derive(Clone, Debug, Default)]
pub struct DroppedEventCount(std::sync::Arc<std::sync::atomic::AtomicU64>);

impl DroppedEventCount {
    /// Returns how many events were dropped because the queue was full.
    #[must_use]
    pub fn get(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn increment(&self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Handle that interrupts a blocked subscription receiver.
#[derive(Clone)]
pub struct SubscriptionCloser(std::sync::Arc<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for SubscriptionCloser {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SubscriptionCloser")
            .finish_non_exhaustive()
    }
}

impl SubscriptionCloser {
    fn new(close: impl Fn() + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(close))
    }

    /// Ends the subscription and wakes a blocked receiver.
    pub fn close(&self) {
        (self.0)();
    }
}

/// Bounded event subscription returned by both public API adapters.
#[derive(Debug)]
pub struct Subscription {
    /// Event receiver.
    pub receiver: EventReceiver,
    /// Count of non-terminal events dropped while the queue was full.
    pub dropped: DroppedEventCount,
    /// Handle used to interrupt a blocked receiver.
    pub closer: SubscriptionCloser,
}

/// Common request interface implemented by the embedded engine and local client.
pub trait Secs {
    /// Handles one typed request and turns an error envelope into [`Error::Api`].
    fn call(&self, request: Request) -> Result<Response>;
    /// Handles an untyped JSON request and returns the answer's
    /// `{"method", "data"}` object as JSON.
    ///
    /// An error envelope becomes [`Error::Api`], or [`Error::UnknownApi`] with
    /// a code this crate does not know. A running app's answer arrives with
    /// every field as it was sent, and an error has them in `raw`, so this
    /// works with an app of any version.
    fn call_json(&self, request: serde_json::Value) -> Result<serde_json::Value>;
    /// Waits for one job's terminal event. [`Duration::MAX`](std::time::Duration::MAX)
    /// waits without a limit.
    fn wait_job(&self, job: JobId, timeout: std::time::Duration) -> Result<JobEvent>;
    /// Waits like [`Secs::wait_job`] and returns the event as JSON, with every
    /// field as a running app of any version sent it.
    ///
    /// `keep_waiting` is asked about ten times a second, for a caller that can
    /// be interrupted. When it says no the answer is `None`, and the job goes on.
    fn wait_job_json(
        &self,
        job: JobId,
        timeout: std::time::Duration,
        keep_waiting: &dyn Fn() -> bool,
    ) -> Result<Option<serde_json::Value>>;
    /// Subscribes to events emitted after this call.
    fn subscribe(&self) -> Result<Subscription>;
    /// The library version of the side that handles the requests: this crate's
    /// own for an embedded engine, the running app's for a client.
    fn library_version(&self) -> Result<String>;
}

/// The error for an answer or event that does not fit this crate's types. The
/// other side has another version then, so the message names both.
fn unreadable(what: &str, error: &serde_json::Error, other: Result<String>) -> Error {
    Error::Protocol(format!(
        "{what}: {error} (the app has library version {}, this client {})",
        other.as_deref().unwrap_or("unknown"),
        env!("CARGO_PKG_VERSION")
    ))
}

#[cfg(feature = "engine")]
fn envelope_result(envelope: secs_types::ipc::Envelope) -> Result<Response> {
    match envelope {
        secs_types::ipc::Envelope::Ok(response) => Ok(*response),
        secs_types::ipc::Envelope::Err(error) => Err(error.into()),
    }
}

#[cfg(feature = "engine")]
mod engine {
    use std::collections::{HashMap, VecDeque};
    use std::fmt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use secs_service::{Deps, EventSink, NoEvents, Service};
    use secs_types::compute::ComputePreference;
    use secs_types::ipc::{JobEvent, JobId, Request, Response};

    use crate::queue::{self, WAIT_SLICE};
    use crate::{Error, Event, Result, Secs, Subscription, SubscriptionCloser, envelope_result};

    type AudioFactory = Arc<dyn Fn() -> Box<dyn secs_audio::AudioBackend> + Send + Sync>;
    type RewFactory = Arc<dyn Fn() -> Box<dyn secs_rew::Transport> + Send + Sync>;

    const TERMINAL_RETENTION: usize = 32;

    struct Subscriber {
        id: u64,
        sender: queue::EventSender,
    }

    #[derive(Default)]
    struct EventState {
        subscribers: Vec<Subscriber>,
        terminal: HashMap<JobId, JobEvent>,
        terminal_order: VecDeque<JobId>,
    }

    struct Observer {
        state: Mutex<EventState>,
        changed: Condvar,
        next_subscriber: AtomicU64,
        external: Option<Arc<dyn EventSink>>,
    }

    impl fmt::Debug for Observer {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            let state = lock(&self.state);
            formatter
                .debug_struct("Observer")
                .field("subscribers", &state.subscribers.len())
                .field("terminal_jobs", &state.terminal.len())
                .field("external", &self.external.as_ref().map(|_| "observer"))
                .finish()
        }
    }

    impl EventSink for Observer {
        fn send(&self, event: JobEvent) {
            if let Some(external) = &self.external {
                external.send(event.clone());
            }
            let terminal_job = match &event {
                JobEvent::Finished { job, .. } => Some(*job),
                _ => None,
            };
            let wrapped = Event::Job(event.clone());
            let mut state = lock(&self.state);
            state
                .subscribers
                .retain(|subscriber| subscriber.sender.push(wrapped.clone()));
            if let Some(job) = terminal_job {
                if state.terminal.insert(job, event).is_none() {
                    state.terminal_order.push_back(job);
                }
                while state.terminal_order.len() > TERMINAL_RETENTION {
                    if let Some(expired) = state.terminal_order.pop_front() {
                        state.terminal.remove(&expired);
                    }
                }
                self.changed.notify_all();
            }
        }
    }

    /// Builder for an embedded [`Engine`].
    ///
    /// Methods marked unstable take a type of an internal crate, which can change
    /// in any release. The others are part of this crate's version policy.
    pub struct EngineBuilder {
        deps: Deps,
    }

    impl fmt::Debug for EngineBuilder {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("EngineBuilder")
                .field("deps", &self.deps)
                .finish()
        }
    }

    impl Default for EngineBuilder {
        fn default() -> Self {
            Self::from_deps(Deps {
                app_version: env!("CARGO_PKG_VERSION").into(),
                rew_transport: Arc::new(|| Box::new(secs_rew::HttpTransport::default())),
                ..Deps::default()
            })
        }
    }

    impl EngineBuilder {
        /// Creates a builder from a complete service dependency set.
        ///
        /// # Stability
        ///
        /// [`Deps`] and the internal-crate traits stored in it are an unstable
        /// escape hatch and are not part of this crate's compatibility promise.
        #[must_use]
        pub fn from_deps(deps: Deps) -> Self {
            Self { deps }
        }

        /// Stores application settings at `path` instead of keeping them in memory.
        #[must_use]
        pub fn app_settings_path(mut self, path: impl Into<PathBuf>) -> Self {
            self.deps.app_settings_path = Some(path.into());
            self
        }

        /// Overrides the persisted compute preference for this engine process.
        #[must_use]
        pub fn compute_preference(mut self, preference: ComputePreference) -> Self {
            self.deps.compute_override = Some(preference);
            self
        }

        /// Unstable: supplies an internal audio backend factory for measurement requests.
        ///
        /// [`secs_audio::AudioBackend`] may change without a compatibility promise
        /// (ADR 0016). Typed [`Secs`] calls are the stable surface.
        #[must_use]
        pub fn audio_backend_factory(mut self, factory: AudioFactory) -> Self {
            self.deps.audio_backend = factory;
            self
        }

        /// Unstable: supplies the internal REW transport factory for measurement requests.
        ///
        /// [`secs_rew::Transport`] may change without a compatibility promise
        /// (ADR 0016). Typed [`Secs`] calls are the stable surface.
        #[must_use]
        pub fn rew_transport_factory(mut self, factory: RewFactory) -> Self {
            self.deps.rew_transport = factory;
            self
        }

        /// Unstable: supplies the process probe used to find REW.
        ///
        /// [`secs_rew::launch::ProcessProbe`] may change without a compatibility promise (ADR 0016).
        #[must_use]
        pub fn process(
            mut self,
            process: Arc<dyn secs_rew::launch::ProcessProbe + Send + Sync>,
        ) -> Self {
            self.deps.process = process;
            self
        }

        /// Unstable: supplies the memory probe used for compute budgets.
        ///
        /// [`secs_compute::MemoryProbe`] may change without a compatibility promise (ADR 0016).
        #[must_use]
        pub fn memory(mut self, memory: Arc<dyn secs_compute::MemoryProbe>) -> Self {
            self.deps.memory = memory;
            self
        }

        /// Unstable: supplies the DSP apply adapter.
        ///
        /// [`secs_service::ApplyAdapter`] may change without a compatibility promise (ADR 0016).
        #[must_use]
        pub fn apply(mut self, apply: Arc<dyn secs_service::ApplyAdapter>) -> Self {
            self.deps.apply = apply;
            self
        }

        /// Unstable: supplies the managed-host adapter.
        ///
        /// [`secs_service::ManagedHostAdapter`] may change without a compatibility promise (ADR 0016).
        #[must_use]
        pub fn managed_host(
            mut self,
            managed_host: Arc<dyn secs_service::ManagedHostAdapter>,
        ) -> Self {
            self.deps.managed_host = managed_host;
            self
        }

        /// Supplies the Equalizer APO installation detector.
        #[must_use]
        pub fn eqapo_install(
            mut self,
            eqapo_install: Arc<dyn Fn() -> Option<secs_types::ipc::EqApoInstall> + Send + Sync>,
        ) -> Self {
            self.deps.eqapo_install = eqapo_install;
            self
        }

        /// Unstable: supplies a local wall clock and its offset east of UTC.
        ///
        /// [`secs_service::LocalTime`] may change without a compatibility promise (ADR 0016).
        #[must_use]
        pub fn clock(
            mut self,
            clock: Arc<dyn Fn() -> secs_service::LocalTime + Send + Sync>,
            offset_seconds: Arc<dyn Fn() -> i32 + Send + Sync>,
        ) -> Self {
            self.deps.clock = clock;
            self.deps.clock_offset_seconds = offset_seconds;
            self
        }

        /// Supplies milliseconds since the Unix epoch.
        #[must_use]
        pub fn unix_ms(mut self, unix_ms: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
            self.deps.unix_ms = unix_ms;
            self
        }

        /// Unstable: supplies UUID values for exported measurements.
        ///
        /// [`secs_service::UuidSource`] may change without a compatibility promise (ADR 0016).
        #[must_use]
        pub fn uuid(mut self, uuid: secs_service::UuidSource) -> Self {
            self.deps.uuid = uuid;
            self
        }

        /// Unstable: supplies the compute acceleration selector.
        ///
        /// [`secs_engine::AccelerationSelection`] may change without a compatibility promise (ADR 0016).
        #[must_use]
        pub fn acceleration(
            mut self,
            acceleration: Arc<
                dyn Fn(ComputePreference) -> secs_engine::AccelerationSelection + Send + Sync,
            >,
        ) -> Self {
            self.deps.acceleration = acceleration;
            self
        }

        /// Exposes the application log directory through bootstrap.
        #[must_use]
        pub fn log_dir(mut self, log_dir: impl Into<PathBuf>) -> Self {
            self.deps.log_dir = Some(log_dir.into());
            self
        }

        /// Unstable: adds an observer that receives every job event in service order.
        /// [`Engine::subscribe`] is the stable way to follow events.
        ///
        /// [`EventSink`] may change without a compatibility promise (ADR 0016).
        #[must_use]
        pub fn observer(mut self, observer: Arc<dyn EventSink>) -> Self {
            self.deps.observer = observer;
            self
        }

        /// Builds the embedded engine.
        #[must_use]
        pub fn build(mut self) -> Engine {
            let observer = Arc::new(Observer {
                state: Mutex::new(EventState::default()),
                changed: Condvar::new(),
                next_subscriber: AtomicU64::new(1),
                external: Some(self.deps.observer.clone()),
            });
            self.deps.observer = observer.clone();
            Engine {
                service: Service::new(self.deps),
                observer,
            }
        }
    }

    /// Embedded, file-based SECS 2R service.
    ///
    /// Dropping the engine requests cancellation of its jobs and waits at most
    /// three seconds for device access to stop. Terminal events after drop are
    /// not guaranteed to reach subscribers; use `wait_job` before dropping the
    /// engine when the terminal result is required.
    pub struct Engine {
        service: Service,
        observer: Arc<Observer>,
    }

    impl fmt::Debug for Engine {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("Engine")
                .field("service", &self.service)
                .field("observer", &self.observer)
                .finish()
        }
    }

    impl Drop for Engine {
        fn drop(&mut self) {
            self.service.shutdown(Duration::from_secs(3));
        }
    }

    impl Default for Engine {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Engine {
        /// Builds an engine with in-memory settings, CPU computation, no native
        /// audio backend, and the default REW HTTP transport.
        #[must_use]
        pub fn new() -> Self {
            EngineBuilder::default().build()
        }

        /// Subscribes to events emitted after this call.
        pub fn subscribe(&self) -> Result<Subscription> {
            let (sender, mut subscription) = queue::subscription();
            let id = self
                .observer
                .next_subscriber
                .fetch_add(1, Ordering::Relaxed);
            lock(&self.observer.state)
                .subscribers
                .push(Subscriber { id, sender });
            let observer = Arc::downgrade(&self.observer);
            let queue_closer = subscription.closer.clone();
            subscription.closer = SubscriptionCloser::new(move || {
                if let Some(observer) = observer.upgrade() {
                    // Observer state precedes the queue lock everywhere.
                    let mut state = lock(&observer.state);
                    queue_closer.close();
                    state.subscribers.retain(|subscriber| subscriber.id != id);
                } else {
                    queue_closer.close();
                }
            });
            subscription.receiver.on_drop = Some(subscription.closer.clone());
            Ok(subscription)
        }

        /// Waits for the terminal event of `job_id` until `timeout` expires.
        ///
        /// Returns [`Error::Timeout`] with `job: job_id` when the deadline expires.
        /// Returns [`Error::JobNotFound`] with `job: job_id` if the job is neither
        /// running nor among the retained terminal events.
        pub fn wait_job(&self, job_id: JobId, timeout: Duration) -> Result<JobEvent> {
            self.wait(job_id, timeout, &|| true)?
                .ok_or(Error::Timeout { job: job_id })
        }

        fn wait(
            &self,
            job: JobId,
            timeout: Duration,
            keep_waiting: &dyn Fn() -> bool,
        ) -> Result<Option<JobEvent>> {
            let started = Instant::now();
            // Query the service before locking the observer. A finishing job may
            // hold the service state while it publishes its terminal event.
            let known =
                self.knows_job(job) || lock(&self.observer.state).terminal.contains_key(&job);
            if !known {
                return Err(Error::JobNotFound { job });
            }
            loop {
                let remaining = timeout.saturating_sub(started.elapsed());
                let (state, _) = self
                    .observer
                    .changed
                    .wait_timeout_while(
                        lock(&self.observer.state),
                        remaining.min(WAIT_SLICE),
                        |state| !state.terminal.contains_key(&job),
                    )
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(event) = state.terminal.get(&job) {
                    return Ok(Some(event.clone()));
                }
                if remaining.is_zero() {
                    return Err(Error::Timeout { job });
                }
                // Asked without the lock: the caller may need another lock to
                // answer, Python's for example, and the thread that holds that
                // one may be in `subscribe`.
                drop(state);
                if !keep_waiting() {
                    return Ok(None);
                }
            }
        }

        /// Whether the service lists `job`. The job list needs no session, which
        /// opening a large project holds for long; the status does.
        fn knows_job(&self, job: JobId) -> bool {
            let jobs = envelope_result(self.service.call(Request::Jobs, Arc::new(NoEvents)));
            matches!(jobs, Ok(Response::Jobs(jobs)) if jobs.iter().any(|item| item.job == job))
        }

        /// Unstable: returns the internal service for operations not wrapped by this crate.
        ///
        /// Its items may change without a compatibility promise (ADR 0016).
        /// Typed [`Secs`] calls are the stable surface.
        #[must_use]
        pub fn service(&self) -> &Service {
            &self.service
        }
    }

    fn to_json(value: impl serde::Serialize) -> Result<serde_json::Value> {
        serde_json::to_value(value)
            .map_err(|error| Error::Protocol(format!("answer JSON: {error}")))
    }

    impl Secs for Engine {
        fn call_json(&self, request: serde_json::Value) -> Result<serde_json::Value> {
            to_json(envelope_result(
                self.service.call_value(request, Arc::new(NoEvents)),
            )?)
        }

        fn call(&self, request: Request) -> Result<Response> {
            envelope_result(self.service.call(request, Arc::new(NoEvents)))
        }

        fn wait_job(&self, job: JobId, timeout: Duration) -> Result<JobEvent> {
            Engine::wait_job(self, job, timeout)
        }

        fn wait_job_json(
            &self,
            job: JobId,
            timeout: Duration,
            keep_waiting: &dyn Fn() -> bool,
        ) -> Result<Option<serde_json::Value>> {
            self.wait(job, timeout, keep_waiting)?
                .map(to_json)
                .transpose()
        }

        fn subscribe(&self) -> Result<Subscription> {
            Engine::subscribe(self)
        }

        fn library_version(&self) -> Result<String> {
            Ok(env!("CARGO_PKG_VERSION").into())
        }
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::queue::CAPACITY as SUBSCRIPTION_CAPACITY;
        use std::sync::mpsc;

        #[test]
        fn a_full_subscription_counts_drops_without_blocking_td127() {
            let observer = Observer {
                state: Mutex::new(EventState::default()),
                changed: Condvar::new(),
                next_subscriber: AtomicU64::new(1),
                external: None,
            };
            let (sender, subscription) = queue::subscription();
            let Subscription {
                receiver, dropped, ..
            } = subscription;
            lock(&observer.state)
                .subscribers
                .push(Subscriber { id: 1, sender });
            for id in 0..=1024 {
                observer.send(JobEvent::Started {
                    job: JobId(u64::try_from(id).unwrap()),
                    kind: secs_types::ipc::JobKind::Export,
                });
            }
            assert_eq!(dropped.get(), 1);
            assert_eq!(receiver.try_iter().count(), 1024);
        }

        /// 2026-12 architecture review A38: a subscriber that never reads
        /// filled its queue, and the terminal event then waited for room
        /// while the observer lock was held, so the job thread, `wait_job`
        /// and `subscribe` all stopped.
        #[test]
        fn a_subscriber_that_never_reads_blocks_neither_the_job_nor_wait_job_a38() {
            let engine = Arc::new(Engine::new());
            let subscription = engine.subscribe().unwrap();
            for id in 0..SUBSCRIPTION_CAPACITY {
                engine.observer.send(JobEvent::Started {
                    job: JobId(1000 + u64::try_from(id).unwrap()),
                    kind: secs_types::ipc::JobKind::Export,
                });
            }
            let job = JobId(5);
            let (published, published_rx) = mpsc::channel();
            let publisher = Arc::clone(&engine);
            std::thread::spawn(move || {
                publisher.observer.send(JobEvent::Finished {
                    job,
                    status: secs_types::ipc::JobStatus::Succeeded,
                    result: None,
                    error: None,
                });
                let _ = published.send(());
            });
            assert!(
                published_rx.recv_timeout(Duration::from_secs(5)).is_ok(),
                "the job thread blocked while publishing its terminal event"
            );

            let (waited, waited_rx) = mpsc::channel();
            let waiter = Arc::clone(&engine);
            std::thread::spawn(move || {
                let _ = waited.send(waiter.wait_job(job, Duration::from_millis(200)));
            });
            let outcome = waited_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("wait_job did not return within its timeout");
            assert!(
                matches!(outcome, Ok(JobEvent::Finished { job: finished, .. }) if finished == job),
                "{outcome:?}"
            );

            let (subscribed, subscribed_rx) = mpsc::channel();
            let late = Arc::clone(&engine);
            std::thread::spawn(move || {
                let _ = subscribed.send(late.subscribe().is_ok());
            });
            assert_eq!(subscribed_rx.recv_timeout(Duration::from_secs(5)), Ok(true));

            // The terminal event still reaches the subscriber once it reads.
            let received: Vec<Event> = subscription.receiver.try_iter().collect();
            assert!(
                received.iter().any(|event| matches!(
                    event,
                    Event::Job(JobEvent::Finished { job: finished, .. }) if *finished == job
                )),
                "the terminal event was not delivered"
            );
            assert!(subscription.dropped.get() >= 1);
        }

        #[test]
        fn terminal_events_keep_only_the_service_retention_td127() {
            let observer = Observer {
                state: Mutex::new(EventState::default()),
                changed: Condvar::new(),
                next_subscriber: AtomicU64::new(1),
                external: None,
            };
            for id in 0..40 {
                observer.send(JobEvent::Finished {
                    job: JobId(id),
                    status: secs_types::ipc::JobStatus::Succeeded,
                    result: None,
                    error: None,
                });
            }
            let state = lock(&observer.state);
            assert_eq!(state.terminal.len(), 32);
            assert!(!state.terminal.contains_key(&JobId(7)));
            assert!(state.terminal.contains_key(&JobId(8)));
            assert!(state.terminal.contains_key(&JobId(39)));
        }
    }
}

#[cfg(feature = "engine")]
pub use engine::{Engine, EngineBuilder};

#[cfg(feature = "client")]
mod client {
    use std::fs;
    use std::io::Read;
    use std::net::{SocketAddr, TcpStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use secs_types::ipc::{ErrorCode, JobEvent, JobId, JobStatus, Request, Response};
    use secs_types::local_api::{self, Status};
    use serde::Deserialize;
    use serde_json::{Value, json};
    use tungstenite::client::ClientRequestBuilder;
    use tungstenite::protocol::WebSocket;
    use tungstenite::stream::MaybeTlsStream;

    use crate::queue::{self, Queued, WAIT_SLICE};
    use crate::{
        ApiError, Error, Event, Result, Secs, Subscription, SubscriptionCloser, WireError,
        unreadable,
    };

    const APP_IDENTIFIER: &str = "io.github.115dkk.secs2r";
    const BODY_LIMIT: u64 = 16 * 1024 * 1024;
    // The app answers on the loopback at once; this only bounds a server that hangs.
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
    /// The app answers a status only when it can read its session, which it
    /// holds while it opens or saves a project.
    const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
    /// What `wait_job` spends on finding the job at least, so that a caller
    /// with a shorter timeout is still told of a finished or unknown job.
    const LOOKUP_TIMEOUT: Duration = Duration::from_millis(500);
    /// How long a quiet event socket rests before it looks again for an event
    /// and for its closer's flag.
    const EVENT_POLL: Duration = Duration::from_millis(10);
    /// The reason of the `Closed` event a subscription ends with when its
    /// closer ended it.
    const CLOSED_BY_CALLER: &str = "subscription closed";

    #[derive(Deserialize)]
    struct WireEnvelope {
        ok: bool,
        data: Option<Value>,
        error: Option<Value>,
    }

    /// Blocking client for a running SECS 2R app's authenticated loopback API.
    #[derive(Clone)]
    pub struct Client {
        port: u16,
        token: String,
        agent: ureq::Agent,
    }

    impl std::fmt::Debug for Client {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter
                .debug_struct("Client")
                .field("port", &self.port)
                .field("token", &"<redacted>")
                .finish_non_exhaustive()
        }
    }

    impl Client {
        /// Creates a client for `127.0.0.1:port` with one bearer token.
        #[must_use]
        pub fn new(port: u16, token: impl Into<String>) -> Self {
            let config = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_connect(Some(HANDSHAKE_TIMEOUT))
                .proxy(None)
                .max_redirects(0)
                .build();
            Self {
                port,
                token: token.into(),
                agent: config.into(),
            }
        }

        /// Reads a bearer token from `path` and creates a client.
        pub fn from_token_file(port: u16, path: impl AsRef<Path>) -> Result<Self> {
            let token = fs::read_to_string(path.as_ref()).map_err(|error| {
                Error::Transport(format!(
                    "could not read token file {}: {error}",
                    path.as_ref().display()
                ))
            })?;
            Ok(Self::new(port, token.trim().to_owned()))
        }

        /// Returns the desktop app's default `local-api-token` path.
        ///
        /// The base is the platform configuration directory used by Tauri and
        /// the next component is the identifier `io.github.115dkk.secs2r` from
        /// `apps/secs2r/tauri.conf.json`.
        #[must_use]
        pub fn default_token_path() -> PathBuf {
            config_dir()
                .join(APP_IDENTIFIER)
                .join(local_api::TOKEN_FILE)
        }

        /// Sends an untyped request and returns the answer's `{"method", "data"}`
        /// object with every field as the app sent it.
        ///
        /// Error envelopes become [`Error::Api`], or [`Error::UnknownApi`] with
        /// a code this crate does not know.
        ///
        /// There is no time limit: requests such as `project_open` and
        /// `mdat_scan` answer when they are done.
        pub fn call_json(&self, request: Value) -> Result<Value> {
            let body = serde_json::to_vec(&request)
                .map_err(|error| Error::Protocol(format!("request JSON: {error}")))?;
            let text = self.post(local_api::CALL_PATH, &body)?;
            decode_envelope(&text)
        }

        /// Reads the aggregate state of the running app. An app that does not
        /// answer within ten seconds is an [`Error::Transport`].
        pub fn status(&self) -> Result<Status> {
            let status = self.status_json()?;
            Status::deserialize(&status)
                .map_err(|error| unreadable("status response", &error, library_version(&status)))
        }

        /// Reads the state like [`Client::status`] and returns it as JSON, with
        /// every field as the app sent it.
        pub fn status_json(&self) -> Result<Value> {
            self.status_within(STATUS_TIMEOUT)
        }

        fn status_within(&self, limit: Duration) -> Result<Value> {
            let text = self.get(local_api::STATUS_PATH, limit)?;
            serde_json::from_str(&text)
                .map_err(|error| Error::Protocol(format!("status response: {error}")))
        }

        fn connect(&self, limit: Duration) -> Result<TcpStream> {
            let address = SocketAddr::from(([127, 0, 0, 1], self.port));
            TcpStream::connect_timeout(&address, limit).map_err(socket_error)
        }

        /// Opens a blocking iterator over local-API WebSocket events. The app
        /// has `limit` to answer the upgrade.
        fn open_events(&self, stream: TcpStream, limit: Duration) -> Result<RawEvents> {
            let uri = format!("ws://127.0.0.1:{}{}", self.port, local_api::EVENTS_PATH)
                .parse()
                .map_err(|error| Error::Protocol(format!("event URL: {error}")))?;
            let request = ClientRequestBuilder::new(uri)
                .with_header("Authorization", format!("Bearer {}", self.token));
            // A server that accepts the connection but never answers the
            // upgrade must not hold the caller forever, so the handshake has a
            // time limit. The events themselves then wait as long as the
            // server is quiet; the closer ends that wait.
            stream.set_read_timeout(Some(limit)).map_err(socket_error)?;
            stream
                .set_write_timeout(Some(limit))
                .map_err(socket_error)?;
            let refusal = stream.try_clone().map_err(socket_error)?;
            let (socket, _) = tungstenite::client::client_with_config(
                request,
                MaybeTlsStream::Plain(stream),
                None,
            )
            .map_err(|error| match error {
                tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)) => {
                    refused_upgrade(*response, refusal)
                }
                tungstenite::HandshakeError::Failure(error) => Error::Transport(error.to_string()),
                tungstenite::HandshakeError::Interrupted(_) => {
                    Error::Transport("event socket handshake timed out".into())
                }
            })?;
            if let MaybeTlsStream::Plain(stream) = socket.get_ref() {
                stream.set_read_timeout(None).map_err(socket_error)?;
                stream.set_write_timeout(None).map_err(socket_error)?;
                // From here the socket does not block. A read blocked on a
                // quiet server could be ended only through the socket, and
                // neither way holds everywhere. On Windows shutting a socket
                // down is not sure to wake a blocked read (std's own test of
                // it, `close_read_wakes_up`, is off there), so the wait can
                // last until the server closes its side; and a receive that
                // times out leaves the connection in an indeterminate state
                // (Winsock, SO_RCVTIMEO). The reader looks again every
                // EVENT_POLL instead and ends on the closer's flag, with no
                // help from the server.
                stream.set_nonblocking(true).map_err(socket_error)?;
            }
            Ok(RawEvents {
                socket,
                closed: Arc::new(AtomicBool::new(false)),
                finished: false,
            })
        }

        /// Opens a bounded event subscription.
        pub fn subscribe(&self) -> Result<Subscription> {
            let started = Instant::now();
            let stream = self.connect(HANDSHAKE_TIMEOUT)?;
            self.subscribe_on(stream, time_left(started, HANDSHAKE_TIMEOUT))
        }

        fn subscribe_on(&self, stream: TcpStream, limit: Duration) -> Result<Subscription> {
            let events = self.open_events(stream, limit)?;
            let raw_closer = events.closer()?;
            let (sender, mut subscription) = queue::subscription();
            let queue_closer = subscription.closer.clone();
            subscription.closer = SubscriptionCloser::new(move || {
                queue_closer.close();
                raw_closer.close();
            });
            subscription.receiver.on_drop = Some(subscription.closer.clone());
            std::thread::spawn(move || pump(events, &sender));
            Ok(subscription)
        }

        /// Waits for a terminal event, or reports an unknown job or timeout.
        ///
        /// The event of a job that ended before this call has no `result`: the
        /// app's job list keeps none. For the result, subscribe before sending
        /// the request, or let [`call_and_wait`](crate::call_and_wait) do both.
        ///
        /// Looking the job up in the app may take up to half a second, even
        /// with a shorter `timeout`.
        pub fn wait_job(&self, job: JobId, timeout: Duration) -> Result<JobEvent> {
            let event = self
                .wait_job_json(job, timeout, &|| true)?
                .ok_or(Error::Timeout { job })?;
            JobEvent::deserialize(&event)
                .map_err(|error| unreadable("job event", &error, self.library_version()))
        }

        /// Waits like [`Client::wait_job`] and returns the event as JSON, with
        /// every field as the app sent it.
        ///
        /// `keep_waiting` is asked about ten times a second. When it says no the
        /// answer is `None`, and the job goes on.
        pub fn wait_job_json(
            &self,
            job: JobId,
            timeout: Duration,
            keep_waiting: &dyn Fn() -> bool,
        ) -> Result<Option<Value>> {
            let started = Instant::now();
            // On a thread of its own, because an app that holds its session
            // keeps this waiting too. A caller that leaves abandons the thread,
            // which ends when the app answers or the wait's own time is up.
            let (sender, found) = mpsc::channel();
            let client = self.clone();
            std::thread::spawn(move || {
                let _ = sender.send(client.look_up(started, timeout.max(LOOKUP_TIMEOUT), job));
            });
            let (subscription, status) = loop {
                match found.recv_timeout(WAIT_SLICE) {
                    Ok(found) => break found?,
                    Err(mpsc::RecvTimeoutError::Timeout) if keep_waiting() => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => return Ok(None),
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(Error::Transport("the job lookup stopped".into()));
                    }
                }
            };
            // Only the job itself is read: the rest of the status, other jobs
            // included, may hold values this crate does not know.
            let snapshot = status["jobs"]
                .as_array()
                .and_then(|jobs| jobs.iter().find(|item| item["job"] == job.0));
            let Some(snapshot) = snapshot else {
                return Err(Error::JobNotFound { job });
            };
            // A status this crate does not know is an end ([`JobStatus`]).
            let running = JobStatus::deserialize(&snapshot["status"])
                .is_ok_and(|status| !status.is_terminal());
            if !running {
                return Ok(Some(json!({
                    "event": "finished",
                    "job": job,
                    "status": snapshot["status"],
                    "result": null,
                    "error": snapshot["error"],
                })));
            }
            let mut asked = Instant::now();
            loop {
                let remaining = timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(Error::Timeout { job });
                }
                // The events of a busy job can keep every receive from timing out.
                if asked.elapsed() >= WAIT_SLICE {
                    if !keep_waiting() {
                        return Ok(None);
                    }
                    asked = Instant::now();
                }
                let slice = remaining.min(WAIT_SLICE);
                match subscription.receiver.recv_json_timeout(slice) {
                    Ok(mut event) if queue::ends(&event, job) => {
                        return Ok(Some(event["event"].take()));
                    }
                    Ok(event) if event["kind"] == "closed" => {
                        return Err(Error::Transport(format!(
                            "event stream closed: {}",
                            event["event"]["reason"].as_str().unwrap_or_default()
                        )));
                    }
                    Ok(_) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(Error::Transport("event stream closed".into()));
                    }
                }
            }
        }

        /// Subscribes, then reads the status, so that a job which ends in
        /// between is seen by one of the two. Both together take at most `limit`
        /// from `started`; an app that has not answered by then is a timeout of
        /// the wait for `job`.
        fn look_up(
            &self,
            started: Instant,
            limit: Duration,
            job: JobId,
        ) -> Result<(Subscription, Value)> {
            let left = || time_left(started, limit).min(HANDSHAKE_TIMEOUT);
            // An app that is not running is never a timeout, whatever time the
            // system took to say so: Windows tries a refused loopback
            // connection again for about two seconds.
            let stream = self.connect(left())?;
            self.subscribe_on(stream, left())
                .and_then(|subscription| {
                    let status = self.status_within(time_left(started, limit))?;
                    Ok((subscription, status))
                })
                .map_err(|error| {
                    if started.elapsed() >= limit {
                        Error::Timeout { job }
                    } else {
                        error
                    }
                })
        }

        fn get(&self, path: &str, limit: Duration) -> Result<String> {
            // ureq adds the limit to an Instant, which panics when the sum does
            // not fit; a limit that long is none.
            let limit = Instant::now().checked_add(limit).map(|_| limit);
            let response = self
                .agent
                .get(self.url(path))
                .config()
                .timeout_global(limit)
                .build()
                .header("Authorization", self.authorization())
                .header("Host", self.host())
                .call()
                .map_err(transport)?;
            read_response(response)
        }

        fn post(&self, path: &str, body: &[u8]) -> Result<String> {
            let response = self
                .agent
                .post(self.url(path))
                .header("Authorization", self.authorization())
                .header("Host", self.host())
                .header("Content-Type", "application/json")
                .send(body)
                .map_err(transport)?;
            read_response(response)
        }

        fn url(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }

        fn host(&self) -> String {
            format!("127.0.0.1:{}", self.port)
        }

        fn authorization(&self) -> String {
            format!("Bearer {}", self.token)
        }
    }

    impl Secs for Client {
        fn call_json(&self, request: Value) -> Result<Value> {
            Client::call_json(self, request)
        }

        fn call(&self, request: Request) -> Result<Response> {
            let value = serde_json::to_value(request)
                .map_err(|error| Error::Protocol(format!("request value: {error}")))?;
            let answer = self.call_json(value)?;
            Response::deserialize(&answer)
                .map_err(|error| unreadable("call response", &error, self.library_version()))
        }

        fn wait_job(&self, job: JobId, timeout: Duration) -> Result<JobEvent> {
            Client::wait_job(self, job, timeout)
        }

        fn wait_job_json(
            &self,
            job: JobId,
            timeout: Duration,
            keep_waiting: &dyn Fn() -> bool,
        ) -> Result<Option<Value>> {
            Client::wait_job_json(self, job, timeout, keep_waiting)
        }

        fn subscribe(&self) -> Result<Subscription> {
            Client::subscribe(self)
        }

        fn library_version(&self) -> Result<String> {
            library_version(&self.status_json()?)
        }
    }

    struct RawEvents {
        socket: WebSocket<MaybeTlsStream<TcpStream>>,
        /// Set by the closer; the reader ends at its next look.
        closed: Arc<AtomicBool>,
        finished: bool,
    }

    impl std::fmt::Debug for RawEvents {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter
                .debug_struct("RawEvents")
                .field("finished", &self.finished)
                .finish_non_exhaustive()
        }
    }

    impl RawEvents {
        fn closer(&self) -> Result<RawEventsCloser> {
            match self.socket.get_ref() {
                MaybeTlsStream::Plain(stream) => stream
                    .try_clone()
                    .map(|stream| RawEventsCloser {
                        stream,
                        closed: Arc::clone(&self.closed),
                    })
                    .map_err(socket_error),
                _ => Err(Error::Protocol(
                    "event socket is not a plain TCP stream".into(),
                )),
            }
        }
    }

    #[derive(Debug)]
    struct RawEventsCloser {
        stream: TcpStream,
        closed: Arc<AtomicBool>,
    }

    impl RawEventsCloser {
        /// Ends the reader through its flag, then tells the server by
        /// shutting the socket down.
        pub fn close(&self) {
            self.closed.store(true, Ordering::Release);
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
    }

    impl Iterator for RawEvents {
        type Item = Result<Queued>;

        fn next(&mut self) -> Option<Self::Item> {
            if self.finished {
                return None;
            }
            loop {
                let read = self.socket.read();
                if self.closed.load(Ordering::Acquire) {
                    // The caller ended the subscription: that is why the
                    // stream ends, whatever the socket said last.
                    self.finished = true;
                    return Some(Ok(closed(CLOSED_BY_CALLER)));
                }
                match read {
                    Ok(tungstenite::Message::Text(text)) => {
                        return Some(Ok(public_event(text.as_ref())));
                    }
                    Ok(tungstenite::Message::Close(frame)) => {
                        self.finished = true;
                        let reason = frame
                            .map(|frame| {
                                if u16::from(frame.code) == 1013 && frame.reason.is_empty() {
                                    "server closed a lagged subscription".to_owned()
                                } else {
                                    frame.reason.to_string()
                                }
                            })
                            .unwrap_or_else(|| "server closed the subscription".into());
                        return Some(Ok(closed(reason)));
                    }
                    Ok(_) => {}
                    // Nothing to read yet (a frame may be half arrived;
                    // tungstenite keeps what it has): rest, then look again.
                    Err(tungstenite::Error::Io(error))
                        if error.kind() == std::io::ErrorKind::WouldBlock =>
                    {
                        std::thread::sleep(EVENT_POLL);
                    }
                    Err(tungstenite::Error::ConnectionClosed) => {
                        self.finished = true;
                        return Some(Ok(closed("connection closed")));
                    }
                    Err(error) => {
                        self.finished = true;
                        return Some(Err(Error::Transport(error.to_string())));
                    }
                }
            }
        }
    }

    fn closed(reason: impl Into<String>) -> Queued {
        Queued::Event(Event::Closed {
            reason: reason.into(),
        })
    }

    /// Puts one text frame of the event socket in the shape an [`Event`]
    /// serializes to. The server writes the fields of `changed` and `lagged`
    /// beside `kind`, and the public shape has every payload under `event`; a
    /// kind this crate does not know follows the same rule.
    fn public_event(text: &str) -> Queued {
        let frame = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()));
        match frame {
            Value::Object(mut fields) if fields.get("kind").is_some_and(Value::is_string) => {
                if fields.contains_key("event") {
                    return Queued::Json(fields.into());
                }
                let kind = fields.shift_remove("kind");
                Queued::Json(json!({ "kind": kind, "event": fields }))
            }
            raw => Queued::Event(Event::Unrecognized { raw }),
        }
    }

    fn pump(events: impl Iterator<Item = Result<Queued>>, sender: &queue::EventSender) {
        for item in events {
            if !sender.push(item.unwrap_or_else(|error| closed(error.to_string()))) {
                return;
            }
        }
    }

    fn read_response(mut response: ureq::http::Response<ureq::Body>) -> Result<String> {
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_string();
        if !(200..300).contains(&status) {
            return Err(refusal(status, body.unwrap_or_default().as_bytes()));
        }
        body.map_err(transport)
    }

    fn socket_error(error: std::io::Error) -> Error {
        Error::Transport(format!("event socket: {error}"))
    }

    /// What is left of `limit` since `started`. The socket calls refuse a
    /// timeout of zero, so it is never quite used up.
    fn time_left(started: Instant, limit: Duration) -> Duration {
        limit
            .saturating_sub(started.elapsed())
            .max(Duration::from_millis(1))
    }

    fn transport(error: ureq::Error) -> Error {
        Error::Transport(match error {
            ureq::Error::Timeout(_) => "the app did not answer in time".into(),
            error => error.to_string(),
        })
    }

    /// The error of an answer with a failure status. The app explains itself in
    /// an error envelope, and `params.http_status` tells a wrong token from a
    /// malformed request, which have the same code. Any other body comes from
    /// something that is not the app.
    fn refusal(status: u16, body: &[u8]) -> Error {
        let error = serde_json::from_slice::<WireEnvelope>(body)
            .ok()
            .and_then(|envelope| api_error(&envelope.error?));
        let http_status = ("http_status".to_owned(), status.to_string());
        match error {
            Some(Error::Api(mut error)) => {
                error.params.extend([http_status]);
                Error::Api(error)
            }
            Some(Error::UnknownApi(mut error)) => {
                error.params.extend([http_status]);
                Error::UnknownApi(error)
            }
            _ => Error::Transport(format!("HTTP status {status}")),
        }
    }

    /// The error of a refused WebSocket upgrade. tungstenite hands over the
    /// part of the body that arrived with the head; `stream` has the rest.
    fn refused_upgrade(
        response: tungstenite::http::Response<Option<Vec<u8>>>,
        stream: TcpStream,
    ) -> Error {
        let status = response.status().as_u16();
        let length: u64 = response
            .headers()
            .get("content-length")
            .and_then(|length| length.to_str().ok()?.parse().ok())
            .unwrap_or(0);
        let mut body = response.into_body().unwrap_or_default();
        let missing = length.min(BODY_LIMIT).saturating_sub(body.len() as u64);
        // Whatever arrives before the socket's read timeout has to do.
        let _ = stream.take(missing).read_to_end(&mut body);
        refusal(status, &body)
    }

    fn decode_envelope(text: &str) -> Result<Value> {
        let envelope: WireEnvelope = serde_json::from_str(text)
            .map_err(|error| Error::Protocol(format!("call response: {error}")))?;
        let error = match (envelope.ok, envelope.data, envelope.error) {
            (true, Some(response), None) => return Ok(response),
            (false, None, Some(error)) => api_error(&error),
            _ => None,
        };
        Err(error.unwrap_or_else(|| {
            Error::Protocol("call response has an inconsistent envelope".into())
        }))
    }

    /// Reads the `error` object of an envelope; `None` when it has no code.
    fn api_error(error: &Value) -> Option<Error> {
        let code = error["code"].as_str()?;
        let detail = error["detail"].as_str().unwrap_or_default().to_owned();
        let params = error["params"].as_object().into_iter().flatten();
        let params = params
            .map(|(name, value)| {
                let text = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                (name.clone(), text)
            })
            .collect();
        let retryable = error["retryable"].as_bool().unwrap_or(false);
        let raw = Box::new(error.clone());
        Some(match ErrorCode::deserialize(&error["code"]) {
            Ok(code) => Error::Api(ApiError {
                code,
                detail,
                params,
                retryable,
                raw,
            }),
            Err(_) => Error::UnknownApi(WireError::new(
                code.to_owned(),
                detail,
                params,
                retryable,
                Some(raw),
            )),
        })
    }

    fn library_version(status: &Value) -> Result<String> {
        let version = status["library_version"].as_str().map(str::to_owned);
        version.ok_or_else(|| Error::Protocol("status response has no library_version".into()))
    }

    #[cfg(target_os = "windows")]
    fn config_dir() -> PathBuf {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .map(|home| home.join("AppData").join("Roaming"))
            })
            .unwrap_or_else(|| PathBuf::from("."))
    }

    #[cfg(target_os = "macos")]
    fn config_dir() -> PathBuf {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Library").join("Application Support"))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn config_dir() -> PathBuf {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|home| home.join(".config"))
            })
            .unwrap_or_else(|| PathBuf::from("."))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::net::TcpListener;

        /// A server that upgrades the connection and then neither sends, reads
        /// nor closes until the test lets go of it.
        fn mute_server() -> (u16, mpsc::Sender<()>, std::thread::JoinHandle<()>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let (release, held) = mpsc::channel::<()>();
            let server = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let socket = tungstenite::accept(stream).unwrap();
                let _ = held.recv();
                drop(socket);
            });
            (port, release, server)
        }

        /// On Windows the connection to a closed app can fail after a short
        /// wait's time is over. The caller has to hear that the app is gone, not
        /// that its job is slow.
        #[test]
        fn a_failed_connection_is_no_timeout_however_late_td280() {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let client = Client::new(listener.local_addr().unwrap().port(), "token");
            drop(listener);
            // The wait's time is over when the connection fails.
            let (started, limit) = (Instant::now(), Duration::ZERO);
            let found = client.look_up(started, limit, JobId(7));
            assert!(matches!(found, Err(Error::Transport(_))), "{found:?}");
        }

        #[test]
        fn closing_a_subscription_ends_its_reader_without_the_server() {
            let (port, release, server) = mute_server();
            let subscription = Client::new(port, "token").subscribe().unwrap();
            let closer = subscription.closer.clone();
            let (finished, waiting) = mpsc::channel();
            let reader = std::thread::spawn(move || {
                let last = subscription.receiver.recv();
                let _ = finished.send((last, subscription.receiver));
            });
            // By now the reader waits on a quiet stream.
            std::thread::sleep(Duration::from_millis(200));
            closer.close();
            // The server never lets go, so only the closer can end this wait;
            // the limit is wide for a runner that is slow to schedule threads.
            let (last, receiver) = waiting
                .recv_timeout(Duration::from_secs(10))
                .expect("closing must end the reader while the server still holds the connection");
            assert_eq!(
                last,
                Ok(Event::Closed {
                    reason: "subscription closed".into()
                })
            );
            // The thread that fed the receiver is gone as well.
            assert_eq!(
                receiver.recv_timeout(Duration::from_secs(10)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            reader.join().unwrap();
            let _ = release.send(());
            server.join().unwrap();
        }
    }
}

#[cfg(feature = "client")]
pub use client::Client;
