// @vitest-environment happy-dom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Request } from "../../ipc/bindings/Request";
import { createMockService } from "../../ipc/mock";
import { resultsSummary } from "../../ipc/fixtures";
import { createSession } from "../../state/session";
import { SessionProvider } from "../../state/react";
import { useProjectScreen } from "./useProjectScreen";

afterEach(cleanup);
it.each(["cancel", "unmount"] as const)("pauses automatic refresh for the unsaved dialog and resumes on %s", async (end) => {
  vi.useFakeTimers();
  const mock = createMockService({ tickMs: 0, results: resultsSummary });
  const session = createSession(mock);
  await session.start(); await session.settled();
  const close = vi.fn(async () => {});
  const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  const starts = () => mock.calls.filter((request) => request.method === "recommend_xo" || request.method === "calibrate");
  try {
    await act(async () => {
      await session.writers.app.edit({ auto_refresh: true });
      await session.call({ method: "calibration_settings_edit", params: { edit: { kind: "boost_max", db: 4 } } });
      await session.settled();
    });
    act(() => hook.result.current.requestClose());
    expect(hook.result.current.view.dialog).toMatchObject({ kind: "unsaved", reason: "close" });
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); await session.settled(); });
    expect(starts()).toEqual([]);
    expect(close).not.toHaveBeenCalled();
    if (end === "cancel") {
      act(() => hook.result.current.actions.cancel());
      expect(hook.result.current.view.dialog).toBeNull();
    } else hook.unmount();
    await act(async () => { await vi.advanceTimersByTimeAsync(0); await session.settled(); });
    expect(starts()).toEqual([{ method: "recommend_xo", params: { background: true } }]);
    expect(close).not.toHaveBeenCalled();
  } finally {
    hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers();
  }
});

it.each(["open", "close"] as const)("asks about unsaved changes on %s while an edit response is pending", async (action) => {
  const mock = createMockService({ tickMs: 0 });
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => { release = resolve; });
  const session = createSession({ ...mock, request: async (request) => {
    const response = await mock.request(request);
    if (request.method === "target_set_points") await delayed;
    return response;
  } });
  await session.start();
  await session.call({ method: "project_save", params: { path: "C:/room.secs" } });
  const close = vi.fn(async () => {});
  const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  const edit = session.call({ method: "target_set_points", params: { points: [[20, 3], [20000, -3]] } });
  try {
    expect(session.stores.project.getSnapshot()?.dirty).toBe(false);
    act(() => action === "open" ? hook.result.current.actions.openRecent("C:/other.secs") : hook.result.current.requestClose());
    expect(hook.result.current.view.dialog).toMatchObject({ kind: "unsaved", reason: action });
    expect(mock.calls.some((r) => r.method === "project_open")).toBe(false);
    expect(close).not.toHaveBeenCalled();
    await act(async () => { release(); await edit; });
  } finally { release(); await edit; hook.unmount(); session.dispose(); mock.dispose(); }
});
it.each(["open", "close"] as const)("waits for every queued edit before save then %s and stops on failure", async (action) => {
  for (const fails of [false, true]) {
    const mock = createMockService({ tickMs: 0 });
    let release!: () => void;
    const delayed = new Promise<void>((resolve) => { release = resolve; });
    let edits = 0;
    const session = createSession({ ...mock, request: async (request) => {
      if (request.method === "dsp_set" && ++edits === 1) {
        await delayed;
        if (fails) throw new Error("edit refused");
      }
      return mock.request(request);
    } });
    await session.start(); await session.settled();
    const close = vi.fn(async () => {});
    const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
    const first = session.writers.dsp.edit({ fir_taps: 4096 });
    const second = session.writers.dsp.edit({ fir_budget: 12345 });
    try {
      act(() => action === "open" ? hook.result.current.actions.openRecent("C:/other.secs") : hook.result.current.requestClose());
      act(() => hook.result.current.actions.saveAndContinue());
      await act(async () => { await Promise.resolve(); await Promise.resolve(); });
      expect(mock.calls.filter((r) => r.method === "project_save")).toHaveLength(0);
      await act(async () => { release(); await Promise.all([first, second]); await session.settled(); });
      await waitFor(() => expect(hook.result.current.view.busy).toBe(false));
      expect(mock.calls.filter((r) => r.method === "project_save")).toHaveLength(fails ? 0 : 1);
      expect(mock.calls.filter((r) => r.method === "project_open")).toHaveLength(!fails && action === "open" ? 1 : 0);
      expect(close).toHaveBeenCalledTimes(!fails && action === "close" ? 1 : 0);
      if (!fails) {
        const methods = mock.calls.map((r) => r.method);
        expect(methods.lastIndexOf("dsp_set")).toBeLessThan(methods.indexOf("project_save"));
      }
    } finally { release(); await Promise.all([first, second]); hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); }
  }
});

