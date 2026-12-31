import { expect, it } from "vitest";
import { createMockService } from "../ipc/mock";
import { activeExport, startExport } from "./exportRun";
import type { FinishedJob } from "./jobLedger";
import { createSession } from "./session";

it.each([false, true])("stores the files before refreshing the default folder and opens them only for the same project (replace=%s)", async (replace) => {
  const mock = createMockService({ tickMs: 0 });
  let release!: () => void;
  const blocked = new Promise<void>((resolve) => { release = resolve; });
  let delayFolder = false;
  const session = createSession({ ...mock, request: async (request) => {
    const delay = delayFolder && request.method === "export_folder_get";
    const response = await mock.request(request);
    if (delay) await blocked;
    return response;
  } });
  try {
    await session.start(); await session.settled();
    session.host.set({ designName: "Cinema", mdatScope: "measurements", extraRates: [96000], exportTab: "rew" });
    mock.calls.length = 0;
    startExport(session, "before_after_mdat"); await session.settled();
    delayFolder = true;
    mock.drain();
    const run = session.host.getSnapshot().runs.before_after_mdat;
    if (run?.status !== "done") throw new Error("export not recorded before the folder refresh");
    expect(mock.calls.map((call) => call.method)).toEqual(["export", "export_folder_get"]);
    delayFolder = false;
    if (replace) {
      await session.call({ method: "project_new", params: { path: "C:/rooms/new.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } });
      expect(session.host.getSnapshot()).toMatchObject({ designName: "", mdatScope: "all", extraRates: [96000], exportTab: "rew" });
    }
    release(); await session.settled();
    if (replace) expect(session.host.getSnapshot().runs).toEqual({});
    const opened = mock.calls.filter((call) => call.method === "open_folder");
    expect(opened).toEqual(replace ? [] : [{ method: "open_folder", params: { path: run.folder } }]);
  } finally { release(); session.dispose(); await session.settled(); mock.dispose(); }
});

it("counts an export as running from the press, before the service has answered its start", async () => {
  const mock = createMockService({ tickMs: 0 });
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  const session = createSession({ ...mock, request: async (request) => {
    if (request.method === "export") await held;
    return mock.request(request);
  } });
  const running = () => activeExport(session.jobs.getSnapshot());
  try {
    await session.start(); await session.settled();
    startExport(session, "before_after_mdat");
    expect(running()).toBe("before_after_mdat");
    release(); await session.settled();
    expect(running()).toBe("before_after_mdat");
    mock.drain(); await session.settled();
    expect(running()).toBeNull();
    // A refused start ends it too.
    mock.failNext("export", "export_failed", "no space");
    startExport(session, "before_after_mdat");
    expect(running()).toBe("before_after_mdat");
    await session.settled();
    expect(running()).toBeNull();
  } finally { release(); session.dispose(); await session.settled(); mock.dispose(); }
});

it("tracks the requested export while a side mdat job remains active", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  const running = () => activeExport(session.jobs.getSnapshot());
  try {
    await session.start(); await session.settled();
    const sideJob = 901;
    mock.events.emit({ event: "started", job: sideJob, kind: "export" });
    expect(running()).toBeNull();
    startExport(session, "before_after_mdat");
    expect(running()).toBe("before_after_mdat");
    await session.settled();
    expect(session.jobs.getSnapshot().starting).toEqual([]);
    expect(running()).toBe("before_after_mdat");
    mock.drain(); await session.settled();
    expect(session.jobs.getSnapshot().jobs.find((job) => job.job === sideJob)?.status).toBe("running");
    expect(running()).toBeNull();
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("handles an export that finishes before its start reply only once", async () => {
  const mock = createMockService({ tickMs: 0 });
  let finished: FinishedJob | undefined;
  const off = mock.events.subscribe((event) => {
    if (event.event === "finished" && event.result?.kind === "export") finished = event;
  });
  const session = createSession({ ...mock, request: async (request) => {
    const response = await mock.request(request);
    if (request.method === "export") mock.drain();
    return response;
  } });
  try {
    await session.start(); await session.settled();
    mock.calls.length = 0;
    startExport(session, "before_after_mdat"); await session.settled();
    expect(activeExport(session.jobs.getSnapshot())).toBeNull();
    if (finished?.result?.kind !== "export") throw new Error("missing export result");
    const { files, folder, output_rate, notes } = finished.result.data;
    expect(session.host.getSnapshot().runs.before_after_mdat).toEqual({ status: "done", files, folder, rate: output_rate, notes });
    mock.events.emit(finished); await session.settled();
    expect(mock.calls.map((call) => call.method)).toEqual(["export", "export_folder_get", "open_folder"]);
  } finally { off(); session.dispose(); await session.settled(); mock.dispose(); }
});

it("keeps the notice of a failed read when the finished export opens its folder", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    startExport(session, "before_after_mdat"); await session.settled();
    mock.failNext("export_folder_get", "project_io", "read failed");
    mock.drain(); await session.settled();
    expect(mock.calls.map((call) => call.method)).toContain("open_folder");
    expect(session.errors.getSnapshot()?.error.detail).toBe("read failed");
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("refreshes the default folder for another client's export without claiming its files or opening them", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    mock.calls.length = 0;
    await mock.request({ method: "export", params: { kind: "before_after_mdat", folder: "/elsewhere", mdat_scope: "measurements" } });
    expect(activeExport(session.jobs.getSnapshot())).toBeNull();
    mock.drain(); await session.settled();
    expect(session.host.getSnapshot().runs).toEqual({});
    expect(mock.calls.map((call) => call.method)).toEqual(["export", "export_folder_get"]);
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});

it("follows the ledger through cancellation without opening a folder or recording a failure", async () => {
  const mock = createMockService({ tickMs: 0 });
  const session = createSession(mock);
  try {
    await session.start(); await session.settled();
    mock.calls.length = 0;
    startExport(session, "before_after_mdat"); await session.settled();
    mock.tick();
    const job = session.jobs.getSnapshot().jobs.find((job) => job.kind === "export")!;
    expect(job.progress).not.toBeNull();
    await session.jobs.cancel(job.job);
    expect(activeExport(session.jobs.getSnapshot())).toBe("before_after_mdat");
    mock.drain(); await session.settled();
    expect(activeExport(session.jobs.getSnapshot())).toBeNull();
    expect(session.host.getSnapshot().runs).toEqual({});
    expect(mock.calls.map((call) => call.method)).toEqual(["export", "job_cancel", "export_folder_get"]);
  } finally { session.dispose(); await session.settled(); mock.dispose(); }
});
