import { configOf, resultFixture } from "./fixtures";
import { describe, expect, it } from "vitest";
import type { Request } from "./bindings/Request";
import type { UpdatePhase } from "./bindings/UpdatePhase";
import { SCALAR_EDITS } from "./bindings/rules";
import { createMockService, ipcError, updateStates, type MockService } from "./mock";
import { RECORDED, RECORDED_EDITS, RECORDED_EXPORTS, RECORDED_RESULTS, RECORDED_RESULT_LINES, RECORDED_UPDATE_TRANSITIONS, recordedEngineKey, correctionKey, recordedCalibration, RECORDED_XO, RECORDED_MIMO_REFUSALS, RECORDED_CALIBRATION_REFUSALS, RECORDED_DSP, RECORDED_DSP_EDITS } from "./recorded";
import { newProjectSettings } from "./fixtures";

// Each recorded file is replayed on the project crates/secs-service/tests/recorded.rs
// answered it on, and the mock must answer as recorded (ADR 0014, ADR 0052).

const created = (sample: boolean, preset = "2.0"): Request => ({ method: "project_new", params: { path: "/recorded.secs", preset, sub_count: sample ? 3 : 0, sample, tutorial: false } });

async function withMock(run: (mock: MockService) => Promise<void>) {
  const mock = createMockService({ tickMs: 0, project: null });
  try { await run(mock); } finally { mock.dispose(); }
}

const noInput = Object.entries(RECORDED).flatMap(([method, entries]) =>
  entries.map((entry) => [`${method} ${JSON.stringify(entry.params)}`, method, entry.params, entry.data] as const),
);

describe("recorded no-input responses", () => {
  it.each(noInput)("the mock answers %s as recorded", (_name, method, params, data) => withMock(async (mock) => {
    await mock.request(created(false));
    const request = (params === null ? { method } : { method, params }) as Request;
    expect(await mock.invoke("secs_call", { request })).toEqual({ ok: true, data: { method, data } });
  }));
});

describe("recorded configuration fixtures", () => {
  it.each(RECORDED.config_apply_preset)("rebuilds $params.preset as the service recorded it", ({ data }) => {
    const { config } = data;
    expect(configOf(config.preset, config.speakers, config.device)).toEqual(config);
  });
});

/** Inputs and opaque engine keys are supplied by the recorder, not a parallel case list. */
const RESULT_CASES = RECORDED_RESULTS.map((entry, index) => [entry.params.case, entry.params.edits, index] as const);

describe("recorded calibrations", () => {
  it("files every recorded case under its settings' key", () => {
    expect(RECORDED_RESULTS.map((entry) => entry.params.engine_key)).toEqual(RECORDED_RESULT_LINES.map((entry) => entry.params.engine_key));
    for (const entry of RECORDED_RESULTS) {
      expect(recordedEngineKey(entry.params.settings)).toBe(entry.params.engine_key);
      expect(recordedCalibration(entry.params.engine_key).results).toEqual(entry.data);
    }
  });

  it.each(RESULT_CASES)("the mock answers the %s calibration of the sample room as recorded", (_name, edits, index) => withMock(async (mock) => {
    await mock.request(created(true));
    await mock.request({ method: "sample_load", params: { positions: 9 } });
    mock.drain();
    for (const edit of edits) await mock.request({ method: "calibration_settings_edit", params: { edit } });
    const settings = await mock.request({ method: "calibration_settings_get" });
    expect(recordedEngineKey(settings)).toBe(RECORDED_RESULTS[index]!.params.engine_key);
    await mock.request({ method: "calibrate", params: { settings: null, subs_only: false } });
    mock.drain();
    expect(await mock.request({ method: "results" })).toEqual(RECORDED_RESULTS[index]!.data);
    expect(await mock.request({ method: "result_lines" })).toEqual(RECORDED_RESULT_LINES[index]!.data);
  }));

  it("answers a combination that was not recorded with the defaults' record, current or stale as this session's state says", () => withMock(async (mock) => {
    await mock.request(created(true));
    await mock.request({ method: "sample_load", params: { positions: 9 } });
    mock.drain();
    await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mode", mode: "linear" } } });
    expect(recordedEngineKey({ ...newProjectSettings, mode: "linear" })).toBe("");
    await mock.request({ method: "calibrate", params: { settings: null, subs_only: false } });
    mock.drain();
    expect(await mock.request({ method: "results" })).toEqual(RECORDED_RESULTS[0]!.data);
    await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "boost_max", db: 6 } } });
    const stale = RECORDED_RESULTS[0]!.data.calibration!;
    expect((await mock.request({ method: "results" })).calibration).toEqual({ ...stale, stale: true, stale_reason: "settings" });
    expect((await mock.request({ method: "result_lines" })).stale).toBe(true);
  }));
});

/** The recorded edits the scalar table decides, and every recorded refusal. */
const scalarKinds = new Set<string>(SCALAR_EDITS.map((rule) => rule.kind));
const edits = RECORDED_EDITS.filter((entry) => !entry.data.ok || scalarKinds.has(entry.params.edit.kind))
  .map((entry) => [JSON.stringify(entry.params.edit), entry.params.edit, entry.data] as const);

