// @vitest-environment happy-dom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { createMockService } from "../../ipc/mock";
import { IpcFailure } from "../../ipc/client";
import { SessionProvider } from "../../state/react";
import { createSession } from "../../state/session";
import { levelRoles } from "./state";
import { useConnectScreen, useLiveLevel, withLiveLevel } from "./useConnectScreen";

let mock: ReturnType<typeof createMockService>;
let session: ReturnType<typeof createSession>;
const ticks = (count: number) => { for (let i = 0; i < count; i++) mock.tick(); };
const wrapper = ({ children }: { children: ReactNode }) => <SessionProvider value={session}>{children}</SessionProvider>;
async function perform(work: () => unknown) {
  await act(async () => { await work(); await session.settled(); });
}
/** The hook with the level monitor's live fields, as the app draws the screen (`LiveConnectScreen`, TD-176). */
function useConnectView(active: boolean) {
  const screen = useConnectScreen(active);
  const live = useLiveLevel();
  return { ...screen, view: screen.view && withLiveLevel(screen.view, live) };
}
beforeEach(async () => {
  mock = createMockService({ tickMs: 0 }); session = createSession(mock); await session.start();
  mock.calls.length = 0;
});
afterEach(async () => {
  cleanup(); await session.settled();
  await session.monitor(false); session.dispose(); mock.dispose(); vi.restoreAllMocks(); vi.useRealTimers();
});

describe("useConnectScreen mic calibration", () => {
  it("loads the file only on an active native path and exposes the resource", async () => {
    await session.configure({ method: "native" });
    session.stores.micCalibration.set(null);
    mock.calls.length = 0;
    const { result, rerender } = renderHook(({ active }) => useConnectScreen(active), { wrapper, initialProps: { active: false } });
    expect(result.current.view?.micCalibration).toEqual({ status: null, busy: null, error: null });
    expect(mock.calls).toEqual([]);
    await perform(() => rerender({ active: true }));
    expect(mock.calls.filter((call) => call.method === "mic_calibration_get")).toHaveLength(1);
    expect(result.current.view?.micCalibration.status).toEqual(session.stores.micCalibration.getSnapshot());
    await perform(() => rerender({ active: false }));
    await perform(() => result.current.actions.choosePath("rew"));
    mock.calls.length = 0;
    await perform(() => rerender({ active: true }));
    expect(mock.calls.some((call) => call.method === "mic_calibration_get")).toBe(false);
    await perform(() => result.current.actions.choosePath("native"));
    expect(mock.calls.filter((call) => call.method === "mic_calibration_get")).toHaveLength(1);
  });

  it("picks, attaches and clears a file while cancellation leaves it unchanged", async () => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    const a = result.current.actions;
    const count = result.current.view!.micCalibration.status!.attachable;
    await perform(a.pickMicCalibration);
    expect(mock.calls).toContainEqual({ method: "dialog_open_file", params: { kind: "mic_calibration" } });
    expect(mock.calls).toContainEqual({ method: "mic_calibration_set", params: { path: "C:/Users/demo/Documents/UMIK-1/7000001_90deg.txt" } });
    const selected = result.current.view!.micCalibration.status;
    expect(selected?.file).toMatchObject({ name: "7000001_90deg.txt", points: 615 });
    mock.queueDialog("dialog_open_file", null); mock.calls.length = 0;
    await perform(a.pickMicCalibration);
    expect(result.current.view?.micCalibration.status).toEqual(selected);
    expect(mock.calls).toEqual([{ method: "dialog_open_file", params: { kind: "mic_calibration" } }]);
    await perform(a.attachMicCalibration);
    expect(result.current.view?.micCalibration.status).toMatchObject({ attached: count, attachable: 0 });
    await perform(a.clearMicCalibration);
    expect(result.current.view?.micCalibration).toEqual({ status: { file: null, attached: count, attachable: 0 }, busy: null, error: null });
    expect(session.stores.project.getSnapshot()?.dirty).toBe(true);
  });

  it.each([
    ["dialog_open_file", "pickMicCalibration"], ["mic_calibration_set", "pickMicCalibration"],
    ["mic_calibration_clear", "clearMicCalibration"], ["mic_calibration_attach", "attachMicCalibration"],
  ] as const)("keeps %s failures in the field, then clears them on the next attempt", async (method, action) => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    await perform(result.current.actions.pickMicCalibration);
    const globalErrors: unknown[] = [];
    const off = session.errors.subscribe(() => { if (session.errors.getSnapshot()) globalErrors.push(session.errors.getSnapshot()); });
    try {
      mock.failNext(method, "measurement_input", "invalid mic curve", { reason: "mic_calibration", issue: "row", file: "bad.txt", line: "3" });
      await perform(result.current.actions[action]);
      expect(result.current.view?.micCalibration).toMatchObject({ busy: null, error: { code: "measurement_input", params: { issue: "row", line: "3" } } });
      expect(globalErrors).toEqual([]);
      await perform(result.current.actions[action]);
      expect(result.current.view?.micCalibration).toMatchObject({ busy: null, error: null });
    } finally { off(); }
  });

  it.each([
    ["mic_calibration_set", "pickMicCalibration", "pick"],
    ["mic_calibration_clear", "clearMicCalibration", "clear"],
    ["mic_calibration_attach", "attachMicCalibration", "attach"],
  ] as const)("holds %s busy until the reply and ignores duplicate actions", async (method, action, busy) => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    await perform(result.current.actions.pickMicCalibration);
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => { release = resolve; });
    const original = mock.request;
    vi.spyOn(mock, "request").mockImplementation(async (request) => {
      if (request.method === method) await blocked;
      return original(request);
    });
    mock.calls.length = 0;
    try {
      act(result.current.actions[action]);
      expect(result.current.view?.micCalibration.busy).toBe(busy);
      act(result.current.actions[action]);
      await act(async () => { release(); await session.settled(); });
      expect(mock.calls.filter((call) => call.method === method)).toHaveLength(1);
      expect(result.current.view?.micCalibration.busy).toBeNull();
    } finally { release(); }
  });

  it.each([false, true])("discards an old project's file dialog reply (failure: %s)", async (failed) => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    const original = mock.request;
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => { release = resolve; });
    vi.spyOn(mock, "request").mockImplementation(async (request) => {
      if (request.method === "dialog_open_file") {
        await blocked;
        if (failed) throw new IpcFailure({ code: "measurement_input", params: {}, retryable: false, detail: "old dialog" });
      }
      return original(request);
    });
    try {
      act(result.current.actions.pickMicCalibration);
      expect(result.current.view?.micCalibration.busy).toBe("pick");
      await act(async () => { await session.call({ method: "project_new", params: { path: "/new.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } }); });
      expect(result.current.view?.micCalibration).toEqual({ status: { file: null, attached: 0, attachable: 0 }, busy: null, error: null });
      await act(async () => { release(); await session.settled(); });
      expect(mock.calls.some((call) => call.method === "mic_calibration_set")).toBe(false);
      expect(result.current.view?.micCalibration.error).toBeNull();
    } finally { release(); }
  });

  it("preserves reporting and rethrowing of unexpected errors", async () => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    const error = new Error("unexpected failure");
    const original = mock.request;
    vi.spyOn(mock, "request").mockImplementation(async (request) => {
      if (request.method === "mic_calibration_clear") throw error;
      return original(request);
    });
    let work: Promise<unknown> | undefined;
    vi.spyOn(session, "run").mockImplementation((run) => { work = run(); });
    await act(async () => {
      result.current.actions.clearMicCalibration();
      await expect(work).rejects.toBe(error);
    });
    expect(result.current.view?.micCalibration).toMatchObject({ busy: null, error: null });
    expect(session.errors.getSnapshot()?.error).toMatchObject({ code: "internal", detail: "Error: unexpected failure" });
  });
});

