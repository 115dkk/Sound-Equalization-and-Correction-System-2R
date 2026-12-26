//! Windows managed-host boundary: service control, named pipes, process launch,
//! elevation, and file notification. Non-Windows functions return typed stubs.

use std::path::Path;
use std::time::Duration;

use secs_types::ipc::{ErrorCode, HostRequest, HostResponse, IpcError, ServiceState};

pub const SERVICE_NAME: &str = "SECS2RHost";
pub const SERVICE_DISPLAY_NAME: &str = "SECS 2R Host";
pub const DEFAULT_PIPE_NAME: &str = r"\\.\pipe\secs2r-host";
pub const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GRGW;;;IU)";
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
pub const PIPE_TIMEOUT: Duration = Duration::from_secs(5);
/// `params.reason` when nobody is signed in to the session a call named.
pub const NO_SESSION_REASON: &str = "no_session";
/// How long a client waits for the service's answer once its request is
/// written. Some requests work for seconds first: taking over a busy port
/// waits up to 5 s for the old CamillaDSP to exit before the service starts
/// its own, so the 5 s of [`PIPE_TIMEOUT`] made every takeover time out.
pub const PIPE_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(any(target_os = "windows", test))]
fn ipc_error(detail: impl Into<String>) -> IpcError {
    IpcError::new(ErrorCode::ApplyFailed, detail)
}

/// A failure to open a session's user token. `reason` is `no_session` when
/// Windows says that nobody is signed in there: the caller then waits for a
/// logon instead of counting a failed start.
#[cfg(any(target_os = "windows", test))]
fn session_token_error(operation: &str, error: &std::io::Error) -> IpcError {
    const ERROR_NO_TOKEN: i32 = 1008;
    const ERROR_CTX_WINSTATION_NOT_FOUND: i32 = 7022;

    let failure = ipc_error(format!("{operation}: {error}"));
    match error.raw_os_error() {
        Some(ERROR_NO_TOKEN | ERROR_CTX_WINSTATION_NOT_FOUND) => {
            failure.with_param("reason", NO_SESSION_REASON)
        }
        _ => failure,
    }
}

#[cfg(not(target_os = "windows"))]
fn unsupported(operation: &str) -> IpcError {
    IpcError::new(
        ErrorCode::Unsupported,
        format!("{operation} is available only on Windows"),
    )
}

#[cfg(any(target_os = "windows", test))]
fn frame<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, IpcError> {
    let payload = serde_json::to_vec(value).map_err(|error| ipc_error(error.to_string()))?;
    if payload.len() > MAX_MESSAGE_BYTES {
        return Err(IpcError::new(
            ErrorCode::InvalidRequest,
            "managed-host message exceeds 1 MiB",
        ));
    }
    let length = u32::try_from(payload.len()).map_err(|_| {
        IpcError::new(
            ErrorCode::InvalidRequest,
            "managed-host message is too large",
        )
    })?;
    let mut framed = Vec::with_capacity(4 + payload.len());
    framed.extend_from_slice(&length.to_le_bytes());
    framed.extend_from_slice(&payload);
    Ok(framed)
}

#[cfg(any(target_os = "windows", test))]
fn parse_frame<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, IpcError> {
    if bytes.len() < 4 {
        return Err(IpcError::new(
            ErrorCode::InvalidRequest,
            "managed-host frame has no complete length prefix",
        ));
    }
    let length = u32::from_le_bytes(bytes[..4].try_into().expect("four bytes")) as usize;
    if length > MAX_MESSAGE_BYTES {
        return Err(IpcError::new(
            ErrorCode::InvalidRequest,
            "managed-host message exceeds 1 MiB",
        ));
    }
    if bytes.len() != 4 + length {
        return Err(IpcError::new(
            ErrorCode::InvalidRequest,
            "managed-host frame length does not match its payload",
        ));
    }
    serde_json::from_slice(&bytes[4..]).map_err(|error| {
        IpcError::new(
            ErrorCode::InvalidRequest,
            format!("managed-host message is not valid JSON: {error}"),
        )
    })
}

/// The answer to one complete frame. A request this service does not know is
/// refused in words: a pipe closed without an answer looks to its client like
/// a service that hangs.
#[cfg(any(target_os = "windows", test))]
fn answer(request: &[u8], handler: impl FnOnce(HostRequest) -> HostResponse) -> HostResponse {
    match parse_frame(request) {
        Ok(request) => handler(request),
        Err(error) => HostResponse::Error(error),
    }
}

#[cfg(any(target_os = "windows", test))]
fn read_frame(
    mut read: impl FnMut(&mut [u8]) -> Result<usize, IpcError>,
) -> Result<Vec<u8>, IpcError> {
    let mut header = [0_u8; 4];
    read_exact(&mut read, &mut header)?;
    let length = u32::from_le_bytes(header) as usize;
    if length > MAX_MESSAGE_BYTES {
        return Err(IpcError::new(
            ErrorCode::InvalidRequest,
            "managed-host message exceeds 1 MiB",
        ));
    }
    let mut framed = Vec::with_capacity(4 + length);
    framed.extend_from_slice(&header);
    framed.resize(4 + length, 0);
    read_exact(&mut read, &mut framed[4..])?;
    Ok(framed)
}

#[cfg(any(target_os = "windows", test))]
fn read_exact(
    read: &mut impl FnMut(&mut [u8]) -> Result<usize, IpcError>,
    mut destination: &mut [u8],
) -> Result<(), IpcError> {
    while !destination.is_empty() {
        let count = read(destination)?;
        if count == 0 {
            return Err(ipc_error(
                "managed-host pipe closed before the frame was complete",
            ));
        }
        let (_, remaining) = destination.split_at_mut(count.min(destination.len()));
        destination = remaining;
    }
    Ok(())
}

/// Identity Windows reports for one named-pipe client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipeClientIdentity {
    pub process_id: u32,
    pub session_id: u32,
}

/// One managed-host pipe instance retained across accept polls.
#[cfg(windows)]
#[derive(Debug)]
pub struct PipeServerSlot {
    server: win_custody::PipeServer,
}

#[cfg(windows)]
fn pipe_security_descriptor() -> Result<&'static win_custody::SecurityDescriptor, IpcError> {
    static DESCRIPTOR: std::sync::OnceLock<Result<win_custody::SecurityDescriptor, String>> =
        std::sync::OnceLock::new();
    DESCRIPTOR
        .get_or_init(|| {
            win_custody::SecurityDescriptor::from_sddl(PIPE_SDDL).map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| ipc_error(format!("pipe security descriptor: {error}")))
}

#[cfg(windows)]
impl PipeServerSlot {
    pub fn create(pipe_name: &str) -> Result<Self, IpcError> {
        let server = win_custody::PipeServer::create(
            pipe_name,
            win_custody::PipeDirection::Duplex,
            pipe_security_descriptor()?,
        )
        .map_err(|error| ipc_error(format!("create managed-host pipe: {error}")))?;
        Ok(Self { server })
    }
}

/// Serves one pipe connection. `Ok(false)` means no client arrived before
/// `accept_timeout`; callers use a short timeout to poll their stop signal.
#[cfg(windows)]
pub fn pipe_server(
    slot: &mut PipeServerSlot,
    accept_timeout: Duration,
    handler: impl FnOnce(PipeClientIdentity, HostRequest) -> HostResponse,
) -> Result<bool, IpcError> {
    use win_custody::{PipeError, PipeWait};

    match slot.server.connect(&PipeWait::within(accept_timeout)) {
        Ok(()) => {}
        Err(PipeError::TimedOut) => return Ok(false),
        Err(error) => return Err(ipc_error(format!("accept managed-host pipe: {error}"))),
    }
    let served: Result<(), IpcError> = (|| {
        let process_id = slot
            .server
            .client_process_id()
            .map_err(|error| ipc_error(format!("identify managed-host client: {error}")))?;
        let session_id = win_custody::process_session_id(process_id)
            .map_err(|error| ipc_error(format!("identify managed-host client session: {error}")))?;
        let identity = PipeClientIdentity {
            process_id,
            session_id,
        };
        let request_wait = PipeWait::within(PIPE_TIMEOUT);
        let request_bytes = read_frame(|buffer| {
            slot.server
                .read(buffer, &request_wait)
                .map_err(|error| ipc_error(format!("read managed-host request: {error}")))
        })?;
        let response = frame(&answer(&request_bytes, |request| {
            handler(identity, request)
        }))?;
        let response_wait = PipeWait::within(PIPE_RESPONSE_TIMEOUT);
        slot.server
            .write_all(&response, &response_wait)
            .map_err(|error| ipc_error(format!("write managed-host response: {error}")))?;
        // DisconnectNamedPipe discards unread bytes. Wait until the client has
        // read the response and closed its handle before reusing this instance.
        let mut trailing = [0_u8; 1];
        let _ = slot
            .server
            .read(&mut trailing, &PipeWait::within(PIPE_TIMEOUT));
        Ok(())
    })();
    let disconnected = slot
        .server
        .disconnect()
        .map_err(|error| ipc_error(format!("disconnect managed-host pipe: {error}")));
    served?;
    disconnected?;
    Ok(true)
}

