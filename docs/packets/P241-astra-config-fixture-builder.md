# P241 (ASTRA): one ConfigResult builder that answers as the service does (A58, rest)

Worktree `E:\wt\a26-step4` (branch `fix/audit-2026-12-roles`; P240 is
committed there as 769a1c06, so `ipc\bindings\rules.ts` has `ROLE_TABLE`).
Node 24 (npm 11); `npm ci` has run in `apps\secs2r\ui`. Do not commit, do not
push. Run every command in the foreground and end your turn only after the
report.

Allowed files (all under `apps\secs2r\ui\src`): `ipc\fixtures.ts`,
`screens\calibrate\fixtures.ts`, `screens\system\fixtures.ts`,
`screens\export\fixtures.ts`, the tests and `__snapshots__` that change
because of them, and `ipc\recorded.test.ts`. Do not edit screen components,
hooks, styles, i18n, `mock.ts`, the recorded JSON files, or any Rust file.
These are fixture and test files: no markup, no styles.

## Why (2026-12 architecture review, A58)

Three functions build a `ConfigResult` for the screens' fixtures and each
differs from what the service sends
(`crates\secs-service\src\project_edit.rs`, `config_result`, about lines
55-128):

- `ipc\fixtures.ts` `configOf` (about 312-325) and
  `screens\system\fixtures.ts` `configOf` (about 47-68) sort and de-duplicate
  `summary.outputs`. The service keeps every band's output in speaker and
  band order, duplicates included (`[2, 2, 1, 1]` stays `[2, 2, 1, 1]`).
- `screens\calibrate\fixtures.ts` `config` (about 51-55) sets each group's
  `id` to the Korean key (`프론트`); the service sends the English id from
  `CONFIG_GROUPS` (`front`) and the Korean name as `key`.
- Each keeps its own role-to-group map (`groupOf`, `GROUP_OF`).

The service's rule: a speaker's group key is `role_group(role)`, with `sub`
written `서브`; groups come in `CONFIG_GROUPS` order (`ipc\bindings\rules.ts`),
each with its English id, and a key outside that list goes last with id
`other`; `outputs` are all band outputs in order; `duplicate_outputs` are the
outputs seen more than once, sorted, each once; `max_channel` is the largest
output or 0; `sub_count` counts the roles `SW1` to `SW8`.

And `screens\export\fixtures.ts` `exportRc` (about line 62) still writes the
RC limit as a `Notice` with code `rc_limit`; since A42 the service sends it
as the typed `RcCeiling` (`result_lines().rc_limit`), and `rc` holds only the
room-volume notices.

## Decisions (made; do not reopen)

1. **One builder**, `configOf(preset, speakers, device)` in `ipc\fixtures.ts`,
   follows the service rule above. The group key comes from the generated
   `ROLE_TABLE` (its `group` field; `sub` as `서브`), not from a hand map.
   `screens\system\fixtures.ts` and `screens\calibrate\fixtures.ts` use it
   and lose their own builders and group maps. Speaker sizes and band layout
   stay whatever each fixture passes in (calibrate's rule, `small` when the
   layout has subs and `large` otherwise, moves to where it builds its
   speakers).
2. **Fixture rooms stay as they are**: same roles, subs, outputs and device.
3. **`exportRc` uses an `RcCeiling`** for the limit, the shape
   `result_lines` sends, followed by the room-volume notice. If some screen
   code accepts a `Notice` with code `rc_limit` only because of this fixture,
   name it in the report; do not change screen code.
4. **Synthetic variants stay**, each with a one-line comment that says it is
   synthetic and why (missing measurement, role order, failure, MIMO with no
   recording), where it lacks one. The scorecard tests keep their own
   assembled results: their order and gaps are what they test.
5. Visible changes in the gallery are expected only where a fixture now
   answers as the service does (group ids, output lists). List every
   snapshot you update and why.

## Verify (foreground, in `apps\secs2r\ui`)

```
npm run typecheck
npm test
npm run build
```

Record the test totals before and after.

## Report

- The builder as written and where each old builder went.
- Every snapshot updated, with the reason.
- Whether any screen code still reads a `Notice` with code `rc_limit`.
- Before and after test totals.
