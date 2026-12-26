import { describe, expect, it } from "vitest";
import { translate, type Locale } from "../../i18n";
import type { Translate } from "../../i18n/react";
import type { GuardCause } from "../../ipc/bindings/GuardCause";
import type { Note } from "../../ipc/bindings/Note";
import type { Notice } from "../../ipc/bindings/Notice";
import { ipcError } from "../../ipc/mock";
import { baseSettings, lfNoteCases, lowProtectNotes, planViews, rcBandsNotes, rcLimitNotes, refusedBandEdit } from "./fixtures";
import { rejectionPlace, type RangeRejection } from "./settingsView";
import { LOW_PROTECT_NEXT, POLARITY_NEXT, lowProtectFailures, polarityWarnings, modeSpecText, noteLines, noticeText, rangeRejectionText, targetLevels, type FormatNumber } from "./text";

// The engine's typed notes (ADR 0042) and the service's own notices (a code
// and scalar string params), turned into the verdict card's lines in both
// languages.
function words(locale: Locale): { t: Translate; number: FormatNumber } {
  const t: Translate = (key, params) => translate(locale, key, params);
  const number: FormatNumber = (value, digits = 0) =>
    new Intl.NumberFormat(locale === "ko" ? "ko-KR" : "en-US", { minimumFractionDigits: digits, maximumFractionDigits: digits }).format(value).replace("-", "−");
  return { t, number };
}

const lines = (locale: Locale, notices: (Notice | Note)[], lfAlign = false, lfAlignAvailable = true) => {
  const { t, number } = words(locale);
  return noteLines(t, number, notices, lfAlign, lfAlignAvailable);
};
const n = (code: string, params: Record<string, string>): Notice => ({ code, params });
type RcLimit = Extract<Note, { code: "rc_limit" }>;
type LowProtect = Extract<Note, { code: "low_protect" }>;
const lowProtect = (note: Pick<LowProtect, "role"> & Partial<LowProtect>): LowProtect => ({ code: "low_protect", rolloff_hz: null, hp_hz: null, limited: true, reduced: 0, cuts: 0, ...note });
const dips = (role: string, values: [number, number, number][]): Note[] => [{ code: "dip_limit", role, dips: values.map(([hz, depth_db, fill_db]) => ({ hz, depth_db, fill_db })) }];
const pair = (a: string, b: string, bands: [string, string, string, string][]): Note[] =>
  [{ code: "pair_phase", a, b, bands: bands.map(([lo, hi, phase, loss]) => ({ lo_hz: Number(lo), hi_hz: Number(hi), phase_deg: Number(phase), loss_db: Number(loss) })) }];

describe("mode words", () => {
  it.each(["ko", "en"] as const)("says how many PEQ bands the mode without FIR uses, and to check them where it is recommended (%s)", (locale) => {
    const { t, number } = words(locale);
    expect(modeSpecText(t, number, { ...planViews.unmeasured.modeSpec, fir_taps: 0, peq_bands: 32 })).toContain("32");
    for (const key of ["calibrate.mode.fir_over", "calibrate.mode.fir_over.rate"] as const) expect(t(key, {})).toContain("PEQ");
  });
});

describe("target levels", () => {
  it("reads the lowest and highest points in any order, to a tenth, without a signed zero", () => {
    const { t, number } = words("ko");
    const levels = (preset: string | null, points: [number, number][]) => targetLevels(t, number, { preset, points, presets: [] });
    expect(levels("harman", [[16000, -3], [1000, 0], [25, 6]])).toBe("저음(25 Hz) +6 dB, 고음(16,000 Hz) −3 dB");
    expect(levels(null, [[31.5, 6.46], [18000, -0.04]])).toBe("점 2개 · 저음(32 Hz) +6.5 dB, 고음(18,000 Hz) 0.0 dB");
    expect(levels(null, [])).toBeNull();
  });
});

