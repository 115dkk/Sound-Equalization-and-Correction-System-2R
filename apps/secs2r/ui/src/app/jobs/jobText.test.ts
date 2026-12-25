import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { isMessageKey, translate, type Locale } from "../../i18n";
import ko from "../../i18n/ko.json";
import en from "../../i18n/en.json";
import type { ErrorCode } from "../../ipc/bindings/ErrorCode";
import { JOB_STAGES, STAGE } from "../../ipc/bindings/rules";
import { ipcError } from "../../ipc/mock";
import { failureText } from "../../screens/export/apply";
import { JOB_NAME, WARNING_LOGS, errorText, isVisibleLog, logText, progressText, sizeProgressText, stageText } from "./jobText";

it("excludes calibration settings diagnostics without hiding unknown user notices", () => {
  expect(isVisibleLog("calibration_settings")).toBe(false);
  expect(isVisibleLog("future_notice")).toBe(true);
  expect(isVisibleLog("measurement_low_snr")).toBe(true);
});

it.each(["late", "silent"])("explains a %s recording in both languages", (reason) => {
  for (const locale of ["ko", "en"] as const) {
    const text = errorText((key, params) => translate(locale, key, params), ipcError("recording_failed", "raw", { reason }));
    expect(text.cause).toBe(translate(locale, `error.recording_failed.${reason}` as Parameters<typeof translate>[1]));
    if (reason === "silent") expect(text.next).toContain("macOS");
  }
});

const cases = [
  { reason: "measurement_sample_rate", params: { position: "3", role: "Tfl", actual_hz: "44100", expected_hz: "48000" }, required: ["position", "role", "actual_hz", "expected_hz"], shown: ["3", "Ltf", "44,100", "48,000"] },
  { reason: "unsupported_resampling_rate", params: { position: "3", role: "Tfl", actual_hz: "4000", min_hz: "8000", max_hz: "384000" }, required: ["position", "role", "actual_hz", "min_hz", "max_hz"], shown: ["3", "Ltf", "4,000", "8,000", "384,000"] },
  { reason: "incomplete_positions", params: { position: "4", role: "SW2", usable: "1", required: "3" }, required: ["position", "role", "usable", "required"], shown: ["4", "SW2", "1", "3"] },
  { reason: "invalid_measurement", params: { position: "3", role: "Tfl" }, required: ["position", "role"], shown: ["3", "Ltf"] },
  { reason: "duplicate_measurement", params: { position: "3", role: "Tfl" }, required: ["position", "role"], shown: ["3", "Ltf"] },
  { reason: "missing_reference_position", params: { position: "3" }, required: ["position"], shown: ["3"] },
  { reason: "missing_main_measurement", params: { position: "3" }, required: ["position"], shown: ["3"] },
  { reason: "missing_sub_measurement", params: { position: "3", role: "SW2" }, required: ["position", "role"], shown: ["3", "SW2"] },
  { reason: "sub_filter_order", params: { role: "SW2", hp_hz: "90.5", lp_hz: "80" }, required: ["role", "hp_hz", "lp_hz"], shown: ["SW2", "90.5", "80"] },
  { reason: "rc_agreement_positions", params: { measured: "2", required: "3" }, required: ["measured", "required"], shown: ["2", "3"] },
] satisfies { reason: string; params: Record<string, string>; required: string[]; shown: string[] }[];

it("has a sentence for every engine_input reason the calculation reports (lead-01)", () => {
  const source = readFileSync(new URL("../../../../../../crates/secs-service/src/calibration.rs", import.meta.url), "utf8").split("#[cfg(test)]")[0]!;
  const reasons = [...source.matchAll(/failure\s*\.with_param\("reason", "(\w+)"\)/g)].map((match) => match[1]!);
  expect(reasons.length).toBeGreaterThan(5);
  // memory_budget has its own amounts and test below.
  expect(reasons.filter((reason) => reason !== "memory_budget" && !cases.some((known) => known.reason === reason))).toEqual([]);
});

const words = (locale: Locale, params: Record<string, string>, code: ErrorCode = "engine_input") => errorText((key, values) => translate(locale, key, values), ipcError(code, "private diagnostic: SW3 44100", params));

