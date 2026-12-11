# P231 (ASTRA): the mock answers from recordings and generated tables (A37)

Worktree `E:\wt\a26-a37`, branch `a26/a37`. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-a37` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report. UI dependencies install
with Node 24 / npm 11 (`npm ci` in `apps\secs2r\ui`).

Allowed files: `crates\secs-types\src\rules.rs` and
`crates\secs-types\src\calibration.rs` (only to carry the value kind in
`SCALAR_EDITS`), the regenerated `apps\secs2r\ui\src\ipc\bindings\`,
`crates\secs-service\tests\recorded.rs` (the recorder) and the recorded data
it writes; in `apps\secs2r\ui\src\`: `ipc\mock.ts`, `ipc\mock.test.ts`,
`ipc\recorded.ts`, `ipc\recorded.test.ts`, `ipc\mockWiring.test.ts`,
`screens\calibrate\settingsView.ts`, `screens\calibrate\fixtures.ts`,
`screens\project\types.ts`, `screens\measure\types.ts`, and tests that break
because a constant moved. No markup, styles or catalog text. Do not touch the
service's `src`, docs, `features.toml` or the changelog.

## Why (2026-12 architecture review, A37; ADR 0052)

ADR 0052 said the mock would stop rewriting rules and answer with recorded
responses, and that `mock.ts` would shrink by about 600 lines. It is 1261
lines; it was 1417 on 2026-11-05. By the time you start, A36 (P229) and A35
(P230) will have moved the export check and the stage plan to generated data;
read the current file, not the audit's line numbers.

Rule copies that remain in the mock:
- `scalar()` (around 138-148) extracts numbers only, so boolean and enum
  settings have hand arms (around 571-582).
- Also: the `mimo_max` rounding, `rc_bands` sorting, the `xo` edit turning
  `xo_rec_include` off, the `xo_peq` clamp.
- The audit's helper also reported, without the audit re-reading them:
  - measurement criteria, `rcAgreementError` and stale judgement;
  - `commitMimo`, the calibration pre-check;
  - XO recommendation, MIMO prerequisites, export checks, DSP rules.

  The audit put these at 330-380 lines. ADR 0052 named XO recommendation,
  MIMO prerequisites and DSP rules for removal.
- `mock.test.ts` (around 174-468, 781-797) compares those copies with the
  mock itself.
- `recorded.ts`'s `recordKey` (around 107-127) hand-ports
  `CalibrationSettings::engine_key`. v0.61's `main_delay_off` edited it by
  hand. Meanwhile `mock.ts` builds keys from the generated
  `ENGINE_KEY_FIELDS`: one concept, two ways.
- Eight hand copies of constants that the generated `ipc\bindings\rules.ts`
  already has:
  - in `settingsView.ts`: `SUB_LIMITS` (whose "not generated yet" comment is
    stale), `INFRA_DEFAULT_HZ`, `MIMO_MIN_POSITIONS`, `ALLPASS_Q_DEFAULT`,
    `TRANSITION_FACTORS`, `AGREEMENT_MIN_POSITIONS`;
  - `NEW_PROJECT_PRESETS` in `screens\project\types.ts`;
  - `REPETITIONS` in `screens\measure\types.ts`.
- One boolean setting (`main_delay_off`, commit `80486573`) needed hand edits
  in `mock.ts`, `recorded.ts`, `fixtures.ts`, `mock.test.ts` and
  `mockWiring.test.ts`.

## What to do

1. **The value kind travels in `SCALAR_EDITS`.** Each entry carries its value
   kind (number, optional number, boolean, enum with its allowed values). It
   is generated from the `calibration_settings!` declaration, so nothing is
   listed by hand. The mock's scalar edit becomes one table lookup that
   applies the declared policy (clamp, refuse, round) from the table. The
   hand arms for boolean and enum settings go away.
2. **Record keys come from the recorder.**
   - `crates\secs-service\tests\recorded.rs` writes each recorded
     calibration with the key the service computed (`engine_key`), and the
     mock looks responses up by that key.
   - Delete `recordKey`.
   - If the mock still needs to compute a key for a settings object it
     holds, it uses the same generated field list `mock.ts` uses today. Then
     there is one way, not two. Say which you chose.
3. **The rule bundles ADR 0052 named are removed:** XO recommendation, MIMO
   prerequisites, DSP rules, plus the export check if P229 did not already
   remove it. The mock answers them from:
   - recorded responses (`recorded`, `recordedRefusal`);
   - or response fields the service now sends (A36's `exports`,
     `mimo_shown`, `fir_taps_by_rate`).

   For each of the other rule copies listed above:
   - remove it if a recording or generated table can answer;
   - otherwise keep it and give the reason in the report;
   - keep structure edits (`mock.ts` around 611-646) as hand code (ADR 0052).
4. **Constants.** The eight hand constants import from `ipc\bindings\rules`.
   If one has no generated counterpart, add it to `rules.rs` if it is a real
   service rule. Otherwise leave it and say why.
5. **Tests.**
   - Delete the `mock.test.ts` cases that compare a rule copy with the mock
     itself, once the copy is gone.
   - `recorded.test.ts` checks that recorded responses and mock answers
     agree.
   - The wiring tests (`mockWiring.test.ts`) and screen tests stay green.
   - Regenerate recordings only through the recorder; say how you ran it.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-types -p secs-service --all-targets --locked -- -D warnings
cargo test -p secs-types --locked --no-fail-fast
cargo test -p secs-service --locked --no-fail-fast --test recorded
cd apps/secs2r/ui && npm ci && npm run typecheck && npm test && npm run build
wc -l src/ipc/mock.ts   # from apps/secs2r/ui
```

## Report

- Files changed.
- `mock.ts` line count before and after.
- Each rule copy: removed (answered by what) or kept (why).
- How record keys work now.
- Constants moved.
- Tests deleted and added.
- The tail of every check, including failures you could not resolve.
