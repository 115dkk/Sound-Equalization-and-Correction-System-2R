# P225 (ASTRA): one role's REW conversation is one step in `secs-rew` (A39)

Worktree `E:\wt\a26-rew`, branch `a26/rew`. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-rew` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report.

Allowed files: `crates\secs-rew\**` and
`crates\secs-service\src\measure\rew.rs`, plus the tests of both crates
(`crates\secs-rew\tests\rewapi_real.rs`,
`crates\secs-service\tests\measure_ipc.rs`). Do not touch other
`secs-service` files (another worker edits `measurement.rs` and
`session.rs`), the UI, docs, `features.toml` or the changelog.

## Why (2026-12 architecture review, A39)

The per-role body of `RewClient::run_position`
(`crates\secs-rew\src\client.rs` around 1007-1096) and the service's
`RoleRecorder::record_role` for `RewClient`
(`crates\secs-service\src\measure\rew.rs` around 237-401) run the same
conversation in the same order: output channel, naming, notes
(`"SECS {base}{suffix} P{pos} ({} timing)"`), `measurement_ids`,
`start_sweep`, `wait_for_new_measurement`, `abort` on cancel, and the same
Korean progress texts. They differ in three ways:

1. The service subscribes to REW's progress once per role and reports a
   subscribe failure (TD-215). `run_position` subscribes once per position
   and drops the failure.
2. The type of the current role differs: `Option<String>` in the service,
   empty `String` as "none" in `run_position` (TD-172).
3. On cancel the service returns `None` for the role, and `run_position`
   breaks out of its loop.

Production goes `measurement.rs` → `measure_recording` → `record_role`.
`run_position` is reached only from `measure_position` and `FakeRew`, and no
production code calls REW's `measure_position`. So the recorded-conversation
test in `crates\secs-rew\tests\rewapi_real.rs` proves a conversation that
does not ship, and the conversation that ships is proven separately by the
service's `tests\measure_ipc.rs`. About fourteen `RewClient` methods are
`pub` only because the service forked the conversation.

**The service's version is the reference.** It is the one that ships.
Keep its behaviour for all three differences: per-role subscription with the
failure reported, `Option<String>`, and `None` on cancel.

## What to do

1. In `secs-rew`, add the step (names are suggestions, keep them if they fit):

   ```rust
   /// What one role's sweep produced.
   pub struct RoleOutcome {
       /// The measurement, `None` when the sweep was cancelled.
       pub result: Result<Option<MeasurementResult>, RewError>,
       /// Why subscribing to REW's progress failed; the sweep still ran.
       pub subscribe_error: Option<String>,
   }

   impl<T: Transport> RewClient<T> {
       /// Runs one role's sweep at `pos`: the conversation the app ships.
       /// `current_role` holds the role while its sweep runs and `None`
       /// otherwise; progress from REW is reported only for that role.
       pub fn record_role(
           &mut self,
           plan: &MeasurementPlan,
           role: &str,
           pos: u32,
           on_progress: Option<ProgressCallback>,
           current_role: &Arc<Mutex<Option<String>>>,
           cancel: &CancelToken,
       ) -> RoleOutcome;
   }
   ```

   The body is the service's current `record_role` body, moved. The
   configuration call (`configure`) stays a separate call made once per
   position, as today.
2. `run_position` becomes `configure` followed by `record_role` per role; it
   stops at the first role whose result is `Ok(None)` (cancelled) and returns
   the results so far, or the first `Err`. Its own current-role state becomes
   `Option<String>`. Its subscribe failures are ignored as today: it returns
   only results, so say so in its rustdoc.
3. The service's `RoleRecorder for RewClient` becomes a conversion only:
   call `record_role` and map `RoleOutcome` to `RecordedRole` /
   `MeasureError::{Rew, RewAfterSubscribeFailure}` exactly as today. Keep
   the `RoleRecorder` trait and its two adapters (`RewClient`, `FakeRew`).
4. Methods of `RewClient` that are now used only inside `secs-rew`: make them
   `pub(crate)` unless an example, test or other crate uses them (grep the
   whole workspace including `examples` and `bindings`). `secs-rew` is a
   published crate; narrowing its surface is acceptable at 0.x (the release
   gate picks the bump). List every method you narrowed and every one you
   kept public with its outside caller.
5. If `measure_recording` and `measure_position` in `measure\rew.rs`
   (around 485-517 vs 580-612, and 555-567 vs 633-645) still repeat the same
   lines after this, fold the repeated part into one private function.
   Only do this if it is mechanical. If it is not, leave it and say why.
6. Tests:
   - Point the recorded-conversation test in `rewapi_real.rs` (with
     `RecordedTransport`) at `record_role` and at `run_position`.
   - Add a `record_role` case where subscribing to progress fails: the
     outcome carries `subscribe_error` and the sweep result.
   - Add a cancelled case: `Ok(None)` plus the `cancelled` progress event.
   - Keep the service tests in `measure_ipc.rs` that check observable
     behaviour (subscribe-failure notice, role display) unchanged and passing.
   - If a service test checked only the conversation itself, which the
     `secs-rew` test now covers, you may delete it. List each deleted test.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-rew -p secs-service --all-targets --locked -- -D warnings
cargo test -p secs-rew --locked --no-fail-fast
cargo test -p secs-service --locked --no-fail-fast -- measure rew
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p secs-rew --locked
```

## Report

- Files changed.
- The step's signature and how `run_position` and the service use it.
- Methods narrowed to `pub(crate)` and methods kept public (with caller).
- Tests added, moved or deleted.
- The tail of every check, including failures you could not resolve.