#[cfg(not(target_os = "windows"))]
#[derive(Debug)]
pub struct PipeServerSlot;

#[cfg(not(target_os = "windows"))]
impl PipeServerSlot {
    pub fn create(_pipe_name: &str) -> Result<Self, IpcError> {
        Err(unsupported("managed-host pipe server"))
    }
}

#[cfg(not(target_os = "windows"))]
pub fn pipe_server(
    _slot: &mut PipeServerSlot,
    _accept_timeout: Duration,
    _handler: impl FnOnce(PipeClientIdentity, HostRequest) -> HostResponse,
) -> Result<bool, IpcError> {
    Err(unsupported("managed-host pipe server"))
}

/// The PID listening on TCP `port` of 127.0.0.1 or every IPv4 address, read
/// from `netstat -ano -p TCP`. Only the address columns are matched (a
/// listener's foreign address is `0.0.0.0:0`); the state column is
/// translated on localized Windows.
#[cfg(any(target_os = "windows", test))]
pub fn listener_pid_from_netstat(text: &str, port: u16) -> Option<u32> {
    let wanted = [format!("127.0.0.1:{port}"), format!("0.0.0.0:{port}")];
    text.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 4
            || !fields[0].eq_ignore_ascii_case("TCP")
            || !wanted.iter().any(|address| address == fields[1])
            || fields[2] != "0.0.0.0:0"
        {
            return None;
        }
        fields.last()?.parse().ok()
    })
}

/// The PID listening on TCP `port`, from netstat. A connect probe cannot
/// tell: Windows retries a refused loopback SYN for about two seconds, so a
/// free port and a hung listener both time out under a short deadline.
#[cfg(windows)]
pub fn tcp_listener_pid(port: u16) -> Result<Option<u32>, IpcError> {
    use std::process::Stdio;

    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let netstat = std::path::PathBuf::from(root)
        .join("System32")
        .join("NETSTAT.EXE");
    let output = crate::process::hidden_command(&netstat)
        .args(["-ano", "-p", "TCP"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| ipc_error(format!("run {}: {error}", netstat.display())))?;
    Ok(listener_pid_from_netstat(
        &String::from_utf8_lossy(&output.stdout),
        port,
    ))
}

/// What [`terminate_camilla_listener`] found on the port.
#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListenerOutcome {
    /// The CamillaDSP with this PID was ended.
    Terminated(u32),
    /// netstat showed no listener on the port.
    NotFound,
    /// Another program listens there; it is left alone.
    NotCamilla { pid: u32, image: String },
}

/// Ends the process listening on `port` if, and only if, its image is
/// `camilladsp.exe` (maintainer's decision, 2026-10-30: a CamillaDSP that
/// ignored `Exit` keeps the port, as 4.1.3 does when a capture thread
/// blocks).
#[cfg(windows)]
pub fn terminate_camilla_listener(port: u16) -> Result<ListenerOutcome, IpcError> {
    let Some(pid) = tcp_listener_pid(port)? else {
        return Ok(ListenerOutcome::NotFound);
    };
    let process = win_custody::Process::open(pid, win_custody::ProcessAccess::Terminate)
        .map_err(|error| ipc_error(format!("open port {port} owner {pid}: {error}")))?;
    let image = process
        .image_path()
        .map_err(|error| ipc_error(format!("read port {port} owner {pid} image: {error}")))?;
    let is_camilla = image
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("camilladsp.exe"));
    if !is_camilla {
        return Ok(ListenerOutcome::NotCamilla {
            pid,
            image: image.display().to_string(),
        });
    }
    process
        .terminate(1)
        .map_err(|error| ipc_error(format!("terminate CamillaDSP {pid}: {error}")))?;
    let _ = process.wait(Some(Duration::from_secs(5)));
    Ok(ListenerOutcome::Terminated(pid))
}

