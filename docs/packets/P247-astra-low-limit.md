# P247 (ASTRA): one low limit (ADR 0064)

Worktree `E:\wt\low-limit` (branch `refactor/low-limit`, cut from PR #252's
head `42a89056`). Read `docs\adr\0064-one-low-limit.md` first, then
`docs\adr\0022-low-end-protection.md` (both its parts) and
`docs\adr\0031-input-high-pass.md`. ADR 0064 is decided; do not reopen it.
If the code makes one of its rules impossible, stop that stage and report.

Every cargo command runs with this environment, in the foreground:

```
CARGO_TARGET_DIR=D:\cargo-target\low-limit
CARGO_INCREMENTAL=0
CARGO_PROFILE_DEV_DEBUG=0
CARGO_PROFILE_TEST_DEBUG=0
```

Verify after the first build that `E:\wt\low-limit\target` does not exist.
Test with `cargo test -p <crate> --locked` for the crates a stage touches,
never `--workspace` (disk). Node 24: `npm ci` once in `apps\secs2r\ui`.

Three stages, one local commit each (`git add` by explicit paths, never
`-A`; do not push; do not touch `bindings\dotnet\Secs2R\NativeMethods.g.cs`
if a build rewrites it). Commit titles are given below. End each commit
message with:

```
Co-Authored-By: Claude Mythos 5.2 <noreply@anthropic.com>
```

End your turn only after the report.

## Stage A: the sub bus PEQ and bundle PEQ can stop at a fixed frequency

Title: `refactor: 서브 버스·묶음 PEQ가 고정 하한을 받을 수 있게 정리`

Engine only (`crates\secs-engine`). No settings change yet, so no behaviour
change: every existing test and golden passes unchanged.

- Today the guard of ADR 0022 is driven by `config.low_protect: bool` and a
  measured roll-off (`low_protect::rolloff`). Introduce one engine-side
  value that says where the guard's frequency comes from, for example

  ```rust
  pub enum LowGuard { Off, Measured, Fixed(f64) }
  ```

  on the engine's config/setup in place of the bool (`Measured` = today's
  `low_protect == true`). Name and exact home are yours; keep it in
  `secs-engine` for this stage.
- Thread it to every place that reads `low_protect` (`ba.rs` bus and bundle
  fits and `protect_subs`, `rc.rs`, `design.rs`, `calibration.rs`,
  `input.rs`, `notes.rs`). `Fixed(x)` rules, per ADR 0064 'what manual
  stops':
  1. bus PEQ and bundle PEQ: fit lower bound `x`, then the response check
     (`low_protect::limit`) below `x`;
  2. mains: the response check below `x` on the PEQ and on PEQ+FIR, and the
     FIR DC fix; the mains' fit lower bound comes from `rc_lo` as today;
  3. no sub high-pass (`protect_subs` adds nothing), no one-octave boost
     ramp above `x` (ADR 0022 supplement item 4), nothing for MIMO;
  4. the `LowProtect` note is emitted with `rolloff_hz: Some(x)` and no
     `hp_hz`. Check how the screen's text renders that (`text.ts`); if the
     wording says 'roll-off', report it instead of changing UI text.
- Tests (in `crates\secs-engine\src\tests\low_protect.rs` or a new file
  beside it), on the oracle `room` case in linear mode, mirroring
  `low_protect_room_bass_survives`:
  - `Off` and `Measured` equal today's outputs bit for bit (compare against
    the existing goldens/assertions; do not regenerate any golden);
  - with `rc_lo = 40` and `Fixed(40.0)`: `max_below(bus PEQ response, 40)`
    ≤ 0.5 dB, each main's PEQ·FIR response ≤ 0.5 dB below 40 Hz, no sub got
    a high-pass, and the 50/60/80 Hz bass of mains and sub sum stays within
    1.5 dB of the `Off`, `rc_lo = 40` run (same helper as the existing
    test). Baseline measured 2026-12-16 with `rc_lo = 40`, guard off: bus
    PEQ +5.5/+5.9/+6.1 dB at 20/25/30 Hz.
  - a case with a bundle (see how existing low_protect tests build one):
    the bundle PEQ ≤ 0.5 dB below `x`.

## Stage B: remove the input low cut

Title: `refactor: 입력 저역 컷(input_hp_hz) 제거`

Pure removal (ADR 0064 'the input low cut goes away'). A project without
the key computes and exports byte-identical output; goldens of such
projects must not change.

- Remove `input_hp_hz` from `CalibrationSettings` (`secs-types`, the ADR
  0055 field table), its `SettingEdit`, limits (`rules.rs`), the chain's
  filter (`secs-types\src\chain.rs`), the engine (`input.rs`, `design.rs`,
  `export_view.rs`, `mimo\run.rs`, `notes.rs`, `setup.rs`, `calibration.rs`,
  `testkit.rs`), `secs-graph` (plan, design, validate), `secs-filters`
  (render, playback, lib), `secs-camilla`, `secs-export`, `secs-service`
  (cache, curves, design_export, export_run, settings_edit), and the CLI
  flag `--input-hp`.
