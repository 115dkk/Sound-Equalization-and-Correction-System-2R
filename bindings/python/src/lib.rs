#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyTimeoutError, PyValueError};
use pyo3::prelude::*;
use secs::types::ipc::JobId;
use secs::{
    Client as RustClient, DroppedEventCount, Engine as RustEngine, EngineBuilder,
    Error as RustError, Secs, SubscriptionCloser,
};
use serde_json::Value;

create_exception!(_secs2r, SecsError, PyException);

#[pyclass(name = "Engine", module = "secs2r._secs2r")]
struct Engine {
    /// `None` only while the object ends.
    inner: Option<RustEngine>,
}

impl Engine {
    fn inner(&self) -> &RustEngine {
        self.inner.as_ref().expect("the engine is there until drop")
    }
}

/// The end of an engine can wait seconds for its device and save jobs. Python
/// drops the object with the interpreter lock held, which would stop every
/// other thread for that long.
impl Drop for Engine {
    fn drop(&mut self) {
        let inner = self.inner.take();
        Python::try_attach(|py| py.detach(|| drop(inner)));
    }
}

#[pymethods]
impl Engine {
    #[new]
    #[pyo3(signature = (app_settings_path=None))]
    fn new(app_settings_path: Option<PathBuf>) -> Self {
        let builder = EngineBuilder::default();
        let inner = match app_settings_path {
            Some(path) => builder.app_settings_path(path).build(),
            None => builder.build(),
        };
        Self { inner: Some(inner) }
    }

    fn call(&self, py: Python<'_>, request: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let request = python_to_json(py, request)?;
        call_json(py, self.inner(), request)
    }

    fn wait_job(&self, py: Python<'_>, job_id: u64, timeout: f64) -> PyResult<Py<PyAny>> {
        wait_job(py, self.inner(), job_id, timeout)
    }

    #[pyo3(signature = (timeout=None))]
    fn events(&self, py: Python<'_>, timeout: Option<f64>) -> PyResult<Events> {
        let timeout = event_timeout(timeout)?;
        let subscription = self
            .inner()
            .subscribe()
            .map_err(|error| secs_error(py, error))?;
        Ok(Events::new(subscription, timeout))
    }
}

#[pyclass(name = "_Events", module = "secs2r._secs2r")]
struct Events {
    receiver: EventReceiver,
    dropped: DroppedEventCount,
    closer: SubscriptionCloser,
}

impl Events {
    fn new(subscription: secs::Subscription, timeout: Option<Duration>) -> Self {
        Self {
            receiver: EventReceiver::new(subscription.receiver, timeout),
            dropped: subscription.dropped,
            closer: subscription.closer,
        }
    }
}

#[pymethods]
impl Events {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn dropped_events(&self) -> u64 {
        self.dropped.get()
    }

    fn __next__(&self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        match self.receiver.next(py) {
            Ok(Some(event)) => json_to_python(py, &event).map(Some),
            Ok(None) => {
                self.close();
                Ok(None)
            }
            Err(error) => {
                self.close();
                Err(error)
            }
        }
    }

    fn close(&self) {
        self.closer.close();
        self.receiver.close();
    }

    #[getter]
    fn closed(&self) -> bool {
        self.receiver.closed.load(Ordering::Acquire)
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        self.close();
    }
}

#[pyclass(name = "Client", module = "secs2r._secs2r")]
struct Client {
    inner: RustClient,
}

#[pymethods]
impl Client {
    #[new]
    #[pyo3(signature = (port=4712, token=None, token_path=None))]
    fn new(
        py: Python<'_>,
        port: u16,
        token: Option<String>,
        token_path: Option<PathBuf>,
    ) -> PyResult<Self> {
        if token.is_some() && token_path.is_some() {
            return Err(PyValueError::new_err(
                "token and token_path are mutually exclusive",
            ));
        }
        let inner = if let Some(token) = token {
            RustClient::new(port, token)
        } else {
            let path = token_path.unwrap_or_else(RustClient::default_token_path);
            py.detach(|| RustClient::from_token_file(port, path))
                .map_err(|error| secs_error(py, error))?
        };
        Ok(Self { inner })
    }

    fn call(&self, py: Python<'_>, request: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let request = python_to_json(py, request)?;
        call_json(py, &self.inner, request)
    }

    fn wait_job(&self, py: Python<'_>, job_id: u64, timeout: f64) -> PyResult<Py<PyAny>> {
        wait_job(py, &self.inner, job_id, timeout)
    }

    fn status(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let status = py
            .detach(|| self.inner.status_json())
            .map_err(|error| secs_error(py, error))?;
        json_to_python(py, &status)
    }

    #[pyo3(signature = (timeout=None))]
    fn events(&self, py: Python<'_>, timeout: Option<f64>) -> PyResult<Events> {
        let timeout = event_timeout(timeout)?;
        let subscription = py
            .detach(|| self.inner.subscribe())
            .map_err(|error| secs_error(py, error))?;
        Ok(Events::new(subscription, timeout))
    }
}

