// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import { App } from "../App";
import { LOGOS } from "../app/logo";
import { translate } from "../i18n";
import { createMockService } from "../ipc/mock";
import { cpuComputeReport, gpuComputeStatus, resultsSummary } from "../ipc/fixtures";
import type { ResultsSummary } from "../ipc/bindings/ResultsSummary";
import { installFakeCanvas } from "../test/canvas";

beforeAll(() => installFakeCanvas());
afterEach(cleanup);
const ui = (id: string) => {
  const node = document.querySelector<HTMLElement>(`[data-ui="${id}"]`);
  if (!node) throw new Error(`missing ${id}`);
  return node;
};

it("walks a non-tutorial sample project through mock measurements, calibration and a real export call", async () => {
  const mock = createMockService({ project: null, tickMs: 0 });
  const rendered = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="project.new"]')).not.toBeNull());
    fireEvent.click(screen.getByRole("radio", { name: "데모 방" }));
    fireEvent.click(ui("project.new.create"));
    await waitFor(() => expect(mock.calls.some((r) => r.method === "project_new" && r.params.sample && !r.params.tutorial)).toBe(true));
    await waitFor(() => expect(document.querySelector('[data-ui="project.new"]')).toBeNull());
    // The sample starts at one position; choose the room's full nine-position plan.
    fireEvent.click(ui("system.arrangement.9"));
    await waitFor(() => expect(mock.calls.some((r) => r.method === "layout_set" && r.params.count === 9)).toBe(true));
    fireEvent.click(ui("frame.rail.connect"));
    await waitFor(() => expect(document.querySelector('[data-ui="connect.method"]')).not.toBeNull());
    fireEvent.click(ui("connect.method.mock"));
    await waitFor(() => expect(mock.calls.some((r) => r.method === "measure_configure" && r.params.method === "mock")).toBe(true));
    fireEvent.click(ui("frame.rail.measure"));
    await waitFor(() => expect(document.querySelector('[data-ui="measure.position.start"]')).not.toBeNull());
    const methods = await mock.request({ method: "measure_methods" });
    for (const position of methods.mock_positions) {
      await waitFor(() => expect(ui("measure.position.start").hasAttribute("disabled")).toBe(false));
      fireEvent.click(ui("measure.position.start"));
      await waitFor(() => expect(mock.calls.some((r) => r.method === "measure_position" && r.params.position === position)).toBe(true));
      await act(async () => { mock.drain(); });
      await waitFor(() => expect(document.querySelector(`[data-ui="measure.positions.${position}"]`)).not.toBeNull());
    }
    await waitFor(() => expect(document.querySelector('[data-ui="measure.next"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.calibrate"));
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.compute"]')).not.toBeNull());
    fireEvent.click(ui("calibrate.compute"));
    await waitFor(() => expect(mock.calls.some((r) => r.method === "recommend_xo")).toBe(true));
    await act(async () => { mock.drain(); });
    await waitFor(() => expect(mock.calls.some((r) => r.method === "calibrate")).toBe(true));
    await act(async () => { mock.drain(); });
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.verdict"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.export"));
    await waitFor(() => expect(document.querySelector('[data-ui="export.run.camilla_dsp"]')).not.toBeNull());
    fireEvent.click(ui("export.run.camilla_dsp"));
    await waitFor(() => expect(mock.calls.some((r) => r.method === "export")).toBe(true));
    await act(async () => { mock.drain(); });
    await waitFor(() => expect(mock.calls.some((r) => r.method === "open_folder")).toBe(true));
    expect(mock.calls.filter((r) => ["project_new", "measure_position", "recommend_xo", "calibrate", "export"].includes(r.method)).map((r) => r.method))
      .toEqual(["project_new", ...methods.mock_positions.map(() => "measure_position"), "recommend_xo", "calibrate", "export"]);
    expect(mock.calls.some((r) => r.method === "sample_load")).toBe(false);
    expect(mock.calls.find((r) => r.method === "export")).toEqual({ method: "export", params: { kind: "camilla_dsp", folder: "" } });
  } finally { rendered.unmount(); mock.dispose(); }
  // The whole flow renders the App through four steps; on a loaded runner it
  // can exceed the default 5 s, so it gets a wider bound rather than a retry.
}, 30_000);

