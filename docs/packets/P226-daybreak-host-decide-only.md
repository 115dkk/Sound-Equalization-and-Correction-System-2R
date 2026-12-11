# P226 (Daybreak): the managed host changes its state only in `decide` (A45)

Worktree `E:\wt\a26-host`, branch `a26/host`. Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-host` for every cargo command (check
that the first build really writes there; the worktree must not get a
`target` folder). Do not commit, do not push. Run every command in the
foreground and end your turn only after the report. This machine is
Windows, so the `cfg(windows)` code builds and its tests run here.

Allowed files: `apps\secs2r-host\src\**` and its tests,
`crates\secs-apply\src\supervise.rs` (delete), `crates\secs-apply\src\lib.rs`
(remove the module), `features.toml` (only the `apply.supervise` entry's
`tests` list). Do not touch other crates, the UI, docs or the changelog.

## Why (2026-12 architecture review, A45; ADR 0057)

ADR 0057 put the host's transitions in one pure function,
`transitions::decide`. Four things still change state outside it.

1. `apps\secs2r-host\src\main.rs` writes `core.eqapo_include` directly
   (around 886, 934, 996, 1520, 1540).
2. After the staleness check of a takeover result (around 1350-1355),
   `main.rs` sets `transition_state.pending_takeover = None` (around 1356).
3. `transitions::finish_repair` (around 577-597, called from `main.rs`
   around 1544) changes `State` with neither an `Input` nor an `Effect`.
4. `DriveOutcome.repair_error` (around 599-602) is never set. `drive`
   builds the default and returns it unchanged, yet `main.rs` around 987-989
   turns it into a `HostResponse::Error`. That branch cannot be reached.

In addition, `crates\secs-apply\src\supervise.rs` (public `RestartPolicy`,
`Supervisor`, `Decision`) has no caller. The host keeps a private copy of
the same constants and logic (`transitions.rs` around 10-59). Yet
`features.toml`'s `apply.supervise` still lists `secs-apply::supervise` as a
verifying test. The registry therefore claims to verify code that does not
ship.

## Decisions (made; do not reopen)

- **`repair_error` is deleted.** Repair runs asynchronously through the work
  channel, so a `SetManaged` reply cannot know its outcome.
  - `drive` returns `Result<(), IpcError>`.
  - `DriveOutcome` goes away.
  - The `SetManaged` reply is `HostResponse::Ok` when driving succeeded, as
    it is in practice today.
- **The host's restart policy is the one that stays.**
  - `secs-apply::supervise` is deleted. `secs-apply` is `publish = false`;
    check that nothing else imports it.
  - `features.toml`'s `apply.supervise` lists the host's own supervisor
    tests instead (name them exactly as `check_feature_tests.py` expects;
    run it).
- **The include state becomes part of the transition `State`.**
  - `State` gets the EqualizerAPO include state (or the fields needed to
    derive it).
  - Every change listed under 1 comes from `decide` handling an `Input`.
  - `core` reads the value from `State` when it reports status.
  - Add `Input` variants only as needed. Suggested set:
    - `RepairFinished { result: Result<RepairWork, IpcError> }`, where
      `RepairWork` carries the include state and the optional repair
      timestamp.
    - The existing `StopManaging` also sets the include state to absent.
    - A drive failure that today marks it damaged becomes an input or a
      field update inside `decide`.
  - Effects that write logs or status files stay effects.
- **`finish_repair` becomes the `RepairFinished` arm of `decide`.** Its log
  line becomes an `Effect::Log`.
- **The takeover staleness check moves into `decide` as an input.** For
  example, `TakeoverWorkFinished { pending, started_child: bool }`.
  - It returns either the effects for a current result, or (when stale) an
    effect that stops the started child.
  - `pending_takeover` is cleared only there.
- **Fold the Session and Console arms of `decide`** (around 349-417 and
  418-486) into one shared function, if they differ only in the event type
  and the log text. Only if the result is shorter and every existing test
  still passes. Otherwise leave them and say why.
- **`service_loop`** (around 443-824, four `allow(too_many_arguments)`):
  - Do not restructure it beyond what moving the transitions requires.
  - Do remove an `allow` if moving the transitions made it unnecessary.

## Tests

Write them red first in `transitions.rs`'s test module. `decide` is pure.

- For each input you add, add the state and effects it produces:
  - repair success clears the error and attempts and records the include
    state;
  - repair failure raises attempts, schedules the retry as `finish_repair`
    did, and logs;
  - a stale takeover result stops the child and leaves `pending_takeover`
    alone;
  - a current takeover result clears it;
  - `StopManaging` leaves the include state absent.
- Move the existing `finish_repair` tests to the new input.
- The existing host tests named in `features.toml` must pass unchanged
  (`set_managed_accepts_takeover_and_logoff_while_work_is_pending`, the
  console connect/disconnect tests, and so on).

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs2r-host -p secs-apply --all-targets --locked -- -D warnings
cargo clippy -p secs2r-host -p secs-apply --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings
cargo test -p secs2r-host -p secs-apply --locked --no-fail-fast
python .github/scripts/check_feature_tests.py
```

(`check_feature_tests.py` builds a test list with cargo; `CARGO_TARGET_DIR`
must be set before it runs.)

## Report

- Files changed.
- The new `State` fields and `Input` variants, and which old direct write
  each replaces.
- What happened to the Session and Console arms.
- The `features.toml` change.
- The tail of every check, including failures you could not resolve.