#[cfg(windows)]
fn verify_managed_service_server(process_id: u32) -> Result<(), IpcError> {
    let session_id = win_custody::process_session_id(process_id)
        .map_err(|error| ipc_error(format!("identify managed-host server session: {error}")))?;
    if session_id != 0 {
        return Err(ipc_error(format!(
            "pipe server process {process_id} is not the managed service (session {session_id})"
        )));
    }

    let process = win_custody::Process::open(process_id, win_custody::ProcessAccess::QueryLimited)
        .map_err(|error| ipc_error(format!("open managed-host server {process_id}: {error}")))?;
    let image = process.image_path().map_err(|error| {
        ipc_error(format!(
            "read managed-host server {process_id} image: {error}"
        ))
    })?;
    let program_files = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .ok_or_else(|| ipc_error("ProgramW6432 and ProgramFiles are unavailable"))?;
    let expected = Path::new(&program_files)
        .join("SECS 2R Host")
        .join("secs2r-host.exe");
    let normalized = |path: &Path| {
        path.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    if normalized(&image) != normalized(&expected) {
        return Err(ipc_error(format!(
            "pipe server process {process_id} is not the managed service (image {})",
            image.display()
        )));
    }
    Ok(())
}

/// Makes one request and reads one response from the default host pipe.
pub fn pipe_call(request: &HostRequest) -> Result<HostResponse, IpcError> {
    pipe_call_at(DEFAULT_PIPE_NAME, request)
}

/// Makes one request against an explicitly injected pipe name.
#[cfg(windows)]
pub fn pipe_call_at(pipe_name: &str, request: &HostRequest) -> Result<HostResponse, IpcError> {
    pipe_call_at_impl(pipe_name, request, true)
}

#[cfg(all(target_os = "windows", test))]
fn pipe_call_at_unchecked(
    pipe_name: &str,
    request: &HostRequest,
) -> Result<HostResponse, IpcError> {
    pipe_call_at_impl(pipe_name, request, false)
}

#[cfg(windows)]
fn pipe_call_at_impl(
    pipe_name: &str,
    request: &HostRequest,
    verify_server: bool,
) -> Result<HostResponse, IpcError> {
    use std::time::Instant;
    use win_custody::{PipeAccess, PipeClient, PipeWait};

    let deadline = Instant::now() + PIPE_TIMEOUT;
    let request = frame(request)?;
    // A server that hangs up before it answers is usually a service that
    // restarts, for an update or after an error; the pipe it opens next can
    // serve the request.
    // Only those attempts are made again: a failed write, or a pipe that ends
    // before the first response byte.
    loop {
        let client = PipeClient::open(
            pipe_name,
            PipeAccess::ReadWrite,
            deadline,
            Duration::from_millis(10),
        )
        .map_err(|error| ipc_error(format!("open managed-host pipe: {error}")))?;
        let server_process_id = client
            .server_process_id()
            .map_err(|error| ipc_error(format!("identify managed-host server: {error}")))?;
        if verify_server {
            verify_managed_service_server(server_process_id)?;
        }
        let wait = PipeWait::until(deadline);
        if let Err(error) = client.write_all(&request, &wait) {
            if Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            return Err(ipc_error(format!("write managed-host request: {error}")));
        }
        let answer_wait = PipeWait::until(Instant::now() + PIPE_RESPONSE_TIMEOUT);
        let mut received = 0;
        let response = read_frame(|buffer| {
            let count = client
                .read(buffer, &answer_wait)
                .map_err(|error| ipc_error(format!("read managed-host response: {error}")))?;
            received += count;
            Ok(count)
        });
        match response {
            Ok(response) => return parse_frame(&response),
            Err(_) if received == 0 && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn pipe_call_at(_pipe_name: &str, _request: &HostRequest) -> Result<HostResponse, IpcError> {
    Err(unsupported("managed-host pipe client"))
}

#[cfg(windows)]
#[derive(Debug)]
pub struct ManagedChild {
    process: win_custody::Process,
    job: win_custody::Job,
}

#[cfg(windows)]
impl ManagedChild {
    pub fn pid(&self) -> Result<u32, IpcError> {
        self.process
            .pid()
            .map_err(|error| ipc_error(format!("read CamillaDSP process ID: {error}")))
    }

    /// Waits for process exit and returns its exit code, or `None` on timeout.
    pub fn wait(&self, timeout: Duration) -> Result<Option<u32>, IpcError> {
        use win_custody::WaitOutcome;
        match self
            .process
            .wait(Some(timeout))
            .map_err(|error| ipc_error(format!("wait for CamillaDSP: {error}")))?
        {
            WaitOutcome::TimedOut => Ok(None),
            WaitOutcome::Signaled | WaitOutcome::Abandoned => self
                .process
                .exit_code()
                .map_err(|error| ipc_error(format!("read CamillaDSP exit code: {error}"))),
        }
    }

    pub fn stop(self) -> Result<(), IpcError> {
        self.job
            .terminate(0)
            .map_err(|error| ipc_error(format!("stop CamillaDSP job: {error}")))
    }
}

#[cfg(not(target_os = "windows"))]
#[derive(Debug)]
pub struct ManagedChild;

/// Launches CamillaDSP in the active console user's session and assigns it to a
/// kill-on-close job before its first instruction runs.
#[cfg(windows)]
pub fn launch_camilla(
    executable: &Path,
    config: &Path,
    port: u16,
    session: u32,
) -> Result<ManagedChild, IpcError> {
    use win_custody::{Job, JobLimits, Launch, PrimaryToken};

    let token = PrimaryToken::for_session_user(session)
        .map_err(|error| session_token_error("open active session token", &error))?;
    let job = Job::create(&JobLimits::new().kill_on_close(true))
        .map_err(|error| ipc_error(format!("create CamillaDSP job: {error}")))?;
    let process = Launch::new(executable)
        .args([
            "-p".into(),
            port.to_string().into(),
            "-a".into(),
            "127.0.0.1".into(),
            config.as_os_str().to_owned(),
        ])
        .as_user(&token)
        .desktop(r"winsta0\default")
        .spawn_in_job(&job)
        .map_err(|error| ipc_error(format!("launch CamillaDSP: {error}")))?;
    Ok(ManagedChild { process, job })
}

#[cfg(not(target_os = "windows"))]
pub fn launch_camilla(
    _executable: &Path,
    _config: &Path,
    _port: u16,
    _session: u32,
) -> Result<ManagedChild, IpcError> {
    Err(unsupported("managed CamillaDSP launch"))
}

/// Starts the Equalizer APO repair helper as the managing user.
#[cfg(windows)]
pub fn launch_eqapo_repair(
    host_executable: &Path,
    config_folder: &Path,
    session: u32,
) -> Result<ManagedChild, IpcError> {
    use win_custody::{Job, JobLimits, Launch, PrimaryToken};

    let token = PrimaryToken::for_session_user(session)
        .map_err(|error| ipc_error(format!("open repair session token: {error}")))?;
    let job = Job::create(&JobLimits::new().kill_on_close(true))
        .map_err(|error| ipc_error(format!("create repair job: {error}")))?;
    let process = Launch::new(host_executable)
        .args(["repair-eqapo".into(), config_folder.as_os_str().to_owned()])
        .as_user(&token)
        .desktop(r"winsta0\default")
        .spawn_in_job(&job)
        .map_err(|error| ipc_error(format!("launch Equalizer APO repair: {error}")))?;
    Ok(ManagedChild { process, job })
}

#[cfg(not(target_os = "windows"))]
pub fn launch_eqapo_repair(
    _host_executable: &Path,
    _config_folder: &Path,
    _session: u32,
) -> Result<ManagedChild, IpcError> {
    Err(unsupported("Equalizer APO repair launch"))
}

/// Admission to Windows app startup and updater hand-off. Opening the same
/// file separately also serializes the main app and the tray shell. It lives
/// in the main app's per-user configuration directory, across installations.
fn gate_file(config: &Path, name: &str) -> std::io::Result<std::fs::File> {
    std::fs::create_dir_all(config)?;
    std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(config.join(name))
}

// The launching process owns update.lock until its helper reports success.
// The helper already owns the second lock by then and keeps it across the
// launcher's exit. Never wait for the primary lock while holding the second.
fn check_installer(config: &Path) -> std::io::Result<()> {
    gate_file(config, "update-worker.lock")?.try_lock_shared()?;
    Ok(())
}

/// Hold during startup, before accepting work. Multiple copies may start
/// together. An installer already at the hand-off must prevent startup.
pub fn begin_app_start(config: &Path) -> std::io::Result<std::fs::File> {
    let file = gate_file(config, "update.lock")?;
    file.try_lock_shared()?;
    check_installer(config)?;
    Ok(file)
}

/// Hold until the installer is launched. Count running copies again while
/// holding this lock: an earlier startup may already have released its lock.
pub fn begin_update_install(config: &Path) -> std::io::Result<std::fs::File> {
    let file = gate_file(config, "update.lock")?;
    file.try_lock()?;
    check_installer(config)?;
    Ok(file)
}

#[cfg(any(windows, test))]
fn wait_for_installer(
    config: &Path,
    command: &mut std::process::Command,
    ready: impl FnOnce() -> std::io::Result<()>,
    started: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    let worker = gate_file(config, "update-worker.lock")?;
    worker.try_lock()?;
    // Ask the parent to authorize launch only after the locks overlap. If
    // the parent died before the handoff there can be no late installation.
    ready()?;
    let mut installer = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            // A failed spawn can transiently retain a duplicate descriptor.
            worker.unlock()?;
            return Err(error);
        }
    };
    // NSIS can end the original process before it reads the acknowledgement.
    // Even a broken pipe must not release the lock early.
    let _ = started();
    let status = installer.wait()?;
    worker.unlock()?;
    if !status.success() {
        return Err(std::io::Error::other(format!(
            "installer exited with {status}"
        )));
    }
    Ok(())
}

/// Run from the per-user copy of secs2r-host, outside the directory NSIS
/// replaces. The main app and tray shell can both be killed by its hooks.
#[cfg(windows)]
pub fn run_update_worker(restart: &[std::ffi::OsString]) -> std::io::Result<()> {
    use std::io::{Read, Write};
    use std::process::Stdio;

    let current = std::env::current_exe()?;
    if current.file_name() != Some(std::ffi::OsStr::new("update-worker.exe")) {
        return Err(std::io::Error::other("expected the staged update worker"));
    }
    let config = current
        .parent()
        .ok_or_else(|| std::io::Error::other("missing worker folder"))?;
    let setup = config.join("update-installer.exe");
    let mut command = crate::process::hidden_command(&setup);
    command.args(["/S", "/UPDATE"]).stdout(Stdio::null());
    let signal = |bytes: &[u8]| {
        let mut out = std::io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()
    };
    wait_for_installer(
        config,
        &mut command,
        || {
            signal(b"RD")?;
            let mut permission = [0; 2];
            std::io::stdin().read_exact(&mut permission)?;
            if &permission != b"GO" {
                return Err(std::io::Error::other("installer handoff refused"));
            }
            Ok(())
        },
        || signal(b"OK"),
    )?;
    let _ = std::fs::remove_file(&setup);
    // NSIS /R would race the lock when it launches the app before exiting.
    if let Some((app, args)) = restart.split_first() {
        crate::process::hidden_command(Path::new(app))
            .args(args)
            .spawn()?;
    }
    Ok(())
}

/// Stage verified bytes and pin the exact image against replacement until
/// CreateProcess has opened it. The copied helper is reused on the next update.
#[cfg(windows)]
fn stage_image(path: &Path, bytes: &[u8]) -> std::io::Result<std::fs::File> {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    secs_types::fs::write_atomic_bytes(path, bytes)?;
    let mut image = std::fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    if image.metadata()?.len() != bytes.len() as u64 {
        return Err(std::io::Error::other("staged image size changed"));
    }
    let mut buffer = [0; 8192];
    for chunk in bytes.chunks(buffer.len()) {
        image.read_exact(&mut buffer[..chunk.len()])?;
        if chunk != &buffer[..chunk.len()] {
            return Err(std::io::Error::other("staged image changed"));
        }
    }
    Ok(image)
}

/// Called with the startup gate held, after Update::verify. Only a successful
/// NSIS launch in a separately locked worker may terminate the calling app.
#[cfg(windows)]
pub fn launch_verified_update(config: &Path, bytes: &[u8], restart: bool) -> std::io::Result<()> {
    use std::io::{Read, Write};
    use std::process::Stdio;

    if !bytes.starts_with(b"MZ") {
        return Err(std::io::Error::other("expected a signed NSIS executable"));
    }
    let current = std::env::current_exe()?;
    let host = std::fs::read(crate::embed::host_executable(&current))?;
    let worker = config.join("update-worker.exe");
    let _worker_image = stage_image(&worker, &host)?;
    let _installer_image = stage_image(&config.join("update-installer.exe"), bytes)?;
    let mut command = crate::process::hidden_command(&worker);
    command.arg("install-app-update");
    if restart {
        command
            .arg("--")
            .arg(current)
            .args(std::env::args_os().skip(1));
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut ack = [0; 2];
    let mut output = child.stdout.take().expect("piped stdout");
    let mut input = child.stdin.take().expect("piped stdin");
    if output.read_exact(&mut ack).is_ok()
        && &ack == b"RD"
        && input.write_all(b"GO").is_ok()
        && output.read_exact(&mut ack).is_ok()
        && &ack == b"OK"
    {
        std::process::exit(0);
    }
    drop(input);
    let status = child.wait()?;
    Err(std::io::Error::other(format!(
        "could not start installer: {status}"
    )))
}

/// The executable names of the desktop app: the portable copy and the installed one.
pub const MAIN_APP_NAMES: [&str; 2] = ["SECS 2R.exe", "secs2r.exe"];

/// How many processes with one of these executable names run in the caller's
/// interactive session, the caller included.
#[cfg(windows)]
pub fn processes_in_current_session(names: &[&str]) -> Result<usize, IpcError> {
    let session = win_custody::current_session_id()
        .map_err(|error| ipc_error(format!("read current session: {error}")))?;
    let processes = win_custody::session_processes()
        .map_err(|error| ipc_error(format!("enumerate session processes: {error}")))?;
    Ok(processes
        .iter()
        .filter(|process| {
            process.session_id == session
                && process.name.as_deref().is_some_and(|name| {
                    names
                        .iter()
                        .any(|candidate| name.eq_ignore_ascii_case(candidate))
                })
        })
        .count())
}

#[cfg(not(target_os = "windows"))]
pub fn processes_in_current_session(_names: &[&str]) -> Result<usize, IpcError> {
    Ok(0)
}

/// Whether one of the named executables runs in the caller's interactive session.
pub fn process_running_in_current_session(names: &[&str]) -> Result<bool, IpcError> {
    processes_in_current_session(names).map(|count| count > 0)
}

#[must_use]
pub fn active_console_session() -> Option<u32> {
    #[cfg(windows)]
    {
        win_custody::active_console_session_id()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Canonical `S-1-...` SID of the user represented by the session token.
#[cfg(windows)]
pub fn session_user_identity(session: u32) -> Result<String, IpcError> {
    let token = win_custody::PrimaryToken::for_session_user(session).map_err(|error| {
        session_token_error(&format!("open session {session} user token"), &error)
    })?;
    token
        .user_sid_string()
        .map_err(|error| ipc_error(format!("read session {session} user SID: {error}")))
}

#[cfg(not(target_os = "windows"))]
pub fn session_user_identity(_session: u32) -> Result<String, IpcError> {
    Err(unsupported("session user identity"))
}

#[cfg(windows)]
#[derive(Debug)]
pub struct ConfigWatcher {
    _watcher: notify::RecommendedWatcher,
}

#[cfg(not(target_os = "windows"))]
#[derive(Debug)]
pub struct ConfigWatcher;

/// Watches one configuration file and calls `on_change` after relevant file
/// events. The returned guard must stay alive while watching.
#[cfg(windows)]
pub fn watch_config(
    path: &Path,
    mut on_change: impl FnMut() + Send + 'static,
) -> Result<ConfigWatcher, IpcError> {
    use notify::{RecursiveMode, Watcher};

    let watched = path.to_path_buf();
    let parent = path
        .parent()
        .ok_or_else(|| IpcError::new(ErrorCode::InvalidRequest, "config path has no parent"))?
        .to_path_buf();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event
            .as_ref()
            .is_ok_and(|event| event.paths.iter().any(|changed| changed == &watched))
        {
            on_change();
        }
    })
    .map_err(|error| ipc_error(format!("create config watcher: {error}")))?;
    watcher
        .watch(&parent, RecursiveMode::NonRecursive)
        .map_err(|error| ipc_error(format!("watch {}: {error}", parent.display())))?;
    Ok(ConfigWatcher { _watcher: watcher })
}

#[cfg(not(target_os = "windows"))]
pub fn watch_config(
    _path: &Path,
    _on_change: impl FnMut() + Send + 'static,
) -> Result<ConfigWatcher, IpcError> {
    Err(unsupported("managed config watcher"))
}

/// Facts used by the host's pure ProgramData ownership decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateDirectoryFacts {
    pub is_directory: bool,
    pub is_reparse_point: bool,
    pub owner_is_system_or_administrators: bool,
    /// Whether the folder takes no access entries from its parent.
    pub dacl_is_protected: bool,
    /// Every access right granted to anyone but SYSTEM and Administrators.
    /// `None` when the access entries could not be read as plain grants.
    pub other_access: Option<u32>,
}

/// Facts used to accept a file the host reads from its state directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateFileFacts {
    pub is_file: bool,
    pub is_reparse_point: bool,
    pub owner_is_system_or_administrators: bool,
}

/// Facts used to accept an existing protected service executable directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceDirectoryFacts {
    pub is_directory: bool,
    pub is_reparse_point: bool,
    pub owner_is_system_administrators_or_trusted_installer: bool,
}

