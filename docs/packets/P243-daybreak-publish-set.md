# P243 (Daybreak): one rule for which crates publish, in Python and in the Rust policy (A54)

Worktree `E:\wt\a26-step5` (branch `fix/audit-2026-12-release-gate`; P242's
end-to-end gate test is committed as 9ae7830e). Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-step5`, `CARGO_INCREMENTAL=0`,
`CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` for every cargo
command. Do not commit, do not push. Run every command in the foreground and
end your turn only after the report.

Allowed files:
- new `.github\scripts\workspace_crates.py` and
  `.github\scripts\test_workspace_crates.py`;
- `.github\scripts\release_gate.py`, `.github\scripts\api_dry_run.py`,
  `.github\scripts\publish_crates.py` and their existing tests;
- new `crates\secs-policy\tests\common\mod.rs`,
  `crates\secs-policy\tests\gates.rs`, `crates\secs-policy\tests\publishing.rs`.
Nothing else. Do not change `release.yml` or `ci.yml`, any manifest, or the
release gate's decisions.

## Why (2026-12 architecture review, A54 with A53)

Four places decide which workspace crates publish to crates.io, each its own
way:

- `release_gate.py` `manifest_publishes` (about 259-267) and the
  `crates/*/Cargo.toml` glob in `main()`: a regular expression over the text.
- `api_dry_run.py` (about 64-68): the same regular expression and glob.
- `publish_crates.py` `publishable` (about 35-49): `cargo metadata`, where
  `publish` is null (any registry) or a list of registry names.
- `secs-policy`: `tests\publishing.rs` `packages`/`publish_allowed` scans
  `crates` and `apps` and treats only a missing `publish` key as publishing;
  `tests\gates.rs` (about 950-980) handles a boolean, a registry list and
  `workspace = true` separately; `gates.rs` `workspace_member_dirs` (about
  61-107) reads the members from the root `Cargo.toml`, which `publishing.rs`
  does not.

Today they agree on the real tree. Nothing forces them to keep agreeing.

## Decisions (made; do not reopen)

1. **The rule, written once per language and tested with the same cases.**
   A workspace member publishes to crates.io when its `[package] publish` is
   missing or `true`, or is a list that contains `"crates-io"`;
   `publish.workspace = true` takes the root `[workspace.package] publish`
   under the same rule. `false` and any list without `"crates-io"` do not
   publish. Members are the root `Cargo.toml`'s `[workspace] members`
   (entries ending in `/*` expand to the subdirectories that hold a
   `Cargo.toml`; other glob characters are an error, as in `gates.rs` today).
2. **Two named sets, never merged.**
   - the publish set: the members the rule above says publish;
   - the version set: the publish set plus the two binding manifests in
     `release_gate.BINDINGS` (`bindings/python/Cargo.toml`,
     `bindings/dotnet/native/Cargo.toml`), which carry the API version but do
     not publish to crates.io.
3. **Python reads TOML with `tomllib`.** The release gate job has no Rust
   toolchain, so the gate must not call cargo. `workspace_crates.py` offers
   `members(root) -> list[Path]`, `publishes(manifest: dict, workspace: dict) -> bool`,
   `publish_set(root) -> dict[str, Path]` (package name to manifest path) and
   `version_set(root) -> dict[str, Path]`. `release_gate.py` uses
   `publish_set`/`version_set` instead of `manifest_publishes` and its glob;
   `api_dry_run.py` uses `publish_set`, and keeps its own wider rewriting of
   every dependency table (do not narrow it to the gate's). Delete
   `manifest_publishes` when nothing uses it, with its unit tests moved to
   `test_workspace_crates.py` as rule cases.
4. **`publish_crates.py` keeps `cargo metadata`** for the publish order (it
   runs in the publish job, which has cargo), and before publishing checks that
   the names `publishable(metadata)` returns equal
   `workspace_crates.publish_set(root)`; if not, it exits with a message that
   names the difference.
5. **The Rust policy uses one model.** `tests\common\mod.rs` holds the members
   list and a `publishes` function with the same rule;
   `gates.rs` (members and the 950-980 check) and `publishing.rs`
   (`packages`, `publish_allowed`) use it. `publishing.rs` keeps its
   `PUBLISHED` list as the expected answer.
6. **Agreement checks.**
   - Rule cases, identical in both languages: missing, `true`, `false`,
     `["crates-io"]`, `["other"]`, `[]`, workspace `true` with root `false`,
     workspace `true` with root missing.
   - In `test_workspace_crates.py`, on the real tree: `publish_set` equals
     the `PUBLISHED` list read from `crates\secs-policy\tests\publishing.rs`
     (parse the `const PUBLISHED` array), and, when `cargo` is on `PATH`,
     equals `publish_crates.publishable` of
     `cargo metadata --no-deps --format-version 1 --locked --offline`
     (skip with a reason when cargo is missing or the command fails).
   - The end-to-end gate test from P242 (`test_release_gate_main.py`) must
     pass unchanged.

## Verify (foreground)

```
python -m unittest discover -s .github/scripts -p "test_*.py"
python -m unittest discover -s .github/scripts -p "test_release_gate*.py" -v
cargo fmt --all -- --check
cargo clippy -p secs-policy --all-targets --locked -- -D warnings
cargo test -p secs-policy --locked
```

Record the Python and Rust test counts before and after.

## Report

- `workspace_crates.py` as written (signatures and the rule function).
- Which call sites moved, and what was deleted.
- The real-tree agreement results (publish set, cargo metadata check ran or
  skipped and why).
- Test counts before and after; confirm `test_release_gate_main.py` passed
  unchanged.