it("shows cancel_requested in both the measure view and tray when the measure screen cancels (TD-72)", async () => {
  const mock = createMockService({ tickMs: 0 });
  await mock.request({ method: "measure_configure", params: {
    method: "mock", input_device: null, output_device: null, input_channel: null, output_channels: [], sweep_length: null, repetitions: null,
    sweep_level_dbfs: null, timing: null, loopback_input_channel: null, timing_ref_output: null, share_mode: null,
  } });
  const rendered = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.rail.measure"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.measure"));
    await waitFor(() => expect(document.querySelector('[data-ui="measure.position.start"]')).not.toBeNull());
    fireEvent.click(ui("measure.position.start"));
    await waitFor(() => expect(document.querySelector('[data-ui="measure.cancel"]')).not.toBeNull());
    expect(ui("jobs.cancel.measure").textContent).toBe("취소");
    await act(async () => { fireEvent.click(ui("measure.cancel")); });
    expect(mock.calls.filter((call) => call.method === "job_cancel")).toHaveLength(1);
    expect.soft(ui("measure.cancel").hasAttribute("disabled")).toBe(true);
    expect.soft(ui("measure.status").textContent).toContain("취소 중");
    expect.soft(ui("jobs.cancel.measure").textContent).toBe("취소하는 중");
    await act(async () => { mock.tick(); });
    expect(document.querySelector('[data-ui="measure.run"]')).toBeNull();
    expect(document.querySelector('[data-ui="jobs.job.measure"]')).toBeNull();
  } finally { rendered.unmount(); mock.dispose(); }
});

it("keeps the chosen logo in the app settings and shows it again on the next start", async () => {
  const mock = createMockService({ project: null, tickMs: 0 });
  const logo = () => ui("frame.logo").getAttribute("src");
  const first = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.logo"]')).not.toBeNull());
    expect(logo()).toBe(LOGOS.expert);
    fireEvent.click(ui("frame.settings"));
    expect(ui("frame.settings.logo.expert").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(ui("frame.settings.logo.civilian"));
    await waitFor(() => expect(mock.calls.some((r) => r.method === "app_settings_set" && r.params.settings.icon === "civilian")).toBe(true));
    // A display choice shows once the service has accepted it (TD-68).
    await waitFor(() => expect(logo()).toBe(LOGOS.civilian));
  } finally { first.unmount(); }
  const second = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.logo"]')).not.toBeNull());
    expect(logo()).toBe(LOGOS.civilian);
  } finally { second.unmount(); mock.dispose(); }
});

it("keeps the chosen skin in the app settings and applies it again on the next start", async () => {
  const mock = createMockService({ project: null, tickMs: 0 });
  const first = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.settings"]')).not.toBeNull());
    expect(document.documentElement.hasAttribute("data-skin")).toBe(false);
    fireEvent.click(ui("frame.settings"));
    expect(ui("frame.settings.skin.default").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(ui("frame.settings.skin.rack"));
    await waitFor(() => expect(mock.calls.some((r) => r.method === "app_settings_set" && r.params.settings.skin === "rack")).toBe(true));
    await waitFor(() => expect(document.documentElement.dataset.skin).toBe("rack"));
  } finally { first.unmount(); delete document.documentElement.dataset.skin; }
  const second = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.settings"]')).not.toBeNull());
    expect(document.documentElement.dataset.skin).toBe("rack");
  } finally { second.unmount(); mock.dispose(); delete document.documentElement.dataset.skin; }
});

