# P233 (Daybreak): design identity and manifest in one module; markers read where they are written (A48)

Worktree `E:\wt\a26-export` (the same as P232; P232's work is committed on
`a26/export` before this starts). Set
`CARGO_TARGET_DIR=C:\cargo-target\a26-export` for every cargo command. Do not
commit, do not push. Run every command in the foreground and end your turn
only after the report.

Allowed files: `crates\secs-service\src\design_export.rs`,
`crates\secs-service\src\apply.rs`, `crates\secs-service\src\export.rs`
(only the design id computation), `crates\secs-service\src\fs.rs`,
`crates\secs-camilla\src\lib.rs` (only the title and `secs-design` marker
functions), `crates\secs-filters\src\lib.rs` (only `generation_entry` and its
reading counterpart), `crates\secs-graph\src\files.rs` (only the staging and
backup name rules and the link check), and the tests of those crates. Do not
touch the UI, docs, `features.toml` or the changelog.

## Why (2026-12 architecture review, A48)

The audit did not re-read these lines itself; I checked them on 2026-12-10
against `fix/audit-2026-12`. Numbers may have moved after P232.

- The manifest file name has a constant, `MANIFEST_NAME` (`design_export.rs`
  line 14). `apply.rs` still uses the literal `"secs-design.json"` (around
  422, 424, 573, 602).
- There are two ways to read a manifest: typed in `design_export.rs` (around
  115-128), untyped as `serde_json::Value` in `apply.rs` (around 421-426).
- The check "a real folder (not a link or junction) with a regular
  manifest" is written four times (`apply.rs` around 569-576 and 600-607,
  `design_export.rs` around 440-476 and 618-655).
- The design id is computed in three places with
  `secs_graph::design::design_id(chain, mimo, LfeChoice::DOLBY)`
  (`export.rs` around 829, `design_export.rs` around 284-285, `apply.rs`
  around 451).
- Markers that a writer leaves in a file are reassembled or parsed by
  another crate:
  - CamillaDSP's title and `secs-design {id}` are written by `secs-camilla`
    (`lib.rs` around 843-847, 883-890), and `apply.rs` (around 19-31,
    455-459) rebuilds them to compare.
  - Equalizer APO's include line is written by `generation_entry`
    (`secs-filters` `lib.rs` around 41-43) and parsed by `entry_generation`
    (`apply.rs` around 549-555).
- Staging and backup name rules are in `secs-graph` `files.rs` (around 161,
  231) and in `design_export.rs` (around 186-196, 232-240). The link check is
  in `files.rs` (around 80-94) and in `fs.rs` (around 5-20).

## What to do

1. **`design_export` is the one module for design folders.** It gives:
   - the manifest name;
   - one typed manifest read;
   - one folder check (real folder, regular manifest, as the four copies do
     today; if the four differ, list the differences and keep the strictest,
     saying which);
   - one design id function.
   `apply.rs` and `export.rs` call these. No literal file name and no
   untyped manifest read remain outside it.
2. **Each marker's reader sits next to its writer.**
   - `secs-camilla` gives a function that tells whether a config's title and
     description carry a given design id (or returns the id it carries).
   - `secs-filters` gives the inverse of `generation_entry`.
   - `apply.rs` calls them instead of rebuilding or parsing the text.
   - Round-trip tests in each crate: write, then read back the same value;
     read rejects a foreign line.
3. **Staging, backup names and the link check.** If `secs-graph` `files.rs`
   and `design_export.rs` implement the same name rule or the same
   link/junction test, one calls the other. The Windows reparse-point check in
   `fs.rs` (audit #155 TD-110) must keep working; if `files.rs` lacks it,
   `files.rs` gains it, not the other way round.
4. **Tests.**
   - One set of "is this folder a design" tests in `design_export`: real
     folder with manifest, link, junction (Windows), folder without manifest,
     manifest that is a link.
   - Delete duplicate tests in `apply.rs` that the new set covers, and list
     them.
   - The existing apply and export tests must pass unchanged.

## Checks (foreground, paste the tail of each)

```sh
cargo fmt --all -- --check
cargo clippy -p secs-service -p secs-camilla -p secs-filters -p secs-graph --all-targets --locked -- -D warnings
cargo clippy -p secs-service -p secs-camilla -p secs-filters -p secs-graph --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings
cargo test -p secs-camilla -p secs-filters -p secs-graph --locked --no-fail-fast
cargo test -p secs-service --locked --no-fail-fast
```

## Report

- Files changed.
- What `design_export` now gives, and every former copy that now calls it.
- Differences between the four folder checks, if any, and what you kept.
- The marker reader functions and their round-trip tests.
- Tests deleted as duplicates.
- The tail of every check, including failures you could not resolve.
