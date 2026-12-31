import { useEffect, useRef, useState } from "react";
import type { ProjectInfo } from "../../ipc/bindings/ProjectInfo";
import { RECENT_PROJECTS_MAX } from "../../ipc/bindings/rules";
import { IpcFailure, internalError } from "../../ipc/client";
import { useResource, useSession } from "../../state/react";
import { splitProjectPath, type ProjectDialog, type ProjectDialogsActions, type ProjectDialogsView, type UnsavedReason } from "./types";

export function useProjectScreen(close: () => Promise<void>) {
  const session = useSession();
  const project = useResource("project");
  const settings = useResource("appSettings");
  const [view, setView] = useState<ProjectDialogsView>({ dialog: null, busy: false, error: null });
  const waiting = useRef<{ work: () => Promise<void>; alive: () => boolean } | null>(null);
  const creation = useRef<ReturnType<typeof session.projectGuard> | null>(null);
  const previous = useRef<string | null>(null);
  useEffect(() => () => session.setSavePromptOpen(false), [session]);
  const dialogOpen = useRef(false);
  // Counts the changes of dialog: work started from one dialog touches it only while it is still the one on show.
  const shown = useRef(0);
  const onShow = () => { const at = shown.current; return () => at === shown.current; };
  /** A request made while a dialog is open: that dialog shows its failure, not the global notice (TD-234), unless it was closed or replaced before the answer. */
  const ask: typeof session.call = (request) => {
    const asked = dialogOpen.current;
    const still = onShow();
    return session.call(request, { ownsFailure: () => asked && still() });
  };
  const show = (dialog: ProjectDialog | null) => {
    if (dialog?.kind !== "unsaved") waiting.current = null;
    creation.current = dialog?.kind === "new" ? session.projectGuard() : null;
    shown.current++;
    dialogOpen.current = dialog !== null;
    session.setSavePromptOpen(dialog?.kind === "unsaved");
    setView({ dialog, busy: false, error: null });
  };
  // Invalidate the question at notification time, even before the external refresh renders.
  useEffect(() => session.onProjectReplacement(() => {
    if (waiting.current || creation.current) show(null);
  }), [session]);
  const perform = (work: () => Promise<void>) => {
    const still = onShow();
    setView((v) => ({ ...v, busy: true, error: null }));
    void work().then(() => { if (still()) setView((v) => ({ ...v, busy: false })); }).catch((error: unknown) => {
      if (still()) setView((v) => ({ ...v, busy: false, error: error instanceof IpcFailure ? error.error : internalError(String(error)) }));
    });
  };
  /** Asks about unsaved changes when there are any: the answer goes on with `work`. */
  const asksFirst = (reason: UnsavedReason, work: () => Promise<void>): boolean => {
    const { alive } = session.projectGuard();
    if (!alive()) return true;
    const current = session.stores.project.getSnapshot();
    // A tutorial cannot be saved, so there is nothing to ask (upstream's `ask_before_close = not trial`).
    if (current?.tutorial || (!session.hasPendingProjectEdits() && !current?.dirty)) return false;
    waiting.current = { work, alive };
    show({ kind: "unsaved", reason, fileName: project?.path ? splitProjectPath(project.path).name : null });
    return true;
  };
  const guard = (reason: UnsavedReason, work: () => Promise<void>) => { if (!asksFirst(reason, work)) perform(work); };
  async function remember(path: string) {
    if (!path) return;
    // Built on the latest settings when sent, so a pending edit is not undone (TD-68).
    // It follows an open or a save by itself, and leaves the notice of a read that failed with it (audit #266 TD-315).
    await session.writers.app.edit((latest) => ({ recent_projects: [path, ...latest.recent_projects.filter((p) => p !== path)].slice(0, RECENT_PROJECTS_MAX) }), { keepsErrors: true });
  }
  async function save(as = false): Promise<boolean> {
    const guard = session.projectGuard();
    if (!await session.projectEditsSettled() || !guard.alive()) return false;
    const current = session.stores.project.getSnapshot();
    // The service refuses this and says why; no file is chosen for it first.
    if (current?.tutorial) { await ask({ method: "project_save", params: { path: null } }); return false; }
    const stored = current?.path;
    let path = as ? "" : stored;
    if (!path) path = await ask({ method: "dialog_save_project", params: { suggested: project?.path ?? "" } }) ?? "";
    if (!path || !guard.alive()) return false;
    const saved = await ask({ method: "project_save", params: { path: path === stored ? null : path } });
    if (!guard.alive()) return false;
    await remember(saved.path);
    return guard.alive();
  }
  async function open(path: string) {
    const still = onShow();
    const owner = session.projectGuard();
    await session.monitor(false);
    if (!owner.alive()) return;
    const opened = await ask({ method: "project_open", params: { path } });
    const isActive = (info: ProjectInfo) => {
      if (!session.projectGuard().alive()) return false;
      const current = session.stores.project.getSnapshot();
      return current !== null
        && current.path === info.path
        && current.generation === info.generation;
    };
    if (!isActive(opened)) return;
    const active = session.projectGuard();
    await remember(path);
    if (!active.alive() || !isActive(opened)) return;
    session.navigate("system");
    if (still()) show(null);
  }
  async function tutorial() {
    const still = onShow();
    const current = session.stores.project.getSnapshot();
    // Started again inside a tutorial, it still goes back to the project before it.
    if (!current?.tutorial) previous.current = current?.path || null;
    await session.startTutorial();
    session.navigate("system"); if (still()) show(null);
  }
  const actions: ProjectDialogsActions = {
    createProject: (input) => perform(async () => {
      const owner = creation.current;
      if (!owner?.alive()) return;
      const still = onShow();
      const path = await ask({ method: "dialog_save_project", params: { suggested: "" } });
      if (!path || !still() || !owner.alive()) return;
      await session.monitor(false);
      if (!still() || !owner.alive()) return;
      await ask({ method: "project_new", params: { path, preset: input.preset, sub_count: input.subCount, sample: input.sample, tutorial: false } });
      // Our own replacement closes the dialog. A second replacement cancels the follow-ups.
      if (!owner.replacedOnce()) return;
      await remember(path);
      if (owner.replacedOnce()) session.navigate("system");
    }),
    saveAndContinue: () => perform(async () => {
      const question = waiting.current;
      if (!question?.alive() || !await save() || waiting.current !== question || !question.alive()) return;
      show(null);
      await question.work();
    }),
    discardAndContinue: () => perform(async () => {
      const question = waiting.current;
      if (!question?.alive()) return;
      show(null);
      await question.work();
    }),
    cancel: () => show(null),
    startTutorial: () => guard("tutorial", tutorial),
    openRecent: (path) => guard("open", () => open(path)),
    browseProject: () => perform(async () => {
      const path = await ask({ method: "dialog_open_project" });
      if (path && !asksFirst("open", () => open(path))) await open(path);
    }),
  };
  return {
    view, actions,
    menu: {
      onNew: () => guard("new", async () => show({ kind: "new" })),
      onOpen: () => show({ kind: "open", recent: settings?.recent_projects ?? [], current: project?.path || null }),
      onSave: () => perform(async () => { await save(); }),
      onSaveAs: () => perform(async () => { await save(true); }),
    },
    requestClose: () => guard("close", close),
    offerTutorial: () => show({ kind: "tutorial", dirty: !!project?.dirty && !project.tutorial }),
    finishTutorial: () => {
      const back = previous.current;
      // Without a project to go back to, the next one starts here: it needs a file, which the user names.
      if (back) perform(() => open(back));
      else show({ kind: "new" });
    },
  };
}
