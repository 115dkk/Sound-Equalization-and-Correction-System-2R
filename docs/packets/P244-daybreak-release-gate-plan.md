# P244 (Daybreak): the release gate decides in one pure function and acts in another (A53, part 2)

Worktree `E:\wt\a26-step5` (branch `fix/audit-2026-12-release-gate`; P242's
end-to-end test is 9ae7830e and P243's publish set is 986422a3). Do not
commit, do not push. Run every command in the foreground and end your turn
only after the report.

Allowed files: `.github\scripts\release_gate.py` and
`.github\scripts\test_release_gate.py`. Do not edit
`test_release_gate_main.py`: it is the contract this change must keep.

## Why (2026-12 architecture review, A53)

`release_gate.main()` (about lines 480-590 after P243) mixes three things:
reading git and the manifests, deciding the app and API versions, and acting
(commit the bump, push, handle a rejected push, write `$GITHUB_OUTPUT`). The
decision can only be exercised through a real repository, which
`test_release_gate_main.py` now does for twelve cases. The decision itself has
no direct test.

## Decisions (made; do not reopen)

1. **Three steps.**
   - `gather(force: bool) -> Facts`: every git and file read `main()` does
     today, and nothing else. `Facts` is a frozen dataclass: the trigger head,
     main's head, app tags, workspace version, the shipped files and their
     commit messages since the version tag, the API version and its tags, the
     API package files changed since the API tag and their messages, the
     binding versions (path to version), the publish and version sets from
     `workspace_crates`, `GITHUB_REF`, and `force`. Reading the API changes
     may happen whether or not the app releases (it is only `git diff` and
     `git log`); everything else is read exactly as now.
   - `plan(facts: Facts) -> Plan`: pure, no I/O, no printing. It returns a
     frozen dataclass with the app action and version, the previous tag, the
     API action and version, whether a bump commit is needed and with which
     `(old, new, manifests)`, whether the trigger is stale, and the log lines
     `main()` prints today (as data). It raises `SystemExit` with today's
     messages for a binding whose version differs from the API version and
     for a bump due on a ref that is not main.
   - `execute(plan: Plan, facts: Facts) -> dict[str, str]`: prints the log
     lines, calls `_commit_bump` when the plan needs a commit, turns a
     rejected push on a moved main into "nothing released" exactly as now,
     and returns the nine outputs; `main()` writes them to `$GITHUB_OUTPUT`
     and prints them.
   `_commit_bump` and its push handling stay as they are.
2. **Behaviour and text stay.** The nine outputs, the bump commit's content
   and message, the push handling, the order of the checks that raise, and
   every printed line (wording and order) stay as they are. If a printed
   line has to move between `plan` and `execute`, keep its text.
3. **Tests.** `test_release_gate_main.py` passes unchanged. Add `plan()` unit
   tests in `test_release_gate.py` built from `Facts` values, no git: at
   least the twelve situations of the end-to-end file plus API changed with
   no app ship (API waits), and a stale trigger that would otherwise resume
   the API.

## Verify (foreground, from the worktree root)

```
python -m unittest discover -s .github/scripts -p "test_release_gate*.py" -v
python -m unittest discover -s .github/scripts -p "test_*.py"
```

## Report

- The `Facts` and `Plan` fields as written.
- What moved from `main()` into each step.
- Any printed line whose position changed.
- Test counts before and after; confirm `test_release_gate_main.py` is
  untouched (`git diff --stat` of it is empty) and passes.
