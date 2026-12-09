# P229 (ASTRA): the service decides what can be exported and says so in the results (A36)

Worktree `E:\wt\a26-a36`, branch `a26/a36`. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-a36` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report. UI dependencies install
with Node 24 / npm 11 (`npm ci` in `apps\secs2r\ui`).

Allowed files:
- `crates\secs-types\src\ipc.rs`, `crates\secs-types\src\rules.rs` and the
  regenerated `apps\secs2r\ui\src\ipc\bindings\`.
- `crates\secs-service\src\results.rs`, `results_tests.rs`, `export.rs` (only
  the scope check around 790-815), `design_export.rs` (only to expose the
  name rules), `apply.rs` (only to expose the address check if needed),
  `crates\secs-service\src\ipc.rs` and the service's tests.
- `crates\secs-export\src\lib.rs` (only `rew_mdat_filename`, to reuse it).
- In `apps\secs2r\ui\src\`: `screens\export\types.ts`, `types.test.ts`,
  `useExportScreen.ts`, `screens\calibrate\scorecard.ts`,
  `screens\calibrate\Settings.tsx` (only the tap logic around 145-157,
  506-526, 1014-1018 and the hooks that feed it),
  `screens\calibrate\settingsView.ts`, `screens\system\outputRate.ts`,
  `ipc\mock.ts`, `ipc\recorded.ts` and the recorded data, and the tests and
  fixtures of these screens.

You may change the logic of `.tsx` files, but not their markup or styles,
with one exception: `ExportScreen.tsx` may pass a new view-model field
through to where the tab already renders its hint lines. Do not draw the new
warning; Claude adds that line. Do not touch other service files, docs,
`features.toml`, the catalogs or the changelog.

## Why (2026-12 architecture review, A36; ADR 0052)

"Can this result be exported as this kind" is decided three times, and the
three places already disagree.

- The service passes `has_mimo` as `MimoVerdict::exported()`, which is true
  only for `MimoExportDecision::Included`.
- The screen's `mimoInclusion` (`screens\export\types.ts` around 468-481)
  treats `no_supports` as included, so `exportBlock` blocks `filter_text`
  for MIMO on a result whose MIMO has no support paths.
- The mock follows the service, and `types.test.ts` pins the screen's copy.

**Decision (maintainer, 2026-12-10):**
- A MIMO result without support paths does not block the filter text
  export. The service rule stays.
- The screen stops blocking and instead shows a warning that the export
  carries no MIMO.
- Claude records this as a deviation from upstream
  (`calibration.py filter_export_block` blocks it).

Other copies of the same rules:
- The "which MIMO result counts" predicate is written four times in the
  screen, each with different conditions (`scorecard.ts` around 53-57,
  `export\types.ts` around 468-481, `Settings.tsx` around 513,
  `settingsView.ts` around 43).
- Screen copies of service validators: `designNameProblem` (around 585-597,
  of `validate_design_name` in `design_export.rs`), `addressProblem` (around
  286-306, of `validate_address` in `apply.rs`), and `mdatFileName` with
  `MODE_LABEL` (around 525-538, of `secs_export::rew_mdat_filename`).
  `mock.ts` imports these screen functions, so tests that go through the mock
  compare the screen with itself.
- FIR tap usage (v0.60) has no service code; the screen computes it.
  - `tapsAt` (`outputRate.ts` around 24-27) is a hand port of
    `secs_dsp::rate::taps_at`.
  - The estimate rounds the 48 kHz sum, while the export rounds each path.
  - The budget comparison is written three times in `Settings.tsx`.
- `results.rs` around 388 compares with a literal `< 3` while
  `rules::MIMO_MIN_POSITIONS` exists. No service code reads
  `MIMO_MIN_POSITIONS`, `AGREEMENT_MIN_POSITIONS`, `REPETITIONS` or
  `EXPORT_FOLDER_TAGS`.

## What to do

### 1. Types (`secs-types`, then `cargo test -p secs-types`)

Add to `ResultsSummary`:

```rust
/// Whether the graphs and result lines draw the MIMO result (upstream
/// `show_mimo`: on, current, enough positions; support paths not needed).
pub mimo_shown: bool,
/// One entry per export kind, in `ExportKind` declaration order: whether the
/// current result can be exported as that kind and what to tell the user.
pub exports: Vec<ExportAvailability>,
/// The REW mdat file name the service would write now, per scope.
pub mdat_file_names: Vec<MdatFileName>,
```

```rust
pub struct ExportAvailability {
    pub kind: ExportKind,
    /// Why the kind cannot carry the current result; `None` when it can.
    pub block: Option<ExportBlock>,
    /// Something the user should know when it can.
    pub warning: Option<ExportWarning>,
}
#[serde(rename_all = "snake_case")]
pub enum ExportWarning {
    /// MIMO is shown but has no support paths, so the files carry no MIMO.
    MimoWithoutSupports,
}
pub struct MdatFileName { pub scope: MdatScope, pub name: String }
```

FIR taps, per output rate, at the precision the exporter uses:
- `MimoSummary` gets `fir_taps_by_rate: Vec<RateTaps>`: for every
  `OUTPUT_RATES` entry, the sum over exported FIR support paths of
  `taps_at(path_taps, rate)`. Empty for IIR.
- `ModeSpecResult` gets `fir_taps_by_rate: Vec<RateTaps>`: the mode's channel
  FIR at each rate.
- `pub struct RateTaps { pub rate: u32, pub taps: usize }`.

Name rules for live typing:
- `rules.rs` exports the design-name limits the service checks: maximum
  characters, forbidden characters, reserved device names.
- `validate_design_name` reads the same constants, so there is one source.

### 2. Service

- `results` fills the new fields:
  - `mimo_shown` from `MimoVerdict::shown()`.
  - `exports` from the same `secs_types::ipc::export_block` call that
    `start_export` uses. Factor out one function that both call, so the
    answer and the check cannot differ.
  - `warning: Some(MimoWithoutSupports)` when the decision is `NoSupports`
    and the kind is not blocked.
  - `mdat_file_names` from `rew_mdat_filename`, with the settings the export
    would use.
- `results.rs` uses `rules::MIMO_MIN_POSITIONS`. Grep for other literal
  copies of `rules` constants in `crates\secs-service\src`, replace them,
  and list them.
- Service tests:
  - each `MimoExportDecision` gives the expected `exports` entries;
  - `no_supports` gives `filter_text` unblocked with the warning;
  - `fir_taps_by_rate` equals the per-path rounding the exporter uses
    (compare with what the convolution or CamillaDSP export writes for the
    same result if a test helper makes that cheap; otherwise compute it in
    the test from the paths).

### 3. Screen

- `exportBlock`, `mimoInclusion`, `shownMimo` and the `Settings.tsx` and
  `settingsView.ts` predicates read `mimo_shown`, `mimo_export` and
  `exports` from the response. No local rule remains.
  - The export view model exposes the warning per kind as a field (for
    example `warning: ExportWarning | null` next to the block).
  - Claude draws the line.
- The tap lines read `fir_taps_by_rate` entries for the counted rate.
  - Delete `tapsAt`.
  - The three budget comparisons become one helper.
- `designNameProblem` keeps its live check but reads the generated limits.
  `designNameRejection` (service refusal) stays.
- `addressProblem` stays as a live hint. Add a doc comment that the service's
  `validate_address` decides and that its refusal is what the row shows after
  submitting.
- `mdatFileName` and `MODE_LABEL` are deleted; the screen shows
  `mdat_file_names`.
- `mock.ts` imports nothing from `screens\`.
  - Its export check reads the same `exports` entries it serves.
  - Its validations use the generated limits or recorded refusals
    (`recordedRefusal`).
  - Its results responses carry the new fields. Regenerate recorded data
    with the service recorder (`crates\secs-service\tests\recorded.rs`) if
    the data comes from there; never edit generated recordings by hand. Say
    how you ran it.
- Tests:
  - Delete the `types.test.ts` cases that pinned the screen's own copy of
    the rule.
  - Add cases that the screen shows what the response says: a blocked kind,
    an unblocked kind with the warning, and the tap line at 96 kHz.
- `state\session.ts` around 280-299 records `xoWasIncluded` before a call to
  guess what the service did. If the response already carries the answer,
  read it. Otherwise leave it and say so; it is not in scope to add a field
  for it.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-types -p secs-service -p secs-export --all-targets --locked -- -D warnings
cargo test -p secs-types --locked --no-fail-fast
cargo test -p secs-service --locked --no-fail-fast
cd apps/secs2r/ui && npm ci && npm run typecheck && npm test && npm run build
```

## Report

- Files changed.
- The generated TypeScript of the new types.
- The one function that both `results` and `start_export` use for the scope
  check.
- How the screen and mock now read each former rule copy, and what was
  deleted.
- The `rules` literal copies you replaced in the service.
- How recorded data was regenerated.
- The tail of every check, including failures you could not resolve.