describe("recorded settings edits", () => {
  it.each(edits)("the mock answers %s on the sample room as recorded", (_name, edit, data) => withMock(async (mock) => {
    await mock.request(created(true, "7.1.4"));
    expect(await mock.invoke("secs_call", { request: { method: "calibration_settings_edit", params: { edit } } })).toEqual(data);
  }));
});

describe("recorded exports", () => {
  it.each(RECORDED_EXPORTS.map((entry) => [entry.params.kind, entry] as const))("the mock writes the %s export as recorded", (kind, entry) => withMock(async (mock) => {
    await mock.request(created(false));
    await mock.request({ method: "sample_load", params: { positions: 9 } });
    mock.drain();
    // The exports were recorded from a calibration of the 2.0 project: two mains, no subs.
    const calibration = RECORDED_RESULTS[0]!.data.calibration!;
    mock.setResults(resultFixture({ ...RECORDED_RESULTS[0]!.data, calibration: { ...calibration, main_roles: ["L", "R"], sub_roles: [] } }));
    const finished: unknown[] = [];
    mock.events.subscribe((event) => { if (event.event === "finished") finished.push(event.result); });
    const folder = `C:/recorded/${entry.data.folder}`;
    await mock.request({ method: "export", params: { kind, folder, ...(kind === "before_after_mdat" ? { mdat_scope: "all" } : {}) } });
    mock.drain();
    expect(finished).toEqual([{ kind: "export", data: { ...entry.data, folder, files: entry.data.files.map((file) => `${folder}/${file}`) } }]);
  }));
});

/** A phase of every kind, for the updater replay. */
const PHASES: Record<UpdatePhase["kind"], UpdatePhase> = {
  off: { kind: "off" }, idle: { kind: "idle" }, checking: { kind: "checking" }, up_to_date: { kind: "up_to_date" },
  available: updateStates.available.phase, downloading: updateStates.downloading.phase, ready: updateStates.readyOnExit.phase,
  installing: { kind: "installing", version: "1.2.0" }, portable: updateStates.portable.phase, failed: updateStates.failed.phase,
};

describe("recorded updater transitions", () => {
  it("covers every request in every phase", () => {
    const kinds = new Set(RECORDED_UPDATE_TRANSITIONS.map((entry) => entry.params.phase));
    for (const method of ["app_settings_set", "update_check", "update_download", "update_restart", "update_notice_dismiss"] as const) {
      for (const kind of kinds) expect(RECORDED_UPDATE_TRANSITIONS.some((entry) => entry.params.method === method && entry.params.phase === kind), `${method} ${kind}`).toBe(true);
    }
  });

  it.each(RECORDED_UPDATE_TRANSITIONS.map((entry) => [`${entry.params.method} (${entry.params.policy}, ${entry.params.phase})`, entry] as const))("the mock answers %s as recorded", (_name, entry) => withMock(async (mock) => {
    const { method, policy, phase } = entry.params;
    // app_settings_set records the policy chosen; the updater starts in another one.
    mock.setUpdateStatus({ ...updateStates.upToDate, policy: method !== "app_settings_set" ? policy : policy === "auto" ? "notify" : "auto", phase: PHASES[phase] });
    const request: Request = method === "app_settings_set"
      ? { method, params: { settings: { ...await mock.request({ method: "app_settings_get" }), updates: policy } } }
      : { method };
    const answer = await mock.invoke("secs_call", { request });
    if ("error" in entry.data) {
      expect(answer).toMatchObject({ ok: false, error: entry.data.error });
      expect((await mock.request({ method: "update_status" })).phase).toEqual(PHASES[phase]);
    } else {
      expect(answer).toMatchObject({ ok: true });
      expect(await mock.request({ method: "update_status" })).toMatchObject({ policy: entry.data.policy, phase: { kind: entry.data.phase } });
    }
  }));
});


describe("recorded XO recommendation", () => {
  it.each(RECORDED_XO)("returns the recorded job result and stores its recommendation", (entry) => withMock(async (mock) => {
    await mock.request(created(true));
    await mock.request({ method: "calibration_settings_set", params: { settings: entry.params.settings } });
    const finished: unknown[] = [];
    mock.events.subscribe((event) => { if (event.event === "finished") finished.push(event.result); });
    await mock.request({ method: "recommend_xo" }); mock.drain();
    expect(finished).toEqual([entry.data.result]);
    const settings = await mock.request({ method: "calibration_settings_get" });
    expect(settings.xo_rec).toEqual(entry.data.settings.xo_rec);
    expect(settings.xo_rec_key).toEqual(entry.data.settings.xo_rec_key);
  }));
});

