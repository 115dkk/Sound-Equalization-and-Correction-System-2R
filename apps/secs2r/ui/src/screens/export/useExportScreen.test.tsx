// @vitest-environment happy-dom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { StrictMode, type ReactNode } from "react";
import { createMockService } from "../../ipc/mock";
import { SessionProvider } from "../../state/react";
import { createSession } from "../../state/session";
import { CAMILLA_EXE_FILE, EXPORT_KINDS, FILTER_KINDS, MDAT_SCOPES, canApply, canExport, exportBlock } from "./types";
import type { CamillaDevices } from "../../ipc/bindings/CamillaDevices";
import type { RcCeiling } from "../../ipc/bindings/RcCeiling";
import * as fx from "../../ipc/fixtures";
import { measureMethods } from "../../ipc/fixtures";
import { IpcFailure } from "../../ipc/client";
import { renderWith } from "../../test/render";
import { ApplyOutcome } from "./apply";
import { useExportScreen } from "./useExportScreen";

let mock: ReturnType<typeof createMockService>;
let session: ReturnType<typeof createSession>;
const camillaDevices: CamillaDevices = {
  capture: { type: "wasapi", device: null, format: "F32", exclusive: false, loopback: false },
  playback: { type: "wasapi", device: "Speakers (Tesira)", format: "S24", exclusive: true },
};
const wrapper = ({ children }: { children: ReactNode }) => <SessionProvider value={session}>{children}</SessionProvider>;
async function perform(work: () => unknown) {
  await act(async () => { await work(); await session.settled(); });
}
beforeEach(async () => {
  mock = createMockService({ tickMs: 0 }); session = createSession(mock); await session.start();
  // The hook runs on every step (App.tsx); the apply status is read only while 내보내기 is the one on show.
  session.host.set({ current: "export" });
  mock.calls.length = 0;
});
afterEach(async () => { cleanup(); await session.monitor(false); session.dispose(); mock.dispose(); vi.restoreAllMocks(); });