it("keeps the compute choice when the theme changes while that choice is being saved (TD-68)", async () => {
  const mock = createMockService({ tickMs: 0 });
  await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_on", on: true } } });
  await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_fir", on: true } } });
  const original = mock.request;
  let release!: () => void;
  let entered!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  const reached = new Promise<void>((resolve) => { entered = resolve; });
  let writes = 0;
  // The service stores the compute choice at once; only its answer is late.
  const slow = vi.spyOn(mock, "request").mockImplementation(async (request) => {
    const data = await original(request);
    if (request.method === "app_settings_set" && ++writes === 1) { entered(); await held; }
    return data;
  });
  const rendered = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.rail.calibrate"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.calibrate"));
    await waitFor(() => expect((ui("calibrate.compute.preference") as HTMLSelectElement).disabled).toBe(false));
    fireEvent.change(ui("calibrate.compute.preference"), { target: { value: "cpu" } });
    await act(async () => { await reached; });
    fireEvent.click(ui("frame.settings"));
    fireEvent.click(ui("frame.settings.theme.dark"));
    await act(async () => { release(); });
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe("dark"));
    expect(await original({ method: "app_settings_get" })).toMatchObject({ compute: "cpu", theme: "dark" });
  } finally { release(); rendered.unmount(); slow.mockRestore(); mock.dispose(); delete document.documentElement.dataset.theme; }
});

it("applies the saved matrix skin on startup before any user action", async () => {
  const mock = createMockService({ project: null, tickMs: 0 });
  const settings = await mock.request({ method: "app_settings_get" });
  await mock.request({ method: "app_settings_set", params: { settings: { ...settings, skin: "matrix" } } });
  mock.calls.length = 0;
  delete document.documentElement.dataset.skin;
  const rendered = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.settings"]')).not.toBeNull());
    expect(document.documentElement.dataset.skin).toBe("matrix");
    expect(mock.calls.some((r) => r.method === "app_settings_set")).toBe(false);
  } finally { rendered.unmount(); mock.dispose(); delete document.documentElement.dataset.skin; }
});

it("keeps all modes, local device sharing and project values unchanged when either logo is selected", async () => {
  const mock = createMockService({ tickMs: 0 });
  const rendered = render(<App ipc={mock} />);
  const values = async () => ({
    project: await mock.request({ method: "project_info" }),
    config: await mock.request({ method: "config_get" }),
    measurement: await mock.request({ method: "measure_config_get" }),
    correction: await mock.request({ method: "calibration_settings_get" }),
  });
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.rail.connect"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.connect"));
    fireEvent.click(ui("connect.method.native"));
    await waitFor(() => expect(document.querySelector('[data-ui="connect.devices.details"]')).not.toBeNull());
    fireEvent.click(ui("connect.devices.details"));
    fireEvent.click(ui("connect.share_mode.shared"));
    await waitFor(() => expect(mock.calls.some((call) => call.method === "measure_configure" && call.params.share_mode === "shared")).toBe(true));
    fireEvent.click(ui("frame.rail.calibrate"));
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.mode.ultra"]')).not.toBeNull());
    fireEvent.click(ui("calibrate.mode.ultra"));
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.mode.ultra_ms"]')).not.toBeNull());
    const before = await values();
    const mutating = () => mock.calls.filter((call) => ["measure_configure", "calibration_settings_edit", "config_set_speaker", "config_apply_preset"].includes(call.method)).length;
    const writes = mutating();
    for (const icon of ["civilian", "expert"] as const) {
      fireEvent.click(ui("frame.settings"));
      expect(document.querySelector('[data-ui="frame.settings.expert"]')).toBeNull();
      fireEvent.click(ui(`frame.settings.logo.${icon}`));
      await waitFor(() => expect(ui("frame.logo").getAttribute("src")).toBe(LOGOS[icon]));
      fireEvent.click(ui("frame.settings"));
      for (const mode of ["zero", "mixed", "linear", "ultra"]) expect(document.querySelector(`[data-ui="calibrate.mode.${mode}"]`)).not.toBeNull();
      expect(ui("calibrate.mode.ultra").getAttribute("aria-checked")).toBe("true");
      expect((ui("calibrate.mode.ultra_ms") as HTMLInputElement).value).toBe(String(before.correction.ultra_ms));
      fireEvent.click(ui("frame.rail.connect"));
      await waitFor(() => expect(document.querySelector('[data-ui="connect.share_mode.shared"]')).not.toBeNull());
      expect(ui("connect.share_mode.shared").getAttribute("aria-checked")).toBe("true");
      expect(await values()).toEqual(before);
      expect(mutating()).toBe(writes);
      fireEvent.click(ui("frame.rail.calibrate"));
      await waitFor(() => expect(document.querySelector('[data-ui="calibrate.mode.ultra"]')).not.toBeNull());
    }
  } finally { rendered.unmount(); mock.dispose(); }
}, 15_000);