describe.each(["ko", "en"] as const)("structured calculation errors (%s)", (locale) => {
  it.each(cases)("uses $reason only with its complete fields and displays user-facing role names", ({ reason, params, shown }) => {
    const text = words(locale, { ...params, reason });
    expect(text.generic).toBe(false);
    for (const value of shown) expect(text.cause).toContain(value);
    expect(`${text.cause} ${text.next}`).not.toMatch(/[{}]|Tfl|private diagnostic/);
  });

  it.each(cases)("falls back safely when any required $reason value is absent", ({ reason, params, required }) => {
    for (const key of required) {
      const incomplete: Record<string, string> = { ...params, reason };
      delete incomplete[key];
      const text = words(locale, incomplete);
      expect(text).toEqual({
        cause: translate(locale, "error.engine_input"),
        next: translate(locale, "error.engine_input.next"),
        generic: true,
      });
      expect(`${text.cause} ${text.next}`).not.toMatch(/[{}]|private diagnostic/);
    }
  });

  // The XO recommendation names a sub missing at any position, not only the reference (secs-engine `check_scored_positions`).
  it("does not call the position of a missing sub the reference (engine_ba_xo-06)", () => {
    const text = words(locale, { reason: "missing_sub_measurement", position: "2", role: "SW2" });
    expect(`${text.cause} ${text.next}`).not.toMatch(/기준 위치|reference position/);
  });

  it("does not infer a measurement cause from diagnostic text or malformed metadata", () => {
    for (const params of [
      {}, { reason: "future_reason" }, { reason: "constructor" },
      { reason: "invalid_measurement", position: "1", role: " " },
      ...["-1", "1.5", "NaN", "1e3", "4294967296"].map((position) => ({ reason: "invalid_measurement", position, role: "SW1" })),
    ]) {
      expect(words(locale, params).generic).toBe(true);
      expect(words(locale, params).cause).toBe(translate(locale, "error.engine_input"));
    }
  });
});

describe.each(["ko", "en"] as const)("a calculation refused for memory (%s)", (locale) => {
  const memory = locale === "ko" ? "메모리" : "memory";

  it("names memory instead of sending the user to the measurements (TD-375)", () => {
    // The service sends the amounts, but an answer without them is still about memory.
    const text = words(locale, { reason: "memory_budget" });
    expect(text.generic).toBe(false);
    expect(text.cause.toLowerCase()).toContain(memory);
    expect(text.cause).not.toMatch(/MB|undefined|NaN|[{}]/);
    expect(text.next).not.toBe(translate(locale, "error.engine_input.next"));
  });

  it("adds what was needed and what there was in MB", () => {
    const text = words(locale, { reason: "memory_budget", requested: String(6 * 1024 ** 3), total: String(1536 * 1024 ** 2 + 700_000) });
    expect(text.cause).toContain("6,144 MB");
    expect(text.cause).toContain("1,536 MB");
    expect(words(locale, { reason: "memory_budget", requested: "many", total: "1024" })).toEqual(words(locale, { reason: "memory_budget" }));
  });
});

describe.each(["ko", "en"] as const)("a calibrate that failed in its MIMO part (%s)", (locale) => {
  const t = (key: Parameters<typeof translate>[1], values?: Parameters<typeof translate>[2]) => translate(locale, key, values);

  it("says the correction finished and MIMO failed, and points at MIMO alone when the cause names nothing", () => {
    const text = errorText(t, ipcError("engine_input", "invalid input: MIMO support design produced nonfinite filters", { stage: "mimo" }));
    expect(text).toEqual({ cause: translate(locale, "error.stage.mimo"), next: translate(locale, "error.stage.mimo.next"), generic: false });
  });

  it("keeps a cause that names something after the MIMO sentence, with its own next step", () => {
    const text = errorText(t, ipcError("engine_input", "private diagnostic", { stage: "mimo", reason: "invalid_measurement", position: "2", role: "SW2" }));
    expect(text.cause.startsWith(`${translate(locale, "error.stage.mimo")} `)).toBe(true);
    expect(text.cause).toContain(translate(locale, "error.engine_input.invalid_measurement", { position: "2", role: "SW2" }));
    expect(text.next).toBe(translate(locale, "error.engine_input.invalid_measurement.next", { position: "2", role: "SW2" }));
    expect(text.generic).toBe(false);
    const internal = errorText(t, ipcError("internal", "panic", { stage: "mimo" }));
    expect(internal.cause).toBe(`${translate(locale, "error.stage.mimo")} ${translate(locale, "error.internal")}`);
  });

  it("leaves errors of other stages, and without one, as they were", () => {
    expect(errorText(t, ipcError("engine_input", "x", { stage: "correction" }))).toEqual(errorText(t, ipcError("engine_input", "x")));
    expect(errorText(t, ipcError("engine_input", "x")).generic).toBe(true);
  });

  it("names the agreement basis's positions instead of the generic cause", () => {
    const text = errorText(t, ipcError("engine_input", "RC agreement requires at least 3 measured positions", { reason: "rc_agreement_positions", measured: "2", required: "3" }));
    expect(text).toEqual({
      cause: translate(locale, "error.engine_input.rc_agreement_positions", { measured: "2", required: "3" }),
      next: translate(locale, "error.engine_input.rc_agreement_positions.next", { required: "3" }),
      generic: false,
    });
  });
});