- `secs-project`: the key is no longer written. On read it is ignored, but
  the reader reports that it was present so the service can say so: the
  service adds a calibration note (a new typed note in
  `secs-types\src\notes.rs`, e.g. `InputHpRemoved`) through the existing
  `adapter_notes` path whenever the opened project file carried the key.
  Add the note's text key to `ko.json` and `en.json`
  (`notice.input_hp_removed`): ko '입력 저역 컷은 없어졌습니다. 저역 하한을
  쓰십시오.', en 'The input low cut has been removed. Use the low limit
  instead.' and wire it in `text.ts` like its neighbours.
- Tests that only exercise the cut are deleted with it
  (`secs-engine\src\tests\input_hp.rs` and the cut-specific cases
  elsewhere); goldens that exist only for the cut are deleted, others
  untouched. Add: a project file with `input_hp_hz` opens, computes the same
  as without it, and yields the note; saving drops the key.
- Regenerate, do not hand-edit: `cargo test -p secs-types` rewrites
  `apps\secs2r\ui\src\ipc\bindings\`; the recorded answers under
  `apps\secs2r\ui\src\ipc\recorded\` are rewritten by
  `secs-service\tests\recorded.rs` (read its header for the command).
- UI: delete the manual-setting rows and their strings only as far as
  typecheck and tests need (`Settings.tsx`, `settingRows.ts`, `text.ts`,
  fixtures, tests). No new markup or styles.
- Docs: `docs\DEVIATIONS.md` (withdraw the input-cut deviation, keep its
  number with status 철회 and a pointer to ADR 0064), ADR 0031's status
  line becomes `상태: 대체됨(ADR 0064), 2026-12-16`, `features.toml`
  (remove the feature), `docs\M5-reach.md` rows.

## Stage C: the setting

Title: `feat: 저역 하한 하나로 통합 (ADR 0064)`

- `secs-types`: replace `rc_lo: f64` and `low_protect: bool` in
  `CalibrationSettings` with

  ```rust
  pub enum LowLimit { Off, Auto, Manual { hz: f64 } }   // default Off
  pub low_limit: LowLimit,
  ```

  serde/ts-rs shape: a tagged object the UI can switch on
  (`{ "kind": "off" } | { "kind": "auto" } | { "kind": "manual", "hz": 25 }`).
  One `SettingEdit` kind `low_limit` carrying the same value. Manual range
  is the old `rc_lo` limit (20..=200, refusal codes renamed accordingly);
  `rules.rs` exports `LOW_LIMIT_MANUAL_START_HZ = 25.0` to `rules.ts`.
  `engine_key`: Off contributes exactly what `rc_lo = 20, low_protect =
  false` did, Auto what `low_protect = true` did (so cached keys of default
  and auto projects do not change); Manual adds its own token.
- Engine mapping (one function, tested): Off → `rc_lo 20`, `LowGuard::Off`;
  Auto → `rc_lo 20`, `Measured`; Manual{hz} → `rc_lo hz`, `Fixed(hz)`.
- `secs-project` read/write exactly as ADR 0064 'project file': key
  `low_limit` (`"auto"`/`"manual"`) written only when on; `rc_lo` always
  written (20 for Off and Auto, hz for Manual) in its current position in
  `project_order`; `low_protect` never written. Reading without
  `low_limit` follows the four-row table of the ADR. Tests: the table, round
  trips of all three values, default project bytes unchanged
  (existing golden), unknown `low_limit` value reads as the legacy table.
- CLI: `--low-limit off|auto|<Hz>` replaces `--rc-lo` and `--low-protect`.
- Service, recorded answers, bindings: regenerate as in stage B.
- UI wiring only: the smallest change that keeps `npm run typecheck`,
  `npm test`, `npm run build` green. Map the existing lower-limit number
  field and the automatic toggle onto `low_limit` edits without redesign;
  the unified control (switch, collapse while off, auto/manual selector) is
  drawn by someone else later. Do not add markup, classes or styles; leave
  `calibrate.css` alone. New or changed strings: keys in both `ko.json` and
  `en.json`.
- Docs: `docs\DEVIATIONS.md` new row (bus and bundle PEQ follow the manual
  low limit; upstream uses `rc_lo` for RC only) citing the stage A tests;
  `features.toml` registers the low limit with real test names;
  `CONTEXT.md` terms if it lists the three old settings; `CHANGELOG.md`:
  add entries under the existing top section (do not rename the section).

## Gates before each commit

```
cargo fmt --all -- --check
cargo clippy -p <touched crates> --all-targets --locked -- -D warnings
cargo test -p <touched crates> --locked
```

and after stage B and C also, in `apps\secs2r\ui`:
`npm run typecheck && npm test && npm run build`, plus
`python .github\scripts\check_feature_tests.py` only if the test list is
already built in this target (otherwise say it was not run).

## Report

Per stage: commit hash, files changed (count by crate), the gate commands
with their final lines, every golden or recorded file that changed and why,
anything in ADR 0064 you could not satisfy, and anything you were unsure of
(API you had to guess, text you could not verify). Then a list of what the
screen needs from the new type (type name, edit kind, limits constant,
note key) for the person who draws the control.