describe("recorded prerequisite refusals", () => {
  it.each(RECORDED_MIMO_REFUSALS)("returns the recorded MIMO refusal for $params", (entry) => withMock(async (mock) => {
    await mock.request(created(true));
    await mock.request({ method: "sample_load", params: { positions: entry.params.positions ?? 3 } }); mock.drain();
    await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_on", on: entry.params.enabled ?? true } } });
    if (entry.params.live !== false && entry.params.enabled !== false && entry.params.positions === undefined) {
      await mock.request({ method: "calibrate", params: { settings: null, subs_only: false } }); mock.drain();
    }
    if (entry.params.stale) await mock.request({ method: "target_apply_preset", params: { preset: "flat" } });
    const settings = await mock.request({ method: "calibration_settings_get" });
    const override = entry.params.matches === false ? { ...settings, boost_max_db: 4 } : null;
    expect(await mock.invoke("secs_call", { request: { method: "mimo", params: { settings: override } } })).toEqual({ ok: false, error: entry.data });
    expect(await mock.request({ method: "jobs" })).toEqual([]);
  }));

  it.each(RECORDED_CALIBRATION_REFUSALS)("finishes calibration with the recorded refusal for $params", (entry) => withMock(async (mock) => {
    await mock.request(created(true));
    await mock.request({ method: "sample_load", params: { positions: entry.params.positions } }); mock.drain();
    await mock.request({ method: "calibration_settings_edit", params: { edit: { kind: "rc_hi_basis", basis: "agreement" } } });
    const finished: unknown[] = [];
    mock.events.subscribe((event) => { if (event.event === "finished") finished.push(event.error); });
    await mock.request({ method: "calibrate", params: { settings: null, subs_only: false } }); mock.drain();
    expect(finished).toEqual([entry.data]);
  }));
});

describe("recorded DSP edits", () => {
  it.each(RECORDED_DSP)("selects $params.preset as recorded", (entry) => withMock(async (mock) => {
    await mock.request(created(false));
    expect(await mock.request({ method: "dsp_set", params: { preset: entry.params.preset, fields: null } })).toEqual(entry.data);
  }));

  it.each(RECORDED_DSP_EDITS)("replays $params.profile changes $params.changes", (entry) => withMock(async (mock) => {
    await mock.request(created(false));
    const before = await mock.request({ method: "dsp_set", params: { preset: entry.params.profile, fields: null } });
    const fields = { ...before.fields };
    for (const key of entry.params.changes) {
      if (key === "output_rate") fields.output_rate = "auto";
      else if (key === "output_rate_editable") fields.output_rate_editable = !fields.output_rate_editable;
      else fields[key]++;
    }
    mock.setResults(resultFixture({ ...RECORDED_RESULTS[0]!.data, calibration: { ...RECORDED_RESULTS[0]!.data.calibration!, stale: false } }));
    expect(await mock.invoke("secs_call", { request: { method: "dsp_set", params: { preset: null, fields } } })).toEqual(entry.data.answer);
    if (entry.data.answer.ok) expect((await mock.request({ method: "results" })).calibration?.stale).toBe(entry.data.stale);
  }));

  it("derives the window and resolution from the FIR taps and rate it returns", () => withMock(async (mock) => {
    // Sol review on PR #233: a custom profile that keeps 65,536 taps answered
    // with the custom preset's 2,048-tap window when it was saved unchanged.
    await mock.request(created(false));
    const camilla = await mock.request({ method: "dsp_set", params: { preset: "camilla", fields: null } });
    const fields = { ...camilla.fields, fir_taps: camilla.fields.fir_taps + 1 };
    const custom = await mock.request({ method: "dsp_set", params: { preset: null, fields } });
    const again = await mock.request({ method: "dsp_set", params: { preset: null, fields: custom.fields } });
    for (const answer of [custom, again]) {
      const rate = answer.fields.output_rate === "auto" ? 48000 : answer.fields.output_rate.fixed;
      expect(answer.window_ms).toBeCloseTo((answer.fields.fir_taps / rate) * 1000, 9);
      expect(answer.resolution_hz).toBeCloseTo(rate / answer.fields.fir_taps, 9);
    }
  }));

  it("refuses a preset sent together with fields, as the service does", () => withMock(async (mock) => {
    // Sol review on PR #233: the service's dsp_set takes exactly one of the
    // two and refuses both, so the mock must neither drop nor merge the fields.
    await mock.request(created(false));
    const before = await mock.request({ method: "dsp_set", params: { preset: "custom", fields: null } });
    const fields = { ...before.fields, output_rate: { fixed: 96000 } };
    expect(await mock.invoke("secs_call", { request: { method: "dsp_set", params: { preset: "custom", fields } } }))
      .toEqual({ ok: false, error: ipcError("invalid_request", "exactly one of preset or fields is required", { field: "dsp" }) });
    expect(await mock.invoke("secs_call", { request: { method: "dsp_set", params: { preset: null, fields: null } } }))
      .toEqual({ ok: false, error: ipcError("invalid_request", "exactly one of preset or fields is required", { field: "dsp" }) });
    expect(await mock.request({ method: "dsp_get" })).toEqual(before);
  }));
});

it("uses the generated projection for unrecorded boolean edits without formatting engine keys", () => {
  const before = RECORDED_RESULTS[0]!.params.settings;
  expect(correctionKey({ ...before, main_delay_off: !before.main_delay_off })).not.toBe(correctionKey(before));
  expect(recordedEngineKey({ ...before, main_delay_off: !before.main_delay_off })).toBe("");
});
