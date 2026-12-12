# P235 (Daybreak): one module reads the stored measurements (A50)

Worktree `E:\wt\a26-step2` (branch `fix/audit-2026-12-loader`). Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-step2`, `CARGO_INCREMENTAL=0`,
`CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` for every cargo
command. Do not commit, do not push. Run every command in the foreground and
end your turn only after the report.

Allowed files: `crates\secs-service\src\measurement_load.rs` (new),
`crates\secs-service\src\lib.rs` (the `mod` line),
`crates\secs-service\src\calibration.rs`, `crates\secs-service\src\session.rs`,
`crates\secs-service\src\mic_calibration.rs`, and any other file of
`crates\secs-service\src` that stops compiling (name it in the report). Do not
touch tests under `crates\secs-service\tests`, other crates, the UI, docs,
`features.toml` or the changelog.

## Why (2026-12 architecture review, A50)

Reading the stored impulse responses is spread over two modules that call
each other:

- `calibration.rs` (about lines 560-776) holds the microphone curve parsing
  (`mic_curve`, `has_valid_meter_calibration`, `curve_arrays_present`,
  `response_correction`), the corrected IR read
  (`measured_ir_with_curve_status_from_source`,
  `measured_ir_with_curve_status`, `measured_ir`) and the measurement set
  loader (`load_measurements_with_notices`, `load_measurements_progress`,
  and its `LoadedMeasurements { measurements, notices }`).
- `session.rs` (about lines 860-1046) holds the memory reservation
  (`measurement_bytes`, `reserve_measurements`), its own
  `LoadedMeasurements { project, values, notices }` and `LoadedOriginals`,
  and the `ProjectSnapshot` methods `load_measurements`,
  `load_measurements_with` and `load_originals`. These call back into
  `calibration.rs`, and `calibration.rs` calls `ProjectSnapshot::load_measurements`.
- `session.rs`'s `StoreEdit::measured_ir` and `mic_calibration.rs` (about
  line 127) also reach into `calibration.rs`.

## What to do

This is a move, not a rewrite. Behaviour, error values, notice codes and
parameters, progress stages, cancellation points and the memory reservation
stay exactly as they are.

1. **Baseline.** Before changing anything run
   `cargo test -p secs-service --all-targets --locked` and record the
   passed/failed/ignored counts of every test binary.
2. **Create `crates\secs-service\src\measurement_load.rs`** and move into it,
   bodies unchanged:
   - from `calibration.rs`: `mic_curve`, `has_valid_meter_calibration`,
     `curve_arrays_present`, `response_correction`,
     `measured_ir_with_curve_status_from_source`,
     `measured_ir_with_curve_status`, `measured_ir`,
     `load_measurements_with_notices`, `load_measurements_progress`, and the
     struct they return. Two structs cannot share the name
     `LoadedMeasurements` in one module: rename calibration's to
     `MeasurementRead` (fields unchanged).
   - from `session.rs`: `measurement_bytes`, `reserve_measurements`,
     `LoadedMeasurements`, `LoadedOriginals`, and the three `ProjectSnapshot`
     methods `load_measurements`, `load_measurements_with`, `load_originals`,
     as an `impl ProjectSnapshot` block in the new module. Leave
     `ProjectSnapshot` itself, `ProjectSnapshot::of` and
     `log_source_warnings` in `session.rs`. If a moved method needs a private
     field, give the field `pub(crate)` rather than adding an accessor.
   - the unit tests of `calibration.rs` that exercise only moved code move
     with it, with their helpers if nothing else uses them:
     `calibration_names_configured_speakers_without_a_measurement` and
     `attached_calibration_is_removed_before_the_engine`. Keep the test
     function names: `features.toml` refers to tests by function name.
3. **Callers** use the new module: `StoreEdit::measured_ir`,
   `mic_calibration.rs`, `calibration.rs`'s `Snapshot::load`, `curves.rs`,
   `export.rs` and the remaining tests. Visibility stays `pub(crate)` or
   narrower; make a moved item private when only the new module uses it.
4. **Module doc comment** at the top of `measurement_load.rs` (English,
   plain): it reads a project's stored impulse responses. For computation the
   microphone and sound card curves attached to a measurement are removed
   (ADR 0015, docs/DEVIATIONS.md D45); the original-measurement export keeps
   the stored samples as they are (F19). It owns the
   `calibration_curve_invalid` and `calibration_roles_unmeasured` notices
   (D60), the read-measurements progress stage, the cancellation checks
   between files, and the memory reservation for a whole set.
5. **Check the dependency is gone:** after the move, `calibration.rs` contains
   no IR reading, and `session.rs` does not name `calibration` for
   measurements. Show `grep -n "calibration::" crates\secs-service\src\session.rs`
   and `grep -n "measurement_load" crates\secs-service\src\*.rs` in the report.

Do not add new tests: the existing suite is the contract for a move.

## Verify (foreground)

```
cargo fmt --all -- --check
cargo clippy -p secs-service --all-targets --locked -- -D warnings
cargo test -p secs-service --all-targets --locked
RUSTDOCFLAGS="-D warnings" cargo doc -p secs-service --no-deps --document-private-items --locked
```

Every count from step 1 must be the same: no test lost, none failing.

## Report

- Files changed, with one line each on what moved.
- The baseline and final test counts per test binary, side by side.
- The two `grep` outputs from step 5.
- Anything you could not move without changing a body, and why.
