// @vitest-environment happy-dom
import { act, cleanup, fireEvent, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { createMockService } from "../../ipc/mock";
import { SessionProvider } from "../../state/react";
import { createSession } from "../../state/session";
import { installFakeCanvas } from "../../test/canvas";
import { renderWith } from "../../test/render";
import { MeasureScreen } from "./MeasureScreen";
import { useMeasureScreen } from "./useMeasureScreen";
import { measureStepState } from "./types";
import type { JobKind } from "../../ipc/bindings/JobKind";

let mock: ReturnType<typeof createMockService>;
let session: ReturnType<typeof createSession>;
const wrapper = ({ children }: { children: ReactNode }) => <SessionProvider value={session}>{children}</SessionProvider>;
async function perform(work: () => unknown) {
  await act(async () => { await work(); await session.settled(); });
}
beforeEach(async () => {
  mock = createMockService({ tickMs: 0 }); session = createSession(mock); await session.start();
  mock.calls.length = 0;
});
afterEach(async () => { cleanup(); await session.monitor(false); session.dispose(); mock.dispose(); vi.restoreAllMocks(); });

describe("useMeasureScreen", () => {
  it("stays ready while any job runs but blocks active monitor playback", async () => {
    await session.configure({ method: "mock" });
    const { result } = renderHook(() => useMeasureScreen(false), { wrapper });
    let job = 99;
    for (const kind of ["level_monitor", "status_watch", "calibrate", "recommend_xo", "mimo", "export", "measure", "sample_load", "mdat_import"] as JobKind[]) {
      await perform(() => mock.events.emit({ event: "started", job, kind }));
      const view = result.current.view!;
      const expected = { status: "ready" };
      expect(measureStepState(view)).toEqual(expected);
      // The state function also accepts passive snapshots independently of hook filtering.
      expect(measureStepState({ ...view, job: { job, kind, status: "cancel_requested", progress: null, position: null } })).toEqual(expected);
      await perform(() => mock.events.emit({ event: "finished", job, status: "cancelled", result: null, error: null }));
      job++;
    }
    await perform(() => session.stores.monitor.set({ playing: "L" }));
    expect(measureStepState(result.current.view!)).toEqual({ status: "blocked", reason: "device_busy" });
    await perform(() => session.stores.monitor.set({ playing: null, playingAll: true }));
    expect(measureStepState(result.current.view!).reason).toBe("device_busy");
    await perform(() => session.stores.monitor.set({ playingAll: false }));
    expect(measureStepState(result.current.view!).status).toBe("ready");
  });

  it("has no manufactured settings, and keeps host-only choices", async () => {
    // Before the session has read the stored settings the hook invents none.
    session.stores.measurementSettings.set(null);
    const { result } = renderHook(() => useMeasureScreen(false), { wrapper });
    expect(result.current.view).toBeNull();
    await perform(() => session.configure({ method: "mdat" }));
    expect(result.current.view?.path).toBe("import");
    expect(result.current.view?.repetitions).toBe(session.stores.measurementSettings.getSnapshot()?.repetitions);
    mock.calls.length = 0;
    await perform(() => {
      result.current.actions.selectPosition(3);
      result.current.actions.setGraphHidden(true);
      result.current.actions.setPlotRange({ x: [20, 200], y: [-20, 10] });
      result.current.actions.closeMdat();
      result.current.actions.openCalibrate();
    });
    expect(result.current.view).toMatchObject({ selected: 3, graphHidden: true, plotRange: { x: [20, 200], y: [-20, 10] }, mdat: null });
    expect(session.host.getSnapshot().current).toBe("calibrate");
    expect(mock.calls).toEqual([]);
  });

  it("drops an old undo and pending measurement writes across a monitor stop", async () => {
    await session.configure({ method: "mock" });
    const { result } = renderHook(() => useMeasureScreen(false), { wrapper });
    const actions = result.current.actions;
    const token = await act(() => actions.clearPosition(1));
    let release!: () => void;
    const held = new Promise<void>((resolve) => { release = resolve; });
    const stop = vi.spyOn(session, "monitor").mockImplementation(() => held);
    try {
      await act(async () => {
        actions.loadSample();
        actions.importMdat({ path: "/old.mdat", position: 1, assignments: [] });
        actions.measurePosition(1);
      });
      expect(stop).toHaveBeenCalledTimes(3);
      await act(async () => { await session.call({ method: "project_open", params: { path: "/B.secs" } }); });
      mock.calls.length = 0;
      await perform(async () => { release(); await actions.undo(token); });
      expect(mock.calls.filter((r) => ["undo", "sample_load", "mdat_import", "measure_position"].includes(r.method))).toHaveLength(0);
    } finally { release(); stop.mockRestore(); }
  });

  it("requires a successful save before measurement and clears selection only at finish", async () => {
    await session.configure({ method: "mock" });
    session.stores.project.set({ ...session.stores.project.getSnapshot()!, path: "" });
    const { result } = renderHook(() => useMeasureScreen(false), { wrapper });
    await perform(() => result.current.actions.selectPosition(2));
    mock.queueDialog("dialog_save_project", null);
    await perform(() => result.current.actions.measurePosition(2));
    expect(mock.calls.some((call) => call.method === "measure_position")).toBe(false);
    expect(result.current.view?.selected).toBe(2);
    mock.queueDialog("dialog_save_project", "/room.secs");
    await perform(() => result.current.actions.measurePosition(2));
    expect(mock.calls).toContainEqual({ method: "project_save", params: { path: "/room.secs" } });
    expect(mock.calls).toContainEqual({ method: "measure_position", params: { position: 2 } });
    expect(result.current.view?.job).toMatchObject({ kind: "measure", position: 2 });
    expect(result.current.view?.selected).toBe(2);
    const job = result.current.view!.job!.job;
    await perform(() => result.current.actions.cancelJob(job));
    expect(mock.calls).toContainEqual({ method: "job_cancel", params: { job } });
    await perform(mock.drain);
    expect(result.current.view?.selected).toBeNull();
    expect(result.current.view?.job).toBeNull();
  });

  it("measures in the tutorial without asking for a project file (TD-313)", async () => {
    await perform(() => session.startTutorial({ quest: "measure.run" }));
    expect(session.stores.project.getSnapshot()).toMatchObject({ tutorial: true, path: "" });
    const { result } = renderHook(() => useMeasureScreen(false), { wrapper });
    mock.calls.length = 0;
    await perform(() => result.current.actions.measurePosition(1));
    expect(mock.calls.map((call) => call.method)).not.toContain("dialog_save_project");
    expect(mock.calls).toContainEqual({ method: "measure_position", params: { position: 1 } });
    expect(session.errors.getSnapshot()).toBeNull();
  });

  it("wires settings, destructive clear and undo, and demo loading", async () => {
    await session.configure({ method: "mock" });
    const { result } = renderHook(() => useMeasureScreen(false), { wrapper });
    const a = result.current.actions;
    await perform(() => a.setStartDelay("5 초"));
    expect(mock.calls).toContainEqual({ method: "layout_set", params: { count: null, start_delay: "5 초", timing: null, confirm: false } });
    await perform(() => a.setSweepLength(65536));
    await perform(() => a.setRepetitions(4));
    expect(mock.calls).toContainEqual({ method: "measure_configure", params: expect.objectContaining({ method: "mock", sweep_length: 65536, repetitions: null, output_channels: [] }) });
    expect(mock.calls).toContainEqual({ method: "measure_configure", params: expect.objectContaining({ method: "mock", repetitions: 4, sweep_length: null }) });
    const token = await act(() => a.clearPosition(1));
    expect(token).toEqual(expect.any(String));
    expect(mock.calls).toContainEqual({ method: "position_clear", params: { position: 1 } });
    await perform(() => a.undo(token));
    expect(mock.calls).toContainEqual({ method: "undo", params: { token } });
    await perform(a.loadSample);
    expect(mock.calls).toContainEqual({ method: "sample_load", params: { positions: null } });
  });

  it("scans only picked files, closes only accepted imports and handles cancellation", async () => {
    await session.configure({ method: "mdat" });
    const { result } = renderHook(() => useMeasureScreen(false), { wrapper });
    const a = result.current.actions;
    mock.queueDialog("dialog_pick_mdat", null);
    await perform(() => a.pickMdat(null));
    expect(mock.calls.some((call) => call.method === "mdat_scan")).toBe(false);
    mock.queueDialog("dialog_pick_mdat", "/room.mdat");
    await perform(() => a.pickMdat(2));
    expect(mock.calls).toContainEqual({ method: "mdat_scan", params: { path: "/room.mdat" } });
    expect(result.current.view?.mdat).toMatchObject({ path: "/room.mdat", position: 2 });
    const params = { path: "/room.mdat", position: 2, assignments: result.current.view!.mdat!.scan.suggestions };
    mock.failNext("mdat_import", "invalid_request");
    await perform(() => a.importMdat(params));
    expect(result.current.view?.mdat).not.toBeNull();
    await perform(() => a.importMdat(params));
    expect(mock.calls).toContainEqual({ method: "mdat_import", params });
    expect(result.current.view?.mdat).toBeNull();
    await perform(mock.drain);
    mock.failNext("position_clear", "invalid_request");
    await act(async () => { await expect(a.clearPosition(2)).rejects.toThrow(); });
    expect(session.errors.getSnapshot()?.error.code).toBe("invalid_request");
  });
});

describe("low S/N warning after the measurement", () => {
  function Live() {
    const { view, actions } = useMeasureScreen(false);
    return view && <MeasureScreen view={view} actions={actions} />;
  }
  const text = (id: string) => document.querySelector(`[data-ui="${id}"]`)?.textContent?.replace(/\u00a0/g, " ") ?? "";

  it("stays on the card and names its position once the screen moved to the next one, until that position is measured again", async () => {
    installFakeCanvas();
    await session.configure({ method: "mock" });
    for (const position of [4, 5, 6, 7, 8, 9]) await session.call({ method: "position_clear", params: { position } });
    renderWith(<Live />, { session });
    await perform(() => session.call({ method: "measure_position", params: { position: 4 } }));
    await perform(mock.drain);
    expect(session.host.getSnapshot().warnings.map((w) => w.position)).toEqual([4]);
    expect(text("measure.where")).toContain("위치 5 / 9");
    expect(text("measure.warning")).toContain("위치 4의 측정: SW2 신호 대 잡음비 17.2 dB");
    expect(text("measure.warning")).toContain("위치 4에서 다시 측정하십시오");
    // With that position chosen, the card's title already names it.
    await perform(() => fireEvent.click(document.querySelector('[data-ui="measure.positions.4"]')!));
    expect(text("measure.where")).toContain("위치 4 / 9");
    expect(text("measure.warning")).not.toContain("위치 4의 측정");
    expect(text("measure.warning")).toContain("이 위치를 다시 측정하십시오");
    await perform(() => session.call({ method: "position_clear", params: { position: 4 } }));
    expect(text("measure.warning")).toBe("");
  });
});