/// Whether a file or directory carries the Windows reparse-point attribute.
#[cfg(windows)]
pub fn is_reparse_point(path: &Path) -> Result<bool, IpcError> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    std::fs::symlink_metadata(path)
        .map(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
        .map_err(|error| ipc_error(format!("inspect {}: {error}", path.display())))
}

#[cfg(not(target_os = "windows"))]
pub fn is_reparse_point(_path: &Path) -> Result<bool, IpcError> {
    Err(unsupported("reparse-point inspection"))
}

/// SYSTEM and Administrators, the owners of what the service writes.
#[cfg(windows)]
fn state_owners() -> Result<[win_custody::OwnedSid; 2], IpcError> {
    let sid = |sddl, name| {
        win_custody::OwnedSid::from_string(sddl)
            .map_err(|error| ipc_error(format!("construct {name} SID: {error}")))
    };
    Ok([sid("SY", "SYSTEM")?, sid("BA", "Administrators")?])
}

#[cfg(windows)]
fn owned_by_any(
    descriptor: &win_custody::ObjectSecurityDescriptor,
    owners: &[win_custody::OwnedSid],
    path: &Path,
) -> Result<bool, IpcError> {
    let owner = descriptor
        .owner()
        .map_err(|error| ipc_error(format!("read {} owner: {error}", path.display())))?;
    Ok(owners.iter().any(|allowed| owner.matches(allowed)))
}

/// Reads the kind, owner and access of an existing state directory without
/// following a directory reparse point as an acceptable host root.
#[cfg(windows)]
pub fn inspect_state_directory(path: &Path) -> Result<StateDirectoryFacts, IpcError> {
    use std::fs::OpenOptions;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use win_custody::ObjectSecurityDescriptor;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    };

    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| ipc_error(format!("inspect {}: {error}", path.display())))?;
    let is_reparse_point = metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    let mut facts = StateDirectoryFacts {
        is_directory: metadata.is_dir(),
        is_reparse_point,
        owner_is_system_or_administrators: false,
        dacl_is_protected: false,
        other_access: None,
    };
    if metadata.is_dir() && !is_reparse_point {
        /// winnt.h
        const SE_DACL_PROTECTED: u16 = 0x1000;

        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .map_err(|error| ipc_error(format!("open {}: {error}", path.display())))?;
        let descriptor = ObjectSecurityDescriptor::query_kernel_object(&directory)
            .map_err(|error| ipc_error(format!("query {} security: {error}", path.display())))?;
        let owners = state_owners()?;
        facts.owner_is_system_or_administrators = owned_by_any(&descriptor, &owners, path)?;
        facts.dacl_is_protected = descriptor
            .control()
            .map_err(|error| ipc_error(format!("read {} access: {error}", path.display())))?
            & SE_DACL_PROTECTED
            != 0;
        facts.other_access = descriptor.dacl().ok().map(|dacl| {
            dacl.allowed_aces()
                .filter(|ace| !owners.iter().any(|owner| ace.trustee_matches(owner)))
                .fold(0, |granted, ace| granted | ace.mask())
        });
    }
    Ok(facts)
}

#[cfg(not(target_os = "windows"))]
pub fn inspect_state_directory(_path: &Path) -> Result<StateDirectoryFacts, IpcError> {
    Err(unsupported("state directory inspection"))
}

/// Reads the kind and owner of a file in the state directory, not of what a
/// link there leads to.
#[cfg(windows)]
pub fn inspect_state_file(path: &Path) -> Result<StateFileFacts, IpcError> {
    use std::fs::OpenOptions;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use win_custody::ObjectSecurityDescriptor;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, READ_CONTROL,
    };

    // No access to the data: a program that shares the file with nobody, such
    // as a scanner, must not make the service's own file look foreign.
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|error| ipc_error(format!("open {}: {error}", path.display())))?;
    let metadata = file
        .metadata()
        .map_err(|error| ipc_error(format!("inspect {}: {error}", path.display())))?;
    let descriptor = ObjectSecurityDescriptor::query_kernel_object(&file)
        .map_err(|error| ipc_error(format!("query {} security: {error}", path.display())))?;
    Ok(StateFileFacts {
        is_file: metadata.is_file(),
        is_reparse_point: metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0,
        owner_is_system_or_administrators: owned_by_any(&descriptor, &state_owners()?, path)?,
    })
}

#[cfg(not(target_os = "windows"))]
pub fn inspect_state_file(_path: &Path) -> Result<StateFileFacts, IpcError> {
    Err(unsupported("state file inspection"))
}