it.each(["open", "close"] as const)("remembers an edit failure before save and continue on %s", async (action) => {
  const mock = createMockService({ tickMs: 0 });
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => { release = resolve; });
  const session = createSession({ ...mock, request: async (request) => {
    if (request.method === "dsp_set") { await delayed; throw new Error("edit refused"); }
    return mock.request(request);
  } });
  await session.start(); await session.settled();
  const close = vi.fn(async () => {});
  const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  const edit = session.writers.dsp.edit({ fir_taps: 4096 });
  try {
    act(() => action === "open" ? hook.result.current.actions.openRecent("C:/other.secs") : hook.result.current.requestClose());
    expect(hook.result.current.view.dialog?.kind).toBe("unsaved");
    await act(async () => { release(); expect(await edit).toBe(false); await session.settled(); });
    await act(async () => { hook.result.current.actions.saveAndContinue(); await session.settled(); });
    await waitFor(() => expect(hook.result.current.view.busy).toBe(false));
    expect(mock.calls.filter((r) => r.method === "project_save")).toHaveLength(0);
    expect(mock.calls.filter((r) => r.method === "project_open")).toHaveLength(0);
    expect(close).not.toHaveBeenCalled();
    expect(await session.projectEditsSettled()).toBe(true);
  } finally { release(); await edit; hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); }
});

it("keeps jobs on cancelled close and saves before an approved close", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  await session.start();
  const close = vi.fn(async () => {});
  const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  try {
    await act(async () => { await session.call({ method: "calibrate", params: { settings: null, subs_only: false } }); });
    act(() => hook.result.current.requestClose());
    expect(hook.result.current.view.dialog?.kind).toBe("unsaved");
    act(() => hook.result.current.actions.cancel());
    expect(close).not.toHaveBeenCalled();
    expect(mock.calls.some((r) => r.method === "job_cancel" || r.method === "status_watch_stop")).toBe(false);
    act(() => hook.result.current.requestClose());
    act(() => hook.result.current.actions.saveAndContinue());
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(mock.calls.some((r) => r.method === "project_save")).toBe(true);
  } finally { hook.unmount(); session.dispose(); mock.dispose(); }
});

