import { describe, expect, it } from "vitest";
import { translate, type Locale } from "../../i18n";
import type { Translate, FormatNumber } from "../../i18n/react";
import type { MimoNote } from "../../ipc/bindings/MimoNote";
import type { Note } from "../../ipc/bindings/Note";
import { noteLines } from "./text";

// Each variant has a typed input; adding a wire variant requires a case here
// too. The sentences were first captured from the string renderer that ADR
// 0042 retired.
const peq = { hz: 38.4, q: 5, gain_db: -4.25 };
const cause = { rejected_db: -3.25, band_position: 2, tail_position: 5, band: { lo_hz: 40, hi_hz: 50.5, db: 1.5 }, tail: { hz: 48, db: 1.25 } };
const mimo = {
  iir_seed_fallback: { code: "iir_seed_fallback", support: "Rb", status: -1 },
  insufficient_positions: { code: "insufficient_positions", measured: 2 },
  excluded_supports: { code: "excluded_supports", roles: ["Rb", "Tfl"] },
  support_ranges: { code: "support_ranges", ranges: [{ role: "Rb", value: { lo_hz: 25, hi_hz: 150 } }, { role: "Tfl", value: null }] },
  guard_reduced: { code: "guard_reduced", role: "Rb", gain_db: -6.25, cause },
  guard_disabled: { code: "guard_disabled", role: "Tfl", cause },
  support_limit: { code: "support_limit", max_supports: 4 },
  fir_budget: { code: "fir_budget", support_count: 2, taps_total: 16000 },
} satisfies { [C in MimoNote["code"]]: Extract<MimoNote, { code: C }> };
const notes = {
  polarity_reversed: { code: "polarity_reversed", role: "Rb", confidence: 0.946, compared: 4, opposite: 3 },
  polarity_split: { code: "polarity_split", groups: { a: ["L", "R"], b: ["Tfl", "Tfr"] }, confidence: 0.9 },
  pair_phase: { code: "pair_phase", a: "Tfl", b: "Rb", bands: [{ lo_hz: 44, hi_hz: 56, phase_deg: 179, loss_db: -12.2 }, { lo_hz: 56, hi_hz: 71, phase_deg: 164.6, loss_db: -18.7 }, { lo_hz: 89, hi_hz: 112, phase_deg: -169.6, loss_db: -20.3 }] },
  lift_capped: { code: "lift_capped", from_ms: 28.25, taps: 2048, lift_ms: 20.55 },
  sub_filters: { code: "sub_filters", filters: [{ role: "SW1", value: { hp_hz: 10, hp_type: "LR12", lp_hz: 80, lp_type: "LR24", peq: [peq, { hz: 63, q: 2, gain_db: 1.5 }] } }, { role: "SW2", value: { hp_hz: 0, hp_type: "LR24", lp_hz: 25, lp_type: "LR24", peq: [] } }] },
  low_protect: { code: "low_protect", role: "Tfl + Tfr", rolloff_hz: 31.498, hp_hz: 25, limited: true, reduced: 2, cuts: 1 },
  rc_limit: { code: "rc_limit", hz: 400, auto: true, schroeder_hz: 154, basis: "lenient", factor: 2, band_hz: 200, band_t60_s: 0.5, positions: null },
  rc_bands: { code: "rc_bands", bands: [{ lo_hz: 20, hi_hz: 310.42 }, { lo_hz: 15000, hi_hz: 20000 }] },
  rc_range_crossed: { code: "rc_range_crossed", lo_hz: 200, hi_hz: 149.4 },
  lf_align: { code: "lf_align", role: "Tfl", strength: 0.6666666666666666, arrival_ms: -1.25, limited: true },
  mode_decay: { code: "mode_decay", role: "Rb", target_t60_s: 0.31, modes: [{ hz: 42.1, t60_s: 0.82, cut_db: -8.4 }, { hz: 63, t60_s: 0.55, cut_db: 4.9 }] },
  hf_phase: { code: "hf_phase", role: "Rb", rotation_deg: -114.6, limited: true },
  dip_limit: { code: "dip_limit", role: "Rb", dips: [{ hz: 94.43, depth_db: 7.54, fill_db: 4.77 }, { hz: 136.78, depth_db: 9.2, fill_db: 5.6 }] },
  input_hp_removed: { code: "input_hp_removed" },
  latency: { code: "latency", latency_ms: 10.25, lift_ms: 8.25, main_extra_ms: 2 },
  phase_strength: { code: "phase_strength", values: [{ role: "L", value: 0.7 }, { role: "R", value: 0 }] },
  phase_band: { code: "phase_band", values: [{ role: "L", hz: 0.7 }, { role: "R", hz: null }] },
  long_mode_boost: { code: "long_mode_boost", cap_db: 3, modes: [{ hz: 40, t60_s: 2 }, { hz: 63.4, t60_s: 1.2 }] },
  gd_cuts: { code: "gd_cuts", role: "Rb", cuts: [peq, { hz: 70, q: 2, gain_db: -2 }] },
  ba_cost: { code: "ba_cost", value: 1.5 },
  ba_bus_pass: { code: "ba_bus_pass", first: 1.5, second: 1.25, kept_first: false },
  ba_manual: { code: "ba_manual" },
  layout_fallback: { code: "layout_fallback", value: "A" },
  layout: { code: "layout", value: "A" },
  two_way: { code: "two_way", roles: ["SW1", "SW2"], gain_db: -1, xo_hz: 50 },
  bus_gain_anchored: { code: "bus_gain_anchored", value: -1.25 },
  mimo: { code: "mimo", note: mimo.guard_reduced },
} satisfies { [C in Note["code"]]: Extract<Note, { code: C }> };