/// Reads the kind and owner of an existing Program Files service directory.
#[cfg(windows)]
pub fn inspect_service_directory(path: &Path) -> Result<ServiceDirectoryFacts, IpcError> {
    // The installer creates this folder directly under Program Files, so its ACL
    // inherits Program Files protection. We reject reparse points and
    // unprivileged owners instead of walking inherited DACLs; changing the
    // parent ACL already requires administrator access (audit #155 Q10).
    use std::fs::OpenOptions;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use win_custody::{ObjectSecurityDescriptor, OwnedSid};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    };

    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| ipc_error(format!("inspect {}: {error}", path.display())))?;
    let is_reparse_point = metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    let owner_is_allowed = if metadata.is_dir() && !is_reparse_point {
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .map_err(|error| ipc_error(format!("open {}: {error}", path.display())))?;
        let descriptor = ObjectSecurityDescriptor::query_kernel_object(&directory)
            .map_err(|error| ipc_error(format!("query {} security: {error}", path.display())))?;
        let owner = descriptor
            .owner()
            .map_err(|error| ipc_error(format!("read {} owner: {error}", path.display())))?;
        [
            "SY",
            "BA",
            "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
        ]
        .into_iter()
        .map(OwnedSid::from_string)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ipc_error(format!("construct privileged owner SID: {error}")))?
        .iter()
        .any(|allowed| owner.matches(allowed))
    } else {
        false
    };
    Ok(ServiceDirectoryFacts {
        is_directory: metadata.is_dir(),
        is_reparse_point,
        owner_is_system_administrators_or_trusted_installer: owner_is_allowed,
    })
}

#[cfg(not(target_os = "windows"))]
pub fn inspect_service_directory(_path: &Path) -> Result<ServiceDirectoryFacts, IpcError> {
    Err(unsupported("service directory inspection"))
}

/// Applies the protected host-state DACL to a newly created or accepted root.
#[cfg(windows)]
pub fn secure_state_directory(path: &Path) -> Result<(), IpcError> {
    let descriptor = win_custody::SecurityDescriptor::from_sddl(
        "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FR;;;BU)",
    )
    .map_err(|error| ipc_error(format!("state directory security descriptor: {error}")))?;
    descriptor
        .apply_to_tree(path, true)
        .map_err(|error| ipc_error(format!("secure {}: {error}", path.display())))
}

#[cfg(not(target_os = "windows"))]
pub fn secure_state_directory(_path: &Path) -> Result<(), IpcError> {
    Err(unsupported("state directory security"))
}