it("does not close when save picker is cancelled and starts tutorial with both flags", async () => {
  const mock = createMockService({ project: null, tickMs: 0 });
  const session = createSession(mock); await session.start();
  await session.call({ method: "project_new", params: { path: "C:/rooms/new.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } });
  // One edit, so closing asks first.
  await session.configure({ method: "mock" });
  session.stores.project.set({ ...session.stores.project.getSnapshot()!, path: "" });
  const close = vi.fn(async () => {});
  const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  try {
    mock.queueDialog("dialog_save_project", null);
    act(() => hook.result.current.requestClose()); act(() => hook.result.current.actions.saveAndContinue());
    await waitFor(() => expect(hook.result.current.view.busy).toBe(false));
    expect(close).not.toHaveBeenCalled();
    expect(hook.result.current.view.dialog?.kind).toBe("unsaved");
    act(() => hook.result.current.actions.cancel());
    mock.calls.length = 0;
    act(() => hook.result.current.offerTutorial());
    expect(hook.result.current.view.dialog?.kind).toBe("tutorial");
    act(() => hook.result.current.actions.startTutorial()); act(() => hook.result.current.actions.discardAndContinue());
    await act(async () => { await session.settled(); });
    await waitFor(() => expect(hook.result.current.view.dialog).toBeNull());
    expect(session.stores.project.getSnapshot()?.tutorial).toBe(true);
    expect(session.tutorialReady.getSnapshot()).toBe(true);
    expect(mock.calls.filter((r) => r.method === "project_new")).toEqual([
      { method: "project_new", params: { path: "", preset: "7.1.4", sub_count: 3, sample: true, tutorial: true } },
    ]);
    expect(mock.calls.filter((r) => r.method === "measure_configure")).toEqual([
      { method: "measure_configure", params: expect.objectContaining({ method: "none" }) },
    ]);
    expect(session.stores.config.getSnapshot()?.speakers.find((speaker) => speaker.role === "SW3")?.bands[0]?.out).toBe(16);
  } finally { hook.unmount(); session.dispose(); mock.dispose(); }
});

it("ends a tutorial that replaced no project through the new project dialog (TD-313)", async () => {
  const mock = createMockService({ project: null, tickMs: 0 });
  const session = createSession(mock); await session.start(); await session.settled();
  const hook = renderHook(() => useProjectScreen(vi.fn(async () => {})), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  try {
    act(() => hook.result.current.actions.startTutorial());
    await act(async () => { await session.settled(); });
    expect(session.stores.project.getSnapshot()?.tutorial).toBe(true);
    act(() => hook.result.current.finishTutorial());
    await act(async () => { await session.settled(); });
    // There is nothing to go back to, and a project needs a file: the user names one.
    expect(session.errors.getSnapshot()).toBeNull();
    expect(hook.result.current.view).toMatchObject({ dialog: { kind: "new" }, busy: false, error: null });
    mock.queueDialog("dialog_save_project", "C:/rooms/first.secs");
    act(() => hook.result.current.actions.createProject({ preset: "2.0", subCount: 0, sample: false }));
    await act(async () => { await session.settled(); });
    expect(session.stores.project.getSnapshot()).toMatchObject({ tutorial: false, path: "C:/rooms/first.secs" });
    expect(hook.result.current.view.dialog).toBeNull();
    expect(session.errors.getSnapshot()).toBeNull();
  } finally { hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); }
});

it("project_dialog_failures_are_not_published_as_a_global_notice_td234", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  await session.start(); await session.settled();
  await session.call({ method: "project_save", params: { path: "C:/room.secs" } });
  const close = vi.fn(async () => {});
  const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  try {
    // The open dialog shows a failing project_open; the global notice stays empty.
    act(() => hook.result.current.menu.onOpen());
    mock.failNext("project_open", "project_io", "missing file");
    act(() => hook.result.current.actions.openRecent("C:/gone.secs"));
    await waitFor(() => expect(hook.result.current.view.busy).toBe(false));
    expect(hook.result.current.view.dialog?.kind).toBe("open");
    expect(hook.result.current.view.error).toMatchObject({ code: "project_io", detail: "missing file" });
    expect(session.errors.getSnapshot()).toBeNull();
    // The new project dialog owns project_new's failure the same way.
    act(() => hook.result.current.menu.onNew());
    mock.queueDialog("dialog_save_project", "C:/new.secs");
    mock.failNext("project_new", "project_io", "read only");
    act(() => hook.result.current.actions.createProject({ preset: "2.0", subCount: 0, sample: false }));
    await waitFor(() => expect(hook.result.current.view.busy).toBe(false));
    expect(hook.result.current.view.error).toMatchObject({ code: "project_io", detail: "read only" });
    expect(session.errors.getSnapshot()).toBeNull();
    // A save from the menu has no dialog to show it: the global notice does.
    act(() => hook.result.current.actions.cancel());
    mock.failNext("project_save", "project_io", "disk full");
    act(() => hook.result.current.menu.onSave());
    await waitFor(() => expect(hook.result.current.view.busy).toBe(false));
    expect(session.errors.getSnapshot()?.error).toMatchObject({ code: "project_io", detail: "disk full" });
    // A failing calculation request is still a global notice.
    await act(async () => { await session.call({ method: "project_save", params: { path: "C:/room.secs" } }); });
    expect(session.errors.getSnapshot()).toBeNull();
    mock.failNext("calibrate", "engine_input", "no curves");
    await act(async () => { await session.call({ method: "calibrate", params: { settings: null, subs_only: false } }).catch(() => {}); });
    expect(session.errors.getSnapshot()?.error).toMatchObject({ code: "engine_input" });
  } finally { hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); }
});

it.each(["openRecent", "createProject", "onSave"] as const)("keeps the notice of a read that failed on the way when %s then stores the recent projects (audit #266 TD-315)", async (action) => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  await session.start(); await session.settled();
  await session.call({ method: "project_save", params: { path: "C:/room.secs" } });
  const hook = renderHook(() => useProjectScreen(async () => {}), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  // A save reads no target; its own follow-up read is the export folder.
  const read = action === "onSave" ? "export_folder_get" : "target_get";
  try {
    mock.queueDialog("dialog_save_project", "C:/new.secs");
    if (action === "createProject") act(() => hook.result.current.menu.onNew());
    mock.failNext(read, "project_io", "read failed");
    mock.calls.length = 0;
    await act(async () => {
      if (action === "openRecent") hook.result.current.actions.openRecent("C:/B.secs");
      else if (action === "createProject") hook.result.current.actions.createProject({ preset: "2.0", subCount: 0, sample: false });
      else hook.result.current.menu.onSave();
      await session.settled();
    });
    await waitFor(() => expect(hook.result.current.view.busy).toBe(false));
    const methods = mock.calls.map((call) => call.method);
    expect(methods.lastIndexOf("app_settings_set")).toBeGreaterThan(methods.indexOf(read));
    expect(session.errors.getSnapshot()?.error.detail).toBe("read failed");
  } finally { hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); }
});

