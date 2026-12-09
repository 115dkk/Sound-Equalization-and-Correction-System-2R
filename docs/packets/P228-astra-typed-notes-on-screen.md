# P228 (ASTRA): the screen reads the typed `Note` directly; the RC ceiling is typed (A42)

Worktree `E:\wt\a26-a42`, branch `a26/a42`. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-a42` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report. UI dependencies install
with Node 24 / npm 11 (`npm ci` in `apps\secs2r\ui`).

Allowed files:
- `crates\secs-types\src\ipc.rs`: only `ResultLinesResult` and the new type
  of step 1. Also the regenerated `apps\secs2r\ui\src\ipc\bindings\` files
  that `cargo test -p secs-types` rewrites.
- `crates\secs-service\src\curves.rs`: only the RC lines block around
  612-680.
- `crates\secs-service\src\calibration.rs`: only `scalar_notice` and the
  helpers it alone uses.
- `crates\secs-engine\src\notes.rs`: only if `NoteRecords` loses its last
  caller.
- In `apps\secs2r\ui\src\`: `screens\calibrate\text.ts`,
  `screens\calibrate\Settings.tsx` (only the `rcLimit` / `rangeNotices`
  lines around 365-375), the calibrate screen's fixtures and tests,
  `ipc\recorded.ts` and the recorded data files, `ipc\mock.ts` (only where
  it builds `lines.rc`).

Markup and styles do not change. No catalog text changes: the rendered
strings must be identical. Do not touch other service files (other workers
are in `session.rs`, `measurement.rs`, `measure\rew.rs`), docs,
`features.toml` or the changelog.

## Why (2026-12 architecture review, A42; ADR 0042 step 2)

ADR 0042's second step made `Note` a wire type so that the screen's text
functions read the union's fields. Instead,
`noteRecords(note: Note): Notice[]` (`screens\calibrate\text.ts` around
126-172) turns every typed variant back into records of string parameters.
It copies literals too (`order: 8`, `required: 3`,
`sample_rate_hz: 48000`). Then `runKey` joins consecutive records back into
one line. It is a TypeScript copy of the engine's `NoteRecords::record`. A
variant missing from `noteRecords` is silently dropped; the compiler does not
see it.

The service still has `scalar_notice` (`crates\secs-service\src\calibration.rs`
around 844-851, with the comment "`curves.rs` is outside P188's allowed files
and still calls this adapter"), called from `curves.rs` around 632. So
`ResultLinesResult.rc` is still `Vec<Notice>`, and the screen turns a string
back into a number (`Number(rcLimit.params.hz)` in `Settings.tsx` around
369-370).

## What to do

### 1. Typed RC ceiling (`secs-types`, then `cargo test -p secs-types` to regenerate bindings)

```rust
/// The RC ceiling line of the result lines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum RcCeiling {
    /// The design's own `rc_limit` note (ADR 0021): basis and evidence.
    Note { note: Note },
    /// A design from before the bases: only the ceiling it used.
    Legacy { hz: f64, auto: bool, schroeder_hz: Option<f64> },
}

pub struct ResultLinesResult {
    // ...
    /// RC ceiling, absent before calibration.
    pub rc_limit: Option<RcCeiling>,
    /// Room-volume notices that follow the ceiling line (service notices,
    /// untyped by ADR 0042).
    pub rc: Vec<Notice>,
    // ...
}
```

Keep the derives that `ResultLinesResult` has. If `Note` is not `Eq`, drop
`Eq` from the new type and say so.

### 2. Service

- `curves.rs` fills `rc_limit`:
  - When the design has an `rc_limit` note, it fills `RcCeiling::Note` with
    a clone of that note.
  - When it has none, it fills `RcCeiling::Legacy` from `design.rc_hi`,
    `design.rc_auto` and `design.schroeder_hz`.
- The room-volume notices stay in `rc`.
- Delete `scalar_notice`.
- If `secs_engine::NoteRecords` then has no caller outside `secs-engine`'s
  own tests, make it `pub(crate)` or test-only, and say which.
- Update the service tests that read `lines.rc[0]` (grep `rc_limit` in
  `crates\secs-service\tests`).

### 3. Screen text

- Delete `noteRecords`, `noticeRecords` and the `runKey` regrouping.
  Replace them with a function that maps one `Note` to its text lines by
  reading the variant's fields.
  - Use a `switch` on `note.code` with an exhaustive `never` check, so a new
    variant is a type error.
  - Where several records used to join into one line (pair-phase bands,
    sub filters with their PEQs, mode-decay modes, dip limits, GD cuts,
    two-way roles, long-mode boosts, the correction bands), build that line
    from the note's own list.
- `phase_band` joins the `phase_strength` line, as the comment around 180
  explains (two notes, one line). Keep that, explicitly.
- The literals `order: 8`, `required: 3`, `sample_rate_hz: 48000` come from
  the generated `ipc\bindings\rules` constants if they exist there. If they
  do not exist there, leave them as named constants with a comment that
  says where the number comes from.
- `Settings.tsx`:
  - The resolved RC ceiling is read as a number from `lines.rc_limit`
    (either kind).
  - The ceiling line's text comes from the same text function: a
    `RcCeiling::Note` renders as the note; a `Legacy` renders today's legacy
    line with the same catalog key and params.
  - The other `rc` notices render as today.
- Every rendered string stays identical. The existing calibrate screen tests,
  `text.test.ts` (if any), the specimen tests and the recorded-response
  tests are the gate.
  - Update recorded data and fixtures only for the wire shape change
    (`rc` → `rc_limit` + `rc`), never for text.
  - If a recorded file comes from the service recorder
    (`crates\secs-service\tests\recorded.rs`), regenerate it with that
    recorder instead of editing it by hand. Say how you ran it.

### 4. Tests

- A screen test feeds one `Note` of each variant, as the generated type
  allows, into the new function. It asserts the text equals what the old
  `noteRecords` path produced.
  - Write this test first, against the old code, so it pins today's output.
  - Then switch the implementation.
- A service test: a design without a note gives `RcCeiling::Legacy` with the
  design's numbers.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-types -p secs-service -p secs-engine --all-targets --locked -- -D warnings
cargo test -p secs-types --locked --no-fail-fast
cargo test -p secs-service --locked --no-fail-fast -- curves result_lines recorded
cd apps/secs2r/ui && npm ci && npm run typecheck && npm test && npm run build
```

## Report

- Files changed.
- The new type as generated in TypeScript.
- How each multi-record note now builds its line, and how `phase_band` joins
  `phase_strength`.
- Where the three literals now come from.
- How recorded data was updated.
- Whether `NoteRecords` changed visibility.
- The tail of every check, including failures you could not resolve.
