use std::any::Any;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use secs::types::ipc::JobId;
use secs::{Client, Engine, EngineBuilder, Error, Secs};
use serde_json::{Value, json};

static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);
static ENGINES: OnceLock<Mutex<HashMap<u64, Arc<Engine>>>> = OnceLock::new();
static CLIENTS: OnceLock<Mutex<HashMap<u64, Arc<Client>>>> = OnceLock::new();
static SUBSCRIPTIONS: OnceLock<Mutex<HashMap<u64, Arc<Mutex<Subscription>>>>> = OnceLock::new();
static RESULTS: OnceLock<Mutex<HashMap<u64, Arc<Vec<u8>>>>> = OnceLock::new();

macro_rules! success {
    ($data:expr) => {
        store_value(json!({ "ok": true, "data": $data }))
    };
}

struct Subscription {
    inner: secs::Subscription,
    closed: bool,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.inner.closer.close();
    }
}

pub(crate) fn guard<T>(operation: impl FnOnce() -> T, recover: impl FnOnce(String) -> T) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation)) {
        Ok(value) => value,
        Err(payload) => recover(panic_message(payload.as_ref())),
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

pub(crate) fn panic_result(detail: String) -> u64 {
    binding_error("internal", "native binding panicked", detail)
}

pub(crate) fn invalid_argument(detail: impl Into<String>) -> u64 {
    let detail = detail.into();
    binding_error("invalid_argument", &detail, &detail)
}

pub(crate) fn validate_pointer<T>(pointer: *const T, length: usize) -> Result<(), String> {
    if length > isize::MAX as usize {
        return Err(format!(
            "buffer length {length} exceeds the maximum supported length"
        ));
    }
    if pointer.is_null() && length != 0 {
        return Err(format!(
            "null pointer cannot describe a buffer of length {length}"
        ));
    }
    Ok(())
}

pub(crate) fn engine_new(path: &[u8]) -> u64 {
    let path = match std::str::from_utf8(path) {
        Ok(path) => path,
        Err(error) => return invalid_argument(format!("app settings path is not UTF-8: {error}")),
    };
    let engine = if path.is_empty() {
        EngineBuilder::default().build()
    } else {
        EngineBuilder::default()
            .app_settings_path(PathBuf::from(path))
            .build()
    };
    let handle = insert(engines(), Arc::new(engine));
    success!(json!({ "handle": handle }))
}

pub(crate) fn engine_free(handle: u64) {
    // Its own statement, so the table is open again while the engine ends.
    let removed = lock(engines()).remove(&handle);
    // Another thread's call can still hold the engine. Its jobs are cancelled
    // now and not when that call returns, which may be waiting for one of them.
    if let Some(Err(shared)) = removed.map(Arc::try_unwrap) {
        shared.service().shutdown(Duration::from_secs(3));
    }
}

pub(crate) fn engine_call(handle: u64, request: &[u8]) -> u64 {
    let engine = match get(engines(), handle) {
        Some(engine) => engine,
        None => return invalid_handle("engine", handle),
    };
    call_json(engine.as_ref(), request)
}

pub(crate) fn engine_wait_job(handle: u64, job_id: u64, timeout_ms: u64) -> u64 {
    engine_wait_job_while(handle, job_id, timeout_ms, &|| true)
}

fn engine_wait_job_while(
    handle: u64,
    job_id: u64,
    timeout_ms: u64,
    keep_waiting: &dyn Fn() -> bool,
) -> u64 {
    let engine = match get(engines(), handle) {
        Some(engine) => engine,
        None => return invalid_handle("engine", handle),
    };
    wait_job(engine.as_ref(), job_id, timeout_ms, keep_waiting)
}

fn wait_job(
    secs: &impl Secs,
    job_id: u64,
    timeout_ms: u64,
    keep_waiting: &dyn Fn() -> bool,
) -> u64 {
    match secs.wait_job_json(
        JobId(job_id),
        Duration::from_millis(timeout_ms),
        keep_waiting,
    ) {
        Ok(event) => success!(event),
        Err(error) => api_error(error),
    }
}

pub(crate) fn engine_subscribe(handle: u64) -> u64 {
    let engine = match get(engines(), handle) {
        Some(engine) => engine,
        None => return invalid_handle("engine", handle),
    };
    let inner = match engine.subscribe() {
        Ok(subscription) => subscription,
        Err(error) => return api_error(error),
    };
    let subscription = Subscription {
        inner,
        closed: false,
    };
    let handle = insert(subscriptions(), Arc::new(Mutex::new(subscription)));
    success!(json!({ "handle": handle }))
}

pub(crate) fn client_new(port: u16, token: &[u8], token_path: &[u8]) -> u64 {
    if !token.is_empty() && !token_path.is_empty() {
        return invalid_argument("token and token path are mutually exclusive");
    }
    let token = match std::str::from_utf8(token) {
        Ok(token) => token,
        Err(error) => return invalid_argument(format!("token is not UTF-8: {error}")),
    };
    let token_path = match std::str::from_utf8(token_path) {
        Ok(path) => path,
        Err(error) => return invalid_argument(format!("token path is not UTF-8: {error}")),
    };
    let client = if !token.is_empty() {
        Client::new(port, token)
    } else {
        let path = if token_path.is_empty() {
            Client::default_token_path()
        } else {
            PathBuf::from(token_path)
        };
        match Client::from_token_file(port, path) {
            Ok(client) => client,
            Err(error) => return api_error(error),
        }
    };
    let handle = insert(clients(), Arc::new(client));
    success!(json!({ "handle": handle }))
}

pub(crate) fn client_free(handle: u64) {
    remove(clients(), handle);
}

pub(crate) fn client_call(handle: u64, request: &[u8]) -> u64 {
    let client = match get(clients(), handle) {
        Some(client) => client,
        None => return invalid_handle("client", handle),
    };
    call_json(client.as_ref(), request)
}

fn call_json(secs: &impl Secs, request: &[u8]) -> u64 {
    let request = match serde_json::from_slice::<Value>(request) {
        Ok(request) => request,
        Err(error) => {
            return binding_error(
                "invalid_request",
                "request is not valid JSON",
                error.to_string(),
            );
        }
    };
    match secs.call_json(request) {
        Ok(response) => success!(response),
        Err(error) => api_error(error),
    }
}

pub(crate) fn client_wait_job(handle: u64, job_id: u64, timeout_ms: u64) -> u64 {
    let client = match get(clients(), handle) {
        Some(client) => client,
        None => return invalid_handle("client", handle),
    };
    wait_job(client.as_ref(), job_id, timeout_ms, &|| true)
}

pub(crate) fn client_status(handle: u64) -> u64 {
    let client = match get(clients(), handle) {
        Some(client) => client,
        None => return invalid_handle("client", handle),
    };
    match client.status_json() {
        Ok(status) => success!(status),
        Err(error) => api_error(error),
    }
}

pub(crate) fn client_events(handle: u64) -> u64 {
    let client = match get(clients(), handle) {
        Some(client) => client,
        None => return invalid_handle("client", handle),
    };
    let inner = match client.subscribe() {
        Ok(subscription) => subscription,
        Err(error) => return api_error(error),
    };
    let subscription = Subscription {
        inner,
        closed: false,
    };
    let handle = insert(subscriptions(), Arc::new(Mutex::new(subscription)));
    success!(json!({ "handle": handle }))
}

pub(crate) fn events_next(handle: u64, timeout_ms: u64) -> u64 {
    let subscription = match get(subscriptions(), handle) {
        Some(subscription) => subscription,
        None => return invalid_handle("subscription", handle),
    };
    let mut subscription = lock(&subscription);
    let dropped = subscription.inner.dropped.get();
    if subscription.closed {
        return success!(event_data(None, true, dropped));
    }
    let timeout = Duration::from_millis(timeout_ms);
    match subscription.inner.receiver.recv_json_timeout(timeout) {
        Ok(event) => success!(event_data(Some(event), false, dropped)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            success!(event_data(None, false, dropped))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            subscription.closed = true;
            success!(event_data(None, true, dropped))
        }
    }
}

fn event_data(event: Option<Value>, closed: bool, dropped: u64) -> Value {
    json!({ "event": event, "closed": closed, "dropped": dropped })
}

pub(crate) fn events_free(handle: u64) {
    remove(subscriptions(), handle);
}

pub(crate) fn result_len(handle: u64) -> usize {
    get(results(), handle).map_or(0, |bytes| bytes.len())
}

pub(crate) fn result_take(handle: u64, buffer: &mut [u8]) -> i32 {
    take_result(results(), handle, buffer)
}

fn take_result(table: &Mutex<HashMap<u64, Arc<Vec<u8>>>>, handle: u64, buffer: &mut [u8]) -> i32 {
    let mut results = lock(table);
    let Some(bytes) = results.get(&handle) else {
        return 1;
    };
    if buffer.len() < bytes.len() {
        return 2;
    }
    buffer[..bytes.len()].copy_from_slice(bytes);
    results.remove(&handle);
    0
}

pub(crate) fn result_free(handle: u64) {
    remove(results(), handle);
}

fn invalid_handle(kind: &str, handle: u64) -> u64 {
    let detail = format!("unknown or freed {kind} handle {handle}");
    binding_error("invalid_handle", &detail, &detail)
}

fn api_error(error: Error) -> u64 {
    store_value(json!({ "ok": false, "error": secs::WireError::from(&error) }))
}

fn binding_error(code: &str, message: &str, detail: impl Into<String>) -> u64 {
    store_value(json!({
        "ok": false,
        "error": {
            "code": code,
            "message": message,
            "detail": detail.into(),
            "params": {},
            "retryable": false
        }
    }))
}

fn store_value(value: Value) -> u64 {
    let bytes = serde_json::to_vec(&value).unwrap_or_else(|_| {
        br#"{"ok":false,"error":{"code":"internal","message":"could not encode result","detail":"JSON serialization failed","params":{},"retryable":false}}"#.to_vec()
    });
    store_result(results(), bytes)
}

fn store_result(table: &Mutex<HashMap<u64, Arc<Vec<u8>>>>, bytes: Vec<u8>) -> u64 {
    let mut results = lock(table);
    if results.len() >= 1024
        && let Some(oldest) = results.keys().copied().min()
    {
        results.remove(&oldest);
    }
    let handle = next_handle();
    results.insert(handle, Arc::new(bytes));
    handle
}

fn next_handle() -> u64 {
    loop {
        let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
        if handle != 0 {
            return handle;
        }
    }
}

fn insert<T>(table: &Mutex<HashMap<u64, Arc<T>>>, value: Arc<T>) -> u64 {
    let handle = next_handle();
    lock(table).insert(handle, value);
    handle
}

fn get<T>(table: &Mutex<HashMap<u64, Arc<T>>>, handle: u64) -> Option<Arc<T>> {
    lock(table).get(&handle).cloned()
}

fn remove<T>(table: &Mutex<HashMap<u64, Arc<T>>>, handle: u64) {
    // Two statements: in one, the value would end before the lock does.
    let removed = lock(table).remove(&handle);
    drop(removed);
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn engines() -> &'static Mutex<HashMap<u64, Arc<Engine>>> {
    ENGINES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn clients() -> &'static Mutex<HashMap<u64, Arc<Client>>> {
    CLIENTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn subscriptions() -> &'static Mutex<HashMap<u64, Arc<Mutex<Subscription>>>> {
    SUBSCRIPTIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn results() -> &'static Mutex<HashMap<u64, Arc<Vec<u8>>>> {
    RESULTS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(test)]
#[forbid(unsafe_code)]
mod tests {
    use std::fs;
    use std::net::TcpListener;
    use std::ptr;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    use super::*;

    static TEMP_ID: AtomicU64 = AtomicU64::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("secs-dotnet-sys-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).expect("create temporary directory");
            Self(path)
        }

        fn settings(&self) -> PathBuf {
            self.0.join("settings.json")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn take_json(handle: u64) -> Value {
        let length = result_len(handle);
        assert_ne!(length, 0);
        let mut bytes = vec![0; length];
        assert_eq!(result_take(handle, &mut bytes), 0);
        serde_json::from_slice(&bytes).expect("result JSON")
    }

    fn new_engine(temp: &TempDir) -> u64 {
        let settings = temp.settings();
        let path = settings.to_string_lossy();
        let result = take_json(engine_new(path.as_bytes()));
        result["data"]["handle"].as_u64().expect("engine handle")
    }

    #[test]
    fn results_table_is_capped_and_evicts_the_oldest_td205() {
        // Isolate the result table from the other ABI tests running in parallel.
        let table = Mutex::new(HashMap::new());
        let first = store_result(&table, br#"{"ok":true,"data":0}"#.to_vec());
        let mut newest = first;
        for _ in 0..1024 {
            newest = store_result(&table, br#"{"ok":true,"data":1024}"#.to_vec());
        }
        let mut buffer = [0; 64];
        // The result-copy ABI reports invalid handles with status 1, not JSON.
        assert_eq!(take_result(&table, first, &mut buffer), 1);
        assert_eq!(lock(&table).len(), 1024);
        assert_eq!(take_result(&table, newest, &mut buffer), 0);
        assert!(buffer.starts_with(br#"{"ok":true,"data":1024}"#));
    }

    /// Dropping an engine waits up to three seconds for its device and save
    /// jobs, and every other call of the table's handles needs the table.
    #[test]
    fn freeing_a_handle_leaves_the_table_open_while_its_value_ends_td322() {
        use std::sync::mpsc;

        struct SlowToEnd(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>);
        impl Drop for SlowToEnd {
            fn drop(&mut self) {
                self.0.send(()).unwrap();
                lock(&self.1).recv().unwrap();
            }
        }
        let (ending, ended) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let table = Mutex::new(HashMap::new());
        let handle = insert(&table, Arc::new(SlowToEnd(ending, Mutex::new(released))));
        let open = std::thread::scope(|scope| {
            scope.spawn(|| remove(&table, handle));
            ended.recv().unwrap();
            let open = table.try_lock().is_ok();
            release.send(()).unwrap();
            open
        });
        assert!(open, "the table was locked while the value ended");
    }

    #[test]
    fn unknown_engine_handle_is_an_error_and_free_is_a_no_op() {
        engine_free(u64::MAX);
        let result = take_json(engine_call(u64::MAX, br#"{"method":"bootstrap"}"#));
        assert_eq!(result["error"]["code"], "invalid_handle");
        assert!(
            result["error"]["detail"]
                .as_str()
                .unwrap()
                .contains("engine")
        );
    }

    /// Dispose promises to cancel the jobs, and another thread may be waiting
    /// for one of them (contract-04).
    #[test]
    fn freeing_an_engine_cancels_a_job_another_thread_waits_for() {
        use std::cell::Cell;
        use std::sync::mpsc;

        const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
        // Pause the export before it commits. The sample load uses its own UUIDs.
        let (exporting, export_entered) = mpsc::channel();
        let (resume_export, export_release) = mpsc::channel();
        let mut export_gate = Some((exporting, export_release));
        let mut next_uuid = 0;
        let temp = TempDir::new();
        let embedded = EngineBuilder::default()
            .app_settings_path(temp.settings())
            .uuid(Arc::new(Mutex::new(Box::new(move || {
                if let Some((entered, release)) = export_gate.take() {
                    entered.send(()).expect("report export entry");
                    release
                        .recv_timeout(Duration::from_secs(20))
                        .expect("release the export");
                }
                next_uuid += 1;
                Ok(next_uuid)
            }))))
            .build();
        let engine = insert(engines(), Arc::new(embedded));
        let ask = |method: &str, params: Value| {
            let request = json!({ "method": method, "params": params }).to_string();
            let reply = take_json(engine_call(engine, request.as_bytes()));
            assert_eq!(reply["ok"], true, "{method}: {reply}");
            reply["data"]["data"].clone()
        };
        let path = temp.0.join("room.secs").to_string_lossy().into_owned();
        ask(
            "project_new",
            json!({ "path": path, "preset": "2.0", "sub_count": 0, "sample": false, "tutorial": false }),
        );
        let load = ask("sample_load", json!({ "positions": 2 }));
        let loaded = take_json(engine_wait_job(
            engine,
            load["job"].as_u64().unwrap(),
            60_000,
        ));
        assert_eq!(loaded["data"]["status"], "succeeded", "{loaded}");
        let output = temp.0.join("export");
        let job = ask(
            "export",
            json!({ "kind": "before_after_mdat", "folder": output, "mdat_scope": "measurements" }),
        )["job"]
            .as_u64()
            .unwrap();
        export_entered
            .recv_timeout(HANDSHAKE_TIMEOUT)
            .expect("export reached the UUID source before commit");

        let (waiting, wait_entered) = mpsc::channel();
        let waited = std::thread::scope(|scope| {
            let waiter = scope.spawn(move || {
                let entered = Cell::new(Some(waiting));
                take_json(engine_wait_job_while(engine, job, 10_000, &|| {
                    if let Some(signal) = entered.take() {
                        signal
                            .send(())
                            .expect("report that the engine wait is active");
                    }
                    true
                }))
            });
            wait_entered
                .recv_timeout(HANDSHAKE_TIMEOUT)
                .expect("the waiter entered the engine wait");
            engine_free(engine);
            resume_export.send(()).expect("resume the cancelled export");
            waiter.join().unwrap()
        });
        assert_eq!(waited["data"]["status"], "cancelled", "{waited}");
        assert!(!output.exists(), "cancelled export created output");
    }

    #[test]
    fn pointer_validation_accepts_only_representable_buffers() {
        assert!(validate_pointer::<u8>(ptr::null(), 0).is_ok());
        assert!(validate_pointer::<u8>(ptr::null(), 5).is_err());
        let pointer = std::ptr::NonNull::<u8>::dangling().as_ptr();
        assert!(validate_pointer(pointer, isize::MAX as usize + 1).is_err());
    }

    #[test]
    fn invalid_json_is_an_invalid_request() {
        let temp = TempDir::new();
        let engine = new_engine(&temp);
        let result = take_json(engine_call(engine, b"not JSON"));
        assert_eq!(result["error"]["code"], "invalid_request");
        engine_free(engine);
    }

    #[test]
    fn bootstrap_reports_the_native_crate_version() {
        let temp = TempDir::new();
        let engine = new_engine(&temp);
        let result = take_json(engine_call(engine, br#"{"method":"bootstrap"}"#));
        assert_eq!(result["data"]["method"], "bootstrap");
        assert_eq!(result["data"]["data"]["version"], env!("CARGO_PKG_VERSION"));
        engine_free(engine);
    }

    #[test]
    fn fresh_engine_results_preserve_structured_api_error() {
        let temp = TempDir::new();
        let engine = new_engine(&temp);
        let result = take_json(engine_call(engine, br#"{"method":"results"}"#));
        assert_eq!(result["error"]["code"], "project_not_open");
        assert!(!result["error"]["message"].as_str().unwrap().is_empty());
        assert!(!result["error"]["detail"].as_str().unwrap().is_empty());
        engine_free(engine);
    }

    #[test]
    fn short_result_buffer_keeps_the_result() {
        let handle = success!(json!({ "answer": 42 }));
        let length = result_len(handle);
        assert!(length > 1);
        assert_eq!(result_take(handle, &mut [0]), 2);
        assert_eq!(result_len(handle), length);
        result_free(handle);
    }

    #[test]
    fn fresh_engine_subscription_times_out_without_closing() {
        let temp = TempDir::new();
        let engine = new_engine(&temp);
        let subscription_result = take_json(engine_subscribe(engine));
        let subscription = subscription_result["data"]["handle"].as_u64().unwrap();
        let result = take_json(events_next(subscription, 1));
        assert!(result["data"]["event"].is_null());
        assert_eq!(result["data"]["closed"], false);
        assert_eq!(result["data"]["dropped"], 0);
        events_free(subscription);
        engine_free(engine);
    }

    #[test]
    fn closed_port_client_call_is_a_transport_error_within_five_seconds() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let client_result = take_json(client_new(port, b"test", b""));
        let client = client_result["data"]["handle"].as_u64().unwrap();
        let started = Instant::now();
        let result = take_json(client_call(client, br#"{"method":"bootstrap"}"#));
        assert_eq!(result["error"]["code"], "transport_error");
        assert!(started.elapsed() < Duration::from_secs(5));
        client_free(client);
    }

    /// The app updates itself and an installed package does not, so a caller
    /// gets everything the app says as it was sent (audit #266 TD-271).
    #[test]
    fn client_answers_of_another_app_version_pass_unchanged_td271() {
        use std::io::{BufRead, BufReader, Read, Write};

        let status = json!({"library_version": "9.8.7", "jobs": [{"kind": "telepathy"}], "new": 1});
        let error = json!({"code": "quota_exceeded", "detail": "", "params": {"jobs": [7]},
                           "retryable": true, "retry_after_ms": 500});
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let answers = [
            status.clone(),
            json!({ "ok": false, "error": error.clone() }),
        ];
        let app = std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                // The whole request, which comes in more than one piece: Windows
                // resets a connection that is closed with data left to read, and
                // the client then loses the answer.
                let mut request = BufReader::new(&stream);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    request.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                request.read_exact(&mut vec![0; length]).unwrap();
                let body = answer.to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let client = take_json(client_new(port, b"test", b""));
        let client = client["data"]["handle"].as_u64().unwrap();
        assert_eq!(take_json(client_status(client))["data"], status);
        let refused = take_json(client_call(client, br#"{"method":"bootstrap"}"#));
        assert_eq!(refused["error"]["code"], "quota_exceeded");
        assert_eq!(refused["error"]["retryable"], true);
        assert_eq!(refused["error"]["params"], json!({"jobs": "[7]"}));
        assert_eq!(refused["error"]["raw"], error);
        client_free(client);
        app.join().unwrap();
    }

    #[test]
    fn guard_turns_a_panic_into_an_internal_error() {
        let result = guard(|| panic!("guard test panic"), panic_result);
        let result = take_json(result);
        assert_eq!(result["error"]["code"], "internal");
        assert!(
            result["error"]["detail"]
                .as_str()
                .unwrap()
                .contains("guard test panic")
        );
    }
}
