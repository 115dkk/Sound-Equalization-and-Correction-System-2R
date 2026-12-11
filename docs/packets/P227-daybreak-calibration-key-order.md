# P227 (Daybreak): the calibration declaration also gives the key list and order (A41)

Worktree `E:\wt\a26-a41`, branch `a26/a41`. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-a41` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report.

Allowed files:
- `crates\secs-types\src\calibration.rs`, `crates\secs-types\src\rules.rs`
  and the regenerated `apps\secs2r\ui\src\ipc\bindings\` files that
  `cargo test -p secs-types` rewrites;
- `crates\secs-project\src\calibration.rs` and its tests;
- `apps\secs2r-cli\src\main.rs`, `apps\secs2r-cli\src\commands.rs`,
  `apps\secs2r-cli\src\args.rs` and the CLI tests;
- `crates\secs-engine\src\calibration.rs` (only the RC band predicate);
- `crates\secs-service\src\settings_edit.rs` and
  `crates\secs-service\src\project_edit.rs` (only `calibration_settings_set`).

Do not touch other service files (other workers are in `session.rs`,
`measurement.rs`, `measure\rew.rs`, `curves.rs`, `calibration.rs`), the UI
outside the generated bindings, docs, `features.toml` or the changelog.

## Why (2026-12 architecture review, A41; ADR 0055)

ADR 0055 said the fields that enter `engine_key` come from the declaration
(`calibration_settings!`). Today only each setting's string
(`scalar_engine_key`) comes from it. Which fields go in, and in what order,
is written by hand twice:
- the `push_str` lines of `engine_key()` (`calibration.rs` around 899-969);
- `rules::ENGINE_KEY_FIELDS` (`rules.rs` around 124-148).

The test that links them, `engine_key_reads_exactly_the_exported_fields`
(around 1458-1476), only checks that the union of the three `*_KEY_FIELDS`
lists and a hand-written exclusion list equals the field names. It does not
check that `engine_key()` reads each field. A field added to
`ENGINE_KEY_FIELDS` without its `push_str` line passes the test, and changing
that setting then never marks the result stale.

The same declaration-derived facts are also written by hand elsewhere:
- `secs-project`'s `CALIBRATION_SHAPE.optional` (`secs-project`
  `calibration.rs` around 22-42), 17 keys that follow from the
  declaration's write policy. Missing one leaves a stale `true` in the
  project file after saving.
- The CLI matches its value array to `SCALAR_FLAGS` by position
  (`commands.rs` around 39-86) and checks only the length.
- Numbers inside the structured settings' hand code are literal copies of
  `SUB_LIMITS` and `CALIBRATION_LIMITS` (`secs-project` `calibration.rs`
  around 248, 269-271, 278-279, 284-285, 319, 373, 385).
- The RC extra-band validity predicate is written five times (`secs-types`
  `calibration.rs` around 89-110 and 837-865, `secs-project` around
  323-346, `secs-engine` `calibration.rs` around 281-297, `secs-service`
  `settings_edit.rs` around 40-72).
- `calibration_settings_set` (`project_edit.rs` around 729-737) stores
  settings without `checked()`.

## Hard rule

`engine_key()` output is byte-identical for every input. Existing results
and caches carry these keys; one changed byte marks every saved result
stale. The golden key tests in `calibration.rs` (around 1291-1923) and
`crates\secs-project\tests\calibration.rs` must pass unchanged. Do not
reorder anything to make the code nicer.

## What to do

1. One ordered key list, declared once, from which both `engine_key()` and
   `ENGINE_KEY_FIELDS` are derived. Each entry names its field and writes
   its own part of the key, including its leading separator, so the
   concatenation reproduces today's bytes. Today's order and separators are
   the specification:
   - `{mode:?}`;
   - then `|rc_lo|rc_hi|room_volume_m3|xo|ultra-or-dash|manual_key`;
   - then `|infra_boost_max_db|xo_peq_on|xo_peq_lo|xo_peq_hi|boost_max_db`;
   - then the conditional `|rc_hi_basis=`, `|rc_hi_transition=`,
     `|rc_bands=` and `|sample_rate_policy=resample` parts;
   - then the flag and prefix scalars `low_protect` through
     `main_delay_off`.

   Implementation choice:
   - Either a section of the `calibration_settings!` macro (as
     `project_order` already is), or a `const` table of `(field, writer)`
     next to it with a `const fn` that builds `ENGINE_KEY_FIELDS` from it.
   - Scalars reuse `scalar_engine_key`. Structured parts (`xo`,
     `manual_key`, `rc_bands`, the ultra part) keep their hand-written
     writer, listed in the table.
   - `manual_key` stays one entry. `MANUAL_KEY_FIELDS` and
     `MIMO_KEY_FIELDS` are untouched.
   - `rules.rs` keeps exporting `ENGINE_KEY_FIELDS` to `rules.ts` with the
     same contents and order. Check the regenerated file.
2. Replace `engine_key_reads_exactly_the_exported_fields` with a test that
   catches the defect:
   - For every name in `ENGINE_KEY_FIELDS`, change that one field of the
     default settings to a different valid value and assert that
     `engine_key()` changes.
   - The per-field changes live in a table in the test.
   - A field without an entry fails the test with its name.
   - Keep a check that every serialized field is in exactly one of the
     three key lists or in the explicit exclusion list.
3. `CALIBRATION_SHAPE.optional`: derive the scalar keys from the
   declaration's write policy (the `project(.., write)` policies that omit a
   default: `true_only`, `present_number` and any other policy with that
   behaviour; read the `write_project_scalar!` arms). Keep the structured
   keys and `xo_rec_key`/`xo_rec_include` in a short hand list beside it.
   - If `secs-project` cannot read a `secs-types` const for this, export
     one from `secs-types`.
   - A test asserts the derived list equals today's 17 keys, in any order.
4. The structured settings' hand code in `secs-project` reads the limits
   from `secs_types::rules` constants instead of literals. Byte-identical
   behaviour.
5. RC extra bands: one predicate in `secs-types`. The other four sites call
   it. If the five copies are not identical today, stop and list the
   differences in the report rather than picking one.
6. CLI: pair each flag's parsed value with its `SCALAR_FLAGS` entry by flag
   name, not by position, so reordering either list cannot pair a value with
   the wrong setting.
   - The hidden `--list-flags` output and the public help must not change.
   - The existing CLI test that compares `--list-flags` stays green.
7. `calibration_settings_set`: run `checked()` before storing. Refuse with
   the same `IpcError` the other setting edits use.
   - If an existing test stores an unchecked value on purpose, report it
     instead of changing the test.
   - Add a test: an out-of-range value is refused and the project is not
     marked dirty.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-types -p secs-project -p secs-engine -p secs-service -p secs2r-cli --all-targets --locked -- -D warnings
cargo test -p secs-types --locked --no-fail-fast
cargo test -p secs-project --locked --no-fail-fast
cargo test -p secs2r-cli --locked --no-fail-fast
cargo test -p secs-service --locked --no-fail-fast -- settings calibration_settings
cargo test -p secs-engine --locked --no-fail-fast -- calibration
git status --short apps/secs2r/ui/src/ipc/bindings
```

## Report

- Files changed.
- Where the ordered list lives, its entries, and confirmation that every
  golden key test passed unchanged.
- The new mutation test's table.
- The derived optional-key list.
- The RC band predicate (and any differences you found).
- The CLI pairing and the `calibration_settings_set` change.
- The tail of every check, including failures you could not resolve.