it("raises the global notice when an open fails after its dialog was cancelled (audit #266 TD-420)", async () => {
  const mock = createMockService({ tickMs: 0 });
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  const session = createSession({ ...mock, request: async (request) => {
    if (request.method === "project_open") await held;
    return mock.request(request);
  } });
  await session.start(); await session.settled();
  await session.call({ method: "project_save", params: { path: "C:/room.secs" } });
  const hook = renderHook(() => useProjectScreen(async () => {}), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  try {
    act(() => hook.result.current.menu.onOpen());
    mock.failNext("project_open", "project_io", "missing file");
    await act(async () => { hook.result.current.actions.openRecent("C:/gone.secs"); });
    act(() => hook.result.current.actions.cancel());
    await act(async () => { release(); await session.settled(); });
    expect(hook.result.current.view.dialog).toBeNull();
    expect(session.errors.getSnapshot()?.error.detail).toBe("missing file");
  } finally { release(); hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); }
});

it("saves in place while the Save As answer is pending", async () => {
  const mock = createMockService({ tickMs: 0 });
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => { release = resolve; });
  const session = createSession({ ...mock, request: async (request) => {
    const response = await mock.request(request);
    if (request.method === "project_save" && mock.calls.filter((sent) => sent.method === "project_save").length === 1) await delayed;
    return response;
  } });
  await session.start(); await session.settled();
  await session.call({ method: "project_open", params: { path: "C:/room.secs" } });
  const hook = renderHook(() => useProjectScreen(async () => {}), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  const saves = () => mock.calls.filter((req) => req.method === "project_save");
  try {
    mock.queueDialog("dialog_save_project", "C:/copy.secs");
    act(() => hook.result.current.menu.onSaveAs());
    await waitFor(() => expect(saves()).toHaveLength(1));
    act(() => hook.result.current.menu.onSave());
    await waitFor(() => expect(saves()).toHaveLength(2));
    expect(saves()[1]?.params.path).toBeNull();
  } finally {
    await act(async () => { release(); await session.settled(); });
    hook.unmount(); session.dispose(); mock.dispose();
  }
});

/** A session over a saved project whose requests wait for each other, as on the service's session lock. `hold(method)` stops at that request until `release()`. */
async function lockedScreen() {
  const mock = createMockService({ tickMs: 0 });
  let held: string | null = null;
  let release!: () => void;
  const released = new Promise<void>((resolve) => { release = resolve; });
  let lock: Promise<unknown> = Promise.resolve();
  const request: typeof mock.request = (sent) => {
    // The app answers a file dialog itself; the service's lock is not involved.
    if (sent.method.startsWith("dialog_")) return mock.request(sent);
    const answer = lock.then(async () => {
      if (sent.method === held) await released;
      return mock.request(sent);
    });
    lock = answer.catch(() => {});
    return answer;
  };
  const session = createSession({ ...mock, request });
  await session.start(); await session.settled();
  await session.call({ method: "project_save", params: { path: "C:/rooms/A.secs" } });
  const close = vi.fn(async () => {});
  const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  return {
    mock, session, hook, close, release, hold: (method: string) => { held = method; },
    end: async () => { release(); hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); },
  };
}

it.each(["saveAndContinue", "discardAndContinue", "cancel", "saveAs"] as const)("keeps the previous project's file when a save is pressed while the next one opens (%s)", async (way) => {
  const { mock, session, hook, release, hold, end } = await lockedScreen();
  const { actions, menu } = hook.result.current;
  try {
    await act(async () => {
      for (const [path, preset] of [["C:/rooms/B.secs", "5.1"], ["C:/rooms/A.secs", "2.0"]] as const) {
        await session.call({ method: "project_new", params: { path, preset, sub_count: 0, sample: false, tutorial: false } });
        await session.call({ method: "project_save", params: { path: null } });
      }
      if (way === "saveAndContinue" || way === "discardAndContinue") await session.configure({ method: "mock" });
      await session.settled();
    });
    hold("project_open");
    act(() => menu.onOpen());
    await act(async () => { actions.openRecent("C:/rooms/B.secs"); });
    await act(async () => { if (way !== "saveAs") actions[way](); });
    mock.queueDialog("dialog_save_project", "C:/rooms/A.secs");
    await act(async () => {
      if (way === "saveAs") menu.onSaveAs(); else menu.onSave();
      await new Promise((resolve) => setTimeout(resolve));
    });
    await act(async () => { release(); await session.settled(); });
    expect(session.stores.project.getSnapshot()).toMatchObject({ path: "C:/rooms/B.secs", preset: "5.1" });
    expect(await mock.request({ method: "project_open", params: { path: "C:/rooms/A.secs" } })).toMatchObject({ preset: "2.0" });
  } finally { await end(); }
});

it("drops Save As to a third path C when B opens over A", async () => {
  const { mock, session, hook, release, hold, end } = await lockedScreen();
  try {
    hold("project_open");
    mock.queueDialog("dialog_save_project", "C:/rooms/C.secs");
    await act(async () => { hook.result.current.actions.openRecent("C:/rooms/B.secs"); });
    await act(async () => { hook.result.current.menu.onSaveAs(); });
    expect(mock.calls.some((r) => r.method === "dialog_save_project")).toBe(true);
    await act(async () => { release(); await session.settled(); });
    expect(mock.calls.filter((r) => r.method === "project_save").map((r) => r.params.path)).toEqual(["C:/rooms/A.secs"]);
    expect((await mock.request({ method: "project_info" })).path).toBe("C:/rooms/B.secs");
  } finally { await end(); }
});

