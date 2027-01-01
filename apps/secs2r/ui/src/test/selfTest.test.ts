// @vitest-environment happy-dom
// The driver of the installers' self-test (apps/secs2r/src/self_test.js) runs
// only inside a packaged app, where a dropped recording comes by chance. Here
// it runs against a fake app whose level check bursts fail on demand.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const DRIVER = readFileSync(join(import.meta.dirname, "../../../src/self_test.js"), "utf8");
const DEVICE = "BlackHole 2ch";

type Params = Record<string, unknown>;
type Report = {
  ok: boolean;
  error: string | null;
  facts: { audio: { levels: Record<string, number>; retries: { stage: string; attempt: number; error: string }[] } };
};

/** Runs the driver. Each burst takes the next entry of `bursts`: an error code fails it, `null` records it. */
async function selfTest(bursts: (string | null)[]) {
  const callbacks: ((frame: unknown) => void)[] = [];
  const jobs: { job: number; status: string }[] = [];
  const levels: Record<string, number> = {};
  let config: Params = {};
  let monitor = { job: 0, send: (_message: unknown) => {} };
  let monitors = 0;
  let report: Report | undefined;
  const start = (status: string) => {
    jobs.push({ job: jobs.length + 1, status });
    return { job: jobs.length };
  };
  const answer = (method: string, params: Params, events?: string): unknown => {
    switch (method) {
      case "measure_methods":
        return { methods: ["mock", "native"], native_devices: [{ id: DEVICE, name: DEVICE, input_channels: 2, output_channels: 2 }], native_error: null };
      case "measure_configure":
        config = params;
        return null;
      case "measure_config_get":
        return { ...config, roles: ["L", "R"], sample_rate: 48000 };
      case "measure_position":
      case "calibrate":
      case "export":
        return start("succeeded");
      case "results":
        return { calibration: { stale: false, sub_roles: [], verdict: {} } };
      case "jobs":
        return structuredClone(jobs);
      case "level_monitor_start": {
        if (jobs.some((entry) => entry.status === "running")) throw new Error("a level monitor is already running");
        const { job } = start("running");
        const callback = callbacks[Number(events?.split(":")[1])];
        monitor = { job, send: (message) => callback?.({ message }) };
        monitors += 1;
        for (let i = 0; i < 5; i += 1) monitor.send({ event: "meter", job });
        return { job };
      }
      case "level_play": {
        const code = bursts.shift();
        if (code === undefined) throw new Error("an unexpected burst");
        const role = String(params.role);
        if (code === null) levels[role] = -20;
        monitor.send({
          event: "log", job: monitor.job, code: "level_play_end",
          params: code === null ? { role, outcome: "done" } : { role, outcome: "failed", error_code: code, detail: "timestamp gap" },
        });
        return null;
      }
      case "level_monitor_stop":
        for (const entry of jobs) if (entry.job === monitor.job) entry.status = "cancelled";
        return null;
      case "levels_get":
        return { levels: { ...levels } };
      case "measurement_records":
        return { records: [{ position: 1, done: true, roles: ["L", "R"], sources: { L: "measured", R: "measured" } }] };
      default:
        return {};
    }
  };
  vi.stubGlobal("__TAURI_INTERNALS__", {
    transformCallback: (callback: (frame: unknown) => void) => callbacks.push(callback) - 1,
    invoke: async (command: string, args: { request: { method: string; params?: Params }; events?: string; report: Report }) => {
      if (command === "secs_self_test_report") {
        report = args.report;
        return null;
      }
      return { ok: true, data: { data: answer(args.request.method, args.request.params ?? {}, args.events) } };
    },
  });
  const source = DRIVER
    .replace("__SECS2R_SELF_TEST_WORK__", JSON.stringify("/work"))
    .replace("__SECS2R_SELF_TEST_AUDIO__", JSON.stringify(DEVICE));
  new Function(source)();
  await vi.advanceTimersByTimeAsync(200_000);
  if (!report) throw new Error("the driver sent no report");
  return { report, monitors, running: jobs.filter((entry) => entry.status === "running").length };
}

beforeEach(() => {
  vi.useFakeTimers();
  document.body.innerHTML = '<div id="root"><p></p></div>';
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("passes without a retry when every burst is recorded", async () => {
  const { report, monitors, running } = await selfTest([null, null]);
  expect(report.error).toBeNull();
  expect(report.ok).toBe(true);
  expect(report.facts.audio.retries).toEqual([]);
  expect({ monitors, running }).toEqual({ monitors: 2, running: 0 });
});

it("plays the level check again after a failed recording left the monitor running", async () => {
  const { report, monitors, running } = await selfTest([null, "recording_failed", null]);
  expect(report.error).toBeNull();
  expect(report.ok).toBe(true);
  expect(report.facts.audio.levels).toEqual({ L: -20, R: -20 });
  expect(report.facts.audio.retries).toEqual([
    { stage: "level_R", attempt: 1, error: expect.stringContaining("recording_failed") },
  ]);
  expect({ monitors, running }).toEqual({ monitors: 3, running: 0 });
});

it("fails after three failed recordings, naming the cause", async () => {
  const { report } = await selfTest([null, "recording_failed", "recording_failed", "recording_failed"]);
  expect(report.ok).toBe(false);
  expect(report.error).toContain("level_play: R failed");
  expect(report.error).toContain("recording_failed");
  expect(report.facts.audio.retries).toHaveLength(2);
});

it("does not play again after a failure that is not a recording's", async () => {
  const { report, monitors } = await selfTest([null, "device_unavailable"]);
  expect(report.ok).toBe(false);
  expect(report.error).toContain("device_unavailable");
  expect(report.facts.audio.retries).toEqual([]);
  expect(monitors).toBe(2);
});