describe.each(["ko", "en"] as const)("적용's job and error codes (%s)", (locale) => {
  const t = (key: Parameters<typeof translate>[1], params?: Record<string, string | number>) => translate(locale, key, params);

  it("names the apply job in the tray", () => {
    expect(t(JOB_NAME.apply)).toBe(locale === "ko" ? "보정 적용" : "Apply correction");
  });

  it.each(["apply_failed", "permission_denied", "unsupported"] as const)("writes %s as a cause and a next step, never the raw text", (code) => {
    const text = errorText(t, ipcError(code, "Access is denied. (os error 5)", { path: "C:/Program Files/EqualizerAPO/config/SECS2R", target: "equalizer_apo" }));
    expect(text.generic).toBe(false);
    expect(text.cause).toBe(t(`error.${code}`));
    expect(text.next).toBe(t(`error.${code}.next`));
    expect(`${text.cause} ${text.next}`).not.toMatch(/[{}]|os error|Program Files/);
  });

  it("writes the row's own words for an apply that failed", () => {
    const denied = ipcError("permission_denied", "Access is denied. (os error 5)", { path: "C:/Program Files/EqualizerAPO/config/SECS2R" });
    expect(failureText(t, "eqapo", denied)).toEqual({ cause: t("export.apply.eqapo.permission"), next: t("export.apply.eqapo.permission.next") });
    expect(failureText(t, "camilla", denied)).toEqual({ cause: t("export.apply.camilla.permission"), next: t("export.apply.camilla.permission.next") });
    expect(failureText(t, "eqapo", ipcError("unsupported", "Equalizer APO is not installed", { target: "equalizer_apo" })))
      .toEqual({ cause: t("export.apply.eqapo.not_installed.cause"), next: t("export.apply.eqapo.not_installed.next") });
    expect(failureText(t, "camilla", ipcError("apply_failed", "connect 127.0.0.1:1234: refused"))).toEqual({ cause: t("error.apply_failed"), next: t("error.apply_failed.next") });
  });
});

