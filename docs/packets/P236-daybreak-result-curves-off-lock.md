# P236 (Daybreak): result curves are computed after the session lock is released (A51)

Worktree `E:\wt\a26-step2` (branch `fix/audit-2026-12-loader`). P235 is
committed there before this starts. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-step2`, `CARGO_INCREMENTAL=0`,
`CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` for every cargo
command. Do not commit, do not push. Run every command in the foreground and
end your turn only after the report.

Allowed files: `crates\secs-service\src\curves.rs`,
`crates\secs-service\src\measurement_load.rs`,
`crates\secs-service\src\results.rs` only if a clone helper is missing there,
and `crates\secs-service\src\curves_tests.rs` if it exists. Do not touch
`crates\secs-service\tests`, other crates, the UI, docs, `features.toml` or the
changelog.

## Why (2026-12 architecture review, A51)

`Service::result_curves` (`curves.rs`, about lines 342-586) runs entirely
inside one `self.with_open(...)` closure, so the session mutex is held for the
whole computation:

- before any calibration, the SPL tab reads a measurement WAV
  (`open.store_mut().measured_ir(&role, 1)`) and computes
  `Design::measurement_spl`;
- the XO tab builds `XoPreview::new(design).curves(...)`;
- the BA tab runs `sub_combine(design)`;
- every tab samples the target and builds the series.

Every other request that needs the session waits for that time.
`measurement_curves` in the same file already follows the right pattern: it
takes what it needs under the lock (`ProjectSnapshot::of`, keys), releases the
lock, and reads and computes outside.

## Decisions (made; do not reopen)

1. **Scope is `result_curves` only.** `result_lines` stays as it is: its
   summary and lines must come from one lock
   (`tests\curves.rs` `result_lines_summary_and_lines_come_from_one_lock_td213`).
2. **Split into two functions.**
   - `fn curves_input(open: &OpenProject, ticket: ProjectTicket, params: &ResultCurvesParams, compute_key: &ComputeIdentity) -> Result<CurvesInput, IpcError>`
     runs under the lock and only copies. It takes everything the computation
     reads from one lock:
     - `subs_only`, `stale`, and the project's `calibration_from_project`
       settings;
     - the project target and `project.xo`;
     - for the chosen run, its `Arc<Design>` (`shared_design()`) and a clone
       of its `settings`;
     - the shown live MIMO SPL values (`mimo.run.spl_mimo`, clone the vector);
     - for the no-run SPL case, a `ProjectSnapshot` and the chosen role. Keep
       the role selection rule exactly as it is now: `params.channel`, else
       the first configured speaker measured at position 1, and only if
       position 1 has that role.
   - `fn curves_from(input: CurvesInput, params: ResultCurvesParams) -> Result<ResultCurvesResult, IpcError>`
     is a free function. It must not take `&Service`, `&Session`,
     `&OpenProject` or anything that can reach the session: that is how the
     type system keeps the lock out of the computation. Everything the current
     closure computes moves here unchanged, including the axes, `rc_band_hz`,
     `rc_bands_hz` and the input high-pass adjustment.
   - `Service::result_curves` validates `xo_hz` as now, takes the lock the
     way `measurement_curves` does (`lock(&self.session)`, `session.ticket()?`,
     `session.require()`), calls `curves_input`, drops the guard, then calls
     `curves_from`.
3. **The pre-run measurement read goes through the loader module.** Add
   `ProjectSnapshot::measured_ir(&self, role: &str, pos: i64) -> Result<(Vec<f32>, u32), IpcError>`
   to `measurement_load.rs`. It opens
   `MeasurementStore::new(&self.path, self.project.clone())` and calls
   `measured_ir_with_curve_status_from_source` with the source from
   `self.sources`, so the attached curves are removed exactly as today. Map
   the error the same way the current call maps it. No memory reservation:
   the current path has none either. (The snapshot's `sources` come from
   `sources_by_position`, which filters like `source_of`; P235's review
   checked this.)
4. **A request answers from its snapshot.** If the project changes after the
   lock is released, the response still describes the inputs taken under the
   lock. The screen asks again on the change events, as it does for
   `measurement_curves`. Do not re-check the ticket after computing. Say this
   in the doc comment of `curves_from`.
5. **Output is unchanged.** Same curves, values, order, axes and flags for
   every tab and every case. The existing fixture tests are the contract.

## Verify (foreground)

```
cargo fmt --all -- --check
cargo clippy -p secs-service --all-targets --locked -- -D warnings
cargo test -p secs-service --all-targets --locked
RUSTDOCFLAGS="-D warnings" cargo doc -p secs-service --no-deps --document-private-items --locked
```

Record the per-binary counts before you change anything and after; they must
match. `tests\curves.rs` must pass unchanged.

## Report

- Files changed and what moved where.
- The `CurvesInput` struct as written.
- The baseline and final counts per test binary.
- Show that `curves_from` cannot reach the session: its signature, and
  `grep -n "lock(\|with_open\|read_open" crates\secs-service\src\curves.rs`.
