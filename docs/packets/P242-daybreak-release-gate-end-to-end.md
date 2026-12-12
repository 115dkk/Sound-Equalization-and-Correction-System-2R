# P242 (Daybreak): pin `release_gate.main()` end to end before it is split (A53, part 1)

Worktree `E:\wt\a26-step5` (branch `fix/audit-2026-12-release-gate`). Do not
commit, do not push. Run every command in the foreground and end your turn
only after the report.

Allowed files: a new `.github\scripts\test_release_gate_main.py` only. Do not
change `release_gate.py` or any other file: this packet records what the
script does today, so a later refactor can be checked against it.

## Why (2026-12 architecture review, A53)

`.github\scripts\release_gate.py` `main()` (about lines 491-597) reads git,
decides the app and API versions, may commit a bump and push it to main, and
writes nine outputs to `$GITHUB_OUTPUT`. Its pure helpers are unit-tested in
`test_release_gate.py`, but `main()` itself runs for real only on a push to
main in `release.yml`. Before anyone moves logic out of it, its whole
behaviour has to be pinned.

## What to build

A `unittest` file, no network, no dependencies beyond the standard library
and the `git` command, that runs `release_gate.main([...])` in throwaway
repositories:

- **Fixture.** In a `tempfile.TemporaryDirectory`, make a bare `origin.git`
  and a clone. The clone holds a minimal workspace shaped like the real one:
  - a root `Cargo.toml` with `[workspace.package] version`, a matching
    `[workspace.dependencies]` exact `=` requirement for the API crates, and
    a `Cargo.lock` with workspace member entries at those versions;
  - `crates/secs-api/Cargo.toml` (published, the API version) and a second
    published crate depending on it with an exact requirement, plus one crate
    with `publish = false`;
  - `bindings/python/Cargo.toml` and `bindings/dotnet/native/Cargo.toml` at
    the API version;
  - one shipped app file under `apps/` and one non-shipped file (`docs/x.md`).
  Read the real parsers (`workspace_version`, `package_field`,
  `manifest_publishes`, `set_*` helpers) to make the fixture match what they
  expect; do not invent formats. Set `user.name`/`user.email` in the fixture
  repos. Tag commits with `git tag` as each scenario needs and push branches
  and tags to `origin`.
- **Running it.** `contextlib.chdir` into the clone; set `GITHUB_SHA`,
  `GITHUB_REF=refs/heads/main` and `GITHUB_OUTPUT` (a temp file) with
  `unittest.mock.patch.dict(os.environ, ...)`; call `release_gate.main(argv)`;
  parse the nine `key=value` outputs. Capture stdout with
  `contextlib.redirect_stdout` so the test output stays clean.
- **What each scenario asserts:** all nine outputs (`should_release`,
  `version`, `tag`, `prerelease`, `previous_tag`, `release_sha`,
  `api_publish`, `api_version`, `api_tag`), whether `origin/main` moved and to
  which commit, that commit's message, and the versions now in the root
  `Cargo.toml`, the API crates' manifests, the two binding manifests and
  `Cargo.lock`.

## Scenarios (one test method each)

1. The workspace version has no tag yet: release as is, no commit.
2. Tagged, only `docs/x.md` changed since the tag: nothing released.
3. Tagged, a `fix:` commit changed the `apps/` file: patch bump commit pushed
   to `origin/main`; API not published (`api_publish=false`) because no API
   package file changed and `api-v<version>` is tagged.
4. As 3 with a `feat:` commit: minor bump.
5. Tagged, a `fix:` commit changed a file inside `crates/secs-api/src`: app
   patch bump and API patch bump in one commit; every published manifest, the
   exact requirements, both bindings and the lock move to the new API
   version; `api_publish=true`.
6. `GITHUB_SHA` is not the head of `origin/main` (a newer commit was pushed):
   nothing released, no commit.
7. Tagged app version whose `api-v` tag is missing, nothing shipped since:
   release the tagged version again; `previous_tag` is the tag before it.
8. `--force` with nothing shipped: patch bump.
9. Push rejected and main moved meanwhile: install a `pre-receive` hook in
   `origin.git` that moves `refs/heads/main` to another commit it already has
   (with `git update-ref`) and exits non-zero. Expect nothing released and
   `origin/main` at the commit the hook chose.
10. Push rejected while main did not move (a hook that only exits non-zero):
    `main()` raises `SystemExit` with "bump push failed while main was
    unchanged".
11. A binding's version differs from the API version: `SystemExit` naming the
    binding.
12. `GITHUB_REF` is not main and a bump is due: `SystemExit` "a bump commits
    to main; run on main".

If a scenario cannot be built as described, say why in the report and build
the closest one that still exercises the same branch of `main()`.

## Verify (foreground, from the worktree root)

```
python -m unittest discover -s .github/scripts -p "test_release_gate*.py" -v
python -m unittest discover -s .github/scripts -p "test_*.py"
```

Run the new file three times; it must pass every time and leave no
directory behind.

## Report

- The test file's scenario list with pass status.
- Anything `main()` does that surprised you (a branch that looks unreachable,
  an output that differs from the docstring).
- Run time of the new file.