it("follows the display settings another client saved", async () => {
  const mock = createMockService({ tickMs: 0, project: null });
  let emit!: (method: string) => void;
  const rendered = render(<App ipc={{ ...mock, externalChanges: { subscribe: async (next) => { emit = next; return () => {}; } } }} />);
  const html = document.documentElement;
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.rail"]')).not.toBeNull());
    expect(html.lang).toBe("ko");
    expect(html.dataset.theme).toBeUndefined();
    const saved = await mock.request({ method: "app_settings_get" });
    await mock.request({ method: "app_settings_set", params: { settings: { ...saved, language: "en", theme: "dark", skin: "rack" } } });
    act(() => emit("app_settings_set"));
    await waitFor(() => expect(html.dataset.theme).toBe("dark"));
    expect(html.lang).toBe("en");
    expect(html.dataset.skin).toBe("rack");
    expect(ui("frame.rail").textContent).toContain(translate("en", "frame.step.calibrate"));
  } finally {
    rendered.unmount();
    mock.dispose();
    for (const key of ["theme", "skin"]) delete html.dataset[key];
  }
});

it("shows app-wide GPU fallback toast from Export, never re-shows on dismiss/step-switch/remount, resets timer on second fallback, and ignores historical fallbacks", async () => {
  // 1) Historical project with fallbacks: 1 NEVER shows a fallback toast on startup.
  const historicalResults: ResultsSummary = {
    ...resultsSummary,
    mimo: {
      ...resultsSummary.mimo!,
      compute: { ...cpuComputeReport, reason: "device_failure", fallbacks: 1 },
    },
  };
  const historicalMock = createMockService({ tickMs: 0, computeStatus: gpuComputeStatus, results: historicalResults });
  const historicalApp = render(<App ipc={historicalMock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.rail.calibrate"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.calibrate"));
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.verdict"]')).not.toBeNull());
    expect(document.querySelector('[data-ui="calibrate.compute.fallback_toast"]')).toBeNull();
  } finally {
    historicalApp.unmount();
    historicalMock.dispose();
  }

  // 2) Live device_failure fallback triggered from Export step (recalibrate) shows immediately in app-wide ToastRegion,
  //    updates computeStatus so Calibrate disables GPU, stays dismissed across step switches / remounts, and never re-shows on subsequent CPU runs.
  const mock = createMockService({ tickMs: 0, computeStatus: gpuComputeStatus });
  await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "xo_rec_include", on: false } } });
  await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_on", on: true } } });
  await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_fir", on: true } } });
  await mock.request({ method: "calibrate", params: { settings: null, subs_only: false, mimo: true } });
  mock.drain();
  await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mode", mode: "linear" } } });
  await mock.request({ method: "project_save", params: { path: "/projects/stale-fallback.secs" } });
  await mock.request({ method: "project_open", params: { path: "/projects/stale-fallback.secs" } });

  const rendered = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.rail.export"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.export"));
    await waitFor(() => expect(document.querySelector('[data-ui="export.tab.rew"]')).not.toBeNull());
    fireEvent.click(ui("export.tab.rew"));
    await waitFor(() => expect(document.querySelector('[data-ui="export.kind.before_after_mdat.recalibrate"]')).not.toBeNull());

    // Trigger recalibrate from Export while staying on Export with a real mock device_failure fallback.
    mock.failNextGpuFallback("device_failure");
    mock.calls.length = 0;
    fireEvent.click(ui("export.kind.before_after_mdat.recalibrate"));
    await waitFor(() => expect(mock.calls.some((call) => call.method === "calibrate")).toBe(true));
    await act(async () => { mock.drain(); });

    // App-wide toast appears immediately on Export without returning to Calibrate.
    await waitFor(() => expect(document.querySelector('.ui-toasts [data-ui="calibrate.compute.fallback_toast"]')).not.toBeNull());
    expect(ui("calibrate.compute.fallback_toast").textContent).toContain("GPU 사용 시 문제가 발생했습니다. CPU를 대신 사용합니다.");

    // Dismiss the toast, then switch to Calibrate and verify computeStatus updated and toast never re-shows on remount.
    fireEvent.click(ui("calibrate.compute.fallback_toast").querySelector<HTMLButtonElement>(".ui-toast__close")!);
    expect(document.querySelector('[data-ui="calibrate.compute.fallback_toast"]')).toBeNull();
    fireEvent.click(ui("frame.rail.calibrate"));
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.verdict"]')).not.toBeNull());
    expect(document.querySelector('[data-ui="calibrate.compute.fallback_toast"]')).toBeNull();
    expect((ui("calibrate.compute.preference").querySelector('option[value="gpu"]') as HTMLOptionElement).disabled).toBe(true);
    expect(document.querySelector(".calibrate-compute")?.textContent).toContain("GPU를 사용할 수 없어 CPU로 계산합니다. GPU를 사용하려면 드라이버를 확인한 뒤 앱을 다시 실행하십시오.");
    fireEvent.click(ui("frame.rail.export"));
    await waitFor(() => expect(document.querySelector('[data-ui="export.tabs"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.calibrate"));
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.verdict"]')).not.toBeNull());
    expect(document.querySelector('[data-ui="calibrate.compute.fallback_toast"]')).toBeNull();

    // A subsequent MIMO run now executes directly on CPU (fallbacks: 0) and must not re-open the fallback toast.
    mock.calls.length = 0;
    fireEvent.click(ui("calibrate.mimo.compute"));
    await waitFor(() => expect(mock.calls.some((call) => call.method === "mimo")).toBe(true));
    await act(async () => { mock.drain(); });
    await waitFor(() => expect(mock.calls.some((call) => call.method === "results")).toBe(true));
    expect(document.querySelector('[data-ui="calibrate.compute.fallback_toast"]')).toBeNull();

    // Switching compute preference to CPU after device_failure keeps GPU disabled while updating the hint to user_cpu.
    fireEvent.change(ui("calibrate.compute.preference"), { target: { value: "cpu" } });
    await waitFor(() => expect(document.querySelector(".calibrate-compute")?.textContent).toContain("저장된 CPU 선택을 사용합니다."));
    expect((ui("calibrate.compute.preference") as HTMLSelectElement).value).toBe("cpu");
    expect((ui("calibrate.compute.preference").querySelector('option[value="gpu"]') as HTMLOptionElement).disabled).toBe(true);
  } finally {
    rendered.unmount();
    mock.dispose();
  }

  // 3) Timer auto-dismiss and replacement on a second live fallback while the first toast is still open
  //    (insufficient_memory keeps GPU available so a follow-up device_failure fallback can fire and replace the timer).
  const timerMock = createMockService({ tickMs: 0, computeStatus: gpuComputeStatus });
  await timerMock.request({ method: "calibration_settings_edit", params: { edit: { kind: "xo_rec_include", on: false } } });
  await timerMock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_on", on: true } } });
  await timerMock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_fir", on: true } } });
  const timerApp = render(<App ipc={timerMock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.rail.calibrate"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.calibrate"));
    await waitFor(() => expect(document.querySelector(".calibrate-compute")).not.toBeNull());

    vi.useFakeTimers();
    try {
      timerMock.failNextGpuFallback("insufficient_memory");
      await act(async () => {
        fireEvent.click(ui("calibrate.compute"));
        await Promise.resolve();
      });
      await act(async () => {
        timerMock.drain();
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(document.querySelectorAll('[data-ui="calibrate.compute.fallback_toast"]')).toHaveLength(1);

      // Advance 4s (toast still visible), then trigger a second live fallback: replaces toast with a fresh 5s timer.
      await act(async () => { await vi.advanceTimersByTimeAsync(4000); });
      expect(document.querySelectorAll('[data-ui="calibrate.compute.fallback_toast"]')).toHaveLength(1);

      timerMock.failNextGpuFallback("device_failure");
      await act(async () => {
        fireEvent.click(ui("calibrate.mimo.compute"));
        await Promise.resolve();
      });
      await act(async () => {
        timerMock.drain();
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(document.querySelectorAll('[data-ui="calibrate.compute.fallback_toast"]')).toHaveLength(1);
      expect((ui("calibrate.compute.preference").querySelector('option[value="gpu"]') as HTMLOptionElement).disabled).toBe(true);

      // After 4 more seconds (8s total since first), the replaced toast is still visible; at +1s (5s since second) it auto-dismisses.
      await act(async () => { await vi.advanceTimersByTimeAsync(4000); });
      expect(document.querySelectorAll('[data-ui="calibrate.compute.fallback_toast"]')).toHaveLength(1);
      await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
      expect(document.querySelector('[data-ui="calibrate.compute.fallback_toast"]')).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  } finally {
    timerApp.unmount();
    timerMock.dispose();
  }
}, 20_000);

it("surfaces compute_unavailable error notice when recalibrating from Export with a blocked explicit GPU preference, and enforces mock IPC compute_unavailable contract", async () => {
  const mock = createMockService({ tickMs: 0, appSettings: { compute: "gpu" } });
  await mock.request({ method: "calibrate", params: { settings: null, subs_only: false, mimo: false } });
  mock.drain();
  await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_on", on: true } } });
  await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_fir", on: true } } });
  await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mode", mode: "linear" } } });
  // Direct mock IPC contract: both calibrate(mimo: true) and mimo reject with compute_unavailable when compute === "gpu" and GPU is unavailable.
  await expect(mock.request({ method: "calibrate", params: { settings: null, subs_only: false, mimo: true } }))
    .rejects.toMatchObject({ error: { code: "compute_unavailable", params: { reason: "no_device" } } });
  await expect(mock.request({ method: "mimo", params: { settings: null } }))
    .rejects.toMatchObject({ error: { code: "compute_unavailable", params: { reason: "no_device" } } });

  await mock.request({ method: "project_save", params: { path: "/projects/stale-blocked.secs" } });
  await mock.request({ method: "project_open", params: { path: "/projects/stale-blocked.secs" } });

  const rendered = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="frame.rail.export"]')).not.toBeNull());
    fireEvent.click(ui("frame.rail.export"));
    await waitFor(() => expect(document.querySelector('[data-ui="export.tab.rew"]')).not.toBeNull());
    fireEvent.click(ui("export.tab.rew"));
    await waitFor(() => expect(document.querySelector('[data-ui="export.kind.before_after_mdat.recalibrate"]')).not.toBeNull());

    mock.calls.length = 0;
    fireEvent.click(ui("export.kind.before_after_mdat.recalibrate"));
    await waitFor(() => expect(document.querySelector('[data-ui="app.error"]')).not.toBeNull());
    const notice = ui("app.error");
    expect(notice.textContent).toContain("선택한 GPU를 사용할 수 없습니다.");
    expect(notice.textContent).toContain("MIMO 설정에서 계산 장치를 자동 또는 CPU로 변경한 뒤 다시 계산하십시오.");
    expect(mock.calls.some((call) => call.method === "recommend_xo" || call.method === "calibrate")).toBe(false);

    // Turning FIR off in Calibrate hides ComputeControl, unblocks the buttons, and lets IIR calibrate complete on CPU; turning FIR back on restores saved "gpu" and re-blocks.
    fireEvent.click(ui("frame.rail.calibrate"));
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.mimo.fir"]')).not.toBeNull());
    expect((ui("calibrate.compute.preference") as HTMLSelectElement).value).toBe("gpu");
    expect((ui("calibrate.compute") as HTMLButtonElement).disabled).toBe(true);
    expect((ui("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(true);

    fireEvent.click(ui("calibrate.mimo.fir"));
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.compute"]')).not.toBeNull());
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.compute.preference"]')).toBeNull());
    expect((ui("calibrate.compute") as HTMLButtonElement).disabled).toBe(false);
    expect(document.querySelector('[data-ui="calibrate.compute.gpu_blocked"]')).toBeNull();

    mock.calls.length = 0;
    fireEvent.click(ui("calibrate.compute"));
    await waitFor(() => expect(mock.calls.some((call) => call.method === "recommend_xo" || call.method === "calibrate")).toBe(true));
    if (mock.calls.some((call) => call.method === "recommend_xo")) {
      await act(async () => { mock.drain(); });
      await waitFor(() => expect(mock.calls.some((call) => call.method === "calibrate")).toBe(true));
    }
    await act(async () => { mock.drain(); });
    await waitFor(() => expect(mock.busy()).toBe(false));
    await waitFor(() => expect((ui("calibrate.compute") as HTMLButtonElement).disabled).toBe(false));
    expect(document.querySelector('[data-ui="app.error"]')).toBeNull();
    expect((await mock.request({ method: "results" })).mimo).toMatchObject({
      kind: "iir",
      stale: false,
      compute: { requested: "gpu", backend: "cpu", reason: "iir_reference" },
    });

    fireEvent.click(ui("calibrate.mimo.fir"));
    await waitFor(() => expect(document.querySelector('[data-ui="calibrate.compute.preference"]')).not.toBeNull());
    expect((ui("calibrate.compute.preference") as HTMLSelectElement).value).toBe("gpu");
    expect((ui("calibrate.compute") as HTMLButtonElement).disabled).toBe(true);
    expect((ui("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(true);
  } finally {
    rendered.unmount();
    mock.dispose();
  }
}, 15_000);

it("a save that kept the user's own mdat says so at once and in the job history (TD-274)", async () => {
  const mock = createMockService({ tickMs: 0 });
  const rendered = render(<App ipc={mock} />);
  // The service's side mdat job: started by project_save, not by an export request.
  const sideJob = (job: number, path: string) => act(async () => {
    mock.events.emit({ event: "started", job, kind: "export" });
    mock.events.emit({ event: "log", job, code: "side_mdat_kept", params: { path } });
    mock.events.emit({ event: "finished", job, status: "succeeded", error: null,
      result: { kind: "export", data: { files: [], folder: "C:/rooms", stale: false, output_rate: 48000, notes: [{ code: "side_mdat_kept", params: { path } }] } } });
  });
  const toasts = () => document.querySelectorAll('.ui-toasts [data-ui="project.side_mdat_kept"]');
  const close = () => fireEvent.click(ui("project.side_mdat_kept").querySelector<HTMLButtonElement>(".ui-toast__close")!);
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="jobs.history.toggle"]')).not.toBeNull());
    await sideJob(901, "C:/rooms/living.mdat");
    await waitFor(() => expect(toasts()).toHaveLength(1));
    expect(toasts()[0]!.textContent).toContain("C:/rooms/living.mdat");
    fireEvent.click(ui("jobs.history.toggle"));
    expect(ui("jobs.history").textContent).toContain("C:/rooms/living.mdat");
    // The next saves leave the same file alone; only the history says it again.
    close();
    await sideJob(902, "C:/rooms/living.mdat");
    expect(toasts()).toHaveLength(0);
    expect(ui("jobs.history").textContent!.split("C:/rooms/living.mdat")).toHaveLength(3);
    // Saved under another name that is also taken: another file, so it is said again.
    await sideJob(903, "C:/rooms/cinema.mdat");
    await waitFor(() => expect(toasts()).toHaveLength(1));
  } finally { rendered.unmount(); mock.dispose(); }
});

it("says a save kept the user's mdat after 'save and continue' opened another project (TD-274)", async () => {
  const mock = createMockService({ project: null, tickMs: 0 });
  const rendered = render(<App ipc={mock} />);
  const job = 901, path = "C:/rooms/living.mdat";
  try {
    await waitFor(() => expect(document.querySelector('[data-ui="project.new"]')).not.toBeNull());
    // The save's job is still building the file when the next project opens.
    await act(async () => { mock.events.emit({ event: "started", job, kind: "export" }); });
    fireEvent.click(screen.getByRole("radio", { name: "데모 방" }));
    fireEvent.click(ui("project.new.create"));
    await waitFor(() => expect(document.querySelector('[data-ui="project.new"]')).toBeNull(), { timeout: 10_000 });
    await act(async () => { mock.events.emit({ event: "log", job, code: "side_mdat_kept", params: { path } }); });
    await waitFor(() => expect(ui("project.side_mdat_kept").textContent).toContain(path));
  } finally { rendered.unmount(); mock.dispose(); }
});
