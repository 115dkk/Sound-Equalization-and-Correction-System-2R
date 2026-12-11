# P223 (ASTRA): progress totals from the loop's own list (A46); `Design` reads the caller's export view (A47)

Worktree `E:\wt\a26-engine`, branch `a26/engine`. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-engine` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report.

Allowed files: everything under `crates\secs-engine\src` and
`crates\secs-engine\tests`, `crates\secs-export\src\lib.rs` and the tests of
`secs-export`, and callers of `Design::stage` that stop compiling (name them
in the report; `secs-service` callers are allowed for that reason only).
Do not touch `secs-service` otherwise (another worker is editing it), the UI,
docs, `features.toml` or the changelog.

Hard rule for both parts: arithmetic and accumulation order do not change
(ADR 0004, ADR 0007). Every golden in `secs-engine` and `secs-export` stays
bit-identical. If a change you planned would move a single bit, drop that
change and say so in the report.

## Part 1: progress totals come from the list the loop walks (A46)

Today several totals are recomputed away from the loop they count:

- `crates\secs-engine\src\mimo\design.rs` around 1487-1497:
  `positions.len() + selected * (selected + 1) / 2 + 19 + 1`, where 19 is a
  hand count of `mimo\acceleration.rs` around 282-289 (one `evaluate(hi)`
  and `for step in 0..18`).
- `crates\secs-engine\src\design.rs` around 965-995: `top_work` repeats the
  eligibility check of the top-PEQ loop (around 1074-1146; its own doc says
  "The same eligibility check as the top-PEQ loop, without fitting
  anything"). `recommendation_work` (around 997-1013) and
  `rc::channel_steps` (`rc.rs` around 1476-1478, whose `> 6.0` condition is
  written again around 1533) have the same shape.
- Advancing takes five shapes (`&dyn Fn()`, `&dyn Fn(usize)`,
  `Option<&StageProgress>`, `&StageProgress`, a Drop guard).

Do this:

1. Where a loop's iterations depend on a condition, compute the work list (or
   the eligible items) once, take the total from its length, and let the loop
   walk the same list. The eligibility predicate exists once.
2. Hand-counted constants become one named constant read by both sides (for
   example the 18 bisection steps of the MIMO acceleration search and the
   extra `evaluate(hi)`), so the total and the loop cannot disagree.
3. Advancing goes through `&StageProgress` (or `Option<&StageProgress>` where
   a caller legitimately has no stage; pick one of the two, use it
   everywhere, and say which). Remove the closure and guard shapes.
4. Leave the per-support IIR fit uncounted, as it is today: commit `25c5ede6`
   (v0.58) recorded that counting it changed results and the cause was never
   found.
5. `crates\secs-engine\src\tests\progress.rs` (`assert_contract`) stays and
   must pass unchanged; it is the gate that totals and advances agree.

## Part 2: `Design` reads the caller's export view (A47)

`Design::stage` (`design.rs` around 179-183) rebuilds `self.export_view()?`
on every call. The view has no cache and runs a 2^17 rfft per IR cell.
`secs-export` builds the view once (`lib.rs` around 408) and then calls
`stages(...)` per main (around 423, 618), which calls `Design::stage`, which
builds the view again. `replay.rs` around 61-64 says the view is kept at the
caller to avoid that rebuild, but `stage` cannot take it. The missing-stage
error is `EngineError::Input(format!("missing stage response {position}/{role}"))`,
and `secs-export` recovers it with `reason.starts_with("missing stage response ")`
(`lib.rs` around 394-401): the error text has become part of the interface.

Do this:

1. Replace `Design::stage(role, position)` with a method that takes the view
   the caller already has and returns `Option<StageResponses>` (absence is
   `None`, not an error string). Suggested shape:

   ```rust
   /// The stage responses of `role` at `position`, read from `view` (built
   /// once with [`Design::export_view`]). `None` when this design has no
   /// response for that role and position.
   pub fn stage_in(&self, view: &ExportView, role: &str, position: u32) -> Option<StageResponses>
   ```

   `chain::stage_responses` already takes the spectra; the method is a thin
   wrapper. If `ExportView` is not nameable outside the crate today, make the
   type public with no public fields beyond what `secs-export` already reads,
   and say what you exposed (ADR 0046 keeps `Design`'s surface to methods; I
   will update its method list).
2. `secs-export` builds the view once per export and passes it; its
   `stages` helper maps `None` to `ExportError::MissingResponse(role)` with no
   string matching.
3. Update `crates\secs-engine\tests\surface.rs` (ADR 0046's surface test) and
   any other caller to the new method.
4. Tests: a `secs-engine` test that a role with no response gives `None`; the
   existing `secs-export` goldens pass unchanged. Optionally (if cheap), count
   `export_view` builds in a test build to show one build per export; do not
   add production instrumentation for it.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-engine -p secs-export --all-targets --locked -- -D warnings
cargo test -p secs-engine --locked --no-fail-fast
cargo test -p secs-export --locked --no-fail-fast
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p secs-engine -p secs-export --locked
```

If a `secs-service` caller had to change, also run
`cargo check -p secs-service --all-targets --locked`.

## Report

- Files changed.
- Part 1: each total you changed, the list it now comes from, the named
  constants, and the advance shape you settled on.
- Part 2: the new method, what became public, every caller you updated.
- Confirmation that no golden changed (name the golden tests that ran).
- The tail of every check, including failures you could not resolve.
