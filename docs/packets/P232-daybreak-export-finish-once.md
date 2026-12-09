# P232 (Daybreak): one export finish, one table of kind facts, no uncalled `secs-export` writers (A49)

Worktree `E:\wt\a26-export`, branch `a26/export`. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-export` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report.

Allowed files: `crates\secs-service\src\export.rs`,
`crates\secs-service\src\export_plan_tests.rs`,
`crates\secs-service\src\design_export.rs`,
`crates\secs-service\src\export_folder.rs` (if it exists; otherwise the file
that holds `export_folder` logic), `crates\secs-service\src\apply.rs` (only
where it reads export kind facts), `crates\secs-export\src\lib.rs` and the
tests of `secs-service` and `secs-export`, and `apps\secs2r-cli\src\commands.rs`
(only its export-kind branches). Do not touch `secs-filters`, `secs-camilla`,
`secs-graph` or `secs-mdat` (the next packet changes those), the UI, docs,
`features.toml` or the changelog.

## Why (2026-12 architecture review, A49; ADR 0043, ADR 0060)

- `Service::start_export` (`export.rs` around 950-1419) is about 470 lines.
  One function holds:
  - source preparation, including a recalibration it runs inside around
    1229-1293;
  - the MIMO variables (around 1107-1153);
  - writer selection (around 1162-1332);
  - the finish (around 1333-1417).
- The measurement-export branch writes the finish a second time (around
  1020-1045 against 1392-1416).
- `plan_export` is about 400 lines, with two 21-field `ExportPlan` literals
  (around 690-733 and 907-947).
- About twenty branches on the export kind sit in `export.rs`. More are in
  `kind_name` (`design_export.rs` around 171-180), the export-folder code
  (around 86-113) and the CLI's `commands.rs` (around 387-392, 421-426).
- `ExportGraph::build` runs twice per export: once inside the writer and once
  in `design_export.rs` around 283.
- `secs-export`'s five file writers have no production caller:
  - `export_mdat`, `export_mdat_with_mimo_using`, `export_before_after_mdat`,
    `export_before_after_mdat_with_mimo_using`, `export_rew_mdat_using`
    (`lib.rs` around 813-963);
  - the last one is not called even by tests.
- The service uses only the item builders. Its two mdat writers each repeat
  "make the UUIDs first, then call `secs_mdat::build_reported`"
  (`export.rs` around 256-270 and 308-322).
- The file name `SECS 보정 설계 {label}.mdat` is a literal in both crates
  (`secs-export` around 853, `export.rs` around 324).
- The service tests compare bytes against those uncalled functions
  (`crates\secs-service\tests\export.rs` around 1526-1543), that is, against
  a second implementation instead of the production path.

## What to do

1. **One finish.** Extract the finish into one function that both the design
   branch and the measurement branch of `start_export` call: compute
   provenance, the manifest, replacing a named folder, the index, and the
   export record.
   - Behaviour and the order of side effects stay as they are. Read both
     copies and list every difference you find before you merge them.
   - If the two copies differ on purpose (for example, the measurement
     export writes no manifest), the shared function takes that as an
     explicit parameter. Do not drop it.
2. **One kind table.** Gather the per-kind facts into one place keyed by
   `ExportKind`: folder tag, display or kind name, whether it is a filter
   kind, whether it needs a design name, whether it writes a manifest, and
   any other fact the branches test.
   - `kind_name`, the export-folder code and the CLI branches read it.
   - A `match` with no `_` arm is fine as the table; what matters is that
     each fact has one place.
   - `secs_types::rules::EXPORT_FOLDER_TAGS` exists. If its values are the
     folder tags, read them from there.
3. **Build the graph once.** The writer and the manifest use the same
   `ExportGraph`.
4. **`secs-export` gives one "items to bytes" function.**
   - It takes the items, a UUID source, the time, and the progress.
   - Both service mdat writers call it. The UUID and `build_reported`
     repetition goes away.
   - The `SECS 보정 설계 {label}.mdat` name comes from one function in
     `secs-export`.
   - Delete the five `export_*` file writers. `secs-export` is a published
     crate; removing unused public items is acceptable at 0.x (ADR 0060 did
     the same), and the release gate picks the bump.
   - Before deleting, grep the whole workspace, including `examples`,
     `bindings` and `tools`.
5. **Tests.**
   - The service byte tests compare against the production function, not a
     deleted second implementation. Pin the bytes they produce today as
     goldens before you delete the old functions, so the change is proven
     byte-identical.
   - The existing export tests are the gate for the finish and the table.
     Add a test only where the merge of the two finish copies needed an
     explicit parameter (one case per value).

`plan_export`'s two `ExportPlan` literals:
- If one constructor with the varying fields as arguments makes them shorter
  and clearer, do it.
- Otherwise leave them and say why.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-service -p secs-export -p secs2r-cli --all-targets --locked -- -D warnings
cargo test -p secs-export --locked --no-fail-fast
cargo test -p secs-service --locked --no-fail-fast
cargo test -p secs2r-cli --locked --no-fail-fast
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p secs-export --locked
```

## Report

- Files changed.
- The differences between the two finish copies and how the shared function
  handles each.
- The kind table and every branch that now reads it.
- The new `secs-export` function, the deleted functions, and the workspace
  grep that shows no caller.
- How the byte goldens were pinned before deleting.
- The tail of every check, including failures you could not resolve.