describe("useConnectScreen", () => {
  it("releases the end subscription and timer immediately when level_play fails", async () => {
    vi.useFakeTimers();
    const subscribe = mock.events.subscribe;
    const releases: ReturnType<typeof vi.fn>[] = [];
    vi.spyOn(mock.events, "subscribe").mockImplementation((listener) => {
      const release = vi.fn(subscribe(listener)); releases.push(release); return release;
    });
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    await perform(() => result.current.actions.choosePath("mock"));
    mock.failNext("level_play", "device_unavailable");
    await perform(() => result.current.actions.playLevel("L"));
    expect(releases).toHaveLength(1);
    expect(releases[0]).toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
    expect(result.current.view?.level.playing).toBeNull();
  });
  it("chooses every path and wires every device preference with nullable fields", async () => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    const a = result.current.actions;
    for (const path of ["mock", "native", "rew", "mdat"] as const) {
      await perform(() => a.choosePath(path));
      expect(result.current.view?.path).toBe(path);
      expect(mock.calls).toContainEqual({ method: "measure_configure", params: expect.objectContaining({ method: path, output_channels: [], input_device: null, sweep_length: null }) });
    }
    await perform(() => a.choosePath("mock"));
    for (const [work, patch] of [
      [() => a.setInputDevice("input"), { input_device: "input" }],
      [() => a.setInputChannel(2), { input_channel: 2 }],
      [() => a.setOutputDevice("output"), { output_device: "output" }],
      [() => a.setShareMode("shared"), { share_mode: "shared" }],
    ] as const) {
      await perform(work);
      expect(mock.calls).toContainEqual({ method: "measure_configure", params: {
        method: "mock", input_device: null, output_device: null, input_channel: null, output_channels: [], sweep_length: null,
        repetitions: null, sweep_level_dbfs: null, timing: null, loopback_input_channel: null, timing_ref_output: null, share_mode: null, ...patch,
      } });
    }
    await perform(a.refreshMethods);
    expect(mock.calls).toContainEqual({ method: "measure_methods" });
    mock.calls.length = 0;
    await perform(() => { a.setMasterLevel(-14); a.next(); });
    expect(result.current.view?.level.masterDbfs).toBe(-14);
    expect(session.host.getSnapshot().current).toBe("measure");
    expect(mock.calls).toEqual([]);
  });

  it("switches REW's driver from its reply and reads REW again after opening a chosen REW device", async () => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    await perform(() => result.current.actions.choosePath("rew"));
    await perform(() => session.stores.rew.load());
    expect(result.current.view?.rew.details.driver).toBe("Java");
    mock.calls.length = 0;
    await perform(() => result.current.actions.setRewDriver("ASIO"));
    expect(mock.calls).toContainEqual({ method: "rew_driver_set", params: { driver: "ASIO" } });
    expect(mock.calls).not.toContainEqual({ method: "rew_info" });
    expect(result.current.view?.rew.details.driver).toBe("ASIO");
    expect(result.current.view?.rew.switchingDriver).toBe(false);
    mock.calls.length = 0;
    await perform(() => result.current.actions.setOutputDevice("Speakers (Realtek)"));
    const methods = mock.calls.map((call) => call.method);
    expect(methods.indexOf("rew_info")).toBeGreaterThan(methods.indexOf("measure_configure"));
    expect(methods.indexOf("measure_configure")).toBe(0);
    expect(result.current.view?.rew.details.current?.outputDevice).toBe("Speakers (Realtek)");
  });

  it("gives an ASIO device chosen for one direction to both, and a Java device to its own (rew-04)", async () => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    await perform(() => result.current.actions.choosePath("rew"));
    await perform(() => session.stores.rew.load());
    const last = () => mock.calls.flatMap((call) => (call.method === "measure_configure" ? [call.params] : [])).at(-1);
    await perform(() => result.current.actions.setInputDevice("Line In (Realtek)"));
    expect(last()).toMatchObject({ input_device: "Line In (Realtek)", output_device: null });
    await perform(() => result.current.actions.setRewDriver("ASIO"));
    await perform(() => result.current.actions.setInputDevice("MOTU Gen 5"));
    expect(last()).toMatchObject({ input_device: "MOTU Gen 5", output_device: "MOTU Gen 5" });
    await perform(() => result.current.actions.setOutputDevice("ASIO4ALL v2"));
    expect(last()).toMatchObject({ input_device: "ASIO4ALL v2", output_device: "ASIO4ALL v2" });
    // The native path has two devices whatever REW's driver is.
    await perform(() => result.current.actions.choosePath("native"));
    await perform(() => result.current.actions.setInputDevice("mic"));
    expect(last()).toMatchObject({ input_device: "mic", output_device: null });
  });

  it.each([["windows", ["ASIO", "Java"]], ["macos", ["Java"]], ["linux", ["Java"]]] as const)("offers the audio drivers REW has on %s (rew-11)", async (os, drivers) => {
    const bootstrap = session.stores.bootstrap.getSnapshot()!;
    session.stores.bootstrap.set({ ...bootstrap, platform: { ...bootstrap.platform, os } });
    await session.stores.rew.load();
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    expect(result.current.view?.rew.details.drivers).toEqual(drivers);
  });

  it.each([["windows", true], ["macos", false], ["linux", false]] as const)("offers device sharing on %s: %s (text_ui-06)", async (os, offered) => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    const bootstrap = session.stores.bootstrap.getSnapshot()!;
    act(() => session.stores.bootstrap.set({ ...bootstrap, platform: { ...bootstrap.platform, os } }));
    expect(result.current.view?.shareModes).toBe(offered);
  });

  it("sends the REW executable with the stored method only when it changes, an empty path to clear it, and keeps a refusal at the field (TD-221)", async () => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    await perform(() => result.current.actions.choosePath("rew"));
    const configures = () => mock.calls.flatMap((call) => (call.method === "measure_configure" ? [call.params] : []));
    // Another field's edit carries no path.
    mock.calls.length = 0;
    await perform(() => result.current.actions.setOutputDevice("Speakers (Realtek)"));
    expect(configures()).toHaveLength(1);
    expect(configures()[0]).not.toHaveProperty("rew_executable");
    mock.calls.length = 0;
    await perform(() => result.current.actions.setRewExecutable("D:/Tools/REW/roomeqwizard.exe"));
    expect(configures()).toEqual([expect.objectContaining({ method: "rew", rew_executable: "D:/Tools/REW/roomeqwizard.exe", input_device: null, output_device: null })]);
    expect(result.current.view?.settings?.rew_executable_local).toBe("D:/Tools/REW/roomeqwizard.exe");
    // The card's executable line follows the project's path at once (rew-08).
    expect(result.current.view?.rew.details.executable).toBe("D:/Tools/REW/roomeqwizard.exe");
    mock.calls.length = 0;
    await perform(() => result.current.actions.setRewExecutable(""));
    expect(configures()).toEqual([expect.objectContaining({ method: "rew", rew_executable: "" })]);
    expect(result.current.view?.settings).not.toHaveProperty("rew_executable_local");
    // The service refuses a relative path with its field: kept at the field, not as a global notice.
    mock.failNext("measure_configure", "measurement_input", "executable path must be absolute", { field: "rew_executable" });
    await perform(() => result.current.actions.setRewExecutable("REW/roomeqwizard.exe"));
    expect(result.current.view?.rew.executableError).toMatchObject({ code: "measurement_input", params: { field: "rew_executable" } });
    expect(session.errors.getSnapshot()).toBeNull();
    // A path taken clears it.
    await perform(() => result.current.actions.setRewExecutable("D:/REW/roomeqwizard.exe"));
    expect(result.current.view?.rew.executableError).toBeNull();
  });

  it("refreshes REW on each opening, monitors only a ready active path, and stops on leaving", async () => {
    await session.configure({ method: "native" });
    const { result, rerender } = renderHook(({ active }) => useConnectView(active), { wrapper, initialProps: { active: false } });
    await perform(() => rerender({ active: true }));
    expect(mock.calls).toContainEqual({ method: "rew_info" });
    expect(mock.calls).toContainEqual({ method: "level_monitor_start", params: { role: null } });
    await perform(mock.tick);
    expect(result.current.view?.level.reading).not.toBeNull();
    await perform(() => rerender({ active: false }));
    expect(mock.calls).toContainEqual({ method: "level_monitor_stop" });
    expect(result.current.view?.level.monitor).toBe("off");
    mock.calls.length = 0;
    await perform(() => rerender({ active: true }));
    expect(mock.calls).toContainEqual({ method: "rew_info" });
    expect(mock.calls).toContainEqual({ method: "level_monitor_start", params: { role: null } });
  });

  it("waits for a running measurement before it starts the monitor, and starts it when that ends (ui_flow-05)", async () => {
    await session.configure({ method: "native" });
    await session.call({ method: "measure_position", params: { position: 4 } });
    mock.calls.length = 0;
    const starts = () => mock.calls.filter((call) => call.method === "level_monitor_start").length;
    const { result } = renderHook(() => useConnectView(true), { wrapper });
    await perform(() => {});
    expect(session.errors.getSnapshot()).toBeNull();
    expect(result.current.view?.level.monitor).toBe("off");
    expect(starts()).toBe(0);
    await act(async () => { mock.drain(); });
    await perform(() => {});
    expect(starts()).toBe(1);
    expect(result.current.view?.level.monitor).toBe("starting");
    expect(session.errors.getSnapshot()).toBeNull();
  });

  describe("after another client opens a project", () => {
    let emit!: (method: string) => void;
    const refresh = async (ms: number) => { await act(async () => { await vi.advanceTimersByTimeAsync(ms); }); };
    /** A session that hears other clients, on the native path (every project's here). */
    async function listen(dropJobEvents = false) {
      session.dispose(); await session.settled();
      vi.useFakeTimers();
      session = createSession({
        ...mock, ...(dropJobEvents ? { events: { subscribe: () => () => {} } } : {}),
        externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } },
      });
      await session.start(); await session.settled();
      await session.configure({ method: "native" });
      mock.calls.length = 0;
    }
    const openElsewhere = async () => {
      await mock.request({ method: "project_open", params: { path: "/other.secs" } });
      await mock.request({ method: "measure_configure", params: { method: "native", input_device: null, output_device: null, input_channel: null, output_channels: [], sweep_length: null, repetitions: null, sweep_level_dbfs: null, timing: null, loopback_input_channel: null, timing_ref_output: null, share_mode: null } });
      mock.calls.length = 0;
      emit("project_open");
    };
    const starts = () => mock.calls.filter((call) => call.method === "level_monitor_start").length;

    it("starts the monitor once the replacement settled, when the settings arrive before the other reads", async () => {
      await listen();
      const { result } = renderHook(() => useConnectView(true), { wrapper });
      await refresh(0);
      expect(starts()).toBe(1);
      const request = session.ipc.request;
      let release!: () => void;
      const held = new Promise<void>((resolve) => { release = resolve; });
      const spy = vi.spyOn(session.ipc, "request").mockImplementation(async (sent) => {
        if (sent.method === "results") await held;
        return request(sent);
      });
      try {
        await openElsewhere();
        await refresh(25);
        expect(session.stores.measurementSettings.getSnapshot()?.method).toBe("native");
        expect(result.current.view?.level.monitor).toBe("off");
        expect(starts()).toBe(0);
        release();
        await refresh(0);
        expect(starts()).toBe(1);
        expect(result.current.view?.level.monitor).toBe("starting");
      } finally { release(); spy.mockRestore(); }
    });

    it("follows the previous project's external measurement to its end, then starts the monitor", async () => {
      await listen(true);
      const started = await mock.request({ method: "measure_position", params: { position: 4 } });
      emit("measure_position");
      await refresh(25);
      const status = () => session.jobs.getSnapshot().jobs.find((job) => job.job === started.job)?.status;
      expect(status()).toBe("running");
      const { result } = renderHook(() => useConnectView(true), { wrapper });
      await openElsewhere();
      await refresh(3000);
      expect(status()).toBe("cancel_requested");
      expect(starts()).toBe(0);
      mock.drain();
      await refresh(1100);
      expect(status()).toBeUndefined();
      expect(starts()).toBe(1);
      expect(result.current.view?.level.monitor).toBe("starting");
      mock.calls.length = 0;
      await refresh(3000);
      expect(mock.calls.filter((call) => call.method === "jobs")).toHaveLength(0);
    });
  });

  it("restarts monitoring on path and device changes", async () => {
    await session.configure({ method: "mock" });
    const { result } = renderHook(() => useConnectView(true), { wrapper });
    await perform(() => {});
    mock.calls.length = 0;
    await perform(() => result.current.actions.choosePath("native"));
    await perform(() => {});
    expect(result.current.view?.level.monitor).toBe("starting");
    expect(mock.calls).toContainEqual({ method: "level_monitor_start", params: { role: null } });
    mock.calls.length = 0;
    await perform(() => result.current.actions.setInputChannel(2));
    await perform(() => {});
    expect(mock.calls).toContainEqual({ method: "level_monitor_stop" });
    expect(mock.calls).toContainEqual({ method: "level_monitor_start", params: { role: null } });
  });

  it.each(["leaving the screen", "a device change"] as const)("keeps the notice of a failed read when %s stops the level check (audit #266 TD-315)", async (cause) => {
    await session.configure({ method: "mock" });
    const { result, rerender } = renderHook(({ active }) => useConnectView(active), { wrapper, initialProps: { active: true } });
    await perform(() => {});
    mock.calls.length = 0;
    mock.failNext("results", "project_io", "read failed");
    if (cause === "leaving the screen") {
      await perform(() => session.stores.results.load());
      await perform(() => rerender({ active: false }));
    } else {
      await perform(() => result.current.actions.setInputChannel(2));
      await perform(() => {});
    }
    const methods = mock.calls.map((call) => call.method);
    expect(methods.lastIndexOf("level_stop")).toBeGreaterThan(methods.indexOf("results"));
    expect(methods).toContain("level_monitor_stop");
    expect(session.errors.getSnapshot()?.error.detail).toBe("read failed");
    // 정지 is the user's own request: its success clears the notice.
    await perform(result.current.actions.stopLevel);
    expect(session.errors.getSnapshot()).toBeNull();
  });

  it("loads REW details and handles typed launch failures without rejecting callbacks", async () => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    await perform(result.current.actions.readRewSettings);
    expect(mock.calls).toContainEqual({ method: "rew_info" });
    expect(result.current.view?.rew.readingSettings).toBe(false);
    expect(result.current.view?.rew.details.executable).toBe(session.stores.rew.getSnapshot()?.executable_path);
    mock.failNext("rew_launch", "rew_failed", "not installed", { reason: "exe_not_found" });
    await perform(result.current.actions.launchRew);
    expect(result.current.view?.rew).toMatchObject({ launch: "idle", problem: "exe_not_found", problemDetail: "not installed" });
    mock.calls.length = 0;
    await perform(result.current.actions.launchRew);
    expect(mock.calls).toEqual([{ method: "rew_launch" }, { method: "measure_methods" }, { method: "rew_info" }]);
    expect(result.current.view?.rew.problem).toBeNull();
  });

  it.each(["exe_not_found", "cannot_launch", "launch_failed"] as const)("shows a refused REW launch on the card alone (%s, text_ui-05)", async (reason) => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    mock.failNext("rew_launch", "rew_failed", "not started", { reason });
    await perform(result.current.actions.launchRew);
    expect(result.current.view?.rew).toMatchObject({ launch: "idle", problem: reason, problemDetail: "not started" });
    expect(session.errors.getSnapshot()).toBeNull();
  });

  it("plays levels in row order and fills defaults", async () => {
    await session.configure({ method: "mock" });
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    const a = result.current.actions;
    const plays = () => mock.calls.filter((call) => call.method === "level_play");
    act(() => a.playLevel("L"));
    await waitFor(() => expect(mock.calls).toContainEqual({ method: "level_play", params: { role: "L", master_dbfs: -20 } }));
    // The mock burst ends after five monitor ticks with level_play_end.
    await act(async () => { ticks(5); });
    await perform(() => {});
    expect(result.current.view?.level).toMatchObject({ playing: null, playingAll: false });
    await perform(a.stopLevel);
    expect(mock.calls).toContainEqual({ method: "level_stop" });
    mock.calls.length = 0;
    act(a.playAllLevels);
    const roles = levelRoles(result.current.view!);
    for (let i = 0; i < roles.length; i++) {
      await waitFor(() => expect(plays()).toHaveLength(i + 1));
      await act(async () => { ticks(5); });
    }
    await perform(() => {});
    expect(plays().map((call) => call.params.role)).toEqual(roles);
    expect(mock.calls).toContainEqual({ method: "project_info" });
    expect(result.current.view?.level).toMatchObject({ playing: null, playingAll: false });
    await perform(a.skipLevels);
    expect(mock.calls).toContainEqual({ method: "levels_fill_defaults" });
  });

  it("keeps the output of a native or simulated burst below where its noise would clip, and leaves REW's alone (native_measure-07)", async () => {
    await session.configure({ method: "native" });
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    // −5 dBFS was set while measuring with REW, which plays it.
    await perform(() => { session.host.set({ path: "rew" }); result.current.actions.setMasterLevel(-5); });
    expect(result.current.view?.level.masterDbfs).toBe(-5);
    await perform(() => session.host.set({ path: "native" }));
    expect(result.current.view?.level.masterDbfs).toBe(-13);
    act(() => result.current.actions.playLevel("L"));
    await waitFor(() => expect(mock.calls).toContainEqual({ method: "level_play", params: { role: "L", master_dbfs: -13 } }));
    await act(async () => { ticks(5); });
    await perform(() => {});
  });

  it("moves on when the monitor reports the burst ended, and stop ends the wait", async () => {
    await session.configure({ method: "mock" });
    const plays = () => mock.calls.filter((call) => call.method === "level_play");
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    act(result.current.actions.playAllLevels);
    await waitFor(() => expect(plays()).toHaveLength(1));
    await act(async () => { ticks(4); });
    expect(plays()).toHaveLength(1);
    await act(async () => { ticks(1); });
    await waitFor(() => expect(plays()).toHaveLength(2));
    await perform(result.current.actions.stopLevel);
    expect(result.current.view?.level).toMatchObject({ playing: null, playingAll: false });
    await act(async () => { ticks(10); });
    expect(plays()).toHaveLength(2);
  });

  it("gives up on a lost end event after 8 s, and stop cancels that timer", async () => {
    await session.configure({ method: "mock" });
    vi.useFakeTimers();
    const plays = () => mock.calls.filter((call) => call.method === "level_play");
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    act(result.current.actions.playAllLevels);
    await act(async () => { await vi.advanceTimersByTimeAsync(7999); });
    expect(plays()).toHaveLength(1);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(plays()).toHaveLength(2);
    await perform(result.current.actions.stopLevel);
    expect(vi.getTimerCount()).toBe(0);
    expect(result.current.view?.level).toMatchObject({ playing: null, playingAll: false });
  });

  it("clears the playing row when the monitor job fails, keeps its error, and a play restarts the monitor first", async () => {
    await session.configure({ method: "native" });
    const plays = () => mock.calls.filter((call) => call.method === "level_play");
    const { result } = renderHook(() => useConnectView(false), { wrapper });
    act(result.current.actions.playAllLevels);
    await waitFor(() => expect(plays()).toHaveLength(1));
    expect(result.current.view?.level).toMatchObject({ playing: "L", playingAll: true, error: null });
    // The input is gone: the job fails without ending the burst.
    const monitor = session.jobs.getSnapshot().jobs.find((job) => job.kind === "level_monitor")!;
    await act(async () => {
      mock.events.emit({ event: "finished", job: monitor.job, status: "failed", result: null,
        error: { code: "measurement_input", params: { field: "level" }, retryable: false, detail: "format not supported: native Output 48000 Hz / 16 channels unavailable" } });
    });
    await mock.request({ method: "level_monitor_stop" });
    await perform(() => {});
    expect(result.current.view?.level).toMatchObject({
      monitor: "offline", playing: null, playingAll: false, reading: null,
      error: { code: "measurement_input", params: { field: "level" }, detail: "format not supported: native Output 48000 Hz / 16 channels unavailable" },
    });
    // The queue stopped at once (no 8 s wait, no level_play for R), and the panel alone shows the failure.
    expect(plays()).toHaveLength(1);
    expect(session.errors.getSnapshot()).toBeNull();
    // A play pressed while offline starts the monitor before it plays, and that clears the error.
    mock.calls.length = 0;
    act(() => result.current.actions.playLevel("R"));
    await waitFor(() => expect(plays()).toHaveLength(1));
    const methods = mock.calls.map((call) => call.method);
    expect(methods.indexOf("level_monitor_start")).toBeGreaterThanOrEqual(0);
    expect(methods.indexOf("level_monitor_start")).toBeLessThan(methods.indexOf("level_play"));
    expect(result.current.view?.level).toMatchObject({ playing: "R", error: null });
    // The restarted monitor plays the burst through.
    await act(async () => { ticks(5); });
    await perform(() => {});
    expect(result.current.view?.level).toMatchObject({ monitor: "receiving", playing: null, error: null });
    expect(result.current.view?.levels.R).toBeTypeOf("number");
  });

  it("stops the queue at a burst that failed to play and says why, until the next play (ui_flow-03)", async () => {
    await session.configure({ method: "native" });
    const plays = () => mock.calls.filter((call) => call.method === "level_play");
    const { result } = renderHook(() => useConnectView(false), { wrapper });
    mock.failLevelPlay("device_unavailable", "WASAPI: AUDCLNT_E_DEVICE_IN_USE");
    act(result.current.actions.playAllLevels);
    await waitFor(() => expect(plays()).toHaveLength(1));
    // The service ends the burst as failed and keeps the monitor (P238).
    await act(async () => { mock.tick(); });
    await perform(() => {});
    expect(plays()).toHaveLength(1);
    expect(result.current.view?.level).toMatchObject({
      playing: null, playingAll: false, error: null,
      playFailure: { role: "L", outcome: "failed", error_code: "device_unavailable", detail: "WASAPI: AUDCLNT_E_DEVICE_IN_USE" },
    });
    expect(result.current.view?.level.monitor).not.toBe("offline");
    // The next play drops it before it ends, and plays through.
    act(() => result.current.actions.playLevel("R"));
    await waitFor(() => expect(plays()).toHaveLength(2));
    expect(result.current.view?.level.playFailure).toBeNull();
    await act(async () => { ticks(5); });
    await perform(() => {});
    expect(result.current.view?.level).toMatchObject({ playing: null, playFailure: null });
    expect(result.current.view?.levels.R).toBeTypeOf("number");
  });

  it("ends the queue when REW does not stop, and leaves the message to the app's notice", async () => {
    await session.configure({ method: "native" });
    const plays = () => mock.calls.filter((call) => call.method === "level_play");
    const { result } = renderHook(() => useConnectView(false), { wrapper });
    act(result.current.actions.playAllLevels);
    await waitFor(() => expect(plays()).toHaveLength(1));
    const job = session.jobs.getSnapshot().jobs.find((known) => known.kind === "level_monitor")!.job;
    await act(async () => { mock.events.emit({ event: "log", job, code: "level_play_end", params: { role: "L", outcome: "failed", reason: "stop", error_code: "rew_unreachable", detail: "timeout" } }); });
    await perform(() => {});
    expect(plays()).toHaveLength(1);
    expect(result.current.view?.level).toMatchObject({ playing: null, playingAll: false, playFailure: null });
    expect(session.errors.getSnapshot()).toBeNull();
    expect(session.host.getSnapshot().rewStopFailure).toMatchObject({
      reason: "stop",
      error: { code: "rew_failed", params: { reason: "stop", role: "L" } },
    });
  });

  it("awaits each blocking burst and a stop cancels the remaining local queue", async () => {
    await session.configure({ method: "mock" });
    const original = mock.request;
    const releases: (() => void)[] = [];
    vi.spyOn(mock, "request").mockImplementation(async (request) => {
      const value = await original(request);
      if (request.method === "level_play") await new Promise<void>((resolve) => releases.push(resolve));
      return value;
    });
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    act(() => result.current.actions.playAllLevels());
    await waitFor(() => expect(releases).toHaveLength(1));
    expect(mock.calls.filter((call) => call.method === "level_play")).toHaveLength(1);
    act(() => result.current.actions.stopLevel());
    await act(async () => { releases[0]!(); await session.settled(); });
    expect(mock.calls.filter((call) => call.method === "level_play")).toHaveLength(1);
    expect(result.current.view?.level).toMatchObject({ playing: null, playingAll: false });
  });
});

