# P237 (Daybreak): one meter-window rule and one recording check in secs-audio (A55)

Worktree `E:\wt\a26-step3` (branch `fix/audit-2026-12-audio`). Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-step3`, `CARGO_INCREMENTAL=0`,
`CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` for every cargo
command. Do not commit, do not push. Run every command in the foreground and
end your turn only after the report.

Allowed files: `crates\secs-audio\src\session.rs`, `crates\secs-audio\src\level.rs`,
`crates\secs-audio\src\measurement.rs`, `crates\secs-audio\src\lib.rs`, a new
private module `crates\secs-audio\src\meter_window.rs`,
`crates\secs-audio\tests\session_fake.rs`, `crates\secs-audio\tests\input_meter.rs`.
Nothing else: not `secs-sys`, not `secs-service`, not docs, `features.toml` or
the changelog. `secs-audio` is a published crate: add no public item.

## Why (2026-12 architecture review, A55)

Two places cut the captured input into 0.1-second meter windows:

- `session.rs` `MeterWindow::copy_read` (about lines 139-196), for the meter
  that runs during a measurement session (`SessionEvent::InputWindow`);
- `level.rs` `input_meter` (about lines 139-227), for the stand-alone input
  meter.

They treat a capture discontinuity differently. `level.rs` marks the window in
progress when a read reports a discontinuity and clears the mark when that
window ends. `session.rs` sets the mark again for every frame of the
discontinuous read. So when a discontinuous read crosses a window boundary,
the input meter reports the window after the boundary and the session meter
drops it too.

And `measurement.rs` (about lines 219-240) and `level.rs` (about lines
337-357) both reject a recording with the same three checks in the same order:
discontinuity (`RecordingIssue::Gap`), then playback underruns (`Underrun`),
then non-finite samples (`NonFinite`).

## Decision (made; do not reopen)

A discontinuity is a break at the start of the read that reports it. Only the
window that contains the break is dropped: the window in progress when the
discontinuous read starts (or the window it starts, if none is in progress).
Windows that begin after that break hold contiguous samples and are reported.
An empty read that reports a discontinuity marks the window in progress. A
window with a non-finite sample on the metered channel is dropped. This is
the input meter's current behaviour; the session meter changes to it.

## What to do

1. **Red first.** In `tests\session_fake.rs`, add a test where, with the meter
   on, a read that reports a discontinuity arrives while a window is partly
   filled and carries enough frames to cross into the next window, followed
   by contiguous reads. Assert the window holding the break is not sent and
   the window after it is sent with the expected samples. Extend or add a
   fake as needed (the existing `Fake` reports a discontinuity only when its
   cursor reaches 7). Run it and show that it fails today, with the output.
2. **Pin the input meter.** In `tests\input_meter.rs`, add the same scenario
   for `input_meter` (expect it to pass today), and one where an empty read
   reports the discontinuity.
3. **One window cutter.** Add `meter_window.rs` (private, `pub(crate)` items)
   with one type that takes each read (`&[f32]` interleaved, the channel
   count, the metered channel index, the discontinuity flag) and yields each
   finished window of `sample_rate / 10` frames (at least 1) that is not
   dropped. Allocation stays as now: reserve the window once with
   `try_reserve_exact` and map a failure to the same `AudioError::Backend`
   text each caller uses today. Both `MeterWindow` in `session.rs` and the
   loop in `input_meter` use it. `input_meter` keeps its own checks
   (frames > window, cancellation, `stop_when` after each window, the 5 ms
   sleep on an empty read) and converts the window to `f64` for
   `analyse_level` as now.
4. **One recording check.** Add
   `pub(crate) fn check_recording(recording: &Recording) -> Result<(), AudioError>`
   (in `session.rs`, beside `Recording`) with the three checks in the order
   above and the same error values and detail strings. `measurement.rs` and
   `level.rs` call it. `level.rs` still returns its `level_error` only after
   this check, as now.
5. Existing tests pass unchanged, including
   `measurement_rejects_recording_issues_in_priority_order`,
   `level_check_rejects_each_recording_issue` and
   `session_meter_sends_selected_channel_and_drops_bad_windows`.

## Verify (foreground)

```
cargo fmt --all -- --check
cargo clippy -p secs-audio --all-targets --locked -- -D warnings
cargo test -p secs-audio --all-targets --locked
RUSTDOCFLAGS="-D warnings" cargo doc -p secs-audio --no-deps --document-private-items --locked
```

Record the per-binary counts before you change anything and after.

## Report

- The red test's name and its failing output before the change.
- Files changed and what each does now.
- Baseline and final counts per test binary (new tests named).
- Confirm no new `pub` item in `secs-audio` (show `git diff` lines that add `pub `).
