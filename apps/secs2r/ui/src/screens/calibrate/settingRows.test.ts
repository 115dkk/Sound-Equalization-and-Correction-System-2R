// @vitest-environment happy-dom
// The settings row table (ADR 0055) against the generated edit table: each
// row edits the field `SCALAR_EDITS` names for its kind, within the limits it
// names. The reach table in CalibrateScreen.test.tsx draws every row.
import { cleanup, fireEvent } from "@testing-library/react";
import { createElement } from "react";
import { describe, expect, it, vi } from "vitest";
import { CALIBRATION_LIMITS, NEW_PROJECT_MIMO_MAX_SUPPORTS, RC_HI_FALLBACK_HZ, SCALAR_EDITS } from "../../ipc/bindings/rules";
import { renderWith } from "../../test/render";
import { SettingRow } from "./controls";
import * as fx from "./fixtures";
import { SETTING_ROWS, rowEdit } from "./settingRows";

const rules = new Map<string, (typeof SCALAR_EDITS)[number]>(SCALAR_EDITS.map((rule) => [rule.kind, rule]));

describe("settingRows", () => {
  it.each(SETTING_ROWS.map((row) => [row.id, row] as const))("%s edits the field and limits SCALAR_EDITS names for its kind", (_id, row) => {
    // Every row sends a scalar kind: the structured edits (rc_bands, room_dims, xo, xo_peq, infra, sub…) stay hand-written.
    const rule = rules.get(row.kind);
    expect(rule).toBeDefined();
    expect(row.field).toBe(rule!.field);
    expect(Object.keys(rowEdit(row, 1))).toEqual(["kind", row.param]);
    if ("limits" in row) {
      expect(Object.keys(CALIBRATION_LIMITS)).toContain(row.limits);
      expect(row.limits).toBe(rule!.limit);
    }
    // A switch over a number that may be null starts the number inside the kind's limits.
    if ("nullable" in row) {
      const [lo, hi] = CALIBRATION_LIMITS[rule!.limit as keyof typeof CALIBRATION_LIMITS];
      expect(row.nullable.start).toBeGreaterThanOrEqual(lo);
      expect(row.nullable.start).toBeLessThanOrEqual(hi);
    }
  });

  it("sends null from MIMO 하한 자동 and 20 Hz when it is turned off", () => {
    const change = vi.fn(async () => true);
    for (const [mimo_low, sent] of [[30, null], [null, 20]] as const) {
      renderWith(createElement(SettingRow, { id: "calibrate.mimo.low_auto", view: { ...fx.mimoView, settings: { ...fx.mimoView.settings, mimo_low } }, change }));
      const toggle = document.querySelector<HTMLElement>('[data-ui="calibrate.mimo.low_auto"]')!;
      expect(toggle.getAttribute("aria-checked")).toBe(String(mimo_low === null));
      fireEvent.click(toggle);
      expect(change).toHaveBeenLastCalledWith({ kind: "mimo_low", hz: sent });
      cleanup();
    }
  });

  it.each(["zero", "mixed", "linear", "ultra"] as const)("sends main_delay_off edits in %s mode without disabling the switch", (mode) => {
    const change = vi.fn(async () => true);
    for (const view of Object.values(fx.mainDelayOffViews)) {
      renderWith(createElement(SettingRow, { id: "calibrate.mode.main_delay_off", view: { ...view, settings: { ...view.settings, mode } }, change }));
      const toggle = document.querySelector<HTMLButtonElement>('[data-ui="calibrate.mode.main_delay_off"]')!;
      expect(toggle.disabled).toBe(false);
      expect(toggle.getAttribute("aria-checked")).toBe(String(view.settings.main_delay_off));
      fireEvent.click(toggle);
      expect(change).toHaveBeenLastCalledWith({ kind: "main_delay_off", on: !view.settings.main_delay_off });
      cleanup();
    }
  });

  it("formats calibrate.mimo.max help and hint with NEW_PROJECT_MIMO_MAX_SUPPORTS", () => {
    const change = vi.fn(async () => true);
    for (const [locale, expected] of [
      ["ko", `새 프로젝트의 기본값은 ${NEW_PROJECT_MIMO_MAX_SUPPORTS}`],
      ["en", `New projects default to ${NEW_PROJECT_MIMO_MAX_SUPPORTS}`],
    ] as const) {
      renderWith(createElement(SettingRow, { id: "calibrate.mimo.max", view: fx.mimoView, change }), { locale });
      const button = document.querySelector<HTMLButtonElement>('[data-ui="calibrate.mimo.max.help"]')!;
      vi.spyOn(button, "matches").mockImplementation((selector) => selector === ":focus-visible");
      fireEvent.focus(button);
      const tip = document.querySelector('[role="tooltip"]')!;
      expect(tip.textContent).toContain(expected);
      expect(tip.textContent).not.toContain("{count}");
      const hint = document.querySelector(".ui-field__hint")!;
      expect(hint.textContent).toContain(String(NEW_PROJECT_MIMO_MAX_SUPPORTS));
      expect(hint.textContent).not.toContain("{count}");
      cleanup();
    }
  });

  it.each([
    ["ko", `배수를 곱하지 않고 ${RC_HI_FALLBACK_HZ} Hz까지`],
    ["en", `the limit is ${RC_HI_FALLBACK_HZ} Hz.`],
  ] as const)("names the engine's limit without a room volume in the transition help (%s)", (locale, expected) => {
    renderWith(createElement(SettingRow, { id: "calibrate.range.transition", view: fx.rangeViews.strict, change: vi.fn(async () => true) }), { locale });
    const button = document.querySelector<HTMLButtonElement>('[data-ui="calibrate.range.transition.help"]')!;
    vi.spyOn(button, "matches").mockImplementation((selector) => selector === ":focus-visible");
    fireEvent.focus(button);
    expect(document.querySelector('[role="tooltip"]')!.textContent).toContain(expected);
    cleanup();
  });

  it("names every control once", () => {
    const ids = SETTING_ROWS.map((row) => row.id);
    expect(new Set(ids).size).toBe(ids.length);
  });
});