fn call_json(py: Python<'_>, secs: &(impl Secs + Sync), request: Value) -> PyResult<Py<PyAny>> {
    let response = py
        .detach(|| secs.call_json(request))
        .map_err(|error| secs_error(py, error))?;
    json_to_python(py, &response)
}

fn wait_job(
    py: Python<'_>,
    secs: &(impl Secs + Sync),
    job_id: u64,
    timeout: f64,
) -> PyResult<Py<PyAny>> {
    let timeout = event_timeout(Some(timeout))?.expect("explicit timeout");
    let (event, raised) = py.detach(|| {
        // What a signal handler raised: `KeyboardInterrupt` for Ctrl-C.
        let raised = RefCell::new(None);
        let keep_waiting = || match Python::try_attach(|py| py.check_signals()) {
            Some(Ok(())) => true,
            Some(Err(error)) => {
                raised.replace(Some(error));
                false
            }
            // The interpreter is shutting down.
            None => false,
        };
        let event = secs.wait_job_json(JobId(job_id), timeout, &keep_waiting);
        (event, raised.into_inner())
    });
    if let Some(error) = raised {
        return Err(error);
    }
    match event.map_err(|error| secs_error(py, error))? {
        Some(event) => json_to_python(py, &event),
        None => Ok(py.None()),
    }
}

fn event_timeout(timeout: Option<f64>) -> PyResult<Option<Duration>> {
    timeout
        .map(|seconds| {
            Duration::try_from_secs_f64(seconds)
                .map_err(|error| PyValueError::new_err(format!("invalid timeout: {error}")))
        })
        .transpose()
}

struct EventReceiver {
    receiver: Mutex<Option<secs::EventReceiver>>,
    closed: AtomicBool,
    timeout: Option<Duration>,
}

impl EventReceiver {
    fn new(receiver: secs::EventReceiver, timeout: Option<Duration>) -> Self {
        Self {
            receiver: Mutex::new(Some(receiver)),
            closed: AtomicBool::new(false),
            timeout,
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.receiver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
    }

    fn next(&self, py: Python<'_>) -> PyResult<Option<Value>> {
        let started = Instant::now();
        loop {
            py.check_signals()?;
            if self.closed.load(Ordering::Acquire) {
                return Ok(None);
            }
            let remaining = self
                .timeout
                .map(|timeout| timeout.saturating_sub(started.elapsed()));
            let poll = remaining
                .unwrap_or(Duration::from_millis(100))
                .min(Duration::from_millis(100));
            let result = py.detach(|| {
                let receiver = self
                    .receiver
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                receiver
                    .as_ref()
                    .map(|receiver| receiver.recv_json_timeout(poll))
            });
            py.check_signals()?;
            if self.closed.load(Ordering::Acquire) {
                return Ok(None);
            }
            match result {
                Some(Ok(event)) => return Ok(Some(event)),
                Some(Err(mpsc::RecvTimeoutError::Timeout))
                    if self
                        .timeout
                        .is_none_or(|timeout| started.elapsed() < timeout) => {}
                Some(Err(mpsc::RecvTimeoutError::Timeout)) => {
                    return Err(PyTimeoutError::new_err("event wait timed out"));
                }
                _ => {
                    self.close();
                    return Ok(None);
                }
            }
        }
    }
}

// The stdlib JSON round trip keeps Python on the same wire contract as the
// Rust API without adding another Python/Rust conversion dependency.
fn python_to_json(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<Value> {
    let json = py.import("json")?;
    let text: String = json.call_method1("dumps", (value,))?.extract()?;
    serde_json::from_str(&text)
        .map_err(|error| PyValueError::new_err(format!("request is not valid JSON: {error}")))
}

fn json_to_python(py: Python<'_>, value: &Value) -> PyResult<Py<PyAny>> {
    let loads = py.import("json")?.getattr("loads")?;
    Ok(loads.call1((value.to_string(),))?.unbind())
}

fn secs_error(py: Python<'_>, error: RustError) -> PyErr {
    let wire = secs::WireError::from(&error);
    let message = wire.message;
    let exception = SecsError::new_err(message.clone());
    let value = exception.value(py);
    if let Err(error) = value.setattr("code", wire.code) {
        return error;
    }
    if let Err(error) = value.setattr("message", message) {
        return error;
    }
    if let Err(error) = value.setattr("detail", wire.detail) {
        return error;
    }
    if let Err(error) = value.setattr("params", wire.params) {
        return error;
    }
    if let Err(error) = value.setattr("retryable", wire.retryable) {
        return error;
    }
    let raw = match wire.raw {
        Some(raw) => json_to_python(py, &raw),
        None => Ok(py.None()),
    };
    if let Err(error) = raw.and_then(|raw| value.setattr("raw", raw)) {
        return error;
    }
    exception
}

#[pymodule]
fn _secs2r(py: Python<'_>, module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    module.add("SecsError", py.get_type::<SecsError>())?;
    module.add_class::<Engine>()?;
    module.add_class::<Events>()?;
    module.add_class::<Client>()?;
    Ok(())
}