describe("calculation notes", () => {
  it.each(["guard_reduced", "guard_disabled"] as const)("formats %s with and without a position in both locales", (code) => {
    const guard = (cause: Partial<GuardCause>): Note => ({ code: "mimo", note: { code, role: "Rb", gain_db: -6.25, cause: { rejected_db: -3.25, band_position: null, tail_position: null, band: null, tail: null, ...cause } } });
    const values = { band: { lo_hz: 40, hi_hz: 50.5, db: 1.5 }, tail: { hz: 48, db: 1.25 } };
    for (const locale of ["ko", "en"] as const) {
      const action = locale === "ko"
        ? code === "guard_reduced" ? "Rrs 서포트를 −6.3 dB로 줄였습니다." : "Rrs 서포트를 껐습니다."
        : code === "guard_reduced" ? "Reduced Rrs support to −6.3 dB." : "Disabled Rrs support.";
      const causes = locale === "ko" ? "40~51 Hz 늦은 에너지 +1.5 dB · 48 Hz 모드의 꼬리 에너지 +1.3 dB" : "40–51 Hz late energy +1.5 dB · 48 Hz mode tail energy +1.3 dB";
      const at = (position: string) => (locale === "ko" ? `위치 ${position}에서 ` : `At position ${position}, `);
      const band = locale === "ko" ? "40~51 Hz 늦은 에너지 +1.5 dB" : "40–51 Hz late energy +1.5 dB";
      const tail = locale === "ko" ? "48 Hz 모드의 꼬리 에너지 +1.3 dB" : "48 Hz mode tail energy +1.3 dB";
      expect(lines(locale, [guard(values)])).toEqual([`${causes} · ${action}`]);
      // Each guard names its own position: the band at 2, the tail at 5.
      expect(lines(locale, [guard({ ...values, band_position: 2, tail_position: 5 })])).toEqual([`${at("2")}${band} · ${at("5")}${tail} · ${action}`]);
      expect(lines(locale, [guard({ ...values, tail_position: 5 })])).toEqual([`${band} · ${at("5")}${tail} · ${action}`]);
      // Only one guard may have rejected, or neither value is known.
      expect(lines(locale, [guard({})])).toEqual([action]);
      expect(lines(locale, [guard({ tail_position: 3, tail: values.tail })])).toEqual([`${at("3")}${tail} · ${action}`]);
      expect(lines(locale, [guard({ band_position: 3, band: values.band })])).toEqual([`${at("3")}${band} · ${action}`]);
    }
  });

  it("formats guard_disabled with a separate removed support role cleanly in both locales", () => {
    const cause = { rejected_db: -3, band_position: 4, tail_position: null, band: { lo_hz: 20, hi_hz: 150, db: 4.1 }, tail: null };
    const typed: Note = { code: "mimo", note: { code: "guard_disabled", role: "Rb", support: "Tfl", cause } };
    expect(lines("ko", [typed])).toEqual(["위치 4에서 20~150 Hz 늦은 에너지 +4.1 dB · Rrs의 Ltf 서포트를 껐습니다."]);
    expect(lines("en", [typed])).toEqual(["At position 4, 20–150 Hz late energy +4.1 dB · Disabled Ltf support for Rrs."]);
  });

  it("formats reversed polarity with display roles, integer counts and two-decimal correlation in both locales", () => {
    const note: Note = { code: "polarity_reversed", role: "Rb", compared: 4, opposite: 3, confidence: 0.946 };
    expect(lines("ko", [note])).toEqual(["극성 반전이 의심됩니다. Rrs의 직접음이 비교한 스피커 4개 가운데 3개와 반대 부호입니다(상관 0.95)."]);
    expect(lines("en", [note])).toEqual(["Possible reversed polarity: Rrs's direct sound has the opposite sign to 3 of the 4 speakers it was compared with (correlation 0.95)."]);
  });

  it("formats split polarity as dot-joined display roles without choosing a correct group", () => {
    const note: Note = { code: "polarity_split", groups: { a: ["L", "R"], b: ["Tfl", "Tfr"] }, confidence: 0.9 };
    expect(lines("ko", [note])).toEqual(["L·R와 Ltf·Rtf의 직접음 부호가 서로 반대입니다(상관 0.90). 어느 쪽의 극성이 맞는지는 알 수 없습니다."]);
    expect(lines("en", [note])).toEqual(["The direct sound from L·R and Ltf·Rtf has opposite signs (correlation 0.90). It is not possible to tell which group has the correct polarity."]);
  });

  it("selects only polarity warnings and supplies a next step in both locales", () => {
    const reversed: Note = { code: "polarity_reversed", role: "SR", confidence: 0.94, compared: 3, opposite: 3 };
    const split: Note = { code: "polarity_split", groups: { a: ["L", "R"], b: ["SL", "SR"] }, confidence: 0.9 };
    expect(polarityWarnings([{ code: "ba_cost", value: 1 }, reversed, ...lowProtectNotes, split])).toEqual([reversed, split]);
    for (const locale of ["ko", "en"] as const) {
      for (const key of Object.values(POLARITY_NEXT)) expect(words(locale).t(key)).toContain("+/−");
    }
  });

  it("formats limited dips with display roles, integer Hz and one-decimal dB in both locales", () => {
    const note = dips("Rb", [[94.43, 7.54, 4.77], [136.78, 9.20, 5.60]]);
    expect(lines("ko", note)).toEqual(["딥 보정 제한(Rrs): 94 Hz 7.5 dB 딥을 4.8 dB까지, 137 Hz 9.2 dB 딥을 5.6 dB까지"]);
    expect(lines("en", note)).toEqual(["Dip correction limit (Rrs): 94 Hz dip, 7.5 dB deep, filled by up to 4.8 dB, 137 Hz dip, 9.2 dB deep, filled by up to 5.6 dB"]);
  });

  it("keeps the dips of each channel on its own line", () => {
    const notes = [
      ...dips("L", [[80, 6.1, 3]]),
      ...dips("R", [[120, 8, 4]]),
    ];
    expect(lines("ko", notes)).toEqual(["딥 보정 제한(L): 80 Hz 6.1 dB 딥을 3.0 dB까지", "딥 보정 제한(R): 120 Hz 8.0 dB 딥을 4.0 dB까지"]);
  });

  it("formats pair phase with display roles and integer phase and loss in both locales", () => {
    const note = pair("Tfl", "Rb", [["89", "112", "-169.6", "-20.3"]]);
    expect(lines("ko", note, true)).toEqual(["채널 사이 위상(Ltf·Rrs): 89~112 Hz에서 위상차 −170°, 함께 울리면 −20 dB"]);
    expect(lines("en", note, true)).toEqual(["Phase between channels (Ltf·Rrs): 89–112 Hz: −170° phase difference, −20 dB when playing together"]);
  });

  it("merges adjacent pair-phase bands and keeps the phase of the worst loss in each span", () => {
    const note = pair("L", "Ls", [["44", "56", "179.0", "-12.2"], ["56", "71", "164.6", "-18.7"], ["89", "112", "170.0", "-20.3"], ["112", "141", "174.0", "-24.1"], ["141", "178", "178.0", "-22.0"]]);
    expect(lines("ko", note, true)).toEqual(["채널 사이 위상(L·Ls): 44~71 Hz에서 위상차 165°, 함께 울리면 −19 dB, 89~178 Hz에서 위상차 174°, 함께 울리면 −24 dB"]);
    expect(lines("en", note, true)).toEqual(["Phase between channels (L·Ls): 44–71 Hz: 165° phase difference, −19 dB when playing together, 89–178 Hz: 174° phase difference, −24 dB when playing together"]);
  });

  it("does not hint bass arrival alignment when the mode cannot use it", () => {
    const notes = pair("L", "Ls", [["89", "112", "170.0", "-20.3"]]);
    for (const locale of ["ko", "en"] as const) {
      expect(lines(locale, notes, false, false)).toHaveLength(1);
      expect(lines(locale, notes, false, true)).toHaveLength(2);
    }
  });

  it("appends one pair-phase hint at the end only when a pair note exists and bass arrival alignment is off", () => {
    const notes: Note[] = [
      ...pair("L", "Ls", [["89", "112", "170.0", "-20.3"]]),
      ...pair("R", "Rs", [["112", "141", "174.0", "-24.1"]]),
      { code: "ba_cost", value: 1 },
    ];
    for (const locale of ["ko", "en"] as const) {
      const hint = locale === "ko"
        ? "RC 주파수 범위의 고급에서 '저음 도착 맞추기'를 켜면 메인끼리의 저역 위상이 가까워집니다."
        : "Turning on 'Align bass arrival' under RC frequency range → Advanced reduces low-frequency phase differences between the main speakers.";
      const aligned = lines(locale, notes, true);
      expect(aligned).toHaveLength(3);
      expect(aligned).not.toContain(hint);
      expect(lines(locale, notes, false)).toEqual([...aligned, hint]);
      expect(lines(locale, notes.slice(2), false)).toEqual([aligned[2]]);
      expect(lines(locale, [], false)).toEqual([]);
    }
  });

  it("names the measurement whose calibration curve was left out and the MIMO input that kept its starting filters", () => {
    expect(lines("ko", [n("calibration_curve_invalid", { role: "Tfl", position: "2" })])).toEqual(["위치 2의 Ltf 측정에 붙은 보정 곡선 가운데 읽을 수 없는 곡선을 빼고 계산했습니다."]);
    expect(lines("en", [{ code: "mimo", note: { code: "iir_seed_fallback", support: "Rb", status: -1 } }])).toEqual(["IIR support fitting for input Rrs did not converge, so the starting filters were kept."]);
  });

  it("compute_fallback: how many MIMO inputs the CPU recomputed after the GPU failed", () => {
    expect(lines("ko", [n("compute_fallback", { count: "3" })])).toEqual(["GPU 계산 중 문제가 발생한 입력 3개를 CPU로 다시 계산했습니다."]);
    expect(lines("en", [n("compute_fallback", { count: "1" })])).toEqual(["Inputs recomputed on the CPU after a GPU calculation problem: 1"]);
  });

  it("names the channels each position lacks", () => {
    const notice = n("calibration_positions_incomplete", { missing: "2:Tfl,SW2;4:SW1" });
    expect(lines("ko", [notice])).toEqual(["측정이 빠진 채널이 있습니다: 위치 2의 Ltf·SW2, 위치 4의 SW1. 서브 측정이 빠진 위치는 크로스오버가 있는 메인의 방 보정에서 제외합니다. MIMO는 메인 측정이 빠진 위치를 제외하며, 크로스오버를 쓰는 메인이 있으면 서브 측정이 빠진 위치도 제외합니다."]);
    expect(lines("en", [notice])[0]).toContain("position 2 Ltf·SW2, position 4 SW1");
    expect(lines("en", [notice])[0]).toContain("If any main uses a crossover, MIMO also skips positions missing a subwoofer measurement.");
  });

  it("names the configured speakers calibrated without a measurement at the reference position", () => {
    expect(lines("ko", [n("calibration_roles_unmeasured", { roles: "SW1,SW2" })])).toEqual(["기준 위치에 SW1·SW2 측정이 없어 이 스피커들을 빼고 보정했습니다. 내보내는 필터에도 들어가지 않습니다."]);
    expect(lines("en", [n("calibration_roles_unmeasured", { roles: "Tfl" })])).toEqual(["Ltf has no measurement at the reference position, so the calibration and the exported filters leave it out."]);
  });

  it("has a sentence for every notice the service sends in both locales, and none for an engine code", () => {
    const codes = ["measurement_resampled", "compute_fallback", "cache_save_failed", "calibration_curve_invalid", "calibration_roles_unmeasured", "rc_room_volume", "rc_no_room_volume", "rc_auto_cap", "sub_narrow_band", "sub_high_gain"];
    for (const locale of ["ko", "en"] as const) {
      const { t, number } = words(locale);
      for (const code of codes) {
        const text = noticeText(t, number, n(code, {}));
        expect(text, `${locale}: ${code}`).not.toBeNull();
        // Each code fills its sentence's placeholders, even from a record without params.
        expect(text, `${locale}: ${code}`).not.toMatch(/\{\w+\}/);
      }
      // Engine diagnostics arrive as typed notes only (ADR 0042); typedNotes.test.ts covers every variant.
      for (const code of ["rc_limit", "low_protect", "ba_manual"]) expect(noticeText(t, number, n(code, {})), code).toBeNull();
    }
  });
  it("formats the reported resampling count and target rate in both locales", () => {
    expect(lines("ko", [n("measurement_resampled", { count: "1500", target_hz: "48000" })])).toEqual(["측정 1,500개를 계산용 48,000 Hz 데이터로 변환했습니다."]);
    expect(lines("en", [n("measurement_resampled", { count: "1", target_hz: "48000" })])).toEqual(["Converted 1 measurement to 48,000 Hz for calculation."]);
    expect(lines("en", [n("measurement_resampled", { count: "2", target_hz: "48000" })])).toEqual(["Converted 2 measurements to 48,000 Hz for calculation."]);
  });
  it("sub_filters: a sub's HP, LP and each fixed PEQ on one line", () => {
    const notes: Note[] = [{ code: "sub_filters", filters: [{ role: "SW1", value: { hp_hz: 10, hp_type: "LR12", lp_hz: 80, lp_type: "LR24", peq: [{ hz: 40, q: 1, gain_db: -2 }] } }] }];
    expect(lines("ko", notes)).toEqual(["서브 고정 필터(SW1): HP 10 Hz LR 12 · LP 80 Hz LR 24 · PEQ 40 Hz Q 1.00 −2.0 dB"]);
    expect(lines("en", notes)).toEqual(["Sub fixed filters (SW1): HP 10 Hz LR 12 · LP 80 Hz LR 24 · PEQ 40 Hz Q 1.00 −2.0 dB"]);
    // A sub with only an LP names only that.
    expect(lines("en", [{ code: "sub_filters", filters: [{ role: "SW3", value: { hp_hz: 0, hp_type: "LR24", lp_hz: 25, lp_type: "LR24", peq: [] } }] }])).toEqual([
      "Sub fixed filters (SW3): LP 25 Hz LR 24",
    ]);
  });

  it("sub_filters: PEQs without a high-pass or low-pass still read as the sub's fixed filters", () => {
    const peq: Note[] = [{ code: "sub_filters", filters: [{ role: "SW2", value: { hp_hz: 0, hp_type: "LR24", lp_hz: 0, lp_type: "LR24", peq: [{ hz: 38, q: 5, gain_db: -4 }, { hz: 63, q: 2, gain_db: 1.5 }] } }] }];
    expect(lines("ko", peq)).toEqual(["서브 고정 필터(SW2): PEQ 38 Hz Q 5.00 −4.0 dB · PEQ 63 Hz Q 2.00 +1.5 dB"]);
    expect(lines("en", peq)).toEqual(["Sub fixed filters (SW2): PEQ 38 Hz Q 5.00 −4.0 dB · PEQ 63 Hz Q 2.00 +1.5 dB"]);
  });

  it("phase_strength: every main's phase correction strength on one line", () => {
    const notes: Note[] = [{ code: "phase_strength", values: [{ role: "L", value: 0.5 }, { role: "Tfl", value: 1 }] }];
    expect(lines("ko", notes)).toEqual(["위상 보정 세기: L 0.50, Ltf 1.00"]);
    expect(lines("en", notes)).toEqual(["Phase correction strength: L 0.50, Ltf 1.00"]);
  });

  it("phase_band: joins the strength line (the same fraction) and marks the mains without phase correction", () => {
    const notes: Note[] = [
      { code: "phase_strength", values: [{ role: "L", value: 0.7 }, { role: "R", value: 0 }] },
      { code: "phase_band", values: [{ role: "L", hz: 0.7 }, { role: "R", hz: null }] },
    ];
    expect(lines("ko", notes)).toEqual(["위상 보정 세기: L 0.70, R 끔"]);
    expect(lines("en", notes)).toEqual(["Phase correction strength: L 0.70, R off"]);
    // The band note alone reads the same way.
    expect(lines("ko", notes.slice(1))).toEqual(["위상 보정 세기: L 0.70, R 끔"]);
  });

  it("ba_cost: the alignment's score (upstream's cost), two decimals as upstream", () => {
    expect(lines("ko", [{ code: "ba_cost", value: 1.5 }])).toEqual(["BA 평가값 1.50 (낮을수록 좋음)"]);
    expect(lines("en", [{ code: "ba_cost", value: 1.5 }])).toEqual(["BA score 1.50 (lower is better)"]);
  });

  it("ba_bus_pass: the cost the pass ends with, and when the first result is kept", () => {
    const better: Note = { code: "ba_bus_pass", first: 1.5, second: 1.25, kept_first: false };
    const kept: Note = { code: "ba_bus_pass", first: 1.5, second: 1.75, kept_first: true };
    expect(lines("ko", [better, kept])).toEqual(["서브 버스 PEQ 반영 후 BA 평가값 1.50 → 1.25 (낮을수록 좋음)", "서브 버스 PEQ 반영 후 BA 평가값 1.50 → 1.50 (낮을수록 좋음 · 첫 결과 유지)"]);
    expect(lines("en", [better, kept])).toEqual(["BA score with the sub-bus PEQ 1.50 → 1.25 (lower is better)", "BA score with the sub-bus PEQ 1.50 → 1.50 (lower is better; first result kept)"]);
  });

  it("says the sub level was not matched to the mains when a gain is fixed", () => {
    expect(lines("ko", [{ code: "bus_gain_anchored", value: 12.3 }])).toEqual(["게인을 고정한 서브가 있어 서브 레벨을 메인에 맞추지 않았습니다. 메인과의 차이: +12.3 dB"]);
    expect(lines("en", [{ code: "bus_gain_anchored", value: 12.3 }])).toEqual(["A sub gain is fixed, so the sub level was not matched to the mains. Difference from the mains: +12.3 dB"]);
  });

  it("counts a room mode once, however many speakers and phase candidates note it", () => {
    const mode = (hz: number, t60_s: number): Note => ({ code: "long_mode_boost", cap_db: 3, modes: [{ hz, t60_s }] });
    // One mode in two mains (numbers-10), then the same note from both phase candidates (engine_rc-07).
    expect(lines("ko", [mode(32.96, 2.5598), mode(32.96, 2.5569)])).toEqual(["울림이 오래 남는 룸 모드 1곳(33 Hz)의 부스트를 3.0 dB로 제한했습니다."]);
    expect(lines("ko", [mode(40, 2), mode(40, 2)])[0]).toContain("1곳(40 Hz)");
    expect(lines("en", [mode(63.4, 1.2), mode(40, 2), mode(63.4, 1.1)])[0]).toContain("40 Hz, 63 Hz");
  });

  it("keeps adjacent room-mode, GD-cut and two-way notes on their existing shared lines", () => {
    const notes: Note[] = [
      { code: "long_mode_boost", cap_db: 3, modes: [{ hz: 40, t60_s: 2 }] },
      { code: "long_mode_boost", cap_db: 3, modes: [{ hz: 63.4, t60_s: 1.2 }] },
      { code: "gd_cuts", role: "L", cuts: [{ hz: 50, q: 2, gain_db: -3 }] },
      { code: "gd_cuts", role: "L", cuts: [{ hz: 70, q: 2, gain_db: -2 }] },
      { code: "gd_cuts", role: "R", cuts: [{ hz: 55, q: 2, gain_db: -3 }] },
      { code: "two_way", roles: ["SW1"], gain_db: -1, xo_hz: 50 },
      { code: "two_way", roles: ["SW2"], gain_db: -1, xo_hz: 50 },
    ];
    expect(lines("ko", notes)).toEqual([
      "울림이 오래 남는 룸 모드 2곳(40 Hz, 63 Hz)의 부스트를 3.0 dB로 제한했습니다.",
      "L: GD 피크를 줄이는 컷 2개를 넣었습니다.",
      "R: GD 피크를 줄이는 컷 1개를 넣었습니다.",
      "2웨이 서브(SW1·SW2): 저역 서브 게인 −1.0 dB, 크로스오버 50 Hz",
    ]);
    expect(lines("en", notes)[0]).toBe("Boost limited to 3.0 dB at long-ringing room modes: 2 (40 Hz, 63 Hz).");
  });

  it("rc_limit: the upper limit with its basis and evidence (ADR 0021), older notes as before", () => {
    const text = (locale: Locale) => {
      const { t, number } = words(locale);
      return rcLimitNotes.map((note) => noticeText(t, number, note));
    };
    expect(text("ko")).toEqual([
      "RC 상한 154 Hz(엄격한 슈뢰더 154 Hz)",
      "RC 상한 308 Hz(엄격한 슈뢰더 154 Hz × 2)",
      "RC 상한 1,242 Hz(엄격한 슈뢰더 310 Hz × 4)",
      "RC 상한 200 Hz(너그러운 슈뢰더, 200 Hz 대역 T60 0.50초)",
      "RC 상한 400 Hz(너그러운 슈뢰더 200 Hz × 2, 대역 T60 0.50초)",
      // The band (160 Hz) is below the strict value, which the lenient basis keeps.
      "RC 상한 250 Hz(너그러운 슈뢰더, 엄격한 값 250 Hz)",
      "RC 상한 500 Hz(너그러운 슈뢰더, 엄격한 값 250 Hz × 2)",
      "RC 상한 287 Hz(위치 9곳 일치도)",
      "RC 상한 300 Hz(직접 입력)",
      // No room volume: the earlier line, and the hint to enter the volume after it.
      "RC 상한 500 Hz(자동)",
      "방 부피가 없어 자동 상한은 500 Hz입니다. 방 크기를 넣으면 슈뢰더 주파수로 정해집니다.",
      // A note from before the bases keeps its line.
      "RC 상한 310 Hz(자동, 슈뢰더 310 Hz)",
    ]);
    expect(text("en").slice(0, 8)).toEqual([
      "RC upper limit 154 Hz (strict Schroeder 154 Hz)",
      "RC upper limit 308 Hz (strict Schroeder 154 Hz × 2)",
      "RC upper limit 1,242 Hz (strict Schroeder 310 Hz × 4)",
      "RC upper limit 200 Hz (lenient Schroeder, T60 0.50 s in the 200 Hz band)",
      "RC upper limit 400 Hz (lenient Schroeder 200 Hz × 2, band T60 0.50 s)",
      "RC upper limit 250 Hz (lenient Schroeder, strict value 250 Hz)",
      "RC upper limit 500 Hz (lenient Schroeder, strict value 250 Hz × 2)",
      "RC upper limit 287 Hz (agreement of 9 positions)",
    ]);
    // Without a band the lenient basis falls back to the strict value; a strict note's band is not evidence.
    const { t, number } = words("ko");
    const limit = (note: Partial<RcLimit>) => noticeText(t, number, { code: "rc_limit", hz: 200, auto: true, basis: "lenient", factor: 1, schroeder_hz: null, band_hz: 200, band_t60_s: 0.5, positions: null, ...note });
    expect(limit({})).toBe("RC 상한 200 Hz(너그러운 슈뢰더, 200 Hz 대역 T60 0.50초)");
    expect(limit({ hz: 154, basis: "strict", schroeder_hz: 154 })).toBe("RC 상한 154 Hz(엄격한 슈뢰더 154 Hz)");
  });

  it("reads a ceiling cached before the bases without evidence", () => {
    const { t, number } = words("ko");
    const legacy = { kind: "legacy", hz: 310.42, auto: true, schroeder_hz: 310.42 } as const;
    expect(noticeText(t, number, { ...legacy, auto: false })).toBe("RC 상한 310 Hz(직접 입력)");
    expect(noticeText(t, number, { ...legacy, schroeder_hz: null })).toBe("RC 상한 310 Hz(자동)");
  });

  it("shows a code the catalog has no sentence for as an unknown notice, never raw", () => {
    expect(lines("ko", [n("made_up_note", { role: "L", value: "1" })])).toEqual(["알 수 없는 알림"]);
    expect(lines("en", [n("made_up_note", { role: "L", value: "1" })])).toEqual(["Unknown notice"]);
  });

  it("reports only nonzero low-protection changes in both languages", () => {
    const base = { role: "SW1 + SW2", rolloff_hz: 22 };
    expect(lines("ko", [lowProtect({ ...base, reduced: 2, cuts: 1 })])).toEqual([
      "저역 하한(SW1 + SW2): 22 Hz 아래 부스트 안 함 · 이득을 낮춘 부스트 밴드 2개 · 추가한 보호 컷 1개",
    ]);
    expect(lines("en", [lowProtect({ ...base, reduced: 2, cuts: 1 })])).toEqual([
      "Low limit (SW1 + SW2): no boost below 22 Hz · Boost bands reduced: 2 · Protective cuts added: 1",
    ]);
    for (const locale of ["ko", "en"] as const) {
      const reduced = lines(locale, [lowProtect({ ...base, reduced: 2 })])[0];
      const cuts = lines(locale, [lowProtect({ ...base, cuts: 3, hp_hz: 16 })])[0];
      expect(reduced).toContain(words(locale).t("notice.low_protect.reduced", { count: "2" }));
      expect(reduced).not.toContain(words(locale).t("notice.low_protect.cuts", { count: "0" }));
      expect(cuts).toContain(words(locale).t("notice.low_protect.cuts", { count: "3" }));
      expect(cuts).not.toContain(words(locale).t("notice.low_protect.reduced", { count: "0" }));
      const failure = lowProtect({ ...base, limited: false, reduced: 2, cuts: 4 });
      expect(lowProtectFailures([failure])).toEqual([failure]);
      expect(lines(locale, [failure])[0]).toContain(words(locale).t("notice.low_protect.cuts", { count: "4" }));
    }
  });

  it("distinguishes inherited group sub high-pass from a sub's own roll-off in both locales", () => {
    const inherited: Note = { code: "low_protect", role: "SW2", rolloff_hz: null, hp_hz: 21, hp_from: "SW1", limited: true, reduced: 0, cuts: 0 };
    const raised: Note = { code: "low_protect", role: "SW1", rolloff_hz: 20, hp_hz: 27, hp_from: "SW2", limited: true, reduced: 0, cuts: 0 };
    expect(lines("ko", [inherited])).toEqual(["저역 하한(SW2): SW1 기준에 맞춘 21 Hz 하이패스"]);
    expect(lines("en", [inherited])).toEqual(["Low limit (SW2): 21 Hz high-pass matched to SW1"]);
    expect(lines("ko", [raised])).toEqual(["저역 하한(SW1): 20 Hz 아래 부스트 안 함, 27 Hz 하이패스(SW2 기준)"]);
    expect(lines("en", [raised])).toEqual(["Low limit (SW1): no boost below 20 Hz, 27 Hz high-pass (from SW2)"]);
  });

  it("states 저역 하한 per channel: the roll-off, a sub's high-pass, and the bus that could not hold as a warning (ADR 0022)", () => {
    // A sub with the high-pass the engine adds (the roll-off over √2), a sub keeping the user's, a main, the bus.
    expect(lines("ko", lowProtectNotes)).toEqual([
      "저역 하한(SW1): 22 Hz 아래 부스트 안 함, 16 Hz 하이패스",
      "저역 하한(SW2): 28 Hz 아래 부스트 안 함, 25 Hz 하이패스",
      "저역 하한(L): 30 Hz 아래 부스트 안 함",
      "저역 하한: SW1 + SW2 채널의 22 Hz 아래 일부 주파수가 부스트 한도를 넘습니다.",
    ]);
    expect(lines("en", lowProtectNotes)).toEqual([
      "Low limit (SW1): no boost below 22 Hz, 16 Hz high-pass",
      "Low limit (SW2): no boost below 28 Hz, 25 Hz high-pass",
      "Low limit (L): no boost below 30 Hz",
      "Low limit (SW1 + SW2): boost still exceeds the limit at some frequencies below 22 Hz.",
    ]);
    // The engine's roll-offs are unrounded; each role reads as the screen's code, in a group too.
    expect(lines("ko", [lowProtect({ role: "Lb", rolloff_hz: 31.498026247371826 })])).toEqual(["저역 하한(Lrs): 31 Hz 아래 부스트 안 함"]);
    expect(lines("ko", [lowProtect({ role: "Tfl + Tfr", rolloff_hz: 40, limited: false })])).toEqual(["저역 하한: Ltf + Rtf 채널의 40 Hz 아래 일부 주파수가 부스트 한도를 넘습니다."]);
    // Only the bus that exceeds the bound is a warning; it says what to do.
    expect(lowProtectFailures(lowProtectNotes)).toEqual([lowProtectNotes[3]]);
    const { t } = words("ko");
    expect(t(LOW_PROTECT_NEXT)).toBe("부스트 상한을 낮춘 뒤 '다시 보정하기'를 누르십시오.");
    expect(words("en").t(LOW_PROTECT_NEXT)).toBe("Lower the boost limit, then press 'Correct again'.");
  });
});

