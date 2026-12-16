# P248 (ASTRA): a low limit must not change the phase strength above it

Worktree `E:\wt\midprobe` (branch `fix/phase-strength-low-limit`, cut from
main at `v0.63.0`). Every cargo command runs in the foreground with

```
CARGO_TARGET_DIR=C:\cargo-target\midprobe
CARGO_INCREMENTAL=0
CARGO_PROFILE_DEV_DEBUG=0
CARGO_PROFILE_TEST_DEBUG=0
```

Test with `cargo test -p secs-engine --locked` (and any other crate you
touch), never `--workspace`. One local commit at the end, explicit paths, no
push. Title: `fix: 저역 하한이 위상 보정 강도를 바꾸지 않게 함`. End the message
with `Co-Authored-By: Claude Mythos 5.2 <noreply@anthropic.com>`.

## The defect (measured 2026-12-16, main `afcbe0d3`, oracle case `room`)

Raising only `rc_lo` changes the mains' correction filter across the whole
band above it. Mixed mode, `rc_hi = Some(20000.0)`, total filter
(input PEQ × FIR) of each main compared with the `rc_lo = 20` run:

| `rc_lo` | phase difference, 300 Hz to 8 kHz | group-delay difference, 300 Hz to 1 kHz | phase strength L/R/C |
|---|---|---|---|
| 20 (base) | – | – | 0.5 |
| 30, 40, 50, 60 | ≤ 1.1° | ≤ 0.09 ms | 0.5 |
| 80 | about +110° (L, R), +106° (C) | −1.4 to +1.3 ms | 0.9 |
| 150 | about +110° (L, R), +106° (C) | −1.0 to +1.5 ms | 0.9 |

Cause, in `crates\secs-engine\src\rc.rs` (the FIR stage, around the
`Realizer` and the loop over `[0.9, 0.7, 0.5, 0.3]`): the phase strength is
the first fraction whose truncated FIR keeps the magnitude error inside
`rms <= max(0.5, rms0 + 0.3) && max <= max(2, max0 + 1)`, measured over
`phase_error_band`. That error depends on the low-frequency magnitude
correction, which `rc_lo` (and `low_protect`) remove, so a higher fraction
passes, and the chosen strength applies to the phase correction of the whole
band up to `rc_hi·√2` and, through the cumulative phase (ADR 0030), as a
fixed rotation above it. A setting meant for the low end switches the
mid/high phase correction.

The probe that produced the table is saved at
`C:\Users\32170336\AppData\Local\Temp\claude\8a2ed516e7e71310\dfd9acb8-0f42-5b75-b854-52cb68ba2960\scratchpad\probe_low_protect.rs`
(the test `probe_low_limit_mid_band` at its end shows how to load the case,
run the design per `rc_lo`, read `design.mains[i].phase_strength` and
compare filters). Use it as a starting point; do not commit it as is.

## Decision (made; do not reopen)

The phase strength of a channel is capped by the strength the same channel
gets **without a low limit**:

- "Without a low limit" means the same request with `rc_lo = 20.0` and
  `low_protect = false`, everything else equal (the reference design).
- `strength = min(strength of the actual design, strength of the reference
  design)`. When the cap lowers it, realize the actual design's FIR at the
  capped strength (the same `realize` call the ladder uses), and let
  everything downstream (the PEQ refit on the residual, `lf_align`,
  `hf_phase`, the `phase_strength` note and `design.mains[i].phase_strength`)
  see the capped value.
- When the request already has `rc_lo == 20.0` and `low_protect == false`
  the reference is the design itself: do no extra work and change nothing.
  Every existing golden and test must pass unchanged; do not regenerate any.
- The reference only needs to get as far as its ladder decision for that
  channel. Reuse the existing preparation and ladder code with an adjusted
  setup/config rather than copying it. Keep cancellation checks, and if the
  engine reserves memory for RC work (`memory.rs`), account for the extra
  preparation.
- Zero mode has no FIR phase ladder (`lift_ms <= 0`): nothing to do there.

If the structure of `rc.rs` makes "reference as far as the ladder"
impossible without duplicating the preparation, stop and report what is in
the way, with the smallest change you see.

## Tests (new, in `crates\secs-engine\src\tests\`)

On the oracle `room` case:

1. Mixed, `rc_hi = Some(20000.0)`: for `rc_lo` in 40, 80, 150 each main's
   `phase_strength` equals the `rc_lo = 20` run's, and the total filter's
   phase differs from the `rc_lo = 20` run by less than 5° at 300, 500,
   1000, 2000, 4000 and 8000 Hz, and its group delay by less than 0.3 ms
   between 300 Hz and 1 kHz. (Before the fix 80 and 150 fail with about
   110° and more than 1 ms; state the before values in a comment only if
   you measured them yourself.)
2. Same for Linear with `rc_hi = Some(20000.0)` and for Mixed with
   `rc_hi = None` and `Some(2000.0)` (these already pass; they pin the
   behaviour).
3. `low_protect = true`, `rc_lo = 20`: `phase_strength` equals the
   unprotected run's in Mixed and Linear, `rc_hi = Some(20000.0)`.
4. A case where the actual design would pick a lower strength than the
   reference keeps the lower one (construct it if the oracle rooms have
   none; if you cannot construct one, say so in the report and cover the
   `min` with a unit test of the selection function).

Keep the run time of the new tests reasonable: one `#[test]` may loop over
the settings, but do not add minutes to `cargo test -p secs-engine`; if the
full matrix is slow, mark the widest part `#[ignore]` with a reason and keep
case 1 always on.

## Docs in the same commit

- `docs\DEVIATIONS.md`: new row with the next free number. Upstream picks
  the phase strength from the request as given, so `rc_lo` above 20 Hz can
  raise it for the whole band; SECS 2R caps it by the strength without a
  low limit. Cite the new tests by name. Korean, 합니다 style, like the
  neighbouring rows.
- `CHANGELOG.md`: add a new top section `## 0.63.1 - 2026-12-16` with a
  one-line summary and one entry under `### 고친 것` (match the heading the
  file already uses for fixes): 하한이나 극저역 보호를 바꾸면 그 위 대역의 위상
  보정 강도까지 달라지던 문제를 고쳤습니다 …, and what a user will notice
  (projects with `rc_lo` above 20 Hz or 극저역 보호 on may get a lower phase
  strength than before, shown in the calibration notes).

No UI, no i18n, no settings change, no new note type.

## Gates

```
cargo fmt --all -- --check
cargo clippy -p secs-engine --all-targets --locked -- -D warnings
cargo test -p secs-engine --locked
```

## Report

Commit hash; how the reference is computed and what it costs (extra
preparations per channel, measured time of the `room` design with
`rc_lo = 80` before and after); the test names and their final lines; the
before/after table for `rc_lo` 80 and 150 in Mixed 20 kHz (strength, phase
at 1 kHz and 4 kHz, group-delay spread); any golden that changed (none is
expected); anything you could not satisfy or were unsure of.