describe("useExportScreen", () => {
  it("passes the typed ceiling before room-volume notices, including legacy results", async () => {
    await session.stores.lines.load();
    const base = session.stores.lines.getSnapshot()!;
    const volume = { code: "rc_room_volume", params: { volume_m3: "62.5" } };
    const ceilings: RcCeiling[] = [
      { kind: "note", note: { code: "rc_limit", hz: 308, auto: true, schroeder_hz: 154, basis: "strict", factor: 2, band_hz: null, band_t60_s: null, positions: null } },
      { kind: "legacy", hz: 310.4, auto: true, schroeder_hz: 310.4 },
    ];
    const { result } = renderHook(useExportScreen, { wrapper });
    for (const ceiling of ceilings) {
      await perform(() => session.stores.lines.set({ ...base, rc_limit: ceiling, rc: [volume] }));
      expect(result.current.view?.rc).toEqual([ceiling, volume]);
    }
    await perform(() => session.stores.lines.set({ ...base, rc_limit: null, rc: [] }));
    expect(result.current.view?.rc).toEqual([]);
  });

  it.each(["address", "executable", "camilla level", "eqapo level"] as const)("does not apply when saving the %s failed", async (field) => {
    const { result } = renderHook(useExportScreen, { wrapper });
    mock.failNext("apply_settings_set", "project_io");
    await perform(() => {
      const actions = result.current.actions;
      if (field === "address") actions.setCamillaAddress("127.0.0.1:4321");
      else if (field === "executable") actions.setCamillaExe("C:/new/camilladsp.exe");
      else actions.setApplyLevel(field === "eqapo level" ? "eqapo" : "camilla", "apply");
      if (field === "eqapo level") actions.applyEqapo();
      else actions.applyCamilla();
    });
    expect(mock.calls.filter((r) => r.method === "apply_camilla" || r.method === "apply_eqapo")).toEqual([]);
    expect(result.current.view?.apply.applying).toBeNull();
    if (field === "address") expect(session.host.getSnapshot().applyAddressDraft).toBe("127.0.0.1:4321");
    if (field === "executable") expect(session.host.getSnapshot().applyExeDraft).toBe("C:/new/camilladsp.exe");
  });
  it("waits for settings and does no I/O for tutorial exports", async () => {
    await act(async () => session.stores.project.set({ ...session.stores.project.getSnapshot()!, tutorial: true }));
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => {});
    for (const kind of EXPORT_KINDS) {
      await perform(() => result.current.actions.exportFiles(kind));
      expect(result.current.view?.runs[kind]).toEqual({ status: "tutorial" });
    }
    expect(mock.calls).toEqual([]);
    await perform(() => session.stores.settings.set(null));
    expect(result.current.view).toBeNull();
  });

  it("exports all kinds through jobs and opens finished folders", async () => {
    await session.call({ method: "calibrate", params: { settings: null, subs_only: false } });
    mock.drain(); await session.stores.results.load();
    const { result } = renderHook(useExportScreen, { wrapper });
    for (const kind of EXPORT_KINDS) {
      if (kind === "filter_text") {
        // The sample result has subs: the service refuses the text before any
        // job starts (the screen keeps the button off; this is the backstop).
        mock.calls.length = 0;
        await perform(() => result.current.actions.exportFiles(kind));
        expect(session.errors.getSnapshot()?.error).toMatchObject({ code: "export_scope", params: { reason: "subs" } });
        expect(result.current.view?.runs[kind]).toBeUndefined();
        expect(result.current.view?.exporting).toBeNull();
        expect(mock.calls.some((call) => call.method === "open_folder")).toBe(false);
        continue;
      }
      await perform(() => result.current.actions.exportFiles(kind));
      expect(mock.calls).toContainEqual({ method: "export", params: { kind, folder: "", ...(kind === "before_after_mdat" ? { mdat_scope: "all" } : {}) } });
      expect(result.current.view?.exporting).toBe(kind);
      await perform(mock.drain);
      const run = result.current.view?.runs[kind];
      expect(run?.status).toBe("done");
      if (run?.status === "done") expect(mock.calls).toContainEqual({ method: "open_folder", params: { path: run.folder } });
      expect(result.current.view?.exporting).toBeNull();
    }
  });

  it("reads the latest scope and results when exporting and keeps the choice after calibration", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    const actions = result.current.actions;
    expect(result.current.view?.mdatScope).toBe("all");
    await perform(() => actions.setMdatScope("results"));
    expect(result.current.view?.mdatScope).toBe("results");
    expect(session.host.getSnapshot().mdatScope).toBe("results");
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    expect(result.current.view?.mdatScope).toBe("results");
    for (const scope of MDAT_SCOPES) {
      await perform(() => actions.setMdatScope(scope));
      expect(result.current.view?.mdatScope).toBe(scope);
      mock.calls.length = 0;
      await perform(() => actions.exportFiles("before_after_mdat"));
      expect(mock.calls).toContainEqual({ method: "export", params: { kind: "before_after_mdat", folder: "", mdat_scope: scope } });
      await perform(mock.drain);
      expect(result.current.view?.runs.before_after_mdat?.status).toBe("done");
    }
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    expect(result.current.view?.runs).toEqual({});
    expect(result.current.view?.mdatScope).toBe("results");
  });

  it.each(MDAT_SCOPES)("sends measurements without a result when %s was chosen", async (scope) => {
    const { result } = renderHook(useExportScreen, { wrapper });
    expect(result.current.view?.results.calibration).toBeNull();
    await perform(() => result.current.actions.setMdatScope(scope));
    await perform(() => result.current.actions.exportFiles("before_after_mdat"));
    expect(mock.calls).toContainEqual({ method: "export", params: { kind: "before_after_mdat", folder: "", mdat_scope: "measurements" } });
    await perform(mock.drain);
    expect(result.current.view?.runs.before_after_mdat?.status).toBe("done");
    expect(result.current.view?.mdatScope).toBe(scope);
  });

  it.each(EXPORT_KINDS.filter((kind) => kind !== "before_after_mdat"))("never sends mdat_scope for %s", async (kind) => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setMdatScope("measurements"));
    await perform(() => result.current.actions.exportFiles(kind));
    expect(mock.calls.filter((call) => call.method === "export")).toEqual([{ method: "export", params: { kind, folder: "" } }]);
  });

  it.each(EXPORT_KINDS)("sends the current trimmed design name only for filter kind %s", async (kind) => {
    const { result } = renderHook(useExportScreen, { wrapper });
    const actions = result.current.actions;
    await perform(() => actions.setDesignName("\u0085 거실 영화 \u0085"));
    expect(result.current.view?.designName).toBe("\u0085 거실 영화 \u0085");
    await perform(() => actions.exportFiles(kind));
    expect(mock.calls.filter((call) => call.method === "export")).toEqual([{ method: "export", params: {
      kind, folder: "",
      ...(FILTER_KINDS.some((filter) => filter === kind) ? { design_name: "거실 영화" } : {}),
      ...(kind === "before_after_mdat" ? { mdat_scope: "measurements" } : {}),
    } }]);
  });

  it.each(["", "  ", "a".repeat(65), "bad\nname", "bad/name", "bad.", "con.txt"])("omits an unset or invalid design name %j", async (name) => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setDesignName(name));
    for (const kind of FILTER_KINDS) await perform(() => result.current.actions.exportFiles(kind));
    expect(mock.calls.filter((call) => call.method === "export")).toEqual(FILTER_KINDS.map((kind) => ({ method: "export", params: { kind, folder: "" } })));
  });

  it.each(["capture", "playback"] as const)("sends devices only to CamillaDSP when %s is not file", async (side) => {
    const { result } = renderHook(useExportScreen, { wrapper });
    const actions = result.current.actions;
    const devices: CamillaDevices = { capture: { type: "file" }, playback: { type: "file" }, [side]: { type: "asio", device: "Tesira ASIO" } };
    await perform(() => actions.setCamillaDevices(devices));
    expect(result.current.view?.camillaDevices).toEqual(devices);
    for (const kind of EXPORT_KINDS) await perform(() => actions.exportFiles(kind));
    expect(mock.calls.filter((call) => call.method === "export")).toEqual(EXPORT_KINDS.map((kind) => ({ method: "export", params: {
      kind, folder: "", ...(kind === "camilla_dsp" ? { camilla_devices: devices } : {}),
      ...(kind === "before_after_mdat" ? { mdat_scope: "measurements" } : {}),
    } })));
  });

  it.each(["project_open", "project_new"] as const)("resets the name but preserves CamillaDSP devices after %s", async (method) => {
    const { result, unmount } = renderHook(useExportScreen, { wrapper });
    const devices: CamillaDevices = { capture: { type: "file" }, playback: { type: "wasapi", device: "Speakers (Tesira)", format: "S24", exclusive: true } };
    await perform(() => { result.current.actions.setDesignName("Cinema"); result.current.actions.setCamillaDevices(devices); });
    unmount();
    const reopened = renderHook(useExportScreen, { wrapper });
    expect(reopened.result.current.view).toMatchObject({ designName: "Cinema", camillaDevices: devices });
    await perform(() => session.call({ method: "project_save", params: { path: "/projects/cinema.secs" } }));
    expect(reopened.result.current.view?.designName).toBe("Cinema");
    await perform(() => session.call(method === "project_open"
      ? { method, params: { path: "/projects/cinema.secs" } }
      : { method, params: { path: "C:/rooms/new.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } }));
    expect(reopened.result.current.view).toMatchObject({ designName: "", camillaDevices: devices });
  });

  it("sends the chosen extra rates with the convolution IR only, without the rate the files are written at", async () => {
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    const { result } = renderHook(useExportScreen, { wrapper });
    expect(result.current.view).toMatchObject({ outputRate: { fixed: 48000 }, extraRates: [] });
    await perform(() => result.current.actions.setExtraRates([192000, 44100]));
    expect(result.current.view?.extraRates).toEqual([192000, 44100]);
    expect(session.host.getSnapshot().extraRates).toEqual([192000, 44100]);
    mock.calls.length = 0;
    for (const kind of ["camilla_dsp", "convolution"] as const) {
      await perform(() => result.current.actions.exportFiles(kind));
      await perform(mock.drain);
    }
    expect(mock.calls.filter((call) => call.method === "export")).toEqual([
      { method: "export", params: { kind: "camilla_dsp", folder: "" } },
      { method: "export", params: { kind: "convolution", folder: "", extra_rates: [44100, 192000] } },
    ]);
    expect(result.current.view?.runs.convolution).toMatchObject({ status: "done", rate: 48000, notes: [] });
    // At 44.1 kHz the files are written at 44.1 kHz: only 192 kHz goes as an extra rate.
    await perform(() => session.writers.dsp.edit({ output_rate: { fixed: 44100 } }));
    expect(result.current.view?.outputRate).toEqual({ fixed: 44100 });
    mock.calls.length = 0;
    await perform(() => result.current.actions.exportFiles("convolution"));
    expect(mock.calls.filter((call) => call.method === "export")).toEqual([{ method: "export", params: { kind: "convolution", folder: "", extra_rates: [192000] } }]);
    await perform(mock.drain);
    // The run keeps what the service answered (the recorded export's rate).
    expect(result.current.view?.runs.convolution).toMatchObject({ status: "done", rate: 48000 });
    // Kept for the session, across projects.
    await perform(() => session.call({ method: "project_new", params: { path: "C:/rooms/new.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } }));
    expect(result.current.view?.extraRates).toEqual([192000, 44100]);
    // The rate is chosen on 시스템.
    await perform(result.current.actions.goToSystem);
    expect(session.host.getSnapshot().current).toBe("system");
  });

  it("uses the session's device list without repeated reads and follows enumeration updates", async () => {
    const { result, rerender } = renderHook(useExportScreen, { wrapper });
    expect(result.current.view?.nativeDevices).toEqual(measureMethods.native_devices);
    rerender();
    expect(mock.calls.filter((call) => call.method === "measure_methods")).toEqual([]);
    await perform(() => mock.events.emit({ event: "measure_status", job: 0, status: { ...measureMethods, native_devices: [measureMethods.native_devices[0]!] } }));
    expect(result.current.view?.nativeDevices).toEqual([measureMethods.native_devices[0]]);
    await perform(() => session.stores.methods.set({ ...measureMethods, native_error: { code: "device_unavailable", params: {}, detail: "enumeration failed", retryable: true } }));
    expect(result.current.view?.nativeDevices).toBeNull();
    await perform(() => session.stores.methods.set({ ...measureMethods, native_devices: [] }));
    expect(result.current.view?.nativeDevices).toBeNull();
    await perform(() => {
      session.stores.methods.set(measureMethods);
      session.stores.bootstrap.set({ ...session.stores.bootstrap.getSnapshot()!, platform: { os: "linux", arch: "x86_64" } });
    });
    expect(result.current.view?.nativeDevices).toBeNull();
  });

  it.each([false, true])("reads unavailable methods once on mount (failed: %s)", async (failed) => {
    session.stores.methods.set(null);
    if (failed) mock.failNext("measure_methods", "device_unavailable");
    const { result, rerender } = renderHook(useExportScreen, { wrapper: ({ children }: { children: ReactNode }) => <StrictMode><SessionProvider value={session}>{children}</SessionProvider></StrictMode> });
    expect(result.current.view?.nativeDevices).toBeNull();
    await perform(() => {});
    expect(result.current.view?.nativeDevices).toEqual(failed ? null : measureMethods.native_devices);
    rerender();
    expect(mock.calls.filter((call) => call.method === "measure_methods")).toHaveLength(1);
  });

  it.each(["length", "control", "character", "trailing", "reserved"])("records a pre-job design-name %s rejection in the requested row", async (problem) => {
    const { result } = renderHook(useExportScreen, { wrapper });
    const reason = `design_name_${problem}`;
    mock.failNext("export", "invalid_request", "invalid design name", { reason });
    await perform(() => result.current.actions.exportFiles("convolution"));
    expect(result.current.view?.runs.convolution).toMatchObject({ status: "failed", error: { code: "invalid_request", params: { reason } } });
    expect(result.current.view?.exporting).toBeNull();
    expect(mock.calls.some((call) => call.method === "open_folder")).toBe(false);
  });

  it("does not put a late design-name rejection into a replacement project", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    let reject!: (error: unknown) => void;
    const original = mock.request;
    vi.spyOn(mock, "request").mockImplementation((request) => request.method === "export"
      ? new Promise((_, fail) => { reject = fail; }) : original(request));
    act(() => result.current.actions.exportFiles("convolution"));
    await act(async () => { await session.call({ method: "project_open", params: { path: "/projects/next.secs" } }); });
    await perform(() => reject(new IpcFailure({ code: "invalid_request", params: { reason: "design_name_reserved" }, detail: "invalid design name", retryable: false })));
    expect(result.current.view?.runs).toEqual({});
  });

  it.each([[false, false], [false, true], [true, false], [true, true]])("mdat recalibration follows XO include=%s and MIMO=%s", async (include, mimo) => {
    await perform(() => session.call({ method: "calibration_settings_edit", params: { edit: { kind: "xo_rec_include", on: include } } }));
    await perform(() => session.call({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_on", on: mimo } } }));
    const { result } = renderHook(useExportScreen, { wrapper });
    mock.calls.length = 0;
    await perform(result.current.actions.recalibrate);
    expect(mock.calls.filter((r) => r.method === "recommend_xo")).toHaveLength(include ? 1 : 0);
    if (include) await perform(mock.drain);
    expect(mock.calls.filter((r) => r.method === "calibrate")).toEqual([{ method: "calibrate", params: { settings: null, subs_only: false, mimo } }]);
  });

  it("recalibrates a reopened stale cache and unblocks both mdat formats", async () => {
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    await perform(() => session.call({ method: "calibration_settings_edit", params: { edit: { kind: "mode", mode: "linear" } } }));
    await perform(() => session.call({ method: "project_save", params: { path: "/projects/stale.secs" } }));
    await perform(() => session.call({ method: "project_open", params: { path: "/projects/stale.secs" } }));
    const { result } = renderHook(useExportScreen, { wrapper });
    const mdatKinds = ["staged_mdat", "before_after_mdat"] as const;
    expect(result.current.view?.results.calibration).toMatchObject({ cached: true, stale: true, mode: "mixed" });
    for (const kind of mdatKinds) {
      expect(exportBlock(result.current.view!, kind)).toBe("stale_cache");
      await perform(() => result.current.actions.exportFiles(kind));
      expect(session.errors.getSnapshot()?.error).toMatchObject({ code: "export_scope", params: { reason: "stale_cache" } });
      expect(result.current.view?.exporting).toBeNull();
    }
    expect(result.current.view?.recalibrating).toBe(false);

    mock.calls.length = 0;
    await perform(result.current.actions.recalibrate);
    expect(mock.calls).toContainEqual({ method: "recommend_xo" });
    await perform(mock.drain);
    expect(mock.calls).toContainEqual({ method: "calibrate", params: { settings: null, subs_only: false, mimo: false } });
    expect(result.current.view?.recalibrating).toBe(true);
    expect(result.current.view?.computing).toBe(true);
    for (const kind of mdatKinds) expect(exportBlock(result.current.view!, kind)).toBe("stale_cache");
    await perform(mock.drain);
    expect(result.current.view?.recalibrating).toBe(false);
    expect(result.current.view?.computing).toBe(false);
    // A current result again; it is the service's recorded one (the sample room's, in its recorded mode).
    expect(result.current.view?.results.calibration).toMatchObject({ cached: false, stale: false, mode: "mixed" });
    for (const kind of mdatKinds) {
      expect(exportBlock(result.current.view!, kind)).toBeNull();
      await perform(() => result.current.actions.exportFiles(kind));
      expect(result.current.view?.exporting).toBe(kind);
      await perform(mock.drain);
      expect(result.current.view?.runs[kind]?.status).toBe("done");
    }
  });

  it.each(["failed", "cancelled"] as const)("clears recalibrating after a %s job without unblocking the stale cache", async (status) => {
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    await perform(() => session.call({ method: "project_save", params: { path: "/projects/cached.secs" } }));
    await perform(() => session.call({ method: "project_open", params: { path: "/projects/cached.secs" } }));
    await perform(() => session.call({ method: "calibration_settings_edit", params: { edit: { kind: "mode", mode: "linear" } } }));
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => session.call({ method: "calibration_settings_edit", params: { edit: { kind: "xo_rec_include", on: false } } }));
    if (status === "failed") mock.failJobs("calibrate", "engine_input");
    await perform(result.current.actions.recalibrate);
    expect(result.current.view?.recalibrating).toBe(true);
    if (status === "cancelled") {
      const job = session.jobs.getSnapshot().jobs.find((job) => job.kind === "calibrate" && job.status === "running")!;
      await perform(() => session.call({ method: "job_cancel", params: { job: job.job } }));
      expect(result.current.view?.recalibrating).toBe(true);
    }
    await perform(mock.drain);
    expect(result.current.view?.recalibrating).toBe(false);
    expect(result.current.view?.results.calibration).toMatchObject({ cached: true, stale: true });
    expect(exportBlock(result.current.view!, "staged_mdat")).toBe("stale_cache");
    expect(exportBlock(result.current.view!, "before_after_mdat")).toBe("stale_cache");
  });

  it("reports failed exports without opening a folder", async () => {
    await session.call({ method: "calibrate", params: { settings: null, subs_only: false } }); mock.drain(); await session.stores.results.load();
    mock.calls.length = 0; mock.failJobs("export", "export_failed");
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.exportFiles("camilla_dsp"));
    await perform(mock.drain);
    expect(result.current.view?.runs.camilla_dsp).toMatchObject({ status: "failed", error: { code: "export_failed" } });
    expect(mock.calls.some((call) => call.method === "open_folder")).toBe(false);
  });

  it("wires folder selection, cancellation, opening and navigation", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    const original = session.stores.folder.getSnapshot()!.folder;
    mock.queueDialog("dialog_pick_folder", null);
    await perform(result.current.actions.changeFolder);
    expect(mock.calls).toContainEqual({ method: "dialog_pick_folder", params: { start: original } });
    expect(mock.calls.some((call) => call.method === "export_folder_set")).toBe(false);
    mock.queueDialog("dialog_pick_folder", "/exports");
    await perform(result.current.actions.changeFolder);
    expect(mock.calls).toContainEqual({ method: "export_folder_set", params: { folder: "/exports" } });
    expect(result.current.view?.folder?.folder).toBe("/exports");
    await perform(() => result.current.actions.openFolder("/exports"));
    expect(mock.calls).toContainEqual({ method: "open_folder", params: { path: "/exports" } });
    await perform(result.current.actions.goToCalibrate);
    expect(session.host.getSnapshot().current).toBe("calibrate");
  });
});

describe("useExportScreen 적용", () => {
  const applySets = () => mock.calls.filter((call) => call.method === "apply_settings_set").map((call) => call.method === "apply_settings_set" ? call.params : null);
  const statusReads = () => mock.calls.filter((call) => call.method === "apply_status").length;
  async function withResult() {
    await session.call({ method: "calibrate", params: { settings: null, subs_only: false } });
    mock.drain(); await session.stores.results.load(); await session.settled();
    mock.calls.length = 0;
  }

  it("reads no status before 내보내기 is shown while both targets write files, and writes the whole ApplySettings when a level changes", async () => {
    session.host.set({ current: "calibrate" });
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => {});
    expect(statusReads()).toBe(0);
    expect(result.current.view?.apply).toMatchObject({ settings: fx.appSettings.apply, status: null, windows: true, applying: null, runs: {} });
    await perform(() => result.current.actions.setApplyLevel("camilla", "apply"));
    expect(applySets()).toEqual([{ camilla: { level: "apply", address: "127.0.0.1:1234" }, eqapo: { level: "files" } }]);
    expect(result.current.view?.apply.settings.camilla.level).toBe("apply");
    expect(session.stores.appSettings.getSnapshot()?.apply.camilla.level).toBe("apply");
    // A target at 적용 has the status read once the screen is on show.
    expect(statusReads()).toBe(0);
    await perform(() => session.host.set({ current: "export" }));
    expect(statusReads()).toBe(1);
    expect(result.current.view?.apply.status).toEqual(fx.applyStatus);
    expect(result.current.view?.apply.checking).toBe(false);
    await perform(() => result.current.actions.setApplyLevel("eqapo", "apply"));
    expect(applySets().at(-1)).toEqual({ camilla: { level: "apply", address: "127.0.0.1:1234" }, eqapo: { level: "apply" } });
    await perform(() => result.current.actions.setApplyLevel("camilla", "files"));
    expect(applySets().at(-1)).toEqual({ camilla: { level: "files", address: "127.0.0.1:1234" }, eqapo: { level: "apply" } });
    // The quiet 다시 확인 reads it again.
    const before = statusReads();
    await perform(result.current.actions.refreshApplyStatus);
    expect(statusReads()).toBe(before + 1);
  });

  it("reads the status each time 내보내기 is shown, and on no other step", async () => {
    session.host.set({ current: "calibrate" });
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("eqapo", "apply"));
    expect(statusReads()).toBe(0);
    await withResult();
    expect(statusReads()).toBe(0);
    await perform(() => session.host.set({ current: "export" }));
    expect(statusReads()).toBe(1);
    expect(result.current.view?.apply.status?.eqapo.installed).toBe(false);
    // Equalizer APO is installed while another step is on show: coming back finds it.
    await perform(() => session.host.set({ current: "calibrate" }));
    mock.setApplyStatus({ ...fx.applyStatus, eqapo: fx.eqapoXt });
    expect(statusReads()).toBe(1);
    await perform(() => session.host.set({ current: "export" }));
    expect(statusReads()).toBe(2);
    expect(result.current.view?.apply.status?.eqapo).toEqual(fx.eqapoXt);
  });

  it("reads the status again for a project opened while 내보내기 is on show", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "apply"));
    expect(result.current.view?.apply.status).not.toBeNull();
    mock.calls.length = 0;
    // Neither project has a result, so nothing but the replacement itself asks for the read.
    await perform(() => session.call({ method: "project_new", params: { path: "/projects/next.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } }));
    expect(statusReads()).toBe(1);
    expect(result.current.view?.apply.status).toEqual(fx.applyStatus);
  });

  it("does not repeat a status read that failed", async () => {
    session.host.set({ current: "calibrate" });
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "apply"));
    mock.failNext("apply_status", "internal", "no answer");
    await perform(() => session.host.set({ current: "export" }));
    expect(statusReads()).toBe(1);
    expect(result.current.view?.apply.status).toBeNull();
  });

  it("builds each level change from the latest stored settings, so a change elsewhere is kept", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    // Another client stores a new address after this screen read the settings.
    await mock.request({ method: "apply_settings_set", params: { camilla: { level: "files", address: "10.0.0.5:1234" }, eqapo: { level: "files" } } });
    mock.calls.length = 0;
    await perform(() => result.current.actions.setApplyLevel("eqapo", "apply"));
    expect(applySets()).toEqual([{ camilla: { level: "files", address: "10.0.0.5:1234" }, eqapo: { level: "apply" } }]);
  });

  it("keeps the typed address as a draft, stores it trimmed once it is valid, and never stores an invalid one", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "apply"));
    mock.calls.length = 0;
    await perform(() => result.current.actions.setCamillaAddress("192.168.0.40"));
    expect(result.current.view?.apply.addressDraft).toBe("192.168.0.40");
    await perform(result.current.actions.saveCamillaAddress);
    expect(applySets()).toEqual([]);
    await perform(() => result.current.actions.setCamillaAddress(" 192.168.0.40:1234 "));
    await perform(result.current.actions.saveCamillaAddress);
    expect(applySets()).toEqual([{ camilla: { level: "apply", address: "192.168.0.40:1234" }, eqapo: { level: "files" } }]);
    expect(result.current.view?.apply.addressDraft).toBeNull();
    expect(result.current.view?.apply.settings.camilla.address).toBe("192.168.0.40:1234");
    // A new address reads the status again.
    expect(mock.calls.filter((call) => call.method === "apply_status").length).toBeGreaterThan(0);
    // Typing the stored address back is no draft; saving it again sends nothing.
    await perform(() => result.current.actions.setCamillaAddress("192.168.0.40:1234"));
    expect(result.current.view?.apply.addressDraft).toBeNull();
    mock.calls.length = 0;
    await perform(result.current.actions.saveCamillaAddress);
    expect(applySets()).toEqual([]);
  });

  it("stores a pending address before applying, sends the row's devices, and runs one export-group job at a time", async () => {
    await withResult();
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "apply"));
    await perform(() => { result.current.actions.setCamillaDevices(camillaDevices); result.current.actions.setCamillaAddress("127.0.0.1:1300"); });
    mock.calls.length = 0;
    await perform(result.current.actions.applyCamilla);
    const methods = mock.calls.map((call) => call.method);
    expect(methods.indexOf("apply_settings_set")).toBeLessThan(methods.indexOf("apply_camilla"));
    expect(applySets()).toEqual([{ camilla: { level: "apply", address: "127.0.0.1:1300" }, eqapo: { level: "files" } }]);
    expect(mock.calls).toContainEqual({ method: "apply_camilla", params: { camilla_devices: camillaDevices } });
    // The job runs like an export: the row knows it, every export waits.
    expect(result.current.view?.apply.applying).toBe("camilla");
    expect(canExport(result.current.view!, "camilla_dsp")).toBe(false);
    expect(session.jobs.getSnapshot().jobs.find((job) => job.kind === "apply")?.status).toBe("running");
    mock.calls.length = 0;
    await perform(mock.drain);
    expect(result.current.view?.apply.applying).toBeNull();
    expect(result.current.view?.apply.runs.camilla).toEqual({ status: "applied", notes: [], designId: fx.MOCK_DESIGN_ID, folder: "C:/Users/demo/AppData/Roaming/SECS2R/applied/camilladsp" });
    expect(mock.calls.some((call) => call.method === "apply_status")).toBe(true);
    expect(mock.calls.some((call) => call.method === "open_folder")).toBe(false);
  });

  it.each(["camilla", "eqapo"] as const)("blocks repeat applies from %s's first press through saving, start reply, and completion", async (target) => {
    await withResult();
    mock.setApplyStatus({ ...fx.applyStatus, eqapo: fx.eqapoXt });
    const { result } = renderHook(useExportScreen, { wrapper });
    const actions = result.current.actions;
    await perform(() => {
      actions.setCamillaDevices(camillaDevices);
      actions.setApplyLevel("camilla", "apply");
      actions.setApplyLevel("eqapo", "apply");
    });
    const apply = target === "camilla" ? actions.applyCamilla : actions.applyEqapo;
    const other = target === "camilla" ? actions.applyEqapo : actions.applyCamilla;
    const repeat = () => { apply(); other(); };
    const method = target === "camilla" ? "apply_camilla" : "apply_eqapo";
    const request = mock.request.bind(mock);
    let releaseSave!: () => void;
    let releaseApply!: () => void;
    let beganApply!: () => void;
    const saving = new Promise<void>((resolve) => { releaseSave = resolve; });
    const applying = new Promise<void>((resolve) => { releaseApply = resolve; });
    const began = new Promise<void>((resolve) => { beganApply = resolve; });
    const spy = vi.spyOn(mock, "request").mockImplementation(async (call) => {
      if (call.method === "apply_settings_set") await saving;
      if (call.method === "apply_camilla" || call.method === "apply_eqapo") {
        beganApply();
        await applying;
      }
      return request(call);
    });
    const sentApplies = () => spy.mock.calls.map(([call]) => call.method).filter((name) => name === "apply_camilla" || name === "apply_eqapo");
    const expectBusy = () => {
      const view = result.current.view!;
      expect(view.apply.applying).toBe(target);
      expect(canApply(view, "camilla")).toBe(false);
      expect(canApply(view, "eqapo")).toBe(false);
      expect(canExport(view, "camilla_dsp")).toBe(false);
    };
    try {
      await act(async () => {
        if (target === "camilla") actions.setCamillaAddress("127.0.0.1:1300");
        else actions.setApplyLevel("eqapo", "apply");
        apply();
        repeat();
      });
      expectBusy();
      expect(sentApplies()).toEqual([]);
      expect(spy.mock.calls.filter(([call]) => call.method === "apply_settings_set")).toHaveLength(1);

      await act(async () => { releaseSave(); await began; });
      expectBusy();
      await act(async () => repeat());
      expect(sentApplies()).toEqual([method]);

      await perform(releaseApply);
      expectBusy();
      await perform(repeat);
      expect(sentApplies()).toEqual([method]);
      await perform(mock.drain);
      expect(result.current.view?.apply.applying).toBeNull();
      expect(result.current.view?.apply.runs[target]?.status).toBe("applied");
      expect(canApply(result.current.view!, "camilla")).toBe(true);
      expect(canApply(result.current.view!, "eqapo")).toBe(true);
    } finally {
      releaseSave();
      releaseApply();
      await perform(() => {});
    }
  });

  it("records a refusal before any job in its row, and applies once Equalizer APO is there", async () => {
    await withResult();
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("eqapo", "apply"));
    expect(result.current.view?.apply.status?.eqapo.installed).toBe(false);
    await perform(result.current.actions.applyEqapo);
    expect(result.current.view?.apply.applying).toBeNull();
    expect(result.current.view?.apply.runs.eqapo).toMatchObject({ status: "failed", error: { code: "unsupported", params: { target: "equalizer_apo" } } });
    mock.setApplyStatus({ ...fx.applyStatus, eqapo: fx.eqapoXt });
    await perform(result.current.actions.refreshApplyStatus);
    expect(result.current.view?.apply.status?.eqapo).toEqual(fx.eqapoXt);
    await perform(result.current.actions.applyEqapo);
    expect(result.current.view?.apply.applying).toBe("eqapo");
    await perform(mock.drain);
    expect(result.current.view?.apply.runs.eqapo).toMatchObject({ status: "applied", folder: `${fx.eqapoXt.config_path}/SECS2R` });
    expect(result.current.view?.apply.status?.eqapo).toMatchObject({ include: "present", applied_design_id: fx.MOCK_DESIGN_ID });
    // A failed job lands in the row with its folder.
    mock.failJobs("apply", "permission_denied", "Access is denied. (os error 5)", { path: "C:/Program Files/EqualizerAPO/config/SECS2R" });
    await perform(result.current.actions.applyEqapo);
    await perform(mock.drain);
    expect(result.current.view?.apply.applying).toBeNull();
    expect(result.current.view?.apply.runs.eqapo).toMatchObject({ status: "failed", error: { code: "permission_denied", params: { path: "C:/Program Files/EqualizerAPO/config/SECS2R" } } });
  });

  it("takes SECS 2R's line out of config.txt, says so in the row and reads the status again", async () => {
    await withResult();
    mock.setApplyStatus({ ...fx.applyStatus, eqapo: { ...fx.eqapoXt, include: "present", applied_design_id: fx.MOCK_DESIGN_ID } });
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("eqapo", "apply"));
    mock.calls.length = 0;
    await perform(result.current.actions.revertEqapo);
    expect(mock.calls.map((call) => call.method)).toEqual(["revert_eqapo", "apply_status"]);
    expect(result.current.view?.apply.reverting).toBe(false);
    expect(result.current.view?.apply.runs.eqapo).toEqual({ status: "reverted" });
    expect(result.current.view?.apply.status?.eqapo).toMatchObject({ include: "absent", applied_design_id: fx.MOCK_DESIGN_ID });
    // A refusal stays in the row too.
    mock.setApplyStatus(fx.applyStatus);
    await perform(result.current.actions.revertEqapo);
    expect(result.current.view?.apply.runs.eqapo).toMatchObject({ status: "failed", error: { code: "unsupported" } });
  });

  it("opens on the tab the stored levels point at, keeps a picked tab for the session across projects, and reads nothing for it", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => {});
    // Both targets write files: CamillaDSP's tab.
    expect(result.current.view?.tab).toBe("camilla_dsp");
    // Equalizer APO alone beyond 파일만: that is where this user applies.
    await perform(() => result.current.actions.setApplyLevel("eqapo", "apply"));
    expect(result.current.view?.tab).toBe("equalizer_apo");
    // With CamillaDSP beyond 파일만 too, CamillaDSP's again.
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    expect(result.current.view?.tab).toBe("camilla_dsp");
    // A picked tab wins over the levels, costs no request, and stays when another project opens.
    mock.calls.length = 0;
    await perform(() => result.current.actions.selectTab("rew"));
    expect(result.current.view?.tab).toBe("rew");
    expect(session.host.getSnapshot().exportTab).toBe("rew");
    expect(mock.calls).toEqual([]);
    await perform(() => result.current.actions.setApplyLevel("camilla", "files"));
    expect(result.current.view?.tab).toBe("rew");
    await perform(() => session.call({ method: "project_open", params: { path: "/projects/next.secs" } }));
    expect(result.current.view?.tab).toBe("rew");
  });

  it("clears the apply outcomes for a new result and a new project, and keeps the levels", async () => {
    await withResult();
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "apply"));
    await perform(() => result.current.actions.setCamillaDevices(camillaDevices));
    await perform(result.current.actions.applyCamilla);
    await perform(mock.drain);
    expect(result.current.view?.apply.runs.camilla?.status).toBe("applied");
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    expect(result.current.view?.apply.runs).toEqual({});
    session.host.set({ applyRuns: { camilla: { status: "reverted" } } });
    await perform(() => session.call({ method: "project_open", params: { path: "/projects/next.secs" } }));
    expect(result.current.view?.apply.runs).toEqual({});
    expect(result.current.view?.apply.settings.camilla.level).toBe("apply");
  });
});