describe("저음 도착 맞추기, 방 울림 줄이기 and 고역 위상 맞추기 (ADR 0025, 0030)", () => {
  it("reads every case the service sends as a line per record, in both languages", () => {
    expect(lines("ko", lfNoteCases)).toEqual([
      "저음 도착 맞추기(L): 위상 보정 강도 100 %, 고음과의 도착 시간 차이 +0.4 ms (+는 저음이 늦게 도착)",
      "저음 도착 맞추기(Ltf): 위상 보정 강도 75 %, 고음과의 도착 시간 차이 −1.2 ms (+는 저음이 늦게 도착), 지연·앞울림 한도로 도착을 완전히 맞추지 못함",
      "저음 도착 맞추기(C): 위상 보정 강도 0 %, 지연·앞울림 한도로 도착을 완전히 맞추지 못함",
      "방 울림 줄이기(L): 42 Hz 룸 모드의 측정 T60 0.82초, 목표 0.31초, 8.4 dB 컷",
      "방 울림 줄이기(L): 63 Hz 룸 모드의 측정 T60 0.55초, 목표 0.31초, 4.9 dB 컷",
      "방 울림 줄이기(Lrs): 목표 T60 0.31초, 컷을 적용할 룸 모드 없음",
      "고역 위상 맞추기(L): 상한 위의 위상 회전 +37°를 되돌림",
      "고역 위상 맞추기(R): 상한 위의 위상 회전 −115°를 되돌림, 지연 한도로 위상 회전이 일부 남음",
      "고역 위상 맞추기(C): 상한 위에 위상을 맞출 구간이 없어 회전 유지",
    ]);
    expect(lines("en", lfNoteCases)).toEqual([
      "Align bass arrival (L): phase correction strength 100%, bass arrival relative to treble +0.4 ms (+ means bass arrives later)",
      "Align bass arrival (Ltf): phase correction strength 75%, bass arrival relative to treble −1.2 ms (+ means bass arrives later), partial alignment due to delay and pre-ringing limits",
      "Align bass arrival (C): phase correction strength 0%, partial alignment due to delay and pre-ringing limits",
      "Shorten room ringing (L): 42 Hz room mode measured T60 0.82 s, target 0.31 s, 8.4 dB cut",
      "Shorten room ringing (L): 63 Hz room mode measured T60 0.55 s, target 0.31 s, 4.9 dB cut",
      "Shorten room ringing (Lrs): target T60 0.31 s, no room mode eligible for a cut",
      "Align treble phase (L): unwound a +37° rotation above the upper limit",
      "Align treble phase (R): unwound a −115° rotation above the upper limit, some rotation remains due to the delay limit",
      "Align treble phase (C): no range left above the upper limit, so the rotation remains",
    ]);
  });

  it("rounds the engine's unrounded values and reads a cut depth by its size whatever its sign", () => {
    expect(lines("ko", [{ code: "lf_align", role: "R", strength: 0.6666666666666666, arrival_ms: 2.4999999999999996, limited: false }])).toEqual([
      "저음 도착 맞추기(R): 위상 보정 강도 67 %, 고음과의 도착 시간 차이 +2.5 ms (+는 저음이 늦게 도착)",
    ]);
    expect(lines("ko", [{ code: "mode_decay", role: "C", target_t60_s: 0.25, modes: [{ hz: 51.8, t60_s: 0.6123, cut_db: 6 }] }])).toEqual([
      "방 울림 줄이기(C): 52 Hz 룸 모드의 측정 T60 0.61초, 목표 0.25초, 6.0 dB 컷",
    ]);
  });
});

