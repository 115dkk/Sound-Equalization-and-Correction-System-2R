import { describe, expect, it, vi } from "vitest";
import type { JobSnapshot } from "../ipc/bindings/JobSnapshot";
import type { Request } from "../ipc/bindings/Request";
import { resultsSummary } from "../ipc/fixtures";
import { createMockService } from "../ipc/mock";
import { IpcFailure } from "../ipc/client";
import { RECORDED_XO } from "../ipc/recorded";
import { createSession } from "./session";
import { createResource } from "./store";

it.each([false, true])("clears the previous project's resources before failed replacement reads (external=%s)", async (external) => {
  vi.useFakeTimers();
  const mock = createMockService({ tickMs: 0 });
  let emit!: (method: string) => void;
  const session = createSession({ ...mock, externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } } });
  try {
    await session.start(); await session.settled();
    await session.writers.dsp.edit({ fir_taps: 4096 });
    const previous = session.stores.dsp.getSnapshot();
    mock.failNext("dsp_get", "project_io");
    await session.stores.dsp.load();
    expect(session.stores.dsp.getSnapshot()).toEqual(previous);
    mock.failNext("dsp_get", "project_io");
    mock.failNext("calibration_settings_get", "project_io");
    if (external) {
      await mock.request({ method: "project_open", params: { path: "/B.secs" } });
      emit("project_open"); await vi.advanceTimersByTimeAsync(25); await session.settled();
    } else await session.call({ method: "project_open", params: { path: "/B.secs" } });
    expect(session.stores.project.getSnapshot()?.path).toBe("/B.secs");
    expect(session.stores.dsp.getSnapshot()).toBeNull();
    expect(session.stores.settings.getSnapshot()).toBeNull();
    expect(session.stores.modeSpec.getSnapshot()).toBeNull();
    expect(session.stores.dsp.loadState.getSnapshot().status).toBe("failed");
    expect(session.stores.settings.loadState.getSnapshot().status).toBe("failed");
    mock.calls.length = 0;
    expect(await session.writers.dsp.edit({ fir_budget: 12345 })).toBe(false);
    expect(mock.calls.some((r) => r.method === "dsp_set")).toBe(false);
  } finally { session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
});