describe("useConnectScreen REW status", () => {
  type RewStatus = { running: boolean; reachable: boolean; pro: boolean | null };
  /** What REW is now, and what rew_launch leaves behind, as the service answers them. */
  let rew: RewStatus;
  let afterLaunch: RewStatus;
  let listsDevices: boolean;
  /** The status watch's event after REW changed. */
  const report = () => session.stores.methods.set({ ...session.stores.methods.getSnapshot()!, rew: { ...rew } });
  const reads = () => mock.calls.filter((call) => call.method === "rew_info").length;

  beforeEach(async () => {
    rew = { running: false, reachable: false, pro: null }; afterLaunch = rew; listsDevices = true;
    const original = mock.request;
    vi.spyOn(mock, "request").mockImplementation((async (request: Parameters<typeof original>[0]) => {
      const reply = await original(request);
      if (request.method === "rew_launch") { rew = afterLaunch; return { ...rew }; }
      if (request.method === "measure_methods") return { ...(reply as object), rew: { ...rew } };
      if (request.method === "rew_info") return rew.reachable
        ? { ...(reply as object), ...(listsDevices ? {} : { input_devices: [], output_devices: [] }) }
        : { ...(reply as object), running: rew.running, reachable: false, version: null, driver: null, input_devices: null, output_devices: null };
      return reply;
    }) as typeof original);
    await session.configure({ method: "rew" });
    report();
  });

  it("does not wait for a REW that was already open without its API (rew-01)", async () => {
    rew = { running: true, reachable: false, pro: null }; afterLaunch = rew; report();
    const { result } = renderHook(() => useConnectScreen(true), { wrapper });
    await perform(result.current.actions.launchRew);
    expect(result.current.view?.rew).toMatchObject({ launch: "idle", problem: null });
  });

  it("gives up after 40 s when a started REW never answers, and drops that when it answers later (rew-01)", async () => {
    afterLaunch = { running: true, reachable: false, pro: null };
    const { result, rerender } = renderHook(({ active }) => useConnectScreen(active), { wrapper, initialProps: { active: true } });
    vi.useFakeTimers();
    await perform(result.current.actions.launchRew);
    expect(result.current.view?.rew.launch).toBe("launching");
    // Another screen meanwhile does not stop the wait.
    await perform(() => rerender({ active: false }));
    await act(async () => { await vi.advanceTimersByTimeAsync(39_999); });
    expect(result.current.view?.rew.launch).toBe("launching");
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(result.current.view?.rew).toMatchObject({ launch: "idle", problem: "timed_out", problemDetail: null });
    rew = { running: true, reachable: true, pro: null };
    await perform(report);
    expect(result.current.view?.rew).toMatchObject({ launch: "idle", problem: null });
  });

  it("ends the 40 s wait when REW answers or the hook unmounts (rew-01)", async () => {
    afterLaunch = { running: true, reachable: false, pro: null };
    const { result, unmount } = renderHook(() => useConnectScreen(false), { wrapper });
    vi.useFakeTimers();
    await perform(result.current.actions.launchRew);
    expect(vi.getTimerCount()).toBe(1);
    rew = { running: true, reachable: true, pro: null };
    await perform(report);
    expect(result.current.view?.rew).toMatchObject({ launch: "idle", problem: null });
    expect(vi.getTimerCount()).toBe(0);
    rew = { running: false, reachable: false, pro: null };
    await perform(report);
    await perform(result.current.actions.launchRew);
    expect(vi.getTimerCount()).toBe(1);
    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("drops a failed launch once a REW started by hand answers (rew-x1)", async () => {
    const { result } = renderHook(() => useConnectScreen(false), { wrapper });
    mock.failNext("rew_launch", "rew_failed", "not installed", { reason: "exe_not_found" });
    await perform(result.current.actions.launchRew);
    expect(result.current.view?.rew).toMatchObject({ problem: "exe_not_found", problemDetail: "not installed" });
    rew = { running: true, reachable: true, pro: null };
    await perform(report);
    expect(result.current.view?.rew).toMatchObject({ problem: null, problemDetail: null });
  });

  it("reads REW's details when it starts answering, and again only while a device list is empty (rew-03)", async () => {
    const { result } = renderHook(() => useConnectScreen(true), { wrapper });
    await perform(() => {});
    expect(result.current.view?.rew.details.version).toBeNull();
    vi.useFakeTimers();
    mock.calls.length = 0; listsDevices = false;
    rew = { running: true, reachable: true, pro: null };
    await perform(report);
    expect(reads()).toBe(1);
    expect(result.current.view?.rew.details.version).not.toBeNull();
    expect(result.current.view?.rew.details.outputs).toEqual([]);
    listsDevices = true;
    await perform(() => vi.advanceTimersByTimeAsync(2000));
    expect(reads()).toBe(2);
    expect(result.current.view?.rew.details.outputs?.length).toBeGreaterThan(0);
    await perform(() => vi.advanceTimersByTimeAsync(60_000));
    expect(reads()).toBe(2);
  });

  it("stops reading after 15 empty answers, and as soon as the screen is left (rew-03)", async () => {
    const { rerender } = renderHook(({ active }) => useConnectScreen(active), { wrapper, initialProps: { active: true } });
    await perform(() => {});
    vi.useFakeTimers();
    mock.calls.length = 0; listsDevices = false;
    rew = { running: true, reachable: true, pro: null };
    await perform(report);
    for (let i = 0; i < 20; i++) await perform(() => vi.advanceTimersByTimeAsync(2000));
    expect(reads()).toBe(16);
    // Opening the screen again asks anew, and leaving it ends that.
    await perform(() => rerender({ active: false }));
    await perform(() => rerender({ active: true }));
    await perform(() => vi.advanceTimersByTimeAsync(2000));
    expect(reads()).toBe(18);
    await perform(() => rerender({ active: false }));
    await perform(() => vi.advanceTimersByTimeAsync(60_000));
    expect(reads()).toBe(18);
  });
});