describe("extra correction bands (ADR 0024)", () => {
  it("rc_bands: every band of the merged set after the calculation, in both languages", () => {
    const [one, two, merged] = rcBandsNotes;
    expect(one).toEqual({ code: "rc_bands", bands: [{ lo_hz: 20, hi_hz: 310.42 }, { lo_hz: 15000, hi_hz: 20000 }] });
    expect(lines("ko", [one!])).toEqual(["RC 보정 구간 20~310 Hz, 15,000~20,000 Hz"]);
    expect(lines("en", [one!])).toEqual(["RC correction bands 20–310 Hz, 15,000–20,000 Hz"]);
    expect(lines("ko", [two!])).toEqual(["RC 보정 구간 20~310 Hz, 2,000~4,000 Hz, 15,000~20,000 Hz"]);
    // A band overlapping the RC band is merged into it by the engine: one band.
    expect(lines("ko", [merged!])).toEqual(["RC 보정 구간 20~800 Hz"]);
  });

  it("says at the refused input what to enter instead, for each reason the service gives", () => {
    const two = { ...baseSettings, rc_bands: [{ lo_hz: 2000, hi_hz: 4000 }, { lo_hz: 15000, hi_hz: 20000 }] };
    const text = (locale: Locale, rejection: RangeRejection, settings = two) => {
      const { t, number } = words(locale);
      return rangeRejectionText(t, number, rejection, rejectionPlace(rejection, settings));
    };
    const refusal = (edit: RangeRejection["edit"], params: Record<string, string>): RangeRejection => ({ edit, error: ipcError("invalid_request", "", { field: edit.kind, ...params }) });
    expect(text("ko", refusal({ kind: "low_limit", value: { kind: "manual", hz: 15 } }, { reason: "low_limit_range", min: "20", max: "200" }))).toBe("20–200 Hz 사이의 값을 넣으십시오.");
    expect(text("en", refusal({ kind: "low_limit", value: { kind: "manual", hz: 15 } }, { reason: "low_limit_range", min: "20", max: "200" }))).toBe("Enter a value in 20–200 Hz.");
    expect(text("ko", refusal({ kind: "low_limit", value: { kind: "manual", hz: 160 } }, { reason: "low_limit_above_hi", hi_hz: "150" }))).toBe("상한 150 Hz보다 낮은 값을 넣으십시오.");
    expect(text("ko", refusal({ kind: "rc_hi", hz: 120 }, { reason: "rc_hi_below_lo", lo_hz: "150" }))).toBe("하한 150 Hz보다 높은 값을 넣으십시오.");
    expect(text("en", refusal({ kind: "rc_hi", hz: 120 }, { reason: "rc_hi_below_lo", lo_hz: "150" }))).toBe("Enter a value above the lower limit, 150 Hz.");
    expect(text("ko", refusal({ kind: "rc_hi", hz: 30000 }, { reason: "rc_hi_range", min: "100", max: "20000" }))).toBe("100–20000 Hz 사이의 값을 넣으십시오.");
    expect(text("ko", refusal({ kind: "rc_bands", bands: [] }, { reason: "rc_band_count", max: "4" }))).toBe("추가 구간은 4개까지 둘 수 있습니다.");
    // A band: the upper edge set below the lower one says to stay above it; the lower edge set above the upper one, below it.
    expect(text("ko", refusedBandEdit)).toBe("하한 15,000 Hz보다 높은 값을 넣으십시오.");
    expect(text("en", refusedBandEdit)).toBe("Enter a value above the lower limit, 15,000 Hz.");
    expect(text("ko", refusal({ kind: "rc_bands", bands: [] }, { reason: "rc_band_range", index: "1", lo_hz: "5000", hi_hz: "4000" }))).toBe("상한 4,000 Hz보다 낮은 값을 넣으십시오.");
    expect(text("ko", refusal({ kind: "rc_bands", bands: [] }, { reason: "rc_band_range", index: "2", lo_hz: "15000", hi_hz: "25000" }))).toBe("20–20000 Hz 사이의 값을 넣으십시오.");
    expect(text("ko", refusal({ kind: "rc_bands", bands: [] }, { reason: "rc_band_range", index: "3", lo_hz: "10", hi_hz: "50" }))).toBe("하한이 상한보다 낮고 20–20000 Hz 안에 드는 구간을 넣으십시오.");
  });
});

it("names level differences and mixed measurements in both languages", () => {
  for (const locale of ["ko", "en"] as const) {
    const notes = lines(locale, [
      n("calibration_position_levels", { positions: "1,3", difference_db: "20" }),
      n("calibration_mixed_sources", { position: "2", roles: "R,Tfl" }),
    ]);
    expect(notes).toHaveLength(2);
    expect(notes[0]).toContain("1,3");
    expect(notes[0]).toContain("20 dB");
    expect(notes[1]).toContain("2");
    expect(notes[1]).toContain("R·Ltf");
  }
});