describe.each(["ko", "en"] as const)("reasons, logs and stages the service names (%s)", (locale) => {
  const t = (key: Parameters<typeof translate>[1], values?: Parameters<typeof translate>[2]) => translate(locale, key, values);

  it("explains why an update cannot restart with another copy open", () => {
    const text = errorText(t, ipcError("invalid_request", "", { reason: "other_copy_running" }));
    expect(text.cause).not.toBe(t("error.invalid_request"));
    expect(text.next).not.toBe(t("error.invalid_request.next"));
  });

  it("distinguishes output frequency and design errors from folder errors", () => {
    const rate = words(locale, { reason: "above_nyquist", hz: "22300", rate: "44100" }, "export_failed");
    expect(rate.cause).toContain("22300");
    expect(rate.cause).toContain("44100");
    expect(rate.next).toContain("48 kHz");
    const design = words(locale, { reason: "invalid_design" }, "export_failed");
    expect(design.next).not.toBe(t("error.export_failed.next"));
    expect(design.cause).not.toBe(rate.cause);
    expect(words(locale, {}, "export_failed").next).toBe(t("error.export_failed.next"));
  });

  it("gives a reason with its params its own sentence, and its code's sentence without them", () => {
    const path = "C:/prefs/settings.json";
    expect(errorText(t, ipcError("unsupported", "", { reason: "app_settings_newer", path })).cause).toBe(t("error.unsupported.newer_version", { path }));
    expect(errorText(t, ipcError("unsupported", "", { reason: "settings_unreadable", path })).cause).toBe(t("error.unsupported.settings_unreadable", { path }));
    const missing = errorText(t, ipcError("project_io", "No such file", { reason: "not_found", path: "C:/rooms/a.secs" }));
    expect(missing.cause).toBe(t("error.project_io.not_found", { path: "C:/rooms/a.secs" }));
    expect(missing.next).toBe(t("error.project_io.not_found.next"));
    expect(missing.cause).not.toContain("No such file");
    expect(errorText(t, ipcError("project_io", "", { reason: "not_found" })).cause).toBe(t("error.project_io"));
    expect(errorText(t, ipcError("invalid_request", "", { reason: "relative_folder", field: "folder" })).cause).toBe(t("error.invalid_request.relative_folder"));
    const crossed = { reason: "sub_filter_order", role: "SW2", hp_hz: "90.5", lp_hz: "80" };
    expect(errorText(t, ipcError("engine_input", "", crossed))).toMatchObject({ cause: t("error.engine_input.sub_filter_order", crossed), generic: false });
    expect(errorText(t, ipcError("measurement_input", "", { reason: "non_finite", row: "L P1" })).cause).toBe(t("error.measurement_input.non_finite", { row: "L P1" }));
  });

  it("tells a file problem from an input setting and names the file (import-06)", () => {
    for (const reason of ["file_format", "file_too_large", "file_unreadable", "no_measurements"]) {
      const { cause } = errorText(t, ipcError("measurement_input", "", { reason, path: "room.mdat" }));
      expect(cause).toContain("room.mdat");
      expect(errorText(t, ipcError("measurement_input", "", { reason })).cause).toBe(t("error.measurement_input"));
    }
  });

  it("asks for a shorter sweep when the sweep is too long (native_measure-04)", () => {
    expect(errorText(t, ipcError("measurement_input", "", { reason: "sweep_too_long" })).cause).toBe(t("error.measurement_input.sweep_too_long"));
  });

  it("says where the previous project is when a failed save could not put it back (TD-410)", () => {
    const text = errorText(t, ipcError("project_io", "private diagnostic", { reason: "save_rollback", path: "C:/rooms/a.secs", backup: "C:/rooms/.a.secs.old-7-0" }));
    expect(text.cause).toContain("C:/rooms/a.secs");
    expect(text.next).toContain("C:/rooms/.a.secs.old-7-0");
    expect(`${text.cause} ${text.next}`).not.toMatch(/[{}]|private diagnostic/);
  });

  it("does not speak of the project file when another file could not be read or saved", () => {
    const path = "C:/rooms/other.json";
    for (const [code, reason] of [
      ["project_io", "target_file"],
      ["project_io", "file_write"],
      ["permission_denied", "file_write"],
      ["project_io", "measurement_folder_exists"],
    ] as const) {
      const text = errorText(t, ipcError(code, "", { reason, path }));
      expect(text.cause, reason).toContain(path);
      expect(text.cause, reason).not.toBe(t("error.project_io"));
      expect(text.next, reason).not.toBe(t(code === "project_io" ? "error.project_io.next" : "error.permission_denied.next"));
    }
  });

  it("adds the lost REW subscription after a REW failure's cause", () => {
    const text = errorText(t, ipcError("rew_failed", "", { subscribe_error: "websocket closed" }));
    expect(text.cause).toBe(`${t("error.rew_failed")} ${t("error.rew.subscribe_error")}`);
    expect(text.cause).not.toContain("websocket closed");
  });

  it("points to the REW Generator when Stop failed", () => {
    const params = { role: "Tfl", reason: "stop", outcome: "failed" };
    const text = errorText(t, ipcError("rew_failed", "", params));
    expect(text.next).toContain("Generator");
    expect(logText(t, "level_play_end", params).text).toContain("Generator");
  });

  it("writes a failed level check burst with its error code's sentence, never the raw detail", () => {
    const { text, known } = logText(t, "level_play_end", { role: "Tfl", outcome: "failed", error_code: "device_unavailable", detail: "WASAPI 0x88890004" });
    expect(known).toBe(true);
    expect(text).toBe(t("jobs.log.level_play_end.failed", { code: "Ltf", cause: t("error.device_unavailable") }));
    expect(logText(t, "level_play_end", { role: "L", outcome: "done" }).text).toBe(t("jobs.log.level_play_end"));
  });

  it.each(["measurement_clock_unreliable", "measurement_clipped"])("recognises %s as a warning", (code) => {
    expect(logText(t, code, { role: "Tfl" }).known).toBe(true);
    expect(WARNING_LOGS.has(code)).toBe(true);
  });

  it("knows the measurement and sidecar logs and counts them as warnings", () => {
    for (const code of ["measurement_cancel_failed", "measurement_calibration_too_large", "measurement_calibration_unreadable", "measurement_subscribe_failed", "measurement_source_missing", "measurement.source.skipped", "measurement.source.budget"]) {
      expect(logText(t, code, { role: "L", position: "2", path: "C:/mic.txt", entry: "pos1/L.mdat.json", detail: "x" }).known, code).toBe(true);
      expect(WARNING_LOGS.has(code), code).toBe(true);
    }
  });

  it("gives the signal-to-noise ratio one decimal in the history", () => {
    const text = (snr_db: string) => logText(t, "measurement_low_snr", { role: "SW2", snr_db, threshold_db: "20" }).text;
    expect(text("17.233837037231073")).toContain(" 17.2 dB");
    // What is not a number stays as sent.
    expect(text("?")).toContain("? dB");
  });

  it("warns with the number of inputs a GPU failure sent back to the CPU", () => {
    const { text, known } = logText(t, "compute_fallback", { count: "3", reason: "device_failure" });
    expect(known).toBe(true);
    expect(text).toContain("3");
    expect(WARNING_LOGS.has("compute_fallback")).toBe(true);
  });

  it("says a save kept the user's mdat, where the measurements are and how to get an mdat (TD-274)", () => {
    const { text, known } = logText(t, "side_mdat_kept", { path: "C:/rooms/living.mdat" });
    expect(known).toBe(true);
    expect(text).toContain("C:/rooms/living.mdat");
    // The way to an mdat is named as the export screen names it.
    expect(text).toContain(t("export.mdat.scope.measurements"));
    expect(text).toContain(t("export.kind.before_after_mdat.run"));
    expect(WARNING_LOGS.has("side_mdat_kept")).toBe(true);
  });

  it.each(JOB_STAGES)("has translated text for $id in both catalogs, never a measurement role fallback", ({ id, measure_phase }) => {
    const key = `jobs.stage.${id}`;
    expect(Object.hasOwn(ko, key)).toBe(true);
    expect(Object.hasOwn(en, key)).toBe(true);
    expect(isMessageKey(key)).toBe(true);
    if (!isMessageKey(key)) throw new Error(`Missing stage label: ${id}`);
    expect(stageText(t, measure_phase ? "measure" : "export", id)).toBe(t(key));
  });

  it("keeps the measurement role fallback", () => {
    expect(stageText(t, "measure", "Tfl")).toBe(t("jobs.stage.measure_role", { code: "Ltf" }));
  });
});