it.each(["close", "open"] as const)("discards the unsaved %s prompt as soon as an external replacement is announced", async (action) => {
  vi.useFakeTimers();
  const mock = createMockService({ tickMs: 0 });
  let emit!: (method: string) => void;
  const session = createSession({ ...mock, externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } } });
  await session.start(); await session.settled();
  await session.configure({ method: "mock" });
  const close = vi.fn(async () => {});
  const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  try {
    act(() => action === "close" ? hook.result.current.requestClose() : hook.result.current.actions.openRecent("/C.secs"));
    expect(hook.result.current.view.dialog?.kind).toBe("unsaved");
    const discard = hook.result.current.actions.discardAndContinue;
    await mock.request({ method: "project_open", params: { path: "/B.secs" } });
    act(() => { emit("project_open"); discard(); });
    expect(hook.result.current.view.dialog).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(25); await session.settled(); });
    expect(close).not.toHaveBeenCalled();
    expect(mock.calls.filter((r) => r.method === "project_open").map((r) => r.params.path)).toEqual(["/B.secs"]);
  } finally { hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
});

it.each(["dialog", "file", "monitor", "reply"] as const)("retires the new-project confirmation on replacement during %s", async (phase) => {
  const mock = createMockService({ tickMs: 0 });
  let emit!: (method: string) => void;
  let entered!: () => void;
  let release!: () => void;
  const blocked = new Promise<void>((resolve) => { entered = resolve; });
  const held = new Promise<void>((resolve) => { release = resolve; });
  const session = createSession({ ...mock, externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } },
    request: async (request) => {
      if (phase === "file" && request.method === "dialog_save_project") { entered(); await held; }
      const result = await mock.request(request);
      if (phase === "reply" && request.method === "project_new") { entered(); await held; }
      return result;
    },
  });
  await session.start(); await session.settled();
  await session.configure({ method: "mock" });
  const hook = renderHook(() => useProjectScreen(async () => {}), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  try {
    act(() => hook.result.current.menu.onNew());
    expect(hook.result.current.view.dialog?.kind).toBe("unsaved");
    act(() => hook.result.current.actions.discardAndContinue());
    expect(hook.result.current.view.dialog?.kind).toBe("new");
    mock.queueDialog("dialog_save_project", "/C.secs");
    if (phase === "monitor") vi.spyOn(session, "monitor").mockImplementationOnce(async () => { entered(); await held; });
    const create = hook.result.current.actions.createProject;
    const input = { preset: "2.0", subCount: 0, sample: false } as const;
    if (phase !== "dialog") await act(async () => { create(input); await blocked; });
    await mock.request({ method: "project_open", params: { path: "/B.secs" } });
    await mock.request({ method: "target_set_points", params: { points: [[20, 3], [20000, -3]] } });
    act(() => emit("project_open"));
    expect(hook.result.current.view.dialog).toBeNull();
    await act(async () => {
      if (phase === "dialog") create(input);
      release(); await session.settled();
    });
    expect(mock.calls.filter((r) => r.method === "project_new")).toHaveLength(phase === "reply" ? 1 : 0);
    expect(mock.calls.some((r) => r.method === "app_settings_set")).toBe(false);
    expect(await mock.request({ method: "project_info" })).toMatchObject({ path: "/B.secs", dirty: true });
  } finally { release(); hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); }
});

it.each(["reply", "remember"] as const)("skips open follow-ups on replacement during %s", async (phase) => {
  const mock = createMockService({ tickMs: 0 });
  let emit!: (method: string) => void;
  let entered!: () => void;
  let release!: () => void;
  const blocked = new Promise<void>((resolve) => { entered = resolve; });
  const held = new Promise<void>((resolve) => { release = resolve; });
  const session = createSession({
    ...mock,
    externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } },
    request: async (request) => {
      const sent: Request = request;
      const result = await mock.request(request);
      if (phase === "reply" && sent.method === "project_open" && sent.params.path === "/C.secs") {
        entered(); await held;
      }
      if (phase === "remember" && sent.method === "app_settings_set") {
        entered(); await held;
      }
      return result;
    },
  });
  await session.start(); await session.settled();
  await session.call({ method: "project_save", params: { path: "/A.secs" } });
  const navigate = vi.spyOn(session, "navigate");
  const hook = renderHook(() => useProjectScreen(async () => {}), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  try {
    act(() => hook.result.current.menu.onOpen());
    await act(async () => { hook.result.current.actions.openRecent("/C.secs"); await blocked; });
    await mock.request({ method: "project_open", params: { path: "/B.secs" } });
    act(() => emit("project_open"));
    await act(async () => { release(); await session.settled(); });
    await waitFor(() => expect(session.stores.project.getSnapshot()?.path).toBe("/B.secs"));
    await act(async () => { await session.settled(); });
    expect(navigate).not.toHaveBeenCalled();
    expect(mock.calls.filter((r) => r.method === "app_settings_set")).toHaveLength(phase === "remember" ? 1 : 0);
  } finally { release(); hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); }
});

