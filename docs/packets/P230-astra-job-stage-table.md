# P230 (ASTRA): job stages are declared in one table; the job reports through one function (A35)

Worktree `E:\wt\a26-a35`, branch `a26/a35`. Every cargo command runs with
`CARGO_TARGET_DIR=E:\cargo-target\a26-a35 CARGO_INCREMENTAL=0
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0` (check that the first
build really writes there; the worktree must not get a `target` folder). The
last three keep the build output small and do not change generated code. Never
build `--workspace` and never run `check_feature_tests.py`. Do not commit, do
not push. Run every command in the foreground and end your turn only after the
report. UI dependencies install with Node 24 / npm 11 (`npm ci` in
`apps\secs2r\ui`).

State at start (2026-12-10): A34 is integrated. The writers now report through
`Context::stage` (`secs-graph` `install_bundle` reports `export.write` and
`export.install`, `secs-mdat` `build` reports `export.prepare`), so grep the
current tree for stage ids instead of trusting the line numbers below. A36 and
A37 are integrated: `mock.ts` reads recordings, and its `plan()` and the stage
names it builds were left for this packet. A40 changed `session.rs`; keep its
`StoreEdit` rules.

Allowed files: `crates\secs-types\src\rules.rs` and the regenerated
`apps\secs2r\ui\src\ipc\bindings\`; `crates\secs-service\src\jobs.rs`,
`session.rs` (only the two `read_measurements` sites), `measurement.rs` and
`measure\**` (only stage ids and progress calls), `export.rs` and
`design_export.rs` (only stage ids); the stage-id literals in
`crates\secs-engine\src\**`, `crates\secs-filters\src\**`,
`crates\secs-graph\src\**`, `crates\secs-mdat\src\**` (ids only, no logic);
in `apps\secs2r\ui\src\`: `app\jobs\jobText.ts` and its tests, `ipc\mock.ts`
(only `plan()` and the stage names it uses), `screens\measure\MeasureScreen.tsx`
(only the `countdown` special case, logic not markup), `i18n\ko.json` and
`i18n\en.json` (only new `jobs.stage.*` keys if a stage has none), and the
tests that list stage ids. Do not touch other logic, docs, `features.toml` or
the changelog.

## Why (2026-12 architecture review, A35; ADR 0047)

- Stage ids are string literals scattered without a table:
  - the engine (`engine.*`, 13 of them), `secs-filters`
    (`filters.convolution`, `filters.txt`);
  - the service (`read_measurements`, `mdat_import`, `countdown`,
    `export.*`);
  - the measurement phases (`sweep`, `running`, `process`, `done`,
    `cancelled`).

  ADR 0047 called them stable ids that reach the screen and said they would
  be documented; the only record is a `features.toml` note.
- The unit is not on the wire (`JobProgress { stage, done, total }`).
  Depending on the stage, `done` and `total` count seconds, percent (total
  100), roles, items or bytes. The only declaration is the screen's
  `BYTE_STAGES = new Set(["export.write"])` (`jobText.ts` around 146).
  `MEASURE_PHASES` (around 134) is a hand copy of Rust literals.
- The screen looks up text with the dynamic key `jobs.stage.${stage}` and
  silently returns null when the catalog lacks it (`jobText.ts` around 139).
  `countdown` has no catalog key; the measure screen handles it separately
  (`MeasureScreen.tsx` around 61, 265).
- The service has two names for the same body:
  - `report_progress(&'static str, ..)` and `role_progress(&str, ..)`
    (`jobs.rs` around 113-115, 138-155).
- One stage takes two shapes in one file:
  - `session.rs` builds a one-thread, zero-budget `Context` only to get
    `ctx.stage("read_measurements", total)` (around 907-913);
  - then it reports the same stage raw (around 991-995).
- The mock's `plan()` (`mock.ts` around 421-456) writes stage names and
  totals by hand. Two progress fixes in v0.58 and v0.59 (`e802fb4f`,
  `6241969f`) edited that table by hand. Tests list ids by hand too.
  Nothing checks ids, catalog keys and units against each other.

## What to do

1. **One table in `secs-types` `rules.rs`.** Export it to `rules.ts` the way
   `JOB_GROUPS` is exported (`constant(...)` in `rules_ts()`):

   ```rust
   /// What a stage's `done` and `total` count (ADR 0047).
   pub enum StageUnit { Items, Bytes, Seconds, Percent, Untotalled }
   /// One progress stage that reaches the screen.
   pub struct StageRule {
       pub id: &'static str,
       pub unit: StageUnit,
       /// A measurement phase. Other measurement stages are role ids, so
       /// they are not listed.
       pub measure_phase: bool,
   }
   pub const JOB_STAGES: &[StageRule] = &[/* every stage reported today */];
   ```

   - Use whatever representation the `rules.ts` writer handles cleanly. Plain
     tuples are fine if structs are awkward there.
   - List every stage id reported today. Grep `ctx.stage(`,
     `report_progress(`, `role_progress(`, `Progress {` and the measurement
     progress calls. Give each its true unit, read from the code that sets
     its total.
2. **Rust uses the ids from the table.**
   - Crates that already depend on `secs-types` use named constants (for
     example `rules::stage::EXPORT_WRITE`) whose values the table also
     lists.
   - Crates that do not depend on `secs-types` keep their literals. Do not
     add a dependency for this.
   - Add a `secs-service` test that runs representative jobs and collects
     every reported stage:
     - mock calibration with MIMO and BA, export of every kind, mock
       measurement, mdat import;
     - assert each stage is in `JOB_STAGES` (measurement role ids excepted)
       and that its reported totals fit the declared unit (for example
       `Percent` has total 100);
     - also assert that every table entry except the explicitly listed
       rarely-reached ones was seen, so the table does not keep dead
       entries.
3. **The job reports through one function.**
   - `JobContext` gets one method that hands out the stage's `StageProgress`
     for a declared id.
   - `report_progress` and `role_progress` become one function (or go
     away).
   - `session.rs`'s fake `Context` and the raw second report become one
     shape.
4. **Screen.**
   - `BYTE_STAGES` and `MEASURE_PHASES` come from the generated `JOB_STAGES`.
   - Unit formatting (bytes, seconds, percent) reads the unit.
   - Add a screen test that every `JOB_STAGES` id has a `jobs.stage.<id>`
     key in both `ko.json` and `en.json`.
   - If `countdown` or any other stage lacks keys, add them in both catalogs
     in the existing tone (하십시오체 nouns for labels), and list them in the
     report.
   - The measure screen's `countdown` case may stay if it renders
     differently, but its text comes from the catalog key.
   - The mock's `plan()` takes stage names from the table. Totals stay
     mock-specific.
   - Tests that listed ids by hand (`jobText.test.ts`, `JobTray.test.tsx`)
     read the table.
5. `JobProgress` on the wire and `measure::Progress` stay as they are
   (ADR 0047).

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-types -p secs-service -p secs-engine -p secs-filters -p secs-graph -p secs-mdat --all-targets --locked -- -D warnings
cargo test -p secs-types --locked --no-fail-fast
cargo test -p secs-service --locked --no-fail-fast
cargo test -p secs-engine --locked --no-fail-fast -- progress
cd apps/secs2r/ui && npm ci && npm run typecheck && npm test && npm run build
```

## Report

- Files changed.
- The table as generated in TypeScript.
- Which crates use constants and which keep literals.
- The stage-collection test and the stages it saw.
- Catalog keys added.
- The tail of every check, including failures you could not resolve.