function render(locale: Locale, values: Note[]): string[] {
  const t: Translate = (key, params) => translate(locale, key, params);
  const number: FormatNumber = (value, digits = 0) => new Intl.NumberFormat(locale === "ko" ? "ko-KR" : "en-US", { minimumFractionDigits: digits, maximumFractionDigits: digits }).format(value).replace("-", "−");
  return noteLines(t, number, values, true);
}

describe.each(["ko", "en"] as const)("typed note text parity (%s)", (locale) => {
  it.each(Object.entries(notes))("keeps %s text", (_code, note) => {
    expect(render(locale, [note])).toMatchSnapshot();
  });
  it.each(Object.entries(mimo))("keeps MIMO %s text", (_code, note) => {
    expect(render(locale, [{ code: "mimo", note }])).toMatchSnapshot();
  });
  // Every variant is a required key of the two maps above, so a note added on the wire without a sentence fails here.
  it.each([...Object.entries(notes), ...Object.entries(mimo).map(([code, note]) => [`mimo.${code}`, { code: "mimo", note }] as const)])("has a sentence for %s", (_code, note) => {
    const lines = render(locale, [note as Note]);
    expect(lines).not.toHaveLength(0);
    expect(lines).not.toContain(translate(locale, "jobs.log.unknown"));
  });
  it("names the band of each MIMO support, and the speakers that have none, in one line each", () => {
    expect(render(locale, [{ code: "mimo", note: mimo.support_ranges }])).toEqual(locale === "ko"
      ? ["MIMO 서포트 대역: Rrs 25~150 Hz", "서포트로 쓸 저역이 없는 스피커: Ltf"]
      : ["MIMO support bands: Rrs 25–150 Hz", "Speakers without a usable support band: Ltf"]);
  });
  it("keeps empty collections and optional evidence", () => {
    const values: Note[] = [
      { ...notes.pair_phase, bands: [] }, { ...notes.sub_filters, filters: [] },
      { ...notes.rc_bands, bands: [] }, { ...notes.dip_limit, dips: [] },
      { ...notes.gd_cuts, cuts: [] }, { ...notes.long_mode_boost, modes: [] },
      { ...notes.two_way, roles: [] }, { ...notes.phase_strength, values: [] }, { ...notes.phase_band, values: [] },
      { ...notes.mode_decay, modes: [] }, { ...notes.hf_phase, rotation_deg: null },
      { ...notes.lf_align, arrival_ms: null }, { ...notes.low_protect, limited: false, hp_hz: null },
      { ...notes.low_protect, hp_hz: null, reduced: 0, cuts: 0 },
      { ...notes.ba_bus_pass, kept_first: true },
      { code: "mimo", note: { ...mimo.guard_disabled, cause: { ...cause, band: null, tail: null } } },
      { code: "mimo", note: { ...mimo.excluded_supports, roles: [] } },
      { code: "mimo", note: { ...mimo.support_ranges, ranges: [] } },
    ];
    expect(render(locale, values)).toMatchSnapshot();
  });
  it("names the crossover PEQ when only that filter has the bound", () => {
    expect(render(locale, [{ ...notes.low_protect, role: "Tfl", rolloff_hz: 76, hp_hz: null, xo_peq: true, reduced: 1, cuts: 0 }])).toEqual([
      locale === "ko"
        ? "극저역 보호(Ltf 크로스오버 PEQ): 76 Hz 아래 부스트 안 함 · 이득을 낮춘 부스트 밴드 1개"
        : "Low-end protection (Ltf Crossover PEQ): no boost below 76 Hz · Boost bands reduced: 1",
    ]);
  });
  it("joins phase-band evidence to the strength line in producer order", () => {
    expect(render(locale, [notes.phase_strength, notes.phase_band])).toMatchSnapshot();
    expect(render(locale, [notes.phase_band, notes.phase_strength])).toMatchSnapshot();
  });
  it("keeps RC basis and optional evidence text", () => {
    const base = notes.rc_limit;
    const values: Note[] = [
      { ...base, auto: false }, { ...base, basis: "agreement", positions: 9 },
      { ...base, basis: "strict", factor: 1 }, { ...base, basis: "strict", factor: 4 },
      { ...base, band_hz: 100, factor: 1 }, { ...base, band_hz: 100, factor: 2 },
      { ...base, band_hz: null, band_t60_s: null },
      { ...base, schroeder_hz: null }, { ...base, schroeder_hz: null, band_hz: null },
      { ...base, factor: 1 },
    ];
    expect(render(locale, values)).toMatchSnapshot();
  });
});