it.each(["results", "project_info"] as const)("keeps the notice of a failed %s read when the start's own follow-up requests succeed", async (method) => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    mock.failNext(method, "project_io", "read failed");
    await session.start(); await session.settled();
    expect(mock.calls.map((call) => call.method)).toContain("status_watch_start");
    expect(session.errors.getSnapshot()?.error.detail).toBe("read failed");
    // What the user asks for next and gets clears it.
    await session.call({ method: "config_validate" });
    expect(session.errors.getSnapshot()).toBeNull();
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("reports a rejected REW sweep cancellation", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    const { job } = await session.call({ method: "measure_position", params: { position: 1 } });
    mock.events.emit({ event: "log", job, code: "measurement_cancel_failed", params: { role: "L", detail: "timeout" } });
    mock.events.emit({ event: "finished", job, status: "cancelled", result: null, error: null });
    await session.settled();
    // The end of the cancelled job must not take the notice away, and it lives outside `errors`.
    expect(session.errors.getSnapshot()).toBeNull();
    expect(session.host.getSnapshot().rewStopFailure).toMatchObject({
      reason: "cancel",
      error: { code: "rew_failed", params: { reason: "cancel", role: "L" } },
    });
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("reports a failed REW stop even after the play listener has gone", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    await session.monitor(true);
    const job = session.jobs.getSnapshot().jobs.find((j) => j.kind === "level_monitor")!.job;
    await session.monitor(false);
    mock.events.emit({ event: "log", job, code: "level_play_end", params: { role: "L", outcome: "failed", reason: "stop", detail: "timeout" } });
    const first = session.host.getSnapshot().rewStopFailure;
    expect(session.errors.getSnapshot()).toBeNull();
    expect(first).toMatchObject({
      reason: "stop",
      error: { code: "rew_failed", params: { reason: "stop", role: "L" } },
    });
    // A second identical failure advances the sequence id so the UI can show it again.
    mock.events.emit({ event: "log", job, code: "level_play_end", params: { role: "L", outcome: "failed", reason: "stop", detail: "timeout" } });
    const second = session.host.getSnapshot().rewStopFailure;
    expect(second?.id).toBeGreaterThan(first!.id);
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("keeps a failed REW stop notice across project_open", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    await session.monitor(true);
    const job = session.jobs.getSnapshot().jobs.find((j) => j.kind === "level_monitor")!.job;
    mock.events.emit({ event: "log", job, code: "level_play_end", params: { role: "L", outcome: "failed", reason: "stop", detail: "timeout" } });
    const before = session.host.getSnapshot().rewStopFailure;
    expect(before).not.toBeNull();
    await session.call({ method: "project_open", params: { path: "/rooms/other.secs" } });
    await session.settled();
    expect(session.host.getSnapshot().rewStopFailure).toEqual(before);
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("keeps a failed REW stop notice across startTutorial", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    await session.monitor(true);
    const job = session.jobs.getSnapshot().jobs.find((j) => j.kind === "level_monitor")!.job;
    mock.events.emit({ event: "log", job, code: "level_play_end", params: { role: "L", outcome: "failed", reason: "stop", detail: "timeout" } });
    const before = session.host.getSnapshot().rewStopFailure;
    expect(before).not.toBeNull();
    await session.startTutorial();
    await session.settled();
    expect(session.host.getSnapshot().rewStopFailure).toEqual(before);
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("keeps a failed REW stop notice across a measurement method change", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    await session.monitor(true);
    const job = session.jobs.getSnapshot().jobs.find((j) => j.kind === "level_monitor")!.job;
    mock.events.emit({ event: "log", job, code: "level_play_end", params: { role: "L", outcome: "failed", reason: "stop", detail: "timeout" } });
    const before = session.host.getSnapshot().rewStopFailure;
    expect(before).not.toBeNull();
    await session.configure({ method: "native" });
    await session.settled();
    expect(session.host.getSnapshot().rewStopFailure).toEqual(before);
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("keeps the global notice while the level monitor starts and stops", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    mock.failNext("results", "project_io", "read failed");
    await session.stores.results.load();
    await session.monitor(true);
    await session.monitor(false);
    expect(mock.calls.map((call) => call.method)).toEqual(expect.arrayContaining(["level_monitor_start", "level_monitor_stop"]));
    expect(session.errors.getSnapshot()?.error.detail).toBe("read failed");
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("keeps the notice of a read that failed while a project opened or an external change was followed", async () => {
  vi.useFakeTimers();
  const mock = createMockService({ tickMs: 0 });
  let emit!: (method: string) => void;
  const session = createSession({ ...mock, externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } } });
  try {
    await session.start(); await session.settled();
    mock.failNext("results", "project_io", "opening");
    await session.call({ method: "project_open", params: { path: "/B.secs" } });
    expect(session.errors.getSnapshot()?.error.detail).toBe("opening");
    mock.failNext("results", "project_io", "configuring");
    await session.call({ method: "config_renumber" });
    expect(session.errors.getSnapshot()?.error.detail).toBe("configuring");
    mock.failNext("results", "project_io", "external");
    emit("target_apply_preset"); await vi.advanceTimersByTimeAsync(25); await session.settled();
    expect(session.errors.getSnapshot()?.error.detail).toBe("external");
    // The next external change reads every resource again, and the results answer.
    emit("project_save"); await vi.advanceTimersByTimeAsync(25); await session.settled();
    expect(session.errors.getSnapshot()).toBeNull();
  } finally { session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
});

it.each([
  ["project_open", false], ["project_new", false], ["project_open", true],
] as const)("a notice of the previous project does not outlive an external %s (the new project's read fails: %s)", async (method, readFails) => {
  vi.useFakeTimers();
  const mock = createMockService({ tickMs: 0 });
  let emit!: (method: string) => void;
  const session = createSession({ ...mock, externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } } });
  try {
    await session.start(); await session.settled();
    mock.failNext("project_save", "project_io", "A could not be saved");
    await expect(session.call({ method: "project_save", params: { path: "/A.secs" } })).rejects.toThrow();
    expect(session.errors.getSnapshot()?.error.detail).toBe("A could not be saved");
    await mock.request(method === "project_open" ? { method, params: { path: "/B.secs" } }
      : { method, params: { path: "/B.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } });
    if (readFails) mock.failNext("results", "project_io", "B's results failed");
    emit(method); await vi.advanceTimersByTimeAsync(25); await session.settled();
    expect(session.stores.project.getSnapshot()?.path).toBe("/B.secs");
    expect(session.errors.getSnapshot()?.error.detail ?? null).toBe(readFails ? "B's results failed" : null);
  } finally { session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
});

it("withdraws the notice of a failed read once the same read answers, and no other notice", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  const shown = () => session.errors.getSnapshot()?.error.detail ?? null;
  try {
    await session.start(); await session.settled();
    mock.failNext("results", "project_io", "results failed");
    await session.stores.results.load();
    expect(shown()).toBe("results failed");
    await session.stores.target.load();
    expect(shown()).toBe("results failed");
    await session.stores.results.load();
    expect(shown()).toBeNull();
    mock.failNext("result_curves", "project_io", "curves failed");
    await session.stores.resultCurves.load();
    mock.failNext("target_get", "project_io", "target failed");
    await session.stores.target.load();
    // The curves answer again, but the newer notice is not theirs to take back.
    await session.stores.resultCurves.load();
    expect(shown()).toBe("target failed");
    await session.stores.target.load();
    expect(shown()).toBeNull();
    mock.failNext("result_curves", "project_io", "curves failed");
    await session.stores.resultCurves.load();
    expect(shown()).toBe("curves failed");
    await session.stores.resultCurves.load();
    expect(shown()).toBeNull();
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it.each([false, true])("releases an edit barrier on replacement without waiting for the old edit (external=%s)", async (external) => {
  const mock = createMockService({ tickMs: 0 });
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => { release = resolve; });
  let emit!: (method: string) => void;
  const session = createSession({ ...mock,
    externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } },
    request: async (request) => {
      const reply = await mock.request(request);
      if (request.method === "dsp_set") await delayed;
      return reply;
    },
  });
  let edit: Promise<boolean> | undefined;
  try {
    await session.start(); await session.settled();
    edit = session.writers.dsp.edit({ fir_taps: 4096 });
    await vi.waitFor(() => expect(mock.calls.some((r) => r.method === "dsp_set")).toBe(true));
    const finished = vi.fn();
    void session.projectEditsSettled().then(finished);
    expect(finished).not.toHaveBeenCalled();
    if (external) {
      await mock.request({ method: "project_open", params: { path: "/B.secs" } });
      emit("project_open");
    } else await session.call({ method: "project_open", params: { path: "/B.secs" } });
    await vi.waitFor(() => expect(finished).toHaveBeenCalledWith(false));
  } finally { release(); await edit; session.dispose(); await session.settled(); mock.dispose(); }
});

it("rejects stale deletes, saves, edits and creation even before the open notification", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    const a = session.stores.project.getSnapshot()!;
    const b = await mock.request({ method: "project_open", params: { path: a.path } });
    expect(b.generation).not.toBe(a.generation);
    await mock.request({ method: "target_set_points", params: { points: [[20, 3], [20000, -3]] } });
    const before = await mock.request({ method: "project_info" });
    // A background refresh must not silently transfer A's write permission.
    await session.stores.project.load();
    for (const request of [
      { method: "position_clear", params: { position: 1 } },
      { method: "project_save", params: { path: null } },
      { method: "calibration_settings_edit", params: { edit: { kind: "boost_max", db: 4 } } },
      { method: "mic_calibration_clear" },
      { method: "level_monitor_start", params: { role: null } },
      { method: "project_new", params: { path: "/C.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } },
    ] satisfies Request[]) {
      await expect(session.call(request)).rejects.toMatchObject({ error: { code: "stale_inputs" } });
    }
    expect(await mock.request({ method: "project_info" })).toEqual(before);
    expect(before.dirty).toBe(true);
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("blocks direct and queued writes before the external replacement batch starts", async () => {
  vi.useFakeTimers();
  const mock = createMockService({ tickMs: 0 });
  let emit!: (method: string) => void;
  const session = createSession({ ...mock, externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } } });
  try {
    await session.start(); await session.settled();
    await mock.request({ method: "project_open", params: { path: "/B.secs" } });
    const queued = session.writers.dsp.edit({ fir_taps: 4096 });
    emit("project_open");
    const clear = { method: "position_clear", params: { position: 1 } } as const;
    await expect(session.call(clear)).rejects.toMatchObject({ error: { code: "project_not_open" } });
    await expect(session.call({ method: "project_save", params: { path: "/C.secs" } })).rejects.toThrow();
    await expect(session.call({ method: "level_monitor_start", params: { role: null } })).rejects.toMatchObject({ error: { code: "project_not_open" } });
    expect(await queued).toBe(false);
    expect(mock.calls.filter((r) => ["position_clear", "project_save", "dsp_set", "level_monitor_start"].includes(r.method))).toHaveLength(0);
    await vi.advanceTimersByTimeAsync(25); await session.settled();
    await session.call(clear);
    expect(mock.calls.filter((r) => r.method === "position_clear")).toEqual([clear]);
  } finally { session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
});

it("keeps guards dead until the latest external replacement refresh finishes", async () => {
  vi.useFakeTimers();
  const mock = createMockService({ tickMs: 0 });
  let emit!: (method: string) => void;
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => { release = resolve; });
  let delayRead = false;
  const session = createSession({ ...mock,
    externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } },
    request: async (request) => {
      const reply = await mock.request(request);
      if (delayRead && request.method === "project_info") await delayed;
      return reply;
    },
  });
  try {
    await session.start(); await session.settled();
    delayRead = true;
    await mock.request({ method: "project_open", params: { path: "/B.secs" } });
    emit("project_open");
    await vi.advanceTimersByTimeAsync(25);
    const duringRead = session.projectGuard();
    expect(duringRead.alive()).toBe(false);
    await mock.request({ method: "project_open", params: { path: "/C.secs" } });
    emit("project_open");
    release(); await session.settled();
    expect(session.projectGuard().alive()).toBe(false);
    await vi.advanceTimersByTimeAsync(25); await session.settled();
    expect(session.stores.project.getSnapshot()?.path).toBe("/C.secs");
    expect(duringRead.alive()).toBe(false);
    expect(session.projectGuard().alive()).toBe(true);
  } finally { release(); session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
});

describe("resource generations", () => {
  it("does not let an older read overwrite a mutation", async () => {
    let resolve!: (value: number) => void;
    const resource = createResource(() => new Promise<number>((done) => { resolve = done; }), vi.fn());
    const pending = resource.load(); resource.set(2); resolve(1); await pending;
    expect(resource.getSnapshot()).toBe(2);
  });
});

it("starts status watch, reloads job dependencies and clears selection after measurement", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    expect(mock.calls.some((r) => r.method === "status_watch_start")).toBe(true);
    // Measuring happens on 측정·가져오기, the screen that reads the curves (TD-237).
    session.stores.curves.show();
    await session.configure({ method: "mock" });
    session.host.set({ selected: 4 });
    await session.call({ method: "measure_position", params: { position: 4 } });
    const start = mock.calls.length;
    mock.drain(); await session.settled();
    expect(session.host.getSnapshot().selected).toBeNull();
    expect(session.stores.records.getSnapshot()?.records.some((r) => r.position === 4 && r.done)).toBe(true);
    expect(mock.calls.slice(start).map((r) => r.method)).toEqual(expect.arrayContaining(["project_info", "measurement_records", "measurement_curves"]));
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("records an export that finishes before its start reply arrives", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession({ ...mock, request: async (request) => {
    const result = await mock.request(request);
    if (request.method === "export") mock.drain();
    return result;
  } });
  try {
    await session.start(); await session.call({ method: "calibrate", params: { settings: null, subs_only: false } }); mock.drain(); await session.settled();
    await session.call({ method: "export", params: { kind: "camilla_dsp", folder: "" } }); await session.settled();
    expect(session.host.getSnapshot().runs.camilla_dsp?.status).toBe("done");
    expect(mock.calls.some((r) => r.method === "open_folder")).toBe(true);
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("shares a curve generation between selection and automatic refreshes", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start();
    const request = mock.request;
    const replies: (() => void)[] = [];
    let entered!: () => void;
    const reached = () => new Promise<void>((resolve) => { entered = resolve; });
    vi.spyOn(mock, "request").mockImplementation(async (params) => {
      const value = await request(params);
      if (params.method === "result_curves") await new Promise<void>((resolve) => { replies.push(resolve); entered(); });
      return value;
    });
    const first = reached();
    const old = session.stores.resultCurves.load(); await first;
    const second = reached();
    const selected = session.refreshCurves({ tab: "gd", channel: "R", group: null, xo_hz: null, corrected: null }); await second;
    replies[1]!(); await selected;
    replies[0]!(); await old;
    expect(session.stores.resultCurves.getSnapshot()).toMatchObject({ params: { tab: "gd", channel: "R" }, pending: null });
  } finally { session.dispose(); await session.settled(); mock.dispose(); vi.restoreAllMocks(); }
});

describe("level monitor silence", () => {
  it("reconciles jobs after a lost monitor finish and releases the next queued action after five seconds", async () => {
    vi.useFakeTimers();
    const mock = createMockService({ tickMs: 0 });
    const session = createSession({ ...mock, request: (async (request) => {
      const value = await mock.request(request);
      if (request.method === "level_monitor_stop" && value) return { ...(value as import("../ipc/bindings/JobSnapshot").JobSnapshot), status: "cancel_requested", cancellable: true };
      return value;
    }) as typeof mock.request, events: { subscribe: (listener) => mock.events.subscribe((event) => {
      if (event.event !== "finished") listener(event);
    }) } });
    try {
      await session.start(); await session.configure({ method: "mock" }); await session.monitor(true);
      const id = session.jobs.getSnapshot().jobs.find((job) => job.kind === "level_monitor")!.job;
      mock.calls.length = 0;
      const stopped = session.monitor(false);
      const next = session.call({ method: "project_open", params: { path: "C:/next.secs" } });
      await vi.advanceTimersByTimeAsync(0);
      await vi.advanceTimersByTimeAsync(4999);
      expect(mock.calls.some((call) => call.method === "project_open")).toBe(false);
      await vi.advanceTimersByTimeAsync(1); await session.settled();
      expect(mock.calls.some((call) => call.method === "jobs")).toBe(true);
      expect(mock.calls.some((call) => call.method === "project_open")).toBe(true);
      await Promise.all([stopped, next]);
      expect(session.jobs.getSnapshot().jobs.some((job) => job.job === id && ["running", "cancel_requested"].includes(job.status))).toBe(false);
    } finally { session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
  });
  it("leaves a native or mock monitor alone while it is quiet between plays", async () => {
    vi.useFakeTimers();
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled(); await session.configure({ method: "mock" }); await session.monitor(true);
      await vi.advanceTimersByTimeAsync(5000);
      expect(session.stores.monitor.getSnapshot().monitor).not.toBe("stalled");
      expect(mock.calls.filter((call) => call.method === "level_monitor_start")).toHaveLength(1);
      expect(mock.calls.filter((call) => call.method === "level_monitor_stop")).toHaveLength(0);
    } finally { session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
  });

  it("restarts after one second, accepts only its own readings and leaves no timer after stopping", async () => {
    vi.useFakeTimers();
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled(); await session.configure({ method: "rew" }); await session.monitor(true);
      const states: string[] = [];
      const off = session.stores.monitor.subscribe(() => states.push(session.stores.monitor.getSnapshot().monitor));
      const first = session.jobs.getSnapshot().jobs.find((job) => job.kind === "level_monitor")!.job;
      const reading = { event: "meter" as const, job: first, rms_dbfs: -40, peak_dbfs: -30, spl_db: null, clipping: false };
      mock.events.emit(reading);
      expect(session.stores.monitor.getSnapshot().monitor).toBe("receiving");
      await vi.advanceTimersByTimeAsync(999);
      expect(mock.calls.filter((call) => call.method === "level_monitor_start")).toHaveLength(1);
      await vi.advanceTimersByTimeAsync(1);
      expect(states).toContain("stalled");
      expect(session.stores.monitor.getSnapshot().monitor).toBe("stalled");
      expect(mock.calls.filter((call) => ["level_monitor_start", "level_monitor_stop"].includes(call.method)).map((call) => call.method)).toEqual(["level_monitor_start", "level_monitor_stop", "level_monitor_start"]);
      const second = session.jobs.getSnapshot().jobs.find((job) => job.kind === "level_monitor" && job.status === "running")!.job;
      mock.events.emit(reading);
      expect(session.stores.monitor.getSnapshot().monitor).toBe("stalled");
      mock.events.emit({ ...reading, job: second });
      expect(session.stores.monitor.getSnapshot().monitor).toBe("receiving");
      await session.monitor(false);
      expect(session.stores.monitor.getSnapshot().monitor).toBe("off");
      expect(vi.getTimerCount()).toBe(0);
      mock.events.emit({ ...reading, job: second });
      await vi.advanceTimersByTimeAsync(5000);
      expect(session.stores.monitor.getSnapshot().monitor).toBe("off");
      expect(mock.calls.filter((call) => call.method === "level_monitor_start")).toHaveLength(2);
      off();
    } finally { session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
  });

  /** A session on the REW method with the monitor started; `requests` lists what the level monitor was asked. */
  async function rewMonitor() {
    vi.useFakeTimers();
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    await session.start(); await session.settled(); await session.configure({ method: "rew" }); await session.monitor(true);
    const read = () => {
      const job = session.jobs.getSnapshot().jobs.find((known) => known.kind === "level_monitor" && known.status === "running")!.job;
      mock.events.emit({ event: "meter", job, rms_dbfs: -40, peak_dbfs: -30, spl_db: null, clipping: false });
    };
    return { session, mock, read,
      requests: () => mock.calls.map((call) => call.method).filter((method) => method === "level_monitor_start" || method === "level_monitor_stop"),
      end: async () => { session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); } };
  }

  it("lets REW set up and play a level burst without readings, and watches for them again when it ends (sa-x01)", async () => {
    const { session, read, requests, end } = await rewMonitor();
    try {
      read();
      await vi.advanceTimersByTimeAsync(500);
      session.stores.monitor.set({ playing: "L" });
      await vi.advanceTimersByTimeAsync(3000);
      expect(requests()).toEqual(["level_monitor_start"]);
      expect(session.stores.monitor.getSnapshot().monitor).toBe("receiving");
      // A reading during the burst starts no countdown either.
      read();
      await vi.advanceTimersByTimeAsync(2000);
      expect(requests()).toEqual(["level_monitor_start"]);
      session.stores.monitor.set({ playing: null });
      await vi.advanceTimersByTimeAsync(4999);
      expect(requests()).toEqual(["level_monitor_start"]);
      await vi.advanceTimersByTimeAsync(1);
      expect(requests()).toEqual(["level_monitor_start", "level_monitor_stop", "level_monitor_start"]);
    } finally { await end(); }
  });

  it("gives a started REW monitor five seconds for its first reading (sa-x01)", async () => {
    const { session, requests, end } = await rewMonitor();
    try {
      await vi.advanceTimersByTimeAsync(4999);
      expect(requests()).toEqual(["level_monitor_start"]);
      expect(session.stores.monitor.getSnapshot().monitor).toBe("starting");
      await vi.advanceTimersByTimeAsync(1);
      expect(requests()).toEqual(["level_monitor_start", "level_monitor_stop", "level_monitor_start"]);
      expect(session.stores.monitor.getSnapshot().monitor).toBe("stalled");
    } finally { await end(); }
  });

  it("does not restart a REW monitor that failed during a burst (sa-x01)", async () => {
    const { session, mock, read, requests, end } = await rewMonitor();
    try {
      read();
      session.stores.monitor.set({ playing: "L" });
      mock.failJobs("level_monitor", "rew_failed", "REW went away");
      mock.tick();
      await vi.advanceTimersByTimeAsync(5000);
      expect(session.stores.monitor.getSnapshot()).toMatchObject({ monitor: "offline", playing: null });
      expect(requests()).toEqual(["level_monitor_start"]);
      expect(vi.getTimerCount()).toBe(0);
    } finally { await end(); }
  });

  it("does not start again if switched off while the restart is stopping", async () => {
    vi.useFakeTimers();
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled(); await session.configure({ method: "rew" }); await session.monitor(true);
      const original = mock.request;
      let release!: () => void;
      vi.spyOn(mock, "request").mockImplementation(async (request) => {
        const value = await original(request);
        if (request.method === "level_monitor_stop") await new Promise<void>((resolve) => { release = resolve; });
        return value;
      });
      await vi.advanceTimersByTimeAsync(5000);
      const stopped = session.monitor(false);
      release(); await stopped;
      expect(session.stores.monitor.getSnapshot().monitor).toBe("off");
      expect(vi.getTimerCount()).toBe(0);
      expect(mock.calls.filter((call) => call.method === "level_monitor_start")).toHaveLength(1);
    } finally { session.dispose(); await session.settled(); mock.dispose(); vi.restoreAllMocks(); vi.useRealTimers(); }
  });

  it("keeps a failed monitor's error and drops what it was playing until the monitor starts again or is switched off", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled(); await session.configure({ method: "native" }); await session.monitor(true);
      mock.tick(); await session.settled();
      expect(session.stores.monitor.getSnapshot().meter).not.toBeNull();
      session.stores.monitor.set({ playing: "L", playingAll: true });
      mock.failJobs("level_monitor", "device_unavailable", "CPAL: device disconnected", { device: "backend" });
      mock.tick(); await session.settled();
      expect(session.stores.monitor.getSnapshot()).toMatchObject({
        monitor: "offline", meter: null, playing: null, playingAll: false,
        monitorError: { code: "device_unavailable", params: { device: "backend" }, detail: "CPAL: device disconnected" },
      });
      expect(session.errors.getSnapshot()).toBeNull();
      await session.monitor(false);
      expect(session.stores.monitor.getSnapshot()).toMatchObject({ monitor: "off", monitorError: null });
      await session.monitor(true);
      mock.tick(); await session.settled();
      expect(session.stores.monitor.getSnapshot().monitorError).toMatchObject({ code: "device_unavailable" });
      // Wanted all along, so only a start (a play's) runs it again; the start drops the error.
      await session.monitor(true);
      expect(session.stores.monitor.getSnapshot()).toMatchObject({ monitor: "starting", monitorError: null });
      expect(mock.calls.filter((call) => call.method === "level_monitor_start")).toHaveLength(3);
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("runs without a first reading on the mock method, which reads only during a play", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled(); await session.configure({ method: "mock" });
      await session.monitor(true);
      expect(session.stores.monitor.getSnapshot()).toMatchObject({ monitor: "receiving", meter: null });
      await session.monitor(false);
      await session.configure({ method: "native" });
      await session.monitor(true);
      expect(session.stores.monitor.getSnapshot().monitor).toBe("starting");
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("cancels pending restarts when a project is replaced", async () => {
    vi.useFakeTimers();
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled(); await session.configure({ method: "rew" }); await session.monitor(true);
      await session.call({ method: "project_new", params: { path: "C:/rooms/new.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } });
      expect(vi.getTimerCount()).toBe(0);
      await vi.advanceTimersByTimeAsync(5000);
      expect(session.stores.monitor.getSnapshot()).toMatchObject({ monitor: "off", meter: null });
      expect(mock.calls.filter((call) => call.method === "level_monitor_start")).toHaveLength(1);
    } finally { session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
  });
});

describe("measurement settings", () => {
  it.each(["measure_config_get", "measure_configure"] as const)("ignores an old %s reply after opening another project but returns it to the caller", async (method) => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start();
      await session.configure({ method: "mock" });
      await session.call({ method: "project_save", params: { path: "C:/rooms/next.secs" } });
      await session.configure({ method: "rew" });
      const request = mock.request;
      let release!: () => void;
      let entered!: () => void;
      const reached = new Promise<void>((resolve) => { entered = resolve; });
      let delay = true;
      vi.spyOn(mock, "request").mockImplementation(async (params) => {
        const value = await request(params);
        if (params.method === method && delay) {
          delay = false;
          await new Promise<void>((resolve) => { release = resolve; entered(); });
        }
        return value;
      });
      // configure() is the measurement writer and resolves true or false; the reply comes from call().
      const previous = method === "measure_configure" ? session.call({ method, params: {
        method: "rew", input_device: null, output_device: null, input_channel: null, output_channels: [], sweep_length: null, repetitions: null,
        sweep_level_dbfs: null, timing: null, loopback_input_channel: null, timing_ref_output: null, share_mode: null,
      } })
        : session.call({ method });
      await reached;
      await session.call({ method: "project_open", params: { path: "C:/rooms/next.secs" } });
      expect(session.stores.measurementSettings.getSnapshot()?.method).toBe("mock");
      release();
      expect((await previous).method).toBe("rew");
      expect(session.stores.measurementSettings.getSnapshot()?.method).toBe("mock");
      expect(session.host.getSnapshot().path).toBe("mock");
    } finally { session.dispose(); await session.settled(); mock.dispose(); vi.restoreAllMocks(); }
  });
  it("throws an old request failure without reporting it in the new project", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start();
      const request = mock.request;
      const failure = new IpcFailure({ code: "device_unavailable", params: {}, retryable: true, detail: "old device" });
      let reject!: (error: unknown) => void;
      let delay = true;
      vi.spyOn(mock, "request").mockImplementation(async (params) => {
        if (params.method === "measure_config_get" && delay) {
          delay = false;
          await new Promise<void>((_resolve, fail) => { reject = fail; });
        }
        return request(params);
      });
      const previous = session.call({ method: "measure_config_get" });
      const rejected = expect(previous).rejects.toBe(failure);
      await session.call({ method: "project_open", params: { path: "C:/rooms/next.secs" } });
      reject(failure); await rejected;
      expect(session.errors.getSnapshot()).toBeNull();
    } finally { session.dispose(); await session.settled(); mock.dispose(); vi.restoreAllMocks(); }
  });

  it("reads a reopened project's stored method instead of asking again", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock); await session.start();
    try {
      await session.configure({ method: "mock" });
      await session.call({ method: "project_save", params: { path: "C:/rooms/kept.secs" } });
      await session.call({ method: "project_new", params: { path: "C:/rooms/new.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } });
      expect(session.host.getSnapshot().path).toBeNull();
      mock.calls.length = 0;
      await session.call({ method: "project_open", params: { path: "C:/rooms/kept.secs" } });
      expect(mock.calls).toContainEqual({ method: "measure_config_get" });
      expect(mock.calls.some((call) => call.method === "measure_configure")).toBe(false);
      expect(session.host.getSnapshot().path).toBe("mock");
    } finally { session.dispose(); mock.dispose(); }
  });

  it("reads the stored method when the window starts over a project the service already holds", async () => {
    const mock = createMockService({ tickMs: 0 });
    await mock.request({ method: "measure_configure", params: {
      method: "rew", input_device: null, output_device: null, input_channel: null, output_channels: [], sweep_length: null, repetitions: null,
      sweep_level_dbfs: null, timing: null, loopback_input_channel: null, timing_ref_output: null, share_mode: null,
    } });
    const session = createSession(mock);
    try {
      await session.start();
      expect(session.stores.measurementSettings.getSnapshot()?.method).toBe("rew");
      expect(session.host.getSnapshot().path).toBe("rew");
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });
});

describe("XO recommendation completion", () => {
  it.each(["failed", "cancelled"] as const)("does not apply recommendations or recalibrate after a %s recommendation", async (status) => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start();
      const before = await mock.request({ method: "calibration_settings_get" });
      if (status === "failed") mock.failJobs("recommend_xo", "engine_input");
      const started = await session.call({ method: "recommend_xo" });
      if (status === "cancelled") await session.call({ method: "job_cancel", params: { job: started.job } });
      mock.drain(); await session.settled();
      expect(session.stores.settings.getSnapshot()).toEqual(before);
      expect(mock.calls.some((call) => call.method === "calibrate")).toBe(false);
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("does not recalibrate a replacement project while the recommended settings reload is delayed", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start();
      const request = mock.request;
      let release!: () => void;
      let entered!: () => void;
      const reached = new Promise<void>((resolve) => { entered = resolve; });
      let delay = true;
      vi.spyOn(mock, "request").mockImplementation(async (params) => {
        const value = await request(params);
        if (params.method === "calibration_settings_get" && delay) {
          delay = false;
          await new Promise<void>((resolve) => { release = resolve; entered(); });
        }
        return value;
      });
      await session.call({ method: "recommend_xo" });
      mock.drain(); await reached;
      await session.call({ method: "project_open", params: { path: "C:/rooms/next.secs" } });
      const settings = session.stores.settings.getSnapshot();
      release(); await session.settled();
      expect(session.stores.settings.getSnapshot()).toBe(settings);
      expect(mock.calls.some((call) => call.method === "calibrate")).toBe(false);
    } finally { session.dispose(); await session.settled(); mock.dispose(); vi.restoreAllMocks(); }
  });
  it("reloads recommended settings after completion and starts a full calibration", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start();
      const before = await mock.request({ method: "calibration_settings_get" });
      mock.calls.length = 0;
      await session.call({ method: "recommend_xo" });
      expect(await mock.request({ method: "calibration_settings_get" })).toEqual(before);
      expect(mock.calls.some((call) => call.method === "calibrate")).toBe(false);
      mock.drain(); await session.settled();
      expect(session.stores.settings.getSnapshot()?.xo_rec).toMatchObject(RECORDED_XO[0]!.data.settings.xo_rec);
      expect(session.stores.settings.getSnapshot()?.xo).toMatchObject(RECORDED_XO[0]!.data.settings.xo_rec);
      expect(mock.calls).toContainEqual({ method: "calibrate", params: { settings: null, subs_only: false, mimo: false } });
      expect(session.jobs.getSnapshot().jobs.some((job) => job.kind === "calibrate" && job.status === "running")).toBe(true);
      mock.drain(); await session.settled();
      expect(session.stores.results.getSnapshot()?.calibration?.stale).toBe(false);
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });
});

describe("host state after jobs and switches", () => {
  it("treats a cancelled calibration as no failure", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled();
      const started = await session.call({ method: "calibrate", params: { settings: null, subs_only: false } });
      await session.call({ method: "job_cancel", params: { job: started.job } });
      mock.drain(); await session.settled();
      expect(session.jobs.getSnapshot().jobs.find((job) => job.job === started.job)?.status).toBe("cancelled");
      expect(session.host.getSnapshot().failure).toBeNull();
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("keeps low-SNR warnings per run of a position and drops them with the position", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled();
      await session.configure({ method: "mock" });
      await session.call({ method: "measure_position", params: { position: 4 } }); mock.drain(); await session.settled();
      expect(session.host.getSnapshot().warnings).toEqual([{ position: 4, notices: [expect.objectContaining({ code: "measurement_low_snr" })] }]);
      const retry = await session.call({ method: "measure_position", params: { position: 4 } });
      expect(session.host.getSnapshot().warnings[0]?.notices).toHaveLength(1);
      await session.jobs.cancel(retry.job);
      mock.drain(); await session.settled();
      expect(session.host.getSnapshot().warnings[0]?.notices).toHaveLength(1);
      await session.call({ method: "measure_position", params: { position: 4 } });
      mock.drain(); await session.settled();
      expect(session.host.getSnapshot().warnings[0]?.notices).toHaveLength(1);
      await session.call({ method: "position_clear", params: { position: 4 } });
      expect(session.host.getSnapshot().warnings).toEqual([]);
      // Clearing measurements via preset, sub count, layout change or undo drops stale position warnings.
      await session.call({ method: "measure_position", params: { position: 4 } }); mock.drain(); await session.settled();
      expect(session.host.getSnapshot().warnings).toHaveLength(1);
      await session.call({ method: "layout_set", params: { count: 1, start_delay: null, timing: null, confirm: true } });
      expect(session.host.getSnapshot().warnings).toEqual([]);
      await session.call({ method: "layout_set", params: { count: 9, start_delay: null, timing: null, confirm: true } });
      await session.call({ method: "measure_position", params: { position: 4 } }); mock.drain(); await session.settled();
      expect(session.host.getSnapshot().warnings).toHaveLength(1);
      const changed = await session.call({ method: "config_set_sub_count", params: { count: 1, confirm: true } });
      expect(session.host.getSnapshot().warnings).toEqual([]);
      if (changed.undo_token) {
        await session.call({ method: "undo", params: { token: changed.undo_token } });
      }
      await session.call({ method: "measure_position", params: { position: 4 } }); mock.drain(); await session.settled();
      expect(session.host.getSnapshot().warnings).toHaveLength(1);
      await session.call({ method: "config_apply_preset", params: { preset: "2.0", confirm: true } });
      expect(session.host.getSnapshot().warnings).toEqual([]);
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it.each([true, false])("keeps only saved REW roles after cancelling R (L low SNR=%s)", async (low) => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled();
      await session.configure({ method: "mock" });
      const other = { position: 2, notices: [{ code: "measurement_clipped", params: { role: "R" } }] };
      session.host.set({ warnings: [other, { ...other, position: 4 }] });
      const { job } = await session.call({ method: "measure_position", params: { position: 4 } });
      const saved = { position: "4", role: "L", measurement_id: "fresh" };
      const warning = { code: "measurement_low_snr", params: saved };
      mock.events.emit({ event: "log", job, code: "measurement_recorded", params: saved });
      if (low) mock.events.emit({ event: "log", job, ...warning });
      for (const mismatch of [{ measurement_id: "old" }, { position: "2" }, { role: "R" }]) {
        mock.events.emit({ event: "log", job, ...warning, params: { ...saved, ...mismatch } });
      }
      await session.jobs.cancel(job);
      mock.drain(); await session.settled();
      expect(session.host.getSnapshot().warnings).toEqual(low ? [other, { position: 4, notices: [warning] }] : [other]);
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("retains the previous warning when a retry fails after logging a different notice", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled();
      await session.configure({ method: "mock" });
      const previous = [{ position: 4, notices: [{ code: "measurement_clipped", params: { role: "L" } }] }];
      session.host.set({ warnings: previous });
      mock.failJobs("measure", "measurement_input");
      await session.call({ method: "measure_position", params: { position: 4 } });
      mock.drain(); await session.settled();
      expect(session.jobs.getSnapshot().history.some((item) => item.type === "log" && item.code === "measurement_low_snr")).toBe(true);
      expect(session.host.getSnapshot().warnings).toEqual(previous);
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("preserves unrelated warnings on undo, unchanged sub count and targeted imports", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled();
      await session.configure({ method: "mock" });
      for (const position of [1, 3, 4]) {
        await session.call({ method: "measure_position", params: { position } });
        mock.drain(); await session.settled();
      }
      const warned = () => session.host.getSnapshot().warnings.map((w) => w.position);
      const cleared = await session.call({ method: "position_clear", params: { position: 3 } });
      expect(warned()).toEqual([1, 4]);
      await session.call({ method: "undo", params: { token: cleared.token } });
      expect(warned()).toEqual([1, 4]);
      await session.call({ method: "config_set_sub_count", params: { count: session.stores.config.getSnapshot()!.summary.sub_count, confirm: true } });
      expect(warned()).toEqual([1, 4]);
      const request: Request = { method: "mdat_import", params: { path: "/data.mdat", position: 1, assignments: [
        { measurement: "L", role: "L", index: 0, position: 4 },
      ] } };
      const cancelled = await session.call(request);
      await session.jobs.cancel(cancelled.job);
      mock.drain(); await session.settled();
      expect(warned()).toEqual([1, 4]);
      await session.call(request);
      mock.drain(); await session.settled();
      expect(warned()).toEqual([1]);
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it.each([false, true])("attributes measurement warnings arriving before the start reply once (finished=%s)", async (finished) => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession({ ...mock, request: async (sent) => {
      const data = await mock.request(sent);
      if (sent.method === "measure_position") {
        if (finished) mock.drain();
        else for (let tick = 0; tick < 4; tick++) mock.tick();
      }
      return data;
    } });
    try {
      await session.start(); await session.settled();
      await session.configure({ method: "mock" });
      await session.call({ method: "measure_position", params: { position: 5 } });
      const expected = [{ position: 5, notices: [expect.objectContaining({ code: "measurement_low_snr" })] }];
      expect(session.host.getSnapshot().warnings).toEqual(expected);
      mock.drain(); await session.settled();
      expect(session.host.getSnapshot().warnings).toEqual(expected);
      expect(session.jobs.getSnapshot().history.filter((entry) => entry.type === "log" && entry.code === "measurement_low_snr")).toHaveLength(1);
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("takes REW's facts from a driver switch", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled();
      await session.configure({ method: "mock" });
      mock.calls.length = 0;
      await session.call({ method: "rew_driver_set", params: { driver: "ASIO" } });
      expect(session.stores.rew.getSnapshot()?.driver).toBe("ASIO");
      expect(mock.calls.map((call) => call.method)).toEqual(["rew_driver_set", "measure_methods"]);
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("asks mode_spec with the MIMO FIR choice (upstream 1.3.3)", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled();
      await session.call({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_fir", on: true } } });
      expect(mock.calls).toContainEqual({ method: "mode_spec", params: expect.objectContaining({ mimo_fir: true }) });
      expect(session.stores.modeSpec.getSnapshot()?.mimo_filter).toBe("fir");
      await session.call({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_fir", on: false } } });
      expect(session.stores.modeSpec.getSnapshot()?.mimo_filter).toBe("iir");
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });
});

it.each(["refused", "unanswered"] as const)("a %s target edit of the previous project leaves no state on the next one's graph (uirest-01)", async (edit) => {
  const mock = createMockService({ tickMs: 0 });
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  const session = createSession({ ...mock, request: async (request) => {
    const answer = await mock.request(request);
    if (edit === "unanswered" && request.method === "target_set_points") await held;
    return answer;
  } });
  try {
    await session.start(); await session.settled();
    if (edit === "refused") mock.failNext("target_set_points", "invalid_request");
    const work = session.call({ method: "target_set_points", params: { points: [[20, 3], [20000, -3]] } }).catch(() => null);
    if (edit === "refused") await work;
    expect(session.host.getSnapshot().targetEdit).toBe(edit === "refused" ? "failed" : "saving");
    await session.call({ method: "project_open", params: { path: "/B.secs" } });
    release(); await work; await session.settled();
    expect(session.host.getSnapshot().targetEdit).toBe("idle");
  } finally { release(); session.dispose(); await session.settled(); mock.dispose(); }
});

it("counts each project opened or created, so a screen can forget what it hid for the last one", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start();
    expect(session.host.getSnapshot().opened).toBe(0);
    expect(session.host.getSnapshot().mdatScope).toBe("all");
    session.host.set({ mdatScope: "results" });
    await session.call({ method: "project_open", params: { path: "C:/rooms/a.secs" } });
    expect(session.host.getSnapshot().opened).toBe(1);
    expect(session.host.getSnapshot().mdatScope).toBe("all");
    session.host.set({ mdatScope: "measurements" });
    await session.call({ method: "project_save", params: { path: "C:/rooms/b.secs" } });
    expect(session.host.getSnapshot().opened).toBe(1);
    expect(session.host.getSnapshot().mdatScope).toBe("measurements");
    await session.call({ method: "project_new", params: { path: "C:/rooms/new.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } });
    expect(session.host.getSnapshot().opened).toBe(2);
    expect(session.host.getSnapshot().mdatScope).toBe("all");
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

describe("a window loaded again over the monitors of the page before it", () => {
  it("ends them and starts its own", async () => {
    const mock = createMockService({ tickMs: 0, results: resultsSummary });
    const watch = await mock.request({ method: "status_watch_start" });
    await mock.request({ method: "level_monitor_start", params: { role: null } });
    const calculation = await mock.request({ method: "calibrate", params: { settings: null, subs_only: false } });
    const session = createSession(mock);
    try {
      await session.start(); await session.settled();
      expect(session.errors.getSnapshot()).toBeNull();
      const running = (await mock.request({ method: "jobs" })).filter((job) => job.status === "running");
      expect(running.map((job) => job.kind).sort()).toEqual(["calibrate", "status_watch"]);
      expect(running.find((job) => job.kind === "status_watch")?.job).not.toBe(watch.job);
      expect(running.find((job) => job.kind === "calibrate")?.job).toBe(calculation.job);
      await session.configure({ method: "mock" });
      await expect(session.call({ method: "measure_position", params: { position: 1 } })).resolves.toMatchObject({ kind: "measure" });
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("waits until both have ended, as the service only asks them to stop", async () => {
    vi.useFakeTimers();
    const mock = createMockService({ tickMs: 0 });
    // The service's jobs: a stop answers `cancel_requested`, and the end goes to the old page's channel.
    const left = { status_watch: { job: 9001, polls: -1 }, level_monitor: { job: 9002, polls: -1 } };
    const snapshot = (kind: keyof typeof left): JobSnapshot => ({ job: left[kind].job, kind, progress: null, error: null,
      status: left[kind].polls < 0 ? "running" : left[kind].polls > 0 ? "cancel_requested" : "cancelled", cancellable: left[kind].polls < 0 });
    const order: string[] = [];
    const session = createSession({ ...mock, request: (async (request: Request) => {
      order.push(request.method);
      const [, kind, action] = /^(status_watch|level_monitor)_(start|stop)$/.exec(request.method) as [string, keyof typeof left, string] | null ?? [];
      if (kind && action === "stop" && left[kind].polls !== 0) { left[kind].polls = 3; return snapshot(kind); }
      if (kind && action === "start" && left[kind].polls !== 0) throw new IpcFailure({ code: "job_busy", params: {}, retryable: true, detail: kind });
      const answer = await mock.request(request);
      if (request.method !== "jobs") return answer;
      const jobs = [snapshot("status_watch"), snapshot("level_monitor"), ...answer as JobSnapshot[]];
      for (const held of Object.values(left)) if (held.polls > 0) held.polls--;
      return jobs;
    }) as typeof mock.request });
    try {
      const started = session.start().then(() => session.settled());
      await vi.advanceTimersByTimeAsync(2000); await started;
      expect(session.errors.getSnapshot()).toBeNull();
      expect(order.filter((method) => method === "status_watch_start")).toHaveLength(1);
      await session.configure({ method: "native" });
      await session.monitor(true);
      expect(session.errors.getSnapshot()).toBeNull();
      expect(order.filter((method) => method === "level_monitor_start")).toHaveLength(1);
    } finally { session.dispose(); await vi.advanceTimersByTimeAsync(0); await session.settled(); mock.dispose(); vi.useRealTimers(); }
  });
});

describe("the previous project's jobs", () => {
  const measure = { method: "measure_position", params: { position: 1 } } as const;
  const calculate = { method: "calibrate", params: { settings: null, subs_only: false } } as const;
  const write = { method: "export", params: { kind: "camilla_dsp", folder: "C:/out" } } as const;
  it.each([
    { name: "external project replacement cancels the measurement and the calculation", opens: true, external: true },
    { name: "cancels the measurement and the calculation", opens: true },
    { name: "leaves them running when the project does not open", opens: false },
  ])("$name, and never an export", async ({ opens, external }) => {
    const mock = createMockService({ tickMs: 0, results: resultsSummary });
    let emit!: (method: string) => void;
    const session = createSession({ ...mock, externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } } });
    try {
      await session.start(); await session.settled(); await session.configure({ method: "mock" });
      const measuring = await session.call(measure);
      const calculating = await session.call(calculate);
      const writing = await session.call(write);
      if (!opens) mock.failNext("project_open", "project_io", "missing file");
      mock.calls.length = 0;
      const open = { method: "project_open", params: { path: "C:/rooms/next.secs" } } as const;
      if (external) {
        await mock.request(open);
        emit("project_open");
        await vi.waitFor(() => expect(session.stores.project.getSnapshot()?.path).toBe(open.params.path));
      } else await session.call(open).catch(() => {});
      await session.settled();
      expect(mock.calls.filter((call) => call.method === "job_cancel").map((call) => call.params.job)).toEqual(opens ? [measuring.job, calculating.job] : []);
      if (!opens) return;
      mock.tick(); await session.settled();
      const status = (id: number) => session.jobs.getSnapshot().jobs.find((job) => job.job === id)?.status;
      expect([status(measuring.job), status(calculating.job), status(writing.job)]).toEqual(["cancelled", "cancelled", "running"]);
      // The new project's own work starts at once and is not cancelled with the old.
      await session.configure({ method: "mock" });
      const next = await session.call(measure);
      await session.settled();
      expect(status(next.job)).toBe("running");
    } finally { session.dispose(); await session.settled(); mock.dispose(); }
  });
});

it("blocks replacement during the external read and permits a fresh open and save afterwards", async () => {
  vi.useFakeTimers();
  const mock = createMockService({ tickMs: 0 });
  let emit!: (method: string) => void;
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  let hold = false;
  const session = createSession({ ...mock,
    request: async (request) => {
      const value = await mock.request(request);
      if (hold && request.method === "project_info") { hold = false; await held; }
      return value;
    },
    externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } },
  });
  try {
    await session.start(); await session.settled();
    await mock.request({ method: "project_open", params: { path: "/B.secs" } });
    hold = true;
    emit("project_open"); await vi.advanceTimersByTimeAsync(25);
    const open = { method: "project_open", params: { path: "/C.secs" } } as const;
    await expect(session.call(open)).rejects.toMatchObject({ error: { code: "stale_inputs" } });
    release(); await session.settled();
    await session.call(open);
    await session.call({ method: "project_save", params: { path: null } });
    expect(session.stores.project.getSnapshot()?.path).toBe("/C.secs");
    expect(session.projectGuard().alive()).toBe(true);
  } finally { release(); session.dispose(); await session.settled(); mock.dispose(); vi.useRealTimers(); }
});

it.each(["before_service", "after_service"] as const)("completes overlapping project_open(B/C) with concurrent monitor(true) without AB-BA deadlock (%s)", async (pausePoint) => {
  const mock = createMockService({ tickMs: 0 });
  let enteredB!: () => void;
  let releaseB!: () => void;
  const reachedB = new Promise<void>((resolve) => { enteredB = resolve; });
  const heldB = new Promise<void>((resolve) => { releaseB = resolve; });
  const session = createSession({
    ...mock,
    request: async (request) => {
      const sent: Request = request;
      if (pausePoint === "before_service" && sent.method === "project_open" && sent.params.path === "/B.secs") {
        enteredB();
        await heldB;
      }
      const reply = await mock.request(request);
      if (pausePoint === "after_service" && sent.method === "project_open" && sent.params.path === "/B.secs") {
        enteredB();
        await heldB;
      }
      return reply;
    },
  });
  try {
    await session.start(); await session.settled();
    const openB = session.call({ method: "project_open", params: { path: "/B.secs" } });
    await reachedB;
    const openC = session.call({ method: "project_open", params: { path: "/C.secs" } });
    const startMonitor = session.monitor(true);
    await Promise.resolve();
    await Promise.resolve();
    releaseB();
    const [bOutcome] = await Promise.allSettled([openB, startMonitor]);
    expect(bOutcome.status).toBe("fulfilled");
    await openC;
    await session.settled();
    expect(session.stores.project.getSnapshot()?.path).toBe("/C.secs");
    expect(session.stores.monitor.getSnapshot().monitor).toBe("off");
    const runningMonitors = (await mock.request({ method: "jobs" }))
      .filter((job) => job.kind === "level_monitor" && job.status === "running");
    expect(runningMonitors).toEqual([]);
  } finally { releaseB(); session.dispose(); await session.settled(); mock.dispose(); }
});