describe("useExportScreen 관리 갱신", () => {
  const reads = () => mock.calls.filter((call) => call.method === "apply_status").length;
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  });
  afterEach(() => vi.useRealTimers());
  const tick = (ms = 3000) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

  it.each(["camilla", "eqapo"] as const)("polls every three seconds for %s management and stops on unmount", async (target) => {
    const { result, unmount } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel(target, "manage"));
    const initial = reads();
    await tick(2999);
    expect(reads()).toBe(initial);
    await tick(1);
    expect(reads()).toBe(initial + 1);
    await tick();
    expect(reads()).toBe(initial + 2);
    // Another screen on show: no polling until 내보내기 is back.
    await act(async () => session.host.set({ current: "calibrate" }));
    await tick(9000);
    expect(reads()).toBe(initial + 2);
    // Back on show: read at once, then every three seconds.
    await act(async () => session.host.set({ current: "export" }));
    expect(reads()).toBe(initial + 3);
    await tick();
    expect(reads()).toBe(initial + 4);
    unmount();
    await tick(9000);
    expect(reads()).toBe(initial + 4);
  });

  it("pauses while hidden and refreshes immediately when visible again", async () => {
    const visibility = vi.spyOn(document, "visibilityState", "get");
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    const initial = reads();
    await act(async () => { visibility.mockReturnValue("hidden"); document.dispatchEvent(new Event("visibilitychange")); });
    await tick(9000);
    expect(reads()).toBe(initial);
    await perform(() => { visibility.mockReturnValue("visible"); document.dispatchEvent(new Event("visibilitychange")); });
    expect(reads()).toBe(initial + 1);
    await tick();
    expect(reads()).toBe(initial + 2);
  });

  it("does not read when mounted hidden and starts when shown", async () => {
    const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    const settings = session.stores.appSettings.getSnapshot()!;
    session.stores.appSettings.set({ ...settings, apply: { ...settings.apply, camilla: { ...settings.apply.camilla, level: "manage" } } });
    renderHook(useExportScreen, { wrapper });
    await tick(9000);
    expect(reads()).toBe(0);
    await perform(() => { visibility.mockReturnValue("visible"); document.dispatchEvent(new Event("visibilitychange")); });
    expect(reads()).toBe(1);
  });

  it("keeps polling when one of two managed targets switches to files", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    await perform(() => result.current.actions.setApplyLevel("eqapo", "manage"));
    await perform(() => result.current.actions.setApplyLevel("camilla", "files"));
    const initial = reads();
    await tick();
    expect(reads()).toBe(initial + 1);
  });

  it.each(["files", "apply"] as const)("stops polling when both targets use %s", async (level) => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    await perform(() => result.current.actions.setApplyLevel("eqapo", level));
    await perform(() => result.current.actions.setApplyLevel("camilla", level));
    const initial = reads();
    await tick(9000);
    await perform(() => document.dispatchEvent(new Event("visibilitychange")));
    expect(reads()).toBe(initial);
  });

  it("polls while the service still manages a target at another level (TD-291)", async () => {
    mock.setApplyStatus({ ...fx.applyStatus, host: "running", host_status: fx.hostManaging });
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "apply"));
    expect(result.current.view?.apply.host.status?.managed.eqapo).toBeDefined();
    const initial = reads();
    await tick();
    expect(reads()).toBe(initial + 1);
  });

  it("asks once at 파일만 when 내보내기 is shown whether the service still manages a target, and polls while it does (TD-291)", async () => {
    // Nothing managed: one read, and no other for the rest of the run.
    await act(async () => session.host.set({ current: "system" }));
    const { unmount } = renderHook(useExportScreen, { wrapper });
    await tick(9000);
    expect(reads()).toBe(0);
    for (const current of ["export", "system", "export"] as const) {
      await perform(() => session.host.set({ current }));
      await tick(9000);
      expect(reads(), current).toBe(1);
    }
    unmount();

    // A service from before 1.0 went on after the level had left 관리.
    await act(async () => session.stores.applyStatus.set(null));
    mock.setApplyStatus({ ...fx.applyStatus, host: "running", host_status: fx.hostManaging });
    mock.calls.length = 0;
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => {});
    expect(result.current.view?.apply.settings).toMatchObject({ camilla: { level: "files" }, eqapo: { level: "files" } });
    expect(result.current.view?.apply.host.status?.managed.camilla).toBeDefined();
    const initial = reads();
    await tick();
    expect(reads()).toBe(initial + 1);
    await perform(() => result.current.actions.stopManaging("camilla"));
    const stopped = reads();
    await tick(9000);
    expect(reads()).toBe(stopped);
  });

  it("asks nothing at 파일만 where no service can run (TD-291)", async () => {
    await act(async () => session.stores.bootstrap.set({ ...session.stores.bootstrap.getSnapshot()!, platform: { os: "linux", arch: "x86_64" } }));
    const { unmount } = renderHook(useExportScreen, { wrapper });
    await perform(() => {});
    unmount();
    await act(async () => session.stores.bootstrap.set({ ...session.stores.bootstrap.getSnapshot()!, platform: { os: "windows", arch: "x86_64" } }));
    await act(async () => session.stores.project.set({ ...session.stores.project.getSnapshot()!, tutorial: true }));
    renderHook(useExportScreen, { wrapper });
    await perform(() => {});
    expect(reads()).toBe(0);
  });

  it("keeps 다시 확인 usable while the three-second poll reads, and busy only for its own read", async () => {
    const request = mock.request.bind(mock);
    let release!: () => void;
    let held: Promise<void>;
    const hold = () => { held = new Promise<void>((resolve) => { release = resolve; }); };
    hold();
    vi.spyOn(mock, "request").mockImplementation(async (call) => {
      if (call.method === "apply_status") await held;
      return request(call);
    });
    // The first read has nothing to show yet: 확인 중.
    const { result } = renderHook(useExportScreen, { wrapper });
    await tick(0);
    expect(result.current.view?.apply).toMatchObject({ status: null, checking: true });
    await perform(release);
    expect(result.current.view?.apply.checking).toBe(false);
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    hold();
    await tick();
    expect(session.host.getSnapshot().applyChecking).toBe(true);
    expect(result.current.view?.apply.checking).toBe(false);
    await perform(release);
    hold();
    await act(async () => result.current.actions.refreshApplyStatus());
    expect(result.current.view?.apply.checking).toBe(true);
    await perform(release);
    expect(result.current.view?.apply.checking).toBe(false);
  });

  it("skips ticks and visibility refreshes while another status request is in flight", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    const request = mock.request.bind(mock);
    let release!: () => void;
    const pending = new Promise<void>((resolve) => { release = resolve; });
    let inFlightReads = 0;
    vi.spyOn(mock, "request").mockImplementation(async (call) => {
      if (call.method === "apply_status") { inFlightReads++; await pending; }
      return request(call);
    });
    await act(async () => result.current.actions.refreshApplyStatus());
    await tick(9000);
    await act(async () => document.dispatchEvent(new Event("visibilitychange")));
    expect(inFlightReads).toBe(1);
    await perform(release);
    await tick();
    expect(inFlightReads).toBe(2);
  });
});