describe("byte progress units", () => {
  it.each([
    [0, 1023, "0 / 1023 B"],
    [511, 1023, "511 / 1023 B"],
    [512, 1024, "1 / 1 KB"],
    [512 * 1024, 1024 ** 2 - 1, "512 / 1024 KB"],
    [512 * 1024, 1024 ** 2, "0.5 / 1.0 MB"],
    [512 * 1024 ** 2, 1024 ** 3 - 1, "512.0 / 1024.0 MB"],
    [512 * 1024 ** 2, 1024 ** 3, "0.50 / 1.00 GB"],
    [1023, 1023, "1023 / 1023 B"],
    [1024, 1024, "1 / 1 KB"],
    [1024 ** 2, 1024 ** 2, "1.0 / 1.0 MB"],
    [1024 ** 3, 1024 ** 3, "1.00 / 1.00 GB"],
    [52_428_800, 131_596_288, "50.0 / 125.5 MB"],
    [1, 1024 ** 3, "0.00 / 1.00 GB"],
  ] as const)("formats %s of %s bytes as %s using the total's unit", (done, total, expected) => {
    expect(sizeProgressText(done, total)).toBe(expected);
  });
});

describe.each(["ko", "en"] as const)("progress units (%s)", (locale) => {
  const t = (key: Parameters<typeof translate>[1], values?: Parameters<typeof translate>[2]) => translate(locale, key, values);

  it.each(JOB_STAGES)("formats $id using its declared $unit unit", ({ id, unit }) => {
    switch (unit) {
      case "bytes": expect(progressText(t, id, 52_428_800, 131_596_288)).toBe("50.0 / 125.5 MB"); break;
      case "seconds": expect(progressText(t, id, 1, 5)).toBe(locale === "ko" ? "1초 / 5초" : "1 s / 5 s"); break;
      case "percent": expect(progressText(t, id, 41, 100)).toBe(locale === "ko" ? "41 %" : "41%"); break;
      case "untotalled": expect(progressText(t, id, 0, 0)).toBe(""); break;
      case "items": expect(progressText(t, id, 41, 117)).toBe("41/117"); break;
    }
  });

  it("does not guess a unit for an unknown stage or a measurement role", () => {
    for (const stage of ["future.stage", `${STAGE.EXPORT_WRITE}.extra`, "L", null]) {
      expect(progressText(t, stage, 1024, 2048)).toBe("1024/2048");
    }
  });
});

describe.each(["ko", "en"] as const)("managed service refusals (%s)", (locale) => {
  it.each(["host_release", "host_outdated", "host_unreachable"] as const)("says why the managed service kept its target: %s (TD-290)", (reason) => {
    expect(words(locale, { reason }, "apply_failed")).toEqual({
      cause: translate(locale, `error.apply_failed.${reason}`),
      next: translate(locale, `error.apply_failed.${reason}.next`),
      generic: false,
    });
  });
});
