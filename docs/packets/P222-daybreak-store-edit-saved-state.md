# P222 (Daybreak): `StoreEdit` knows what each write saved (A40)

Worktree `E:\wt\a26-a40`, branch `a26/a40`. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-a40` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report.

Allowed files: `crates\secs-service\src\session.rs`,
`crates\secs-service\src\measurement.rs`,
`crates\secs-service\src\mic_calibration.rs`,
`crates\secs-service\src\curves.rs`,
`crates\secs-service\src\calibration.rs` (only `measured_ir` and
`measured_ir_with_curve_status` signatures, if step 3 needs it),
`crates\secs-service\src\export_plan_tests.rs`, and the tests of
`secs-service`. Read `crates\secs-project\src\record.rs` but do not change
`secs-project` (another worker may be in that crate). Do not touch the UI,
docs, `features.toml` or the changelog.

## Why (2026-12 architecture review, A40; ADR 0044)

`OpenProject::store_mut()` returns a `StoreEdit` that marks the project dirty
on drop whenever a write method ran. Some `MeasurementStore` methods already
save the project file (`MeasurementStore::record` calls `self.save()` at
`record.rs:521`), so five call sites in `measurement.rs` (around 523, 619,
707, 742, 1070) call `open.mark_saved()` right after to undo the flag, and
`mic_calibration.rs` (around 368-407) records `was_dirty` and restores it
because `replace_source` writes only a side file. Every caller therefore has
to know which store method saved what, which is the fact ADR 0044 meant
`OpenProject` to hide. Forgetting the undo shows a saved project as unsaved;
calling it wrongly shows unsaved changes as saved.

## What to do

1. In `session.rs`, make `StoreEdit` decide the saved state itself:
   - At creation it remembers `store.save_count()` (`record.rs:799`).
   - Every write method records whether it changed the in-memory project
     (classify each method by reading `record.rs`: `start_position`,
     `clear_position`, `record`, `remove_position`, `restore_position`,
     `replace_source`, `write_result`, `save`). After each call, if
     `save_count()` went up during that call, everything changed so far is on
     disk: clear the pending change and note that a save happened.
   - On drop: a pending in-memory change sets `dirty = true`; otherwise a save
     during the edit sets `dirty = false`; otherwise `dirty` is left alone.
     A method that writes only a side file (as `replace_source` does, if
     `record.rs` confirms it) leaves `dirty` alone.
   - `record` that fails with `RecordError::SaveFailed` changed memory but did
     not save: the project ends dirty, as today.
   - Put the per-method classification in one place (a doc comment table on
     `StoreEdit` is enough) so the next write method has one line to add.
2. Delete the `open.mark_saved()` calls that only undo `StoreEdit`'s flag in
   `measurement.rs`, and `was_dirty` with its conditional `mark_saved()` in
   `mic_calibration.rs`. Keep `mark_saved()` where a real project save happens
   outside `StoreEdit` (for example `session.rs` around 364 and 1449; read
   each before deciding, and list in the report every call you removed or
   kept and why). Test-only uses in `export_plan_tests.rs` and the
   `mic_calibration.rs` tests may stay if they set up a state rather than
   undo `StoreEdit`.
3. Reads go through `OpenProject::store()`: `mic_calibration.rs` (`status`
   around 286, 316, 325) and `curves.rs:406` (`measured_ir`). If a read needs
   `&mut MeasurementStore` only to fill a cache, say so in the report and
   pick one: change it to take `&MeasurementStore` when nothing is cached, or
   keep a clearly named reading method on `StoreEdit` that does not count as a
   write. `StoreEdit::measured_ir` and `source_of` must not mark anything.
4. Tests (red first where the behaviour is new): in `session.rs`'s
   `commit_tests` module (or a new `store_edit_tests` module beside it), one
   case per write method: the dirty flag after the edit matches the table
   (record saved → clean; record save failed → dirty; memory-only change →
   dirty; side-file only → unchanged from before; memory change followed by
   `save()` → clean; `save()` followed by a memory change → dirty). Use a
   temporary project folder the way the neighbouring tests do. The existing
   dirty assertions in `crates\secs-service\tests\measure_ipc.rs` and the mic
   calibration tests must pass unchanged.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-service --all-targets --locked -- -D warnings
cargo test -p secs-service --locked --no-fail-fast
```

## Report

- Files changed.
- The classification table (method, changes memory, saves project file,
  side file only) and where in `record.rs` you read each fact.
- Every `mark_saved()` call removed or kept, with the reason.
- What you did with the `&mut` reads.
- The tail of every check, including failures you could not resolve.