/// Queries the registered Windows service without changing it.
#[cfg(windows)]
pub fn service_state() -> ServiceState {
    use windows_service::service::{ServiceAccess, ServiceState as WindowsState};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    let Ok(manager) = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
    else {
        return ServiceState::Unreachable;
    };
    let service = match manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS) {
        Ok(service) => service,
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1060) => {
            return ServiceState::NotInstalled;
        }
        Err(_) => return ServiceState::Unreachable,
    };
    match service.query_status().map(|status| status.current_state) {
        Ok(WindowsState::Running) => ServiceState::Running,
        Ok(_) => ServiceState::Stopped,
        Err(_) => ServiceState::Unreachable,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn service_state() -> ServiceState {
    ServiceState::NotInstalled
}

/// Starts the host executable's privileged installer through the GUI UAC flow.
#[cfg(windows)]
pub fn install_service_elevated(executable: &Path) -> Result<(), IpcError> {
    elevated(executable, "install")
}

#[cfg(not(target_os = "windows"))]
pub fn install_service_elevated(_executable: &Path) -> Result<(), IpcError> {
    Err(unsupported("service installation"))
}

/// Starts the host executable's privileged uninstaller through the GUI UAC flow.
#[cfg(windows)]
pub fn uninstall_service_elevated(executable: &Path) -> Result<(), IpcError> {
    elevated(executable, "uninstall")
}

#[cfg(not(target_os = "windows"))]
pub fn uninstall_service_elevated(_executable: &Path) -> Result<(), IpcError> {
    Err(unsupported("service removal"))
}

/// The steps of the elevated `secs2r-host install` and `uninstall`, by the exit
/// code that each leaves when it fails (`SetupStep` in `apps/secs2r-host`).
#[cfg(any(target_os = "windows", test))]
const SETUP_STEPS: [(i32, &str); 8] = [
    (10, "prepare the state folder"),
    (11, "prepare the service folder"),
    (12, "stop the service"),
    (13, "replace the program file"),
    (14, "register the service"),
    (15, "start the service"),
    (16, "remove the service"),
    (17, "clear the managed state (host.json)"),
];

/// What the exit code of the elevated program says. `runas` reports a program
/// that never ran (a declined prompt, a blocked file) as -1.
#[cfg(any(target_os = "windows", test))]
fn setup_failure(argument: &str, exit_code: i32) -> IpcError {
    if exit_code == -1 {
        return ipc_error(format!(
            "elevated {argument} was not started: declined, or blocked by Windows"
        ))
        .with_param("reason", "not_started");
    }
    let step = SETUP_STEPS.iter().find(|(code, _)| *code == exit_code);
    ipc_error(match step {
        Some((_, step)) => {
            format!("elevated {argument} failed to {step} (exit code {exit_code})")
        }
        None => {
            format!("elevated {argument} failed with exit code {exit_code} (0x{exit_code:08X})")
        }
    })
    .with_param("reason", "failed")
    .with_param("exit_code", exit_code.to_string())
}

#[cfg(windows)]
fn elevated(executable: &Path, argument: &str) -> Result<(), IpcError> {
    let status = runas::Command::new(executable)
        .arg(argument)
        .gui(true)
        // The host is a console program; its window would only flash.
        .show(false)
        .status()
        .map_err(|error| ipc_error(format!("elevated {argument}: {error}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(setup_failure(argument, status.code().unwrap_or(1)))
    }
}

#[cfg(windows)]
const SHELL_AUTOSTART_VALUE: &str = "SECS2RHostShell";
#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Builds the per-user Run value used to start the host shell without its window.
#[must_use]
pub fn shell_autostart_value(executable: &Path) -> String {
    format!(r#""{}" --hidden"#, executable.display())
}

/// Enables or disables the current user's host-shell logon start.
#[cfg(windows)]
pub fn set_shell_autostart(executable: Option<&Path>) -> Result<(), IpcError> {
    const ERROR_FILE_NOT_FOUND: u32 = 0x8007_0002;

    match executable {
        Some(executable) => {
            let key = windows_registry::CURRENT_USER
                .create(RUN_KEY)
                .map_err(|error| ipc_error(format!("open host-shell Run key: {error}")))?;
            key.set_string(SHELL_AUTOSTART_VALUE, shell_autostart_value(executable))
                .map_err(|error| ipc_error(format!("enable host-shell logon start: {error}")))
        }
        None => {
            // `open` grants read access only, and removing a value needs write.
            let key = match windows_registry::CURRENT_USER
                .options()
                .read()
                .write()
                .open(RUN_KEY)
            {
                Ok(key) => key,
                Err(error) if error.code().0 as u32 == ERROR_FILE_NOT_FOUND => return Ok(()),
                Err(error) => {
                    return Err(ipc_error(format!("open host-shell Run key: {error}")));
                }
            };
            match key.remove_value(SHELL_AUTOSTART_VALUE) {
                Ok(()) => Ok(()),
                Err(error) if error.code().0 as u32 == ERROR_FILE_NOT_FOUND => Ok(()),
                Err(error) => Err(ipc_error(format!(
                    "disable host-shell logon start: {error}"
                ))),
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_shell_autostart(_executable: Option<&Path>) -> Result<(), IpcError> {
    Err(unsupported("host-shell logon start"))
}

/// Starts a GUI companion without a shell and returns after process creation.
#[cfg(windows)]
pub fn spawn_detached(executable: &Path, args: &[&str]) -> Result<(), IpcError> {
    use std::process::Stdio;

    crate::process::hidden_command(executable)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| ipc_error(format!("start {}: {error}", executable.display())))
}

#[cfg(not(target_os = "windows"))]
pub fn spawn_detached(_executable: &Path, _args: &[&str]) -> Result<(), IpcError> {
    Err(unsupported("detached process launch"))
}

/// The service after it was asked to stop.
#[cfg(windows)]
pub struct StoppingService {
    service: windows_service::service::Service,
    process: Option<win_custody::Process>,
}

#[cfg(windows)]
impl std::fmt::Debug for StoppingService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StoppingService")
            .finish_non_exhaustive()
    }
}

#[cfg(windows)]
impl StoppingService {
    /// Asks an open service to stop, unless it already has. Needs
    /// `QUERY_STATUS` and `STOP`.
    fn request(service: windows_service::service::Service) -> Result<Self, IpcError> {
        let status = service
            .query_status()
            .map_err(|error| ipc_error(format!("query {SERVICE_NAME}: {error}")))?;
        // SCM reports Stopped before the process has exited; its executable
        // cannot be deleted until then.
        let process = status.process_id.and_then(|pid| {
            win_custody::Process::open(pid, win_custody::ProcessAccess::Synchronize).ok()
        });
        if status.current_state != windows_service::service::ServiceState::Stopped {
            service
                .stop()
                .map_err(|error| ipc_error(format!("stop {SERVICE_NAME}: {error}")))?;
        }
        Ok(Self { service, process })
    }

    /// Waits up to 30 seconds for the service, then for its process.
    pub fn wait(&self) -> Result<(), IpcError> {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while self
            .service
            .query_status()
            .map_err(|error| ipc_error(format!("query {SERVICE_NAME}: {error}")))?
            .current_state
            != windows_service::service::ServiceState::Stopped
        {
            if std::time::Instant::now() >= deadline {
                return Err(ipc_error(format!(
                    "stop {SERVICE_NAME}: timed out after 30 seconds"
                )));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if let Some(process) = &self.process {
            let _ = process.wait(Some(Duration::from_secs(10)));
        }
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
#[derive(Debug)]
pub struct StoppingService;

#[cfg(not(target_os = "windows"))]
impl StoppingService {
    pub fn wait(&self) -> Result<(), IpcError> {
        Err(unsupported("service update"))
    }
}

/// Asks the existing host service to stop, so that its protected executable can
/// be replaced. `None` when it is not registered.
#[cfg(windows)]
pub fn request_service_stop() -> Result<Option<StoppingService>, IpcError> {
    use windows_service::service::ServiceAccess;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| ipc_error(format!("open service manager: {error}")))?;
    match manager.open_service(
        SERVICE_NAME,
        ServiceAccess::QUERY_STATUS | ServiceAccess::STOP,
    ) {
        Ok(service) => StoppingService::request(service).map(Some),
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1060) => {
            Ok(None)
        }
        Err(error) => Err(ipc_error(format!("open {SERVICE_NAME}: {error}"))),
    }
}

#[cfg(not(target_os = "windows"))]
pub fn request_service_stop() -> Result<Option<StoppingService>, IpcError> {
    Err(unsupported("service update"))
}

/// Waits before the Service Control Manager starts a failed service again. It
/// repeats the last one for every later failure.
#[cfg(any(target_os = "windows", test))]
const RECOVERY_DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(60),
];
/// A service that ran this long without failing starts over at the first wait.
#[cfg(any(target_os = "windows", test))]
const RECOVERY_RESET: Duration = Duration::from_secs(24 * 60 * 60);

#[cfg(windows)]
fn failure_actions() -> windows_service::service::ServiceFailureActions {
    use windows_service::service::{
        ServiceAction, ServiceActionType, ServiceFailureActions, ServiceFailureResetPeriod,
    };

    ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(RECOVERY_RESET),
        reboot_msg: None,
        command: None,
        actions: Some(
            RECOVERY_DELAYS
                .into_iter()
                .map(|delay| ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay,
                })
                .collect(),
        ),
    }
}

/// Has the Service Control Manager restart the registered service after a crash
/// and after a nonzero exit code. Without the second part it ignores the code
/// that a failed worker reports (audit #266 TD-295). An update has to ask for
/// it too: it replaces only the executable, and a service that an older version
/// registered has no recovery.
#[cfg(windows)]
pub fn set_service_recovery() -> Result<(), IpcError> {
    use windows_service::service::ServiceAccess;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| ipc_error(format!("open service manager: {error}")))?;
    // Windows asks for START because the recovery itself starts the service.
    let service = manager
        .open_service(
            SERVICE_NAME,
            ServiceAccess::CHANGE_CONFIG | ServiceAccess::START,
        )
        .map_err(|error| ipc_error(format!("open {SERVICE_NAME}: {error}")))?;
    service
        .update_failure_actions(failure_actions())
        .and_then(|()| service.set_failure_actions_on_non_crash_failures(true))
        .map_err(|error| ipc_error(format!("set {SERVICE_NAME} recovery: {error}")))
}

#[cfg(not(target_os = "windows"))]
pub fn set_service_recovery() -> Result<(), IpcError> {
    Err(unsupported("service recovery"))
}

/// Registers or updates an automatic LocalSystem service without starting it.
/// The caller must already be elevated.
#[cfg(windows)]
pub fn register_service(executable: &Path, service_exists: bool) -> Result<(), IpcError> {
    use std::ffi::OsString;
    use windows_service::service::{
        ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType, ServiceType,
    };
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|error| ipc_error(format!("open service manager: {error}")))?;
    let info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(SERVICE_DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: executable.to_path_buf(),
        launch_arguments: vec![OsString::from("run")],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    };
    let service = if service_exists {
        let service = manager
            .open_service(SERVICE_NAME, ServiceAccess::CHANGE_CONFIG)
            .map_err(|error| ipc_error(format!("open {SERVICE_NAME}: {error}")))?;
        service
            .change_config(&info)
            .map_err(|error| ipc_error(format!("update {SERVICE_NAME}: {error}")))?;
        service
    } else {
        manager
            .create_service(&info, ServiceAccess::CHANGE_CONFIG)
            .map_err(|error| ipc_error(format!("register {SERVICE_NAME}: {error}")))?
    };
    service
        .set_description("Keeps managed CamillaDSP and Equalizer APO configurations active")
        .map_err(|error| ipc_error(format!("describe {SERVICE_NAME}: {error}")))
}

#[cfg(not(target_os = "windows"))]
pub fn register_service(_executable: &Path, _service_exists: bool) -> Result<(), IpcError> {
    Err(unsupported("service registration"))
}

/// Starts the already registered host service without changing its configuration.
#[cfg(windows)]
pub fn start_service() -> Result<(), IpcError> {
    use std::ffi::OsStr;
    use windows_service::service::ServiceAccess;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| ipc_error(format!("open service manager: {error}")))?;
    let service = manager
        .open_service(SERVICE_NAME, ServiceAccess::START)
        .map_err(|error| ipc_error(format!("open {SERVICE_NAME}: {error}")))?;
    service
        .start::<&OsStr>(&[])
        .map_err(|error| ipc_error(format!("start {SERVICE_NAME}: {error}")))
}

#[cfg(not(target_os = "windows"))]
pub fn start_service() -> Result<(), IpcError> {
    Err(unsupported("service start"))
}

/// Stops and deletes the service. The caller must already be elevated.
#[cfg(windows)]
pub fn unregister_service() -> Result<(), IpcError> {
    use windows_service::service::ServiceAccess;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| ipc_error(format!("open service manager: {error}")))?;
    let service = match manager.open_service(
        SERVICE_NAME,
        ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
    ) {
        Ok(service) => service,
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1060) => {
            return Ok(());
        }
        Err(error) => return Err(ipc_error(format!("open {SERVICE_NAME}: {error}"))),
    };
    let stopping = StoppingService::request(service)?;
    stopping.wait()?;
    stopping
        .service
        .delete()
        .map_err(|error| ipc_error(format!("delete {SERVICE_NAME}: {error}")))
}

#[cfg(not(target_os = "windows"))]
pub fn unregister_service() -> Result<(), IpcError> {
    Err(unsupported("service removal"))
}

/// Events delivered by the Windows Service Control Manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceEvent {
    Stop,
    SessionLogon(u32),
    SessionLogoff(u32),
    ConsoleConnect(u32),
    ConsoleDisconnect(u32),
}

#[cfg(windows)]
mod service_dispatch {
    use std::ffi::OsString;
    use std::sync::{Mutex, OnceLock, mpsc};
    use std::time::Duration;

