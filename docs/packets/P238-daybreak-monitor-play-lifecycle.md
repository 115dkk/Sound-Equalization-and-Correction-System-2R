# P238 (Daybreak): one play lifecycle and one failure policy for the level monitor (A44)

Worktree `E:\wt\a26-step3` (branch `fix/audit-2026-12-audio`; P237 is
committed there). Set `CARGO_TARGET_DIR=C:\cargo-target\a26-step3`,
`CARGO_INCREMENTAL=0`, `CARGO_PROFILE_DEV_DEBUG=0` and
`CARGO_PROFILE_TEST_DEBUG=0` for every cargo command. Do not commit, do not
push. Run every command in the foreground and end your turn only after the
report.

Allowed files: `crates\secs-service\src\monitor.rs`,
`crates\secs-service\tests\monitor.rs`, and if a seam is missing,
`crates\secs-service\src\measure\native.rs` or `crates\secs-service\src\measure\mock.rs`
(say why). Nothing else: no IPC types, no UI, no docs, no `features.toml`, no
changelog.

## Why (2026-12 architecture review, A44)

`monitor.rs` runs the level monitor with two loops: `sampled_loop` (native
and mock, about lines 155-234) and `rew_loop` (about lines 300-403). Each
writes the same lifecycle by hand: the play generation, attaching the play's
cancel token, the 2.5-second play, storing the settled level, and the
`level_play_end` log. `JobEvent::Meter` is also built in two places
(`send_meter` and inside `rew_loop`). `monitor_loop` and `sampled_loop` take
nine and seven arguments behind `#[allow(clippy::too_many_arguments)]`.

The two loops also handle a failed play differently:

- REW: a play that fails to start stops the generator, sends
  `level_play_end` with `outcome: "failed"` and the error, and keeps the
  monitor running for the next play
  (`rew_level_monitor_survives_a_failed_play_td265`). But a role with no
  output ends the whole job (`input("role", "role has no output")?`).
- Native and mock: any play error other than `Cancelled` ends the whole job
  (`return Err(level_error(...))`). No test covers a native play that fails
  after the monitor started.

## Decision (made; do not reopen)

A failure that belongs to one play ends that play, not the monitor:

- `level_play_end` is sent once with `outcome: "failed"`, `error_code` (wire
  spelling, as now) and `detail`;
- nothing is stored for that play;
- the play's generation counts as handled, so the next `LevelPlay` request
  starts a new play.

This covers every error from a play: a role the plan cannot play (no output,
unknown role), and an audio or REW error while starting or running the play.
REW keeps stopping the generator after a failed start, as now.

The monitor itself ends only when what it runs on fails: the REW level
monitor cannot start, or the native continuous input meter (the
`input_meter` call between plays) returns an error other than the job's own
cancellation. These keep their current error mapping (`level_error`,
`rew_error`).

Everything else stays: the 2.5-second play, storing the last settled level
on `done`, `stopped` when a newer request or cancellation interrupts, the
`Meter` event fields, the order of events, and cancellation.

## What to do

1. **Red first.** In `tests\monitor.rs`, add a native-method test: start the
   monitor with a fake audio backend (`Deps::audio_backend`) whose first play
   fails after the monitor started and whose second play succeeds. Assert a
   `level_play_end` with `outcome: "failed"` and an `error_code` for the first
   role, no `Finished` event for the job, then `outcome: "done"` for the
   second play and its stored level. Run it and show that it fails today.
   Add the same for a role with no output on REW (today it ends the job).
2. **One lifecycle.** Put the shared parts in one place in `monitor.rs`:
   - a `struct Monitor<'a>` (or similar) that holds the session, state,
     ticket, job and plan, so no function needs the clippy allow;
   - one function that builds and sends `JobEvent::Meter` from
     `(input_dbfs, peak_dbfs, spl_db, clip)`, used by both loops;
   - one place that finishes a play with `done` (store, then send),
     `stopped` or `failed` (send with the error) and marks its generation
     handled.
   Keep the two loops' own driving code: REW's asynchronous callback and
   100 ms polling, and native's blocking `input_meter` between plays, stay as
   they are, on the threads they use now.
3. Remove `#[allow(clippy::too_many_arguments)]` from `monitor.rs`.
4. Existing monitor tests pass unchanged, in particular
   `rew_level_monitor_survives_a_failed_play_td265` and
   `monitor_errors_are_classified`. If `monitor_errors_are_classified`
   asserts that a play error ends the job, it contradicts the decision: name
   the assertion in the report and change only that assertion.

## Verify (foreground)

```
cargo fmt --all -- --check
cargo clippy -p secs-service --all-targets --locked -- -D warnings
cargo test -p secs-service --all-targets --locked
RUSTDOCFLAGS="-D warnings" cargo doc -p secs-service --no-deps --document-private-items --locked
```

Record the per-binary counts before you change anything and after.

## Report

- The red tests' names and their failing output before the change.
- Files changed and the shape of the shared lifecycle (types and functions).
- Baseline and final counts per test binary.
- Any existing assertion you changed, with the reason.
