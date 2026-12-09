# P224 (ASTRA): one subscription queue that never blocks, `Secs::call_json`, run a request to the end (A38)

Worktree `E:\wt\a26-api`, branch `a26/api`. Set
`CARGO_TARGET_DIR=E:\cargo-target\a26-api` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report.

Allowed files: `crates\secs-api\**`, `crates\secs-types\src\ipc.rs` (only the
new `impl Response` block of step 3), `bindings\python\**`,
`bindings\dotnet\**`, `apps\secs2r-cli\src\runner.rs` and the CLI's tests,
`crates\secs-local-api\**` only if a compile error forces it. Do not touch
`secs-service`, `secs-engine`, the UI, `docs\`, `features.toml` or the
changelog. A build rewrites `bindings\dotnet\Secs2R\NativeMethods.g.cs`; keep
that change only if you added an exported function, and say so.

## Why (2026-12 architecture review, A38; ADR 0054, ADR 0032)

1. **Defect.** `Observer::send` (`crates\secs-api\src\lib.rs`, engine module)
   sends to every subscriber while holding `state`. `JobEvent::Finished` goes
   through the blocking `SyncSender::send`. A subscriber that never reads
   fills its 1024 slots, and then the job thread blocks forever while holding
   the lock; `wait_job` (which takes the same lock) and `subscribe` block
   too. The worktree already contains the failing test
   `engine::tests::a_subscriber_that_never_reads_blocks_neither_the_job_nor_wait_job_a38`
   (uncommitted, in `lib.rs`). It fails today with "the job thread blocked
   while publishing its terminal event". Do not weaken it; make it pass.
2. The bounded-queue rule is written twice (engine `Observer::send`, client
   `pump`) and the two ends of stream differ.
3. `call_json` is not on `Secs` and has two return types (`Engine::call_json`
   returns `Envelope`, `Client::call_json` returns `Result<Response>`).
   `Client::wait_job` exists in Rust but not in the Python `Client` or the C
   ABI (`secs_client_*` has new, free, call, status, events).
4. The CLI's `response_job` (`apps\secs2r-cli\src\runner.rs`) lists 9 of the
   11 `Response` variants that carry `JobStarted` and ends with `_ => None`.
   A new job-starting request would make the CLI exit without waiting, with
   no compiler warning. The rule that `ProjectSave` must wait for its side
   mdat job (TD-149) also lives only in the CLI.

## What to do

### 1. The subscription queue (fixes the defect)

New module `crates\secs-api\src\queue.rs`, compiled for both features.

```rust
/// Receiving end of one subscription. Method names and error types follow
/// `std::sync::mpsc::Receiver` so existing callers change only the type.
pub struct EventReceiver { /* Arc<Shared> */ }