    use windows_service::define_windows_service;
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType, SessionChangeReason,
    };
    use windows_service::service_control_handler::{
        self, ServiceControlHandlerResult, ServiceStatusHandle,
    };

    use super::{IpcError, SERVICE_NAME, ServiceEvent};

    type Worker =
        Box<dyn FnOnce(mpsc::Receiver<ServiceEvent>) -> Result<(), IpcError> + Send + 'static>;
    static WORKER: OnceLock<Mutex<Option<Worker>>> = OnceLock::new();

    define_windows_service!(ffi_service_main, service_main);

    pub fn run(worker: Worker) -> windows_service::Result<()> {
        let slot = WORKER.get_or_init(|| Mutex::new(None));
        *slot.lock().unwrap_or_else(|error| error.into_inner()) = Some(worker);
        windows_service::service_dispatcher::start(SERVICE_NAME, ffi_service_main)
    }

    fn service_main(_arguments: Vec<OsString>) {
        let _ = run_inner();
    }

    pub(super) fn exit_code_for<E>(result: &Result<(), E>) -> ServiceExitCode {
        match result {
            Ok(()) => ServiceExitCode::Win32(0),
            Err(_) => ServiceExitCode::ServiceSpecific(1),
        }
    }

    pub(super) fn session_event(
        reason: SessionChangeReason,
        session_id: u32,
    ) -> Option<ServiceEvent> {
        match reason {
            SessionChangeReason::SessionLogon => Some(ServiceEvent::SessionLogon(session_id)),
            SessionChangeReason::SessionLogoff => Some(ServiceEvent::SessionLogoff(session_id)),
            SessionChangeReason::ConsoleConnect => Some(ServiceEvent::ConsoleConnect(session_id)),
            SessionChangeReason::ConsoleDisconnect => {
                Some(ServiceEvent::ConsoleDisconnect(session_id))
            }
            _ => None,
        }
    }

    fn status(
        handle: &ServiceStatusHandle,
        state: ServiceState,
        exit_code: ServiceExitCode,
    ) -> windows_service::Result<()> {
        handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: if state == ServiceState::Running {
                ServiceControlAccept::STOP | ServiceControlAccept::SESSION_CHANGE
            } else {
                ServiceControlAccept::empty()
            },
            exit_code,
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        })
    }

    fn run_inner() -> windows_service::Result<()> {
        let (sender, receiver) = mpsc::channel();
        let event_sender = sender.clone();
        let handler = move |control| match control {
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            ServiceControl::Stop => {
                let _ = event_sender.send(ServiceEvent::Stop);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::SessionChange(change) => {
                let event = session_event(change.reason, change.notification.session_id);
                if let Some(event) = event {
                    let _ = event_sender.send(event);
                }
                ServiceControlHandlerResult::NoError
            }
            _ => ServiceControlHandlerResult::NotImplemented,
        };
        let status_handle = service_control_handler::register(SERVICE_NAME, handler)?;
        status(
            &status_handle,
            ServiceState::Running,
            ServiceExitCode::Win32(0),
        )?;
        let result = WORKER
            .get()
            .and_then(|worker| worker.lock().ok()?.take())
            .map_or(Ok(()), |worker| worker(receiver));
        status(
            &status_handle,
            ServiceState::Stopped,
            exit_code_for(&result),
        )
    }
}

/// Runs a closure as the Windows service body. The closure returns only after a
/// stop event and receives logon, logoff, and console-switch notifications.
#[cfg(windows)]
pub fn run_service(
    worker: impl FnOnce(std::sync::mpsc::Receiver<ServiceEvent>) -> Result<(), IpcError>
    + Send
    + 'static,
) -> Result<(), IpcError> {
    service_dispatch::run(Box::new(worker))
        .map_err(|error| ipc_error(format!("run {SERVICE_NAME}: {error}")))
}