it("does not continue closing or remember A when its save reply arrives after replacement", async () => {
  const mock = createMockService({ tickMs: 0 });
  const request = mock.request.bind(mock);
  let entered!: () => void;
  let release!: () => void;
  const saved = new Promise<void>((resolve) => { entered = resolve; });
  const held = new Promise<void>((resolve) => { release = resolve; });
  const session = createSession({ ...mock, request: async (sent) => {
    const result = await request(sent);
    if (sent.method === "project_save") { entered(); await held; }
    return result;
  } });
  await session.start(); await session.settled();
  await session.call({ method: "project_open", params: { path: "/A.secs" } });
  await session.configure({ method: "mock" });
  const close = vi.fn(async () => {});
  const hook = renderHook(() => useProjectScreen(close), { wrapper: ({ children }: { children: ReactNode }) => createElement(SessionProvider, { value: session, children }) });
  try {
    act(() => hook.result.current.requestClose());
    await act(async () => { hook.result.current.actions.saveAndContinue(); await saved; });
    await act(async () => { await session.call({ method: "project_open", params: { path: "/B.secs" } }); });
    expect(hook.result.current.view.dialog).toBeNull();
    await act(async () => { release(); await session.settled(); });
    expect(close).not.toHaveBeenCalled();
    expect(mock.calls.filter((r) => r.method === "app_settings_set")).toHaveLength(0);
  } finally { release(); hook.unmount(); session.dispose(); await session.settled(); mock.dispose(); }
});

describe("an edit made while another project opens", () => {
  it.each(["project_open", "project_new"] as const)("does not reach the next project (%s, uistate-x01)", async (method) => {
    const { mock, session, hook, release, hold, end } = await lockedScreen();
    const { actions, menu } = hook.result.current;
    try {
      hold(method);
      if (method === "project_open") act(() => menu.onOpen());
      else { act(() => menu.onNew()); mock.queueDialog("dialog_save_project", "C:/rooms/B.secs"); }
      await act(async () => {
        if (method === "project_open") actions.openRecent("C:/rooms/B.secs");
        else actions.createProject({ preset: "5.1", subCount: 0, sample: false });
        await new Promise((resolve) => setTimeout(resolve));
      });
      expect(session.stores.project.getSnapshot()?.path).toBe("C:/rooms/A.secs");
      act(() => actions.cancel());
      mock.calls.length = 0;
      await act(async () => {
        // A bundle's writer, a direct edit, a job and a file dialog's follow-up, all from the previous project's screens.
        session.run(() => session.writers.dsp.edit({ fir_taps: 4096 }));
        session.run(() => session.call({ method: "target_set_points", params: { points: [[20, 3], [20000, -3]] } }));
        session.run(() => session.call({ method: "measure_position", params: { position: 1 } }));
        session.run(() => session.call({ method: "mic_calibration_attach" }));
        await new Promise((resolve) => setTimeout(resolve));
        release(); await session.settled();
      });
      expect(session.stores.project.getSnapshot()).toMatchObject({ path: "C:/rooms/B.secs", dirty: false });
      const sent = mock.calls.map((call) => call.method);
      for (const edit of ["dsp_set", "target_set_points", "measure_position", "mic_calibration_attach"]) expect(sent, edit).not.toContain(edit);
      expect(session.jobs.getSnapshot().jobs.filter((job) => job.kind === "measure")).toEqual([]);
      expect(session.errors.getSnapshot()).toBeNull();
      // The next project takes edits as usual.
      await act(async () => { expect(await session.writers.dsp.edit({ fir_taps: 4096 })).toBe(true); });
    } finally { await end(); }
  });

  it("reaches the previous project when the next one cannot be opened (uistate-x01)", async () => {
    const { mock, session, hook, release, hold, end } = await lockedScreen();
    const { actions, menu } = hook.result.current;
    try {
      hold("project_open");
      act(() => menu.onOpen());
      mock.failNext("project_open", "project_io", "missing file");
      await act(async () => { actions.openRecent("C:/rooms/gone.secs"); });
      act(() => actions.cancel());
      let edit!: Promise<boolean>;
      await act(async () => {
        edit = session.writers.dsp.edit({ fir_taps: 4096 });
        await new Promise((resolve) => setTimeout(resolve));
        release(); await session.settled();
      });
      expect(await edit).toBe(true);
      expect(session.stores.project.getSnapshot()).toMatchObject({ path: "C:/rooms/A.secs", dirty: true });
      expect(session.stores.dsp.getSnapshot()?.fields.fir_taps).toBe(4096);
    } finally { await end(); }
  });
});

