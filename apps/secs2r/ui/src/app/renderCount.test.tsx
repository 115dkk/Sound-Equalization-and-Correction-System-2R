// @vitest-environment happy-dom
// What a service event renders again (TD-176): `Shell` runs the five
// screens' hooks together, so a field that changes many times a second must
// not reach it.
import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "../App";
import { createMockService } from "../ipc/mock";
import * as calibrateHook from "../screens/calibrate/useCalibrateScreen";
import * as sessions from "../state/session";
import { isActiveJob } from "../state/jobRetention";
import { installFakeCanvas } from "../test/canvas";

beforeEach(() => installFakeCanvas());
afterEach(() => { cleanup(); vi.restoreAllMocks(); });
const ui = (id: string) => document.querySelector<HTMLElement>(`[data-ui="${id}"]`);

function capture() {
  const original = sessions.createSession;
  const captured: { session: sessions.Session | null } = { session: null };
  vi.spyOn(sessions, "createSession").mockImplementation((ipc) => (captured.session = original(ipc)));
  const hook = calibrateHook.useCalibrateScreen;
  const runs = { calibrate: 0 };
  vi.spyOn(calibrateHook, "useCalibrateScreen").mockImplementation((...args) => { runs.calibrate++; return hook(...args); });
  return { captured, runs };
}

it.each(["connect", "calibrate"] as const)("a burst of meter readings on %s does not run the calibrate screen's hook again", async (step) => {
  const mock = createMockService({ tickMs: 0 });
  await mock.request({ method: "measure_configure", params: { method: "mock", input_device: null, output_device: null,
    input_channel: null, output_channels: [], sweep_length: null, repetitions: null,
    sweep_level_dbfs: null, timing: null, loopback_input_channel: null, timing_ref_output: null, share_mode: null } });
  const { captured, runs } = capture();
  const rendered = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(ui(`frame.rail.${step}`)).not.toBeNull());
    fireEvent.click(ui(`frame.rail.${step}`)!);
    const session = captured.session!;
    await waitFor(() => expect(session.host.getSnapshot().current).toBe(step));
    // 연결·점검 starts the monitor itself; elsewhere the test starts it, as nothing in the app does.
    if (step === "calibrate") await act(() => session.monitor(true));
    await waitFor(() => expect(session.jobs.getSnapshot().jobs.some((job) => job.kind === "level_monitor" && isActiveJob(job.status))).toBe(true));
    await act(() => session.settled());
    const job = session.jobs.getSnapshot().jobs.find((job) => job.kind === "level_monitor" && isActiveJob(job.status))!.job;
    // The floating mic meter (Ctrl+M) draws the readings too.
    fireEvent.keyDown(window, { key: "m", code: "KeyM", ctrlKey: true });
    await waitFor(() => expect(ui("app.mic")).not.toBeNull());
    const before = runs.calibrate;
    for (let i = 0; i < 12; i++) {
      act(() => mock.events.emit({ event: "meter", job, rms_dbfs: -40 + i, peak_dbfs: -30 + i, spl_db: null, clipping: false }));
    }
    expect(runs.calibrate - before).toBe(0);
    // The meters still show each reading as it arrives.
    expect(ui("app.mic.meter")?.textContent).toContain("29.0");
    if (step === "connect") expect(ui("connect.mic.meter")?.textContent).toContain("29.0");
  } finally { rendered.unmount(); await captured.session?.monitor(false).catch(() => {}); mock.dispose(); }
});

it("the tray's one-second clock while a job runs does not run the calibrate screen's hook again", async () => {
  // The clock is stepped by hand; Testing Library's own waits keep the real timer.
  const clock: (() => void)[] = [];
  const real = window.setInterval.bind(window);
  vi.spyOn(window, "setInterval").mockImplementation(((handler: () => void, ms?: number) => (ms === 1000 ? clock.push(handler) : real(handler, ms))) as typeof window.setInterval);
  const mock = createMockService({ tickMs: 0 });
  const { captured, runs } = capture();
  const rendered = render(<App ipc={mock} />);
  try {
    await waitFor(() => expect(ui("frame.rail.calibrate")).not.toBeNull());
    const session = captured.session!;
    await act(async () => { await session.call({ method: "calibrate", params: { settings: null, subs_only: false } }); });
    await waitFor(() => expect(ui("jobs.job.calibrate")).not.toBeNull());
    await act(() => session.settled());
    const shown = ui("jobs.job.calibrate")!.textContent;
    const before = runs.calibrate;
    const later = Date.now() + 5_000;
    vi.spyOn(Date, "now").mockReturnValue(later);
    act(() => clock.forEach((tick) => tick()));
    expect(ui("jobs.job.calibrate")!.textContent).not.toBe(shown);
    expect(runs.calibrate - before).toBe(0);
  } finally { rendered.unmount(); mock.dispose(); }
});
