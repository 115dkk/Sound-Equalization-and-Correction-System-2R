# P246 (ASTRA): the file export's run lifecycle in one state module (A60)

Worktree `E:\wt\a26-step6` (branch `fix/audit-2026-12-export-run`). Node 24
(npm 11): run `npm ci` in `apps\secs2r\ui` once. Do not commit, do not push.
Run every command in the foreground and end your turn only after the report.

Allowed files (under `apps\secs2r\ui\src`): a new `state\exportRun.ts` and
its test, `screens\export\useExportScreen.ts`, `state\effects.ts`,
`state\session.ts`, `state\projectScope.ts`, and the tests
`screens\export\useExportScreen.test.tsx`, `state\effects.test.ts`,
`state\projectScope.test.ts`, `state\sessionJobs.test.ts`. No markup, no
styles, no i18n, no Rust. `state\jobLedger.ts` is used through its current
interface and not changed.

## Why (2026-12 architecture review, A60)

Running a file export (the four kinds that write files: CamillaDSP,
Equalizer APO, convolution, filter text, plus the mdat files) is spread over
several files:

- start and refusal before start: `screens\export\useExportScreen.ts`
  (about 126-153);
- completion: storing the result files and opening the folder,
  `state\effects.ts` (about 147-159), and re-reading the default export
  folder (about 45);
- reset when the project is replaced: `state\projectScope.ts` (about 61-68,
  94-98);
- progress, events that arrive before the response, and once-only
  completion: `state\jobLedger.ts` (about 196-255), read by the hook (about
  225-235).

No failure has been traced to this spread (generation checks and ordering
are in place). The cost is that one lifecycle has no one owner.

## Decisions (made; do not reopen)

1. **Scope is the file export only.** Applying to CamillaDSP or Equalizer
   APO, undo, status polling and host install stay where they are
   (`useExportScreen.ts` about 175-210, `effects.ts` about 162-179).
2. **`state\exportRun.ts` owns the file export's run**: building the
   request from the screen's state, the checks that refuse before anything
   is sent, what happens on completion (store the result's files, re-read
   the default folder, check the generation, then the follow-up such as
   opening the folder), and which of its own fields reset when the project
   changes.
3. **It is not a second ledger.** Progress and job state stay in
   `jobLedger`; the module reads them. Do not store progress again.
4. **It does not copy the project-replacement table** of ADR 0056
   (`projectScope.ts` about 16-47: runs, design name, mdat scope and apply
   runs belong to the project; output device, extra rates and selected tab
   to the app). `projectScope.ts` stays the one table; the module takes its
   reset from there.
5. **Order and cases stay.** Keep the completion order of `session.ts`
   (about 637-659: store the result, re-read resources, check the
   generation, run the follow-up; tell external clients' jobs apart). These
   tests must pass unchanged (they may move into the new module's test file
   if the code they test moves, keeping their names):
   - a tutorial export does no I/O;
   - a design name refused late is not attached to a new project's row;
   - a failed export does not open the folder;
   - `settled()` waits for `open_folder`;
   (`useExportScreen.test.tsx` about 61-73, 255-274, 350-360;
   `effects.test.ts` about 167-186). Do not re-derive A36's or A42's
   decisions (what can be exported, MIMO shown, the typed `RcCeiling`): read
   them from the service's result as now. Use the A35 stage table for
   progress, do not pin stage strings anew. Test with the recorded mock
   (`ipc\mock.ts`), never a calculation of your own.

## Verify (foreground, in `apps\secs2r\ui`)

```
npm run typecheck
npm test
npm run build
```

Record the test totals before and after.

## Report

- The module's exported functions and types.
- What moved out of each of the four files.
- Every test that moved, with its old and new location.
- Before and after test totals.