#[cfg(not(target_os = "windows"))]
pub fn run_service(
    _worker: impl FnOnce(std::sync::mpsc::Receiver<ServiceEvent>) -> Result<(), IpcError>
    + Send
    + 'static,
) -> Result<(), IpcError> {
    Err(unsupported("Windows service dispatcher"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn worker_error_reports_nonzero_service_exit() {
        use windows_service::service::ServiceExitCode;

        assert_eq!(
            service_dispatch::exit_code_for(&Ok::<(), IpcError>(())),
            ServiceExitCode::Win32(0)
        );
        assert_eq!(
            service_dispatch::exit_code_for(&Err::<(), _>(ipc_error("worker failed"))),
            ServiceExitCode::ServiceSpecific(1)
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_service_is_always_started_again_td295() {
        use windows_service::service::ServiceActionType;

        let actions = failure_actions().actions.expect("no recovery action");
        assert_eq!(actions.len(), RECOVERY_DELAYS.len());
        for (action, delay) in actions.iter().zip(RECOVERY_DELAYS) {
            assert_eq!(action.action_type, ServiceActionType::Restart);
            assert_eq!(action.delay, delay);
        }
    }

    #[test]
    fn service_recovery_waits_longer_after_each_failure_td295() {
        assert!(RECOVERY_DELAYS.is_sorted_by(|earlier, later| earlier < later));
        // A service that fails at every start must not count as recovered.
        assert!(RECOVERY_RESET > RECOVERY_DELAYS.iter().sum());
    }

    #[cfg(windows)]
    #[test]
    fn service_session_change_maps_console_switch_events() {
        use windows_service::service::SessionChangeReason;

        assert_eq!(
            service_dispatch::session_event(SessionChangeReason::ConsoleConnect, 8),
            Some(ServiceEvent::ConsoleConnect(8))
        );
        assert_eq!(
            service_dispatch::session_event(SessionChangeReason::ConsoleDisconnect, 8),
            Some(ServiceEvent::ConsoleDisconnect(8))
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_process_counts_itself_in_its_session() {
        let own = std::env::current_exe().unwrap();
        let own = own.file_name().unwrap().to_str().unwrap();
        assert!(processes_in_current_session(&[own]).unwrap() >= 1);
        assert_eq!(
            processes_in_current_session(&["no such program.exe"]).unwrap(),
            0
        );
    }

    #[test]
    fn app_start_and_update_install_exclude_each_other_in_both_orders() {
        let root = std::env::temp_dir().join(format!("secs-update-gate-{}", std::process::id()));
        let one = begin_app_start(&root).unwrap();
        let two = begin_app_start(&root).unwrap();
        assert!(begin_update_install(&root).is_err());
        drop(one);
        assert!(begin_update_install(&root).is_err());
        drop(two);
        let install = begin_update_install(&root).unwrap();
        assert!(begin_update_install(&root).is_err());
        assert!(begin_app_start(&root).is_err());
        drop(install);
        drop(begin_app_start(&root).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn installer_keeps_startup_closed_after_the_launching_app_exits() {
        use std::io::{Read, Write};
        use std::process::{Command, Stdio};
        use std::sync::mpsc;

        const MOCK_INSTALLER: &str = "SECS_MOCK_INSTALLER";
        // The child receives only the installer pipe, no launcher handles.
        if std::env::var_os(MOCK_INSTALLER).is_some() {
            std::io::stdin().read_exact(&mut [0]).unwrap();
            return;
        }
        let config = std::env::temp_dir().join(format!("secs-worker-gate-{}", std::process::id()));
        let primary = begin_update_install(&config).unwrap();
        let (ready, received) = mpsc::channel();
        let (resume, mut release) = std::io::pipe().unwrap();
        let name = std::thread::current().name().unwrap().to_owned();
        std::thread::scope(|scope| {
            let path = &config;
            let task = scope.spawn(move || {
                let mut command = Command::new(std::env::current_exe().unwrap());
                command
                    .arg("--exact")
                    .arg(name)
                    .env(MOCK_INSTALLER, "1")
                    .stdin(resume)
                    .stdout(Stdio::null());
                wait_for_installer(
                    path,
                    &mut command,
                    || Ok(()),
                    || {
                        ready.send(()).unwrap();
                        Err(std::io::ErrorKind::BrokenPipe.into())
                    },
                )
            });
            received.recv_timeout(Duration::from_secs(10)).unwrap();
            drop(primary);
            assert!(begin_app_start(&config).is_err());
            assert!(begin_update_install(&config).is_err());
            release.write_all(&[1]).unwrap();
            task.join().unwrap().unwrap();
        });
        drop(begin_app_start(&config).unwrap());
        let mut missing = Command::new(config.join("missing"));
        assert!(
            wait_for_installer(
                &config,
                &mut missing,
                || Err(std::io::ErrorKind::BrokenPipe.into()),
                || panic!("no ack")
            )
            .is_err()
        );
        drop(begin_update_install(&config).unwrap());
        assert!(wait_for_installer(&config, &mut missing, || Ok(()), || panic!("no ack")).is_err());
        drop(begin_update_install(&config).unwrap());
        std::fs::remove_dir_all(config).unwrap();
    }

    #[test]
    fn setup_failure_tells_a_declined_prompt_from_a_failed_step() {
        let reason = |code| setup_failure("install", code).params.get("reason").cloned();
        assert_eq!(reason(-1).as_deref(), Some("not_started"));
        for (code, step) in [
            (10, "state folder"),
            (11, "service folder"),
            (12, "stop"),
            (13, "replace"),
            (14, "register"),
            (15, "start"),
        ] {
            let error = setup_failure("install", code);
            assert_eq!(error.params["reason"], "failed");
            assert_eq!(error.params["exit_code"], code.to_string());
            assert!(error.detail.contains(step));
        }
        for action in ["install", "uninstall"] {
            let error = setup_failure(action, 17);
            assert_eq!(error.params["exit_code"], "17");
            assert!(error.detail.contains("host.json"));
        }
        assert_eq!(reason(1).as_deref(), Some("failed"));
    }

    #[test]
    fn shell_autostart_value_quotes_the_executable_and_hides_the_window() {
        assert_eq!(
            shell_autostart_value(Path::new(r"C:\Program Files\SECS 2R\secs2r-host-shell.exe")),
            r#""C:\Program Files\SECS 2R\secs2r-host-shell.exe" --hidden"#
        );
    }

    #[test]
    fn a_session_without_a_user_is_told_apart_from_other_token_failures_td382() {
        let reason = |code| {
            session_token_error(
                "open active session token",
                &std::io::Error::from_raw_os_error(code),
            )
            .params
            .get("reason")
            .cloned()
        };
        // ERROR_NO_TOKEN: the logon screen, or the user has just signed out.
        assert_eq!(reason(1008).as_deref(), Some("no_session"));
        // ERROR_CTX_WINSTATION_NOT_FOUND: the session is gone.
        assert_eq!(reason(7022).as_deref(), Some("no_session"));
        // ERROR_PRIVILEGE_NOT_HELD is a real failure to start.
        assert_eq!(reason(1314), None);
    }

    #[test]
    fn framing_round_trips_and_rejects_bad_lengths() {
        let request = HostRequest::Log { lines: 25 };
        let encoded = frame(&request).unwrap();
        assert_eq!(parse_frame::<HostRequest>(&encoded).unwrap(), request);

        let mut too_large = ((MAX_MESSAGE_BYTES + 1) as u32).to_le_bytes().to_vec();
        too_large.extend_from_slice(b"{}");
        assert_eq!(
            parse_frame::<HostRequest>(&too_large).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            parse_frame::<HostRequest>(&[2, 0, 0, 0, b'{'])
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
    }

    #[test]
    fn a_request_the_service_does_not_know_gets_an_answer_td290() {
        let payload = br#"{"method":"future_request","params":{"target":"camilla"}}"#;
        let mut unknown = u32::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
        unknown.extend_from_slice(payload);

        let HostResponse::Error(error) =
            answer(&unknown, |request| panic!("{request:?} was handled"))
        else {
            panic!("an unknown request must be refused")
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert!(error.detail.contains("future_request"), "{}", error.detail);

        let status = frame(&HostRequest::Status).unwrap();
        assert_eq!(answer(&status, |_| HostResponse::Ok), HostResponse::Ok);
    }

    #[test]
    fn fake_transport_handles_partial_reads_and_deadlines() {
        let encoded = frame(&HostRequest::Status).unwrap();
        let mut offset = 0;
        let received = read_frame(|destination| {
            if offset == encoded.len() {
                return Ok(0);
            }
            destination[0] = encoded[offset];
            offset += 1;
            Ok(1)
        })
        .unwrap();
        assert_eq!(
            parse_frame::<HostRequest>(&received).unwrap(),
            HostRequest::Status
        );

        let error = read_frame(|_| Err(ipc_error("fake transport deadline"))).unwrap_err();
        assert!(error.detail.contains("deadline"));
    }

    #[cfg(windows)]
    #[test]
    fn real_pipe_round_trip_uses_a_unique_name() {
        let name = format!(
            r"\\.\pipe\secs2r-host-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            let mut slot = PipeServerSlot::create(&server_name).unwrap();
            pipe_server(&mut slot, PIPE_TIMEOUT, |_, _| HostResponse::Ok)
        });
        assert_eq!(
            pipe_call_at_unchecked(&name, &HostRequest::Status).unwrap(),
            HostResponse::Ok
        );
        assert!(server.join().unwrap().unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn slow_handler_gets_a_response_with_a_fresh_write_deadline() {
        use std::collections::BTreeMap;
        use std::time::Instant;
        use win_custody::{PipeAccess, PipeClient, PipeWait};

        let name = format!(
            r"\\.\pipe\secs2r-host-slow-handler-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let response = HostResponse::Log(vec![secs_types::ipc::HostLogLine {
            timestamp: "2026-11-06T00:00:00Z".into(),
            event: "slow_handler".into(),
            fields: BTreeMap::from([("payload".into(), "x".repeat(256 * 1024))]),
        }]);
        let server_response = response.clone();
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            let mut slot = PipeServerSlot::create(&server_name).unwrap();
            pipe_server(&mut slot, PIPE_TIMEOUT, |_, _| {
                std::thread::sleep(Duration::from_secs(6));
                server_response
            })
        });

        let client = PipeClient::open(
            &name,
            PipeAccess::ReadWrite,
            Instant::now() + PIPE_TIMEOUT,
            Duration::from_millis(10),
        )
        .unwrap();
        client
            .write_all(
                &frame(&HostRequest::Status).unwrap(),
                &PipeWait::within(PIPE_TIMEOUT),
            )
            .unwrap();
        std::thread::sleep(Duration::from_secs(7));
        let answer_wait = PipeWait::within(PIPE_RESPONSE_TIMEOUT);
        let answer = read_frame(|buffer| {
            client
                .read(buffer, &answer_wait)
                .map_err(|error| ipc_error(format!("read slow response: {error}")))
        })
        .and_then(|bytes| parse_frame::<HostResponse>(&bytes));

        assert_eq!(answer.unwrap(), response);
        drop(client);
        assert!(server.join().unwrap().unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn real_pipe_slot_never_releases_name_between_accept_polls() {
        use std::sync::mpsc;
        use win_custody::{PipeDirection, PipeServer, SecurityDescriptor};

        let name = format!(
            r"\\.\pipe\secs2r-host-slot-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let server_name = name.clone();
        let (ready_sender, ready_receiver) = mpsc::channel();
        let (poll_sender, poll_receiver) = mpsc::channel();
        let (resume_sender, resume_receiver) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let mut slot = PipeServerSlot::create(&server_name).unwrap();
            ready_sender.send(()).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            let mut served = false;
            let mut paused = false;
            while std::time::Instant::now() < deadline || !served {
                let accepted = pipe_server(&mut slot, Duration::from_millis(100), |_, _| {
                    HostResponse::Ok
                })?;
                served |= accepted;
                if !accepted && !paused {
                    paused = true;
                    poll_sender.send(()).unwrap();
                    resume_receiver
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                }
            }
            Ok::<_, IpcError>(served)
        });
        ready_receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        poll_receiver.recv_timeout(Duration::from_secs(5)).unwrap();

        let descriptor = SecurityDescriptor::from_sddl("D:P(A;;GA;;;OW)").unwrap();
        let attack_deadline = std::time::Instant::now() + Duration::from_millis(700);
        let mut intruder = None;
        while std::time::Instant::now() < attack_deadline {
            if let Ok(candidate) = PipeServer::create(&name, PipeDirection::Duplex, &descriptor) {
                intruder = Some(candidate);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let name_was_taken = intruder.is_some();
        drop(intruder);
        resume_sender.send(()).unwrap();
        assert!(
            !name_was_taken,
            "another first pipe instance was created between accept polls"
        );

        assert_eq!(
            pipe_call_at_unchecked(&name, &HostRequest::Status).unwrap(),
            HostResponse::Ok
        );
        assert!(server.join().unwrap().unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn checked_pipe_call_rejects_a_test_process_server() {
        let name = format!(
            r"\\.\pipe\secs2r-host-identity-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            let mut slot = PipeServerSlot::create(&server_name).unwrap();
            pipe_server(&mut slot, PIPE_TIMEOUT, |_, _| HostResponse::Ok)
        });

        let error = pipe_call_at(&name, &HostRequest::Status).unwrap_err();
        assert!(
            error.detail.contains(&std::process::id().to_string()),
            "{}",
            error.detail
        );
        assert!(
            error.detail.contains("not the managed service"),
            "{}",
            error.detail
        );
        assert!(server.join().unwrap().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn pipe_deadline_is_reported_without_a_server() {
        let name = format!(
            r"\\.\pipe\secs2r-host-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let started = std::time::Instant::now();
        assert!(pipe_call_at(&name, &HostRequest::Status).is_err());
        assert!(started.elapsed() < Duration::from_secs(7));
    }

    #[test]
    fn netstat_listener_is_found_by_its_address_columns_only() {
        let text = "\r\nActive Connections\r\n\r\n  Proto  Local Address          Foreign Address        State           PID\r\n  TCP    0.0.0.0:135            0.0.0.0:0              LISTENING       1012\r\n  TCP    127.0.0.1:1234         127.0.0.1:50000        ESTABLISHED     4484\r\n  TCP    127.0.0.1:1234         0.0.0.0:0              \u{c218}\u{c2e0} \u{b300}\u{ae30}       4484\r\n  TCP    [::]:1234              [::]:0                 LISTENING       99\r\n";
        assert_eq!(listener_pid_from_netstat(text, 1234), Some(4484));
        assert_eq!(listener_pid_from_netstat(text, 135), Some(1012));
        assert_eq!(listener_pid_from_netstat(text, 4321), None);
        assert_eq!(
            listener_pid_from_netstat("  TCP    0.0.0.0:1234   0.0.0.0:0   LISTENING   x\n", 1234),
            None
        );
    }
}