describe("a second project opened before the first one is there (uirest-02)", () => {
  it.each(["opens", "fails"] as const)("ends on the project the service holds when the second %s", async (outcome) => {
    const { mock, session, hook, release, hold, end } = await lockedScreen();
    const { actions, menu } = hook.result.current;
    const opened = session.host.getSnapshot().opened;
    try {
      hold("project_open");
      act(() => menu.onOpen());
      await act(async () => { actions.openRecent("C:/rooms/B.secs"); await new Promise((resolve) => setTimeout(resolve)); });
      act(() => actions.cancel());
      act(() => menu.onOpen());
      await act(async () => { actions.openRecent("C:/rooms/C.secs"); await new Promise((resolve) => setTimeout(resolve)); });
      act(() => actions.cancel());
      if (outcome === "fails") {
        const request = mock.request;
        vi.spyOn(mock, "request").mockImplementation((sent) => {
          if (sent.method === "project_open" && sent.params.path.endsWith("C.secs")) mock.failNext("project_open", "project_io", "missing file");
          return request(sent);
        });
      }
      await act(async () => { release(); await session.settled(); });
      const held = await mock.request({ method: "project_info" });
      expect(held.path).toBe(outcome === "opens" ? "C:/rooms/C.secs" : "C:/rooms/B.secs");
      expect(session.stores.project.getSnapshot()?.path).toBe(held.path);
      expect(session.stores.config.getSnapshot()).not.toBeNull();
      expect(session.host.getSnapshot().opened).toBe(opened + (outcome === "opens" ? 2 : 1));
      expect(session.errors.getSnapshot()?.error.detail).toBe(outcome === "opens" ? undefined : "missing file");
    } finally { vi.restoreAllMocks(); await end(); }
  });

  it("remembers the final project, navigates to system and closes the open dialog", async () => {
    const { session, hook, release, hold, end } = await lockedScreen();
    const { actions, menu } = hook.result.current;
    try {
      session.navigate("calibrate");
      hold("project_open");
      act(() => menu.onOpen());
      await act(async () => { actions.openRecent("C:/rooms/B.secs"); await new Promise((resolve) => setTimeout(resolve)); });
      act(() => actions.cancel());
      act(() => menu.onOpen());
      await act(async () => { actions.openRecent("C:/rooms/C.secs"); await new Promise((resolve) => setTimeout(resolve)); });
      expect(hook.result.current.view).toMatchObject({ dialog: { kind: "open" }, busy: true });
      const navigate = vi.spyOn(session, "navigate");
      await act(async () => { release(); await session.settled(); });
      expect(session.stores.project.getSnapshot()?.path).toBe("C:/rooms/C.secs");
      expect(session.stores.appSettings.getSnapshot()?.recent_projects[0]).toBe("C:/rooms/C.secs");
      expect(navigate).toHaveBeenCalledWith("system");
      expect(session.host.getSnapshot().current).toBe("system");
      expect(hook.result.current.view).toEqual({ dialog: null, busy: false, error: null });
    } finally { vi.restoreAllMocks(); await end(); }
  });
});

it("goes back to the project before the tutorial when the tutorial was started again inside it (uistate-x02)", async () => {
  const { session, hook, end } = await lockedScreen();
  try {
    for (let time = 0; time < 2; time++) {
      await act(async () => { hook.result.current.offerTutorial(); });
      await act(async () => { hook.result.current.actions.startTutorial(); await session.settled(); });
      expect(session.stores.project.getSnapshot()).toMatchObject({ tutorial: true, path: "" });
    }
    await act(async () => { hook.result.current.finishTutorial(); await session.settled(); });
    expect(hook.result.current.view.dialog).toBeNull();
    expect(session.stores.project.getSnapshot()).toMatchObject({ tutorial: false, path: "C:/rooms/A.secs" });
    // A tutorial that starts from a project without a file has none to go back to.
    await act(async () => { session.stores.project.set({ ...session.stores.project.getSnapshot()!, path: "" }); });
    await act(async () => { hook.result.current.actions.startTutorial(); await session.settled(); });
    await act(async () => { hook.result.current.finishTutorial(); await session.settled(); });
    expect(hook.result.current.view.dialog).toEqual({ kind: "new" });
  } finally { await end(); }
});