describe("useExportScreen 관리", () => {
  const applySets = () => mock.calls.flatMap((call) => (call.method === "apply_settings_set" ? [call.params] : []));
  async function withResult() {
    await session.call({ method: "calibrate", params: { settings: null, subs_only: false } });
    mock.drain(); await session.stores.results.load(); await session.settled();
    mock.calls.length = 0;
  }

  it("writes 관리 into the whole ApplySettings, picks camilladsp.exe into it, and keeps it through other changes", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    expect(applySets()).toEqual([{ camilla: { level: "manage", address: "127.0.0.1:1234" }, eqapo: { level: "files" } }]);
    expect(result.current.view?.apply.settings.camilla.level).toBe("manage");
    // 관리 reads the status, which carries the service's state.
    expect(result.current.view?.apply.host).toMatchObject({ service: "not_installed", status: null, installing: false, stopping: false, failure: null });
    await perform(result.current.actions.pickCamillaExe);
    expect(mock.calls).toContainEqual({ method: "dialog_open_file", params: { kind: CAMILLA_EXE_FILE } });
    expect(applySets().at(-1)).toEqual({ camilla: { level: "manage", address: "127.0.0.1:1234", exe_path: fx.CAMILLA_EXE }, eqapo: { level: "files" } });
    expect(result.current.view?.apply.settings.camilla.exe_path).toBe(fx.CAMILLA_EXE);
    // Another level change and the address keep the executable.
    await perform(() => result.current.actions.setApplyLevel("eqapo", "manage"));
    await perform(() => result.current.actions.setCamillaAddress("127.0.0.1:1300"));
    await perform(result.current.actions.saveCamillaAddress);
    expect(applySets().at(-1)).toEqual({ camilla: { level: "manage", address: "127.0.0.1:1300", exe_path: fx.CAMILLA_EXE }, eqapo: { level: "manage" } });
    // A cancelled dialog changes nothing.
    const before = applySets().length;
    mock.queueDialog("dialog_open_file", null);
    await perform(result.current.actions.pickCamillaExe);
    expect(applySets()).toHaveLength(before);
  });

  it("keeps a typed executable as a draft, stores it trimmed, and stores none for an empty field", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    mock.calls.length = 0;
    await perform(() => result.current.actions.setCamillaExe("  D:/CamillaDSP/camilladsp.exe "));
    expect(result.current.view?.apply.exeDraft).toBe("  D:/CamillaDSP/camilladsp.exe ");
    expect(applySets()).toEqual([]);
    await perform(result.current.actions.saveCamillaExe);
    expect(applySets()).toEqual([{ camilla: { level: "manage", address: "127.0.0.1:1234", exe_path: "D:/CamillaDSP/camilladsp.exe" }, eqapo: { level: "files" } }]);
    expect(result.current.view?.apply.exeDraft).toBeNull();
    // Typing the stored path back is no draft; leaving the field unchanged stores nothing.
    await perform(() => result.current.actions.setCamillaExe("D:/CamillaDSP/camilladsp.exe"));
    expect(result.current.view?.apply.exeDraft).toBeNull();
    await perform(result.current.actions.saveCamillaExe);
    expect(applySets()).toHaveLength(1);
    // Emptied: the setting goes.
    await perform(() => result.current.actions.setCamillaExe(""));
    await perform(result.current.actions.saveCamillaExe);
    expect(applySets().at(-1)).toEqual({ camilla: { level: "manage", address: "127.0.0.1:1234" }, eqapo: { level: "files" } });
    expect(result.current.view?.apply.settings.camilla.exe_path).toBeUndefined();
  });

  it("installs the service from a row, then 관리 시작 stores a typed executable, applies and hands over, and 관리 끄기 lets go", async () => {
    await withResult();
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    await perform(() => result.current.actions.setCamillaExe(fx.CAMILLA_EXE));
    expect(applySets().at(-1)?.camilla.exe_path).toBeUndefined();
    mock.calls.length = 0;
    await perform(() => result.current.actions.installHost("camilla"));
    expect(mock.calls.map((call) => call.method)).toEqual(["host_install", "apply_status"]);
    expect(result.current.view?.apply.host).toMatchObject({ service: "running", status: fx.hostIdle, installing: false, failure: null });
    // The service cannot run CamillaDSP on file placeholders either.
    expect(canApply(result.current.view!, "camilla")).toBe(false);
    await perform(() => result.current.actions.setCamillaDevices(camillaDevices));
    expect(canApply(result.current.view!, "camilla")).toBe(true);
    mock.calls.length = 0;
    await perform(result.current.actions.applyCamilla);
    const methods = mock.calls.map((call) => call.method);
    // The typed executable is stored before the apply starts.
    expect(methods.indexOf("apply_settings_set")).toBeLessThan(methods.indexOf("apply_camilla"));
    expect(applySets().at(-1)?.camilla.exe_path).toBe(fx.CAMILLA_EXE);
    expect(result.current.view?.apply.applying).toBe("camilla");
    await perform(mock.drain);
    // No CamillaDSP answered: the design went to the service, which starts CamillaDSP with it.
    expect(result.current.view?.apply.runs.camilla).toMatchObject({ status: "applied", handedOver: true });
    expect(result.current.view?.apply.host.status).toMatchObject({ managed: { camilla: { exe_path: fx.CAMILLA_EXE } }, camilla: { state: { kind: "running" }, pid: 4812 } });
    mock.calls.length = 0;
    await perform(() => result.current.actions.stopManaging("camilla"));
    expect(mock.calls.map((call) => call.method)).toEqual(["host_stop_managing", "apply_status"]);
    expect(result.current.view?.apply.host.status).toMatchObject({ managed: {}, camilla: { state: { kind: "stopped" } } });
    expect(result.current.view?.apply.host.stopping).toBe(false);
  });

  it("keeps a failed host action in the row it came from, without the global notice", async () => {
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("eqapo", "manage"));
    mock.failNext("host_install", "apply_failed", "elevated install exited with exit code: 0xffffffff");
    await perform(() => result.current.actions.installHost("eqapo"));
    expect(result.current.view?.apply.host).toMatchObject({ service: "not_installed", installing: false, failure: { action: "install", target: "eqapo", error: { code: "apply_failed" } } });
    expect(session.errors.getSnapshot()).toBeNull();
    // The next try clears it.
    await perform(() => result.current.actions.installHost("eqapo"));
    expect(result.current.view?.apply.host).toMatchObject({ service: "running", failure: null });
    // 관리 끄기 that cannot reach the service says so in its row too.
    await perform(() => mock.request({ method: "host_uninstall" }));
    await perform(() => result.current.actions.stopManaging("eqapo"));
    expect(result.current.view?.apply.host.failure).toMatchObject({ action: "stop", target: "eqapo" });
    expect(session.errors.getSnapshot()).toBeNull();
  });

  /** The sentence under a target's button after its last apply, or null when there is none. */
  function outcome({ current: { view, actions } }: { current: ReturnType<typeof useExportScreen> }, target: "camilla" | "eqapo"): string | null {
    const run = view!.apply.runs[target];
    if (!run) return null;
    const { container, unmount } = renderWith(<ApplyOutcome target={target} run={run} view={view!} actions={actions} />);
    const text = container.querySelector(".export-outcome__text")?.textContent ?? "";
    unmount();
    return text;
  }

  it.each([["camilla", "CamillaDSP 적용 완료"], ["eqapo", "Equalizer APO 적용 완료"]] as const)("does not say that the service keeps %s when only the level went up to 관리 after the apply", async (target, applied) => {
    await withResult();
    mock.setApplyStatus({ ...fx.applyStatus, eqapo: fx.eqapoXt, host: "running", host_status: fx.hostIdle });
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel(target, "apply"));
    if (target === "camilla") await perform(() => result.current.actions.setCamillaDevices(camillaDevices));
    await perform(target === "camilla" ? result.current.actions.applyCamilla : result.current.actions.applyEqapo);
    await perform(mock.drain);
    expect(outcome(result, target)).toBe(applied);
    await perform(() => result.current.actions.setApplyLevel(target, "manage"));
    expect(result.current.view?.apply.host.status?.managed).toEqual({});
    expect(outcome(result, target)).toBe(applied);
  });

  it("ends the claim that the service keeps the design once it lets go: CamillaDSP's run goes, Equalizer APO's line stays applied", async () => {
    await withResult();
    mock.setApplyStatus({ ...fx.applyStatus, eqapo: fx.eqapoXt, host: "running", host_status: fx.hostIdle });
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    await perform(() => result.current.actions.setApplyLevel("eqapo", "manage"));
    await perform(() => result.current.actions.setCamillaExe(fx.CAMILLA_EXE));
    await perform(() => result.current.actions.setCamillaDevices(camillaDevices));
    const manage = async () => {
      await perform(result.current.actions.applyCamilla); await perform(mock.drain);
      await perform(result.current.actions.applyEqapo); await perform(mock.drain);
      expect(outcome(result, "camilla")).toContain("서비스가 이 설계로 CamillaDSP를 시작합니다.");
      expect(outcome(result, "eqapo")).toContain("서비스가 다시 넣습니다.");
    };
    await manage();
    // A service that does not answer says nothing about its targets.
    mock.failNext("apply_status", "internal", "no answer");
    await perform(result.current.actions.refreshApplyStatus);
    expect(outcome(result, "camilla")).toContain("서비스가");
    // 관리 끄기 lets go of both.
    await perform(() => result.current.actions.stopManaging("camilla"));
    expect(outcome(result, "camilla")).toBeNull();
    expect(outcome(result, "eqapo")).toBe("Equalizer APO 적용 완료");
    // So does a level below 관리, for its target only.
    await manage();
    await perform(() => result.current.actions.setApplyLevel("camilla", "apply"));
    expect(outcome(result, "camilla")).toBeNull();
    expect(outcome(result, "eqapo")).toContain("서비스가 다시 넣습니다.");
  });

  it("reads the status again once a target left 관리, so the row stops showing it managed (TD-291)", async () => {
    mock.setApplyStatus({ ...fx.applyStatus, host: "running", host_status: fx.hostManaging });
    const { result } = renderHook(useExportScreen, { wrapper });
    await perform(() => result.current.actions.setApplyLevel("camilla", "manage"));
    expect(result.current.view?.apply.host.status?.managed.camilla).toBeDefined();
    await perform(() => result.current.actions.setApplyLevel("camilla", "files"));
    expect(result.current.view?.apply.host.status?.managed).toEqual({ eqapo: fx.managedEqapo });
  });
});
