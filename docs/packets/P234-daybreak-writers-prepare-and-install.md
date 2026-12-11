# P234 (Daybreak): each writer is a prepare/install pair; one bundle installer (A34)

Worktree `E:\wt\a26-export` (the same as P232 and P233; their work is
committed on `a26/export` before this starts). Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-export` for every cargo command. Do not
commit, do not push. Run every command in the foreground and end your turn
only after the report.

Read first: `docs\adr\0043-export-plan-writer-adapters.md`, the section
"보충: 작성기는 준비와 설치 한 쌍이고 묶음 설치는 한 곳입니다(2026-12-10)".
It is the decision this packet implements. Also read ADR 0047's progress
decision.

Allowed files: `crates\secs-filters\**`, `crates\secs-camilla\**`,
`crates\secs-graph\src\files.rs` and `crates\secs-graph\src\emit\fir.rs`,
`crates\secs-mdat\src\builder.rs`, `crates\secs-service\src\export.rs`,
`crates\secs-service\src\design_export.rs`, the tests and examples of those
crates, and other callers that stop compiling (name them). Do not touch the
UI, docs, `features.toml` or the changelog.

Byte rule: every exported file stays byte-identical. Every golden in
`secs-filters`, `secs-camilla`, `secs-graph`, `secs-mdat` and `secs-service`
passes unchanged. The one intended behaviour change is step 1.

## Why (2026-12 architecture review, A34)

See the ADR supplement. In short:

- **Too many entry points per writer.** Equalizer APO has seven public entry
  points, all funnelling into a private 12-parameter
  `write_eqapo_observed_at`:
  - `export_eqapo`, `export_eqapo_with_options`,
    `export_eqapo_observed_with_options`,
    `export_eqapo_observed_with_channels`, `export_eqapo_reported`;
  - `write_eqapo`, `write_eqapo_observed`.

  The filter text has the same shape with four plus two. The convolution has
  five plus `PreparedConvolution::{install, install_observed,
  install_reported}`. `secs-camilla` has three `make_config`, two
  `prepare_config`, two `install_prepared`, two `write_config` and two
  `export`. Production calls only the `*_reported` variants, from
  `crates\secs-service\src\export.rs`.
- **Copied bundle code.** `secs-filters`' `write_bundle_observed_reported`
  copies `secs_graph::files::write_bundle_reported` and adds one
  `after_stage_write` call. `Installed` is defined twice (`secs-filters` and
  `secs-camilla`).
- **Two install meanings.**
  - `EqapoWriter::prepare` and `FilterTextWriter::prepare` write into a
    `.name.prepare-<job>` folder, and `write` swaps the whole folder
    (`PreparedFolder`, `replace_folder_with_log`).
  - CamillaDSP and the convolution prepare in memory and install file by
    file.
  - With no design name and an existing folder (`plan_export`'s
    `staging = final_folder`, reachable from the CLI and the public API),
    Equalizer APO and the filter text move that folder's unrelated files to a
    backup and delete them. CamillaDSP and the convolution keep them. No test
    pins this.
  - `leftover_backup` is dropped in two kinds (`export.rs` around 147-165).
  - The `export.write` and `export.install` progress comes before commit for
    two kinds and after commit for the other two.
- **The progress contract is written by hand six times.** "Starts at
  (0, total), ends at (total, total), silent when total is 0" appears in
  `files.rs`, `secs-filters` `lib.rs`, `emit\fir.rs`, `design_export.rs`,
  `export.rs` and `secs-mdat` `builder.rs`. `secs_compute::StageProgress`
  already holds that contract and the 100 ms report interval.

## What to do

1. **Red first.** Add a `secs-service` test, in `tests\export_folder.rs` or
   beside it: an export with no design name into an existing folder that
   holds an unrelated file. One case per kind: CamillaDSP, convolution,
   Equalizer APO, filter text.
   - Assert that the unrelated file is still there with its bytes, and that
     the export's files are written.
   - Run it. Equalizer APO and filter text fail today; say so with the
     output.
2. **One bundle installer in `secs-graph` `files`.**
   - It handles staging, backup, the test hook `after_stage_write`, and
     progress through `&secs_compute::Context` (a `ctx.stage(...)` with
     `StageProgress`).
   - Delete the `secs-filters` copy and its `Installed`. `secs-camilla` uses
     the `secs-graph` one.
3. **One prepare/install pair per writer.**
   - In `secs-filters` (Equalizer APO, filter text, convolution) and
     `secs-camilla`, each kind exposes one function that prepares the files
     in memory and one install step, or uses the `secs-graph` installer
     directly.
   - Both take `&Context` for cancel and progress.
   - Delete the convenience variants. Move what tests need into test
     helpers: `cfg(test)`, or a `test-support` feature if another crate's
     tests need them, following how `secs-engine` does it.
   - The test hook `boundary` in `secs-camilla` stays.
   - These crates are published. Removing public items is acceptable at 0.x,
     and the release gate picks the bump.
   - If you change a `Cargo.toml` dependency of a published crate, say so.
     Claude then runs the publish dry run.
4. **Same install for every kind in the service.**
   - `EqapoWriter` and `FilterTextWriter` prepare in memory and install file
     by file, like the other two. `PreparedFolder` and the folder swap leave
     this path.
   - Keep `replace_folder_with_log` only if the named-design replacement
     (DEVIATIONS F21, a temporary folder next to the destination, then a
     swap) still needs it. Say which.
   - `leftover_backup` is handled the same way for all kinds.
   - `export.write` and `export.install` are reported at the same point
     relative to commit for all kinds. Pick the order the convolution and
     CamillaDSP use today, and say what it is.
   - The step 1 test passes.
5. **Progress through `StageProgress`.**
   - Replace the six hand-written closures with `ctx.stage(id, total)` and
     `StageProgress`.
   - Stage ids stay exactly as they are (`export.write`, `export.install`,
     `export.prepare`, `filters.convolution`, `filters.txt`, ...). They reach
     the screen.
   - The existing progress tests (`crates\secs-service\tests\export.rs`'s
     progress cases, `secs-filters`' convolution progress tests) pass.
6. **Tests that called the convenience variants** (`export_eqapo` in 12
   places, `write_eqapo` in 6, `export_filter_text` in 7, and so on) move to
   the pair. Golden comparisons read the prepared bytes without the file
   system where they can. Install tests live once, in `secs-graph`.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-graph -p secs-filters -p secs-camilla -p secs-mdat -p secs-service --all-targets --locked -- -D warnings
cargo clippy -p secs-graph -p secs-filters -p secs-camilla -p secs-mdat -p secs-service --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings
cargo test -p secs-graph -p secs-filters -p secs-camilla -p secs-mdat --locked --no-fail-fast
cargo test -p secs-service --locked --no-fail-fast
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p secs-graph -p secs-filters -p secs-camilla -p secs-mdat --locked
python .github/scripts/check_feature_tests.py
```

(`check_feature_tests.py` needs `CARGO_TARGET_DIR` set. It also catches
`features.toml` test names you renamed or deleted. If one fails, list it and
do not edit `features.toml`; Claude does.)

## Report

- Files changed.
- The step 1 test output before and after.
- The public functions each writer crate now has, and the deleted ones.
- What the service's writers do now, the progress order, and whether
  `replace_folder_with_log` stayed.
- `Cargo.toml` changes, if any.
- `features.toml` test names that broke.
- The tail of every check, including failures you could not resolve.