it.each(["seen", "cancelled"] as const)("a refused edit from before does not cancel the next save (%s)", async (when) => {
  const { mock, session, hook, end } = await lockedScreen();
  try {
    if (when === "cancelled") {
      await act(async () => { await session.configure({ method: "mock" }); });
      act(() => hook.result.current.requestClose());
      expect(hook.result.current.view.dialog?.kind).toBe("unsaved");
    }
    mock.failNext("dsp_set", "invalid_request");
    await act(async () => { expect(await session.writers.dsp.edit({ fir_taps: 4096 })).toBe(false); });
    if (when === "cancelled") act(() => hook.result.current.actions.cancel());
    mock.calls.length = 0;
    await act(async () => { hook.result.current.menu.onSave(); await session.settled(); });
    expect(mock.calls.filter((r) => r.method === "project_save")).toHaveLength(1);
  } finally { await end(); }
});

it("stays busy while the browsed project opens", async () => {
  const { mock, session, hook, release, hold, end } = await lockedScreen();
  try {
    hold("project_open");
    mock.queueDialog("dialog_open_project", "C:/rooms/B.secs");
    act(() => hook.result.current.menu.onOpen());
    await act(async () => {
      hook.result.current.actions.browseProject();
      await new Promise((resolve) => setTimeout(resolve));
    });
    expect(hook.result.current.view).toMatchObject({ dialog: { kind: "open" }, busy: true });
    await act(async () => { release(); await session.settled(); });
    expect(hook.result.current.view).toMatchObject({ dialog: null, busy: false });
    expect(session.stores.project.getSnapshot()?.path).toBe("C:/rooms/B.secs");
  } finally { await end(); }
});

it("asks nothing about a tutorial, which cannot be saved, and says so before a file is chosen", async () => {
  const { mock, session, hook, close, end } = await lockedScreen();
  try {
    await act(async () => { hook.result.current.actions.startTutorial(); await session.settled(); });
    expect(session.stores.project.getSnapshot()).toMatchObject({ tutorial: true, dirty: true });
    for (const save of ["onSave", "onSaveAs"] as const) {
      mock.calls.length = 0;
      await act(async () => { hook.result.current.menu[save](); await session.settled(); });
      expect(mock.calls.some((r) => r.method === "dialog_save_project")).toBe(false);
      expect(session.errors.getSnapshot()?.error.code).toBe("tutorial_blocked");
      session.errors.set(null);
    }
    await act(async () => { hook.result.current.requestClose(); await session.settled(); });
    expect(hook.result.current.view.dialog).toBeNull();
    expect(close).toHaveBeenCalledOnce();
  } finally { await end(); }
});

describe("a dialog that was cancelled while its request ran", () => {
  it.each(["fails", "succeeds"] as const)("keeps the newer creation dialog only if the project survives when open %s", async (outcome) => {
    const { mock, session, hook, release, hold, end } = await lockedScreen();
    try {
      hold("project_open");
      act(() => hook.result.current.menu.onOpen());
      if (outcome === "fails") mock.failNext("project_open", "project_io", "missing file");
      await act(async () => { hook.result.current.actions.openRecent("C:/rooms/B.secs"); });
      act(() => hook.result.current.actions.cancel());
      act(() => hook.result.current.menu.onNew());
      await act(async () => { release(); await session.settled(); });
      expect(hook.result.current.view).toEqual({ dialog: outcome === "fails" ? { kind: "new" } : null, busy: false, error: null });
      expect(session.errors.getSnapshot()?.error.detail).toBe(outcome === "fails" ? "missing file" : undefined);
      expect(session.stores.project.getSnapshot()?.path).toBe(outcome === "fails" ? "C:/rooms/A.secs" : "C:/rooms/B.secs");
    } finally { await end(); }
  });

  it("does not answer the next unsaved question", async () => {
    const { mock, session, hook, release, hold, end } = await lockedScreen();
    try {
      await act(async () => { await session.configure({ method: "mock" }); });
      hold("project_save");
      act(() => hook.result.current.actions.openRecent("C:/rooms/B.secs"));
      await act(async () => { hook.result.current.actions.saveAndContinue(); });
      act(() => hook.result.current.actions.cancel());
      act(() => hook.result.current.menu.onNew());
      await act(async () => { release(); await session.settled(); });
      expect(hook.result.current.view.dialog).toMatchObject({ kind: "unsaved", reason: "new" });
      expect(mock.calls.some((r) => r.method === "project_open")).toBe(false);
    } finally { await end(); }
  });
});

it("names the file in the unsaved question, not the name stored in the project", async () => {
  const { session, hook, end } = await lockedScreen();
  try {
    await act(async () => { session.stores.project.set({ ...session.stores.project.getSnapshot()!, path: "C:/rooms/new.SECS", name: "old", dirty: true }); });
    act(() => hook.result.current.requestClose());
    expect(hook.result.current.view.dialog).toMatchObject({ kind: "unsaved", fileName: "new" });
  } finally { await end(); }
});
