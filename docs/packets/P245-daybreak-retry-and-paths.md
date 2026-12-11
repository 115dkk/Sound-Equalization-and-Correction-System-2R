# P245 (Daybreak): one retry helper with explicit retryability, and three named path checks (A57, rest)

Worktree `E:\wt\a26-step5b` (branch `fix/audit-2026-12-ci-units`). Do not
commit, do not push. Run every command in the foreground and end your turn
only after the report.

Allowed files under `.github\scripts`: `_http.py`, `sol_review.py`,
`sol_review_api.py`, `publish_crates.py`, `art_gate.py`, `art_metrics.py`,
`eqapo_engine.py`, `camilla_engine.py`, `reaper_engine.py`, a new `_paths.py`,
and the `test_*.py` files of those modules (new test files allowed). Nothing
else: no workflow, no Rust, no docs.

## Why (2026-12 architecture review, A57)

**Retries.** `sol_review.py` (about line 62) and `sol_review_api.py` (about
34) each declare the set of retryable HTTP statuses, and each has its own
retry loop (about 105-127 and 150-168). `_http.py` `fetch_file` (about
67-118, thirteen parameters) has a third loop. The delay is already shared
(`_http.retry_delay`). `publish_crates.py` looks up crate versions on
crates.io (about 86-97) without any retry.

**Paths.** Six places check paths, and they are not one policy:
- `art_gate.py` about 275-305: normalises separators, refuses `..`, and
  checks that the real file lies inside its root;
- `art_gate.py` about 411-421: archive member names, refusing backslashes;
- `art_metrics.py` about 114-135: resolves, then checks containment, with an
  option for plain file names;
- `eqapo_engine.py` about 83-92 and `camilla_engine.py` about 20-31: archive
  member name syntax;
- `reaper_engine.py` about 67-98: an empty real directory, duplicate
  destinations, file types.

## Decisions (made; do not reopen)

1. **Retry.** `_http.py` gets one helper, for example
   `retry(operation, *, retryable: Callable[[BaseException], bool], attempts: int, delay=retry_delay, sleep=time.sleep)`.
   `retryable` has no default: every caller says what may be retried. The
   statuses both Sol scripts treat as transient become one named set in
   `_http.py`, used by both. `fetch_file` and the two Sol scripts use the
   helper; keep each caller's attempts and delays as they are now.
   - Never retry a write to GitHub (comments, reviews, labels, check runs) or
     a request to a billed model API that may have been accepted. If a Sol
     script retries such a request today, do not change that behaviour in
     this packet; list it in the report.
   - Not transient: checksum mismatch, 404, and quota exhaustion (429 with a
     quota or usage-limit body, as the scripts already tell apart).
   - `publish_crates.py`'s version lookup is a read: give it a few retries
     on connection errors and 5xx through the helper.
2. **Paths: three named checks in `_paths.py`**, kept apart because they
   answer different questions:
   - `relative_name(name: str, *, allow_backslash: bool) -> PurePosixPath`:
     the syntax of a relative name (not empty, not absolute, no drive, no
     `..` part, and backslashes refused unless the caller allows them, in
     which case they are separators);
   - `inside(root: Path, path: Path) -> Path`: the resolved path lies inside
     the resolved root (symlinks followed), else an error;
   - archive extraction stays where it is (symlinks, file types, duplicate
     destinations, empty directories in `art_gate.py` and
     `reaper_engine.py`): those are not string checks and must not become
     one. They call the first two where they check names and containment.
   Each of the six places uses the check that matches what it does today;
   its accepted and refused inputs stay the same. Error messages may move
   into `_paths.py` only if their text stays the same, since tests and
   logs read them.
3. **Tests.** Every existing test of these modules passes unchanged. Add
   unit tests for `retry` (a retryable failure retried up to `attempts`, a
   non-retryable failure raised at once, no sleep after the last attempt) and
   for the two path checks (absolute, drive letter, `..`, backslash both
   ways, empty, a symlink escaping the root).

## Verify (foreground, from the worktree root)

```
python -m unittest discover -s .github/scripts -p "test_*.py"
```

Record the counts before and after.

## Report

- The `retry` signature and the transient set as written.
- For each caller: what it retries now, attempts and delays, and any write or
  billed request that is retried (unchanged, listed).
- For each of the six path places: which check it uses now.
- Test counts before and after.