impl EventReceiver {
    pub fn recv(&self) -> Result<Event, std::sync::mpsc::RecvError>;
    pub fn recv_timeout(&self, timeout: Duration) -> Result<Event, std::sync::mpsc::RecvTimeoutError>;
    pub fn try_recv(&self) -> Result<Event, std::sync::mpsc::TryRecvError>;
    pub fn try_iter(&self) -> impl Iterator<Item = Event> + '_;
}
impl<'a> IntoIterator for &'a EventReceiver { /* blocking iterator, ends on disconnect */ }
```

Rules, all in this one module:

- Capacity 1024 (one constant used by both adapters; delete the
  `SUBSCRIPTION_CAPACITY` and client `CAPACITY` copies).
- Pushing never blocks.
- A non-terminal event (`Job` other than `Finished`, `Changed`) is dropped
  when the queue holds 1024 events, and `DroppedEventCount` goes up.
- A terminal event (`Job(Finished)`, `Lagged`, `Closed`) is always queued.
  If the queue is full, the oldest non-terminal event is removed to make
  room and counted as dropped. Only when every queued event is terminal may
  the queue exceed 1024.
- The producer side reports whether the receiver is gone (dropped), so the
  engine can forget that subscriber.
- End of stream:
  - When the producer is closed, the receiver drains what is queued and then
    gets `Disconnected`.
  - `SubscriptionCloser::close()` still interrupts a blocked receiver from
    another thread.
  - Make the engine and client ends of stream behave the same, and describe
    in the report what each side now does.
- `Subscription { receiver: EventReceiver, dropped, closer }`. The field type
  changes. This is a breaking change of the published crate and is
  acceptable at 0.x; the release gate picks the bump.

The engine `Observer::send` pushes into each subscriber's queue. Pushing never
blocks, so doing it under `state` is allowed (lock order: observer state,
then queue). The client `pump` thread pushes into the same queue type and so
no longer blocks either.

Update the existing tests that build a `Subscriber` with `mpsc::sync_channel`
(`a_full_subscription_counts_drops_without_blocking_td127`) to the new queue.
Add queue unit tests:
- a full queue drops progress and counts it;
- a terminal event pushed into a full queue evicts the oldest non-terminal
  event and is received;
- a dropped receiver is reported to the producer;
- `recv_timeout` times out on an empty queue;
- close wakes a blocked `recv`.

### 2. `Secs` gets `call_json`, one return type

```rust
pub trait Secs {
    fn call(&self, request: Request) -> Result<Response>;
    /// Handles an untyped JSON request; an error envelope becomes [`Error::Api`].
    fn call_json(&self, request: serde_json::Value) -> Result<Response>;
    fn wait_job(&self, job: JobId, timeout: Duration) -> Result<JobEvent>;
    fn subscribe(&self) -> Result<Subscription>;
}
```

`Engine`'s inherent `call_json -> Envelope` is removed. Python and the C ABI
then convert errors through the one `WireError` path for both adapters
(ADR 0054), and the engine/client branches that differed only in that become
one. The JSON the bindings return to their callers must not change shape;
check `bindings\python\tests` and `bindings\dotnet\tests` for what they
assert.

### 3. `Response` says which job it started

In `crates\secs-types\src\ipc.rs`, add:

```rust
impl Response {
    /// The job this response started that ends by itself, if any. Every
    /// variant is listed so that a new job-starting response is a compile
    /// error here, not a CLI that exits without waiting.
    pub fn finite_job(&self) -> Option<JobId> { match self { /* no `_` arm */ } }
}
```

List every variant explicitly; group the ones without a job in one `|` arm.
`LevelMonitorStart` and `StatusWatchStart` return `None` with a comment that
they run until stopped. Add a `secs-types` unit test that the nine finite
job responses return their id.

### 4. Run a request to the end, in `secs-api`

```rust
/// Sends `request` and, when the response started a job that ends by itself,
/// waits up to `timeout` for that job's terminal event. A `ProjectSave` reply
/// also waits for the side mdat job it started (TD-149).
pub fn call_and_wait(secs: &(impl Secs + ?Sized), request: Request, timeout: Duration) -> Result<Completed>;

pub struct Completed {
    pub response: Response,
    /// Terminal event of the started job (or of the save's side job).
    pub finished: Option<JobEvent>,
}
```

Move the `ProjectSave` rule from `runner.rs` here (subscribe before the call
so the side job's events are not missed, as the CLI does today). The CLI's
`Runner::call` uses `call_and_wait`; `response_job` is deleted. CLI output
(the JSON lines it prints) must not change; the existing CLI tests are the
gate.

Add `public_api.rs` cases that run `call_and_wait` on `Engine`:
- a job-starting request returns the finished event;
- a non-job request returns `finished: None`;
- the timeout is reported as `Error::Timeout`.

### 5. Client-side wait in the bindings

- Python `Client` gets `wait_job(job_id, timeout)` with the same signature
  and errors as the engine's (`bindings\python\src\lib.rs`; update the
  `.pyi` stub and `bindings\python\tests` with a case against the local API
  test server if the existing client tests have one, otherwise a unit-level
  case).
- C ABI gets `secs_client_wait_job(client, job_id, timeout_ms)` mirroring
  `secs_engine_wait_job`, and the C# `Client` gets `WaitJob`.
- The unsafe budget for `secs-dotnet-sys` is 32 lines with `unsafe` and
  `ffi.rs` has 26 now. Count after your change with the same rule the policy
  check uses (`cargo run -p secs-policy -- unsafe` or the repository's
  `unsafe-budget.toml` check; find the command in `.github\workflows\ci.yml`).
  If the new function would take the count above 32, do not add it. Leave
  the C ABI part out and say so in the report.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p sound-equalization-and-correction-system-rust-api -p secs-types -p secs2r-cli --all-targets --all-features --locked -- -D warnings
cargo test -p sound-equalization-and-correction-system-rust-api --all-features --locked --no-fail-fast
cargo test -p secs-types --locked --no-fail-fast
cargo test -p secs2r-cli --locked --no-fail-fast
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p sound-equalization-and-correction-system-rust-api --all-features --locked
```

Also build and test the bindings the way `.github\workflows\ci.yml` does for
the Python and .NET jobs (find the commands there; run what works on this
Windows machine and say which you could not run). Run the unsafe budget check.

## Report

- Files changed.
- The queue's rules as implemented, and the end-of-stream behaviour of each
  adapter before and after.
- The new A38 test's result, and the new queue tests.
- `Secs::call_json`: how each binding's JSON output stayed the same.
- `finite_job` arms; `call_and_wait` and the CLI change.
- Unsafe line count before and after; whether the C ABI function went in.
- The tail of every check, including failures you could not resolve.
