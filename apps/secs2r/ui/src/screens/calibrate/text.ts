// Words and numbers of the 보정 screen: mode names, group names, notice
// codes as sentences, sub modes and filter specs. The service sends codes
// and numbers (ADR 0003); these helpers turn them into the current
// language and never compute an engine value.
import { isMessageKey, type MessageKey, type MessageParams } from "../../i18n";
import { plainNumber, signedNumber, type FormatNumber, type Translate } from "../../i18n/react";
import type { ConfigResult } from "../../ipc/bindings/ConfigResult";
import type { GuardCause } from "../../ipc/bindings/GuardCause";
import type { Mode } from "../../ipc/bindings/Mode";
import type { ModeSpecResult } from "../../ipc/bindings/ModeSpecResult";
import type { Note } from "../../ipc/bindings/Note";
import type { Notice } from "../../ipc/bindings/Notice";
import type { RcCeiling } from "../../ipc/bindings/RcCeiling";
import type { TargetResult } from "../../ipc/bindings/TargetResult";
import { CALIBRATION_LIMITS, DESIGN_RATE, MIMO_MIN_POSITIONS } from "../../ipc/bindings/rules";
import { roleCode } from "../../ui/maps/geometry";
import type { RangeRejection, RejectionPlace } from "./settingsView";
import type { CalibrateJob } from "./types";

export { signedNumber, type FormatNumber };

export const MODES: readonly Mode[] = ["zero", "mixed", "linear", "ultra"];

export const MODE_NAME: Record<Mode, MessageKey> = {
  zero: "calibrate.mode.zero",
  mixed: "calibrate.mode.mixed",
  linear: "calibrate.mode.linear",
  ultra: "calibrate.mode.ultra",
};

export const MODE_EFFECT: Record<Mode, MessageKey> = {
  zero: "calibrate.mode.zero.effect",
  mixed: "calibrate.mode.mixed.effect",
  linear: "calibrate.mode.linear.effect",
  ultra: "calibrate.mode.ultra.effect",
};

export const RUNNING_TEXT: Record<CalibrateJob, MessageKey> = {
  calibrate: "calibrate.running.calibrate",
  calibrate_subs: "calibrate.running.calibrate_subs",
  recommend_xo: "calibrate.running.recommend_xo",
  mimo: "calibrate.running.mimo",
};

export const FAILED_TEXT: Record<CalibrateJob, MessageKey> = {
  calibrate: "calibrate.failed.calibrate",
  calibrate_subs: "calibrate.failed.calibrate_subs",
  recommend_xo: "calibrate.failed.recommend_xo",
  mimo: "calibrate.failed.mimo",
};

/** "낮은 지연" or, for 초고지연, "초고지연 120 ms". */
export function modeName(t: Translate, number: FormatNumber, mode: Mode, ultraMs?: number): string {
  if (mode === "ultra" && ultraMs !== undefined) return t("calibrate.mode.ultra_ms", { ms: number(ultraMs) });
  return t(MODE_NAME[mode]);
}

/** The room-correction filter details from `mode_spec`; MIMO has its own section. */
export function modeSpecText(t: Translate, number: FormatNumber, spec: ModeSpecResult): string {
  if (spec.fir_taps <= 0) return t("calibrate.mode.spec.iir");
  return t("calibrate.mode.spec.fir", { taps: number(spec.fir_taps) });
}

/* ── Target curve ───────────────────────────────────────────────────────── */

/** The service's preset names (`TargetResult.presets`) in words: the name, and what the curve does to the sound. */
const TARGET_PRESET: Readonly<Record<string, { name: MessageKey; effect: MessageKey }>> = {
  default: { name: "calibrate.target.preset.default", effect: "calibrate.target.effect.default" },
  flat: { name: "calibrate.target.preset.flat", effect: "calibrate.target.effect.flat" },
  harman: { name: "calibrate.target.preset.harman", effect: "calibrate.target.effect.harman" },
  cinema: { name: "calibrate.target.preset.cinema", effect: "calibrate.target.effect.cinema" },
};

/** A target's name; null (edited or loaded points) is 사용자 지정. */
export function targetName(t: Translate, preset: string | null): string {
  if (preset === null) return t("calibrate.target.custom");
  const text = TARGET_PRESET[preset];
  return text ? t(text.name) : preset;
}

/** The presets to choose from, in the service's order: the 타겟 곡선 card and the graph's target menu both list these. */
export function targetPresets(t: Translate, target: TargetResult): { name: string; label: string }[] {
  return target.presets.map(([name]) => ({ name, label: targetName(t, name) }));
}

/** What the target does to the sound, in a sentence or two; null for a preset this screen has no words for. */
export function targetEffect(t: Translate, preset: string | null): string | null {
  if (preset === null) return t("calibrate.target.effect.custom");
  const text = TARGET_PRESET[preset];
  return text ? t(text.effect) : null;
}

/** The bass and the treble of the target: its lowest and highest points. 사용자 지정 counts its points too. Null without points. */
export function targetLevels(t: Translate, number: FormatNumber, { points, preset }: TargetResult): string | null {
  const sorted = [...points].sort(([a], [b]) => a - b);
  const bass = sorted[0];
  const treble = sorted[sorted.length - 1];
  if (!bass || !treble) return null;
  // Dragged points have two decimals; one is enough here, and whole levels (every preset) need none.
  const tenths = [bass[1], treble[1]].map((db) => Math.round(db * 10) / 10 || 0);
  const digits = tenths.every(Number.isInteger) ? 0 : 1;
  const levels = t("calibrate.target.levels", {
    bass_hz: number(bass[0]),
    bass: signedNumber(number, tenths[0]!, digits),
    treble_hz: number(treble[0]),
    treble: signedNumber(number, tenths[1]!, digits),
  });
  return preset === null ? `${t("calibrate.target.points", { count: number(points.length) })} · ${levels}` : levels;
}

/* ── Speaker groups ─────────────────────────────────────────────────────── */

/** Configuration group keys (the model's Korean names, stored as is in .secs) to catalog keys. */
const GROUP_KEY: Readonly<Record<string, MessageKey>> = {
  프론트: "calibrate.group.front",
  센터: "calibrate.group.center",
  서브: "calibrate.group.sub",
  서라운드: "calibrate.group.surround",
  백: "calibrate.group.back",
  와이드: "calibrate.group.wide",
  탑: "calibrate.group.top",
  하이트: "calibrate.group.height",
  기타: "calibrate.group.other",
};

const SUB_GROUP = "서브";

export function groupName(t: Translate, group: string): string {
  const key = GROUP_KEY[group];
  return key ? t(key) : group;
}

/** Sub roles in configuration order. */
export function subRoles(config: ConfigResult): string[] {
  return config.speakers.filter((s, i) => s.size === "sub" || config.groups.some((g) => g.key === SUB_GROUP && g.speaker_indices.includes(i))).map((s) => s.role);
}

/** Groups that get a crossover: every main group, when the configuration has subs (upstream `xo_group_names`). */
export function xoGroups(config: ConfigResult): string[] {
  if (subRoles(config).length === 0) return [];
  return config.groups.filter((g) => g.key !== SUB_GROUP).map((g) => g.key);
}

/** The group of a role (null when unknown). */
export function groupOf(config: ConfigResult, role: string): string | null {
  const index = config.speakers.findIndex((s) => s.role === role);
  return config.groups.find((g) => g.speaker_indices.includes(index))?.key ?? null;
}

/* ── Notices ────────────────────────────────────────────────────────────── */

const num = (value: string | undefined) => (value === undefined ? Number.NaN : Number(value));

type PhaseNote = Extract<Note, { code: "phase_strength" | "phase_band" }>;

/** phase_band's `hz` is the same fraction as phase_strength, not hertz
 * (secs-engine rc.rs). Adjacent phase notes share a line; a null band says off.
 */
function phaseText(t: Translate, number: FormatNumber, notes: readonly PhaseNote[]): string[] {
  const values = new Map<string, { strength?: number; band?: number | null }>();
  for (const note of notes) {
    if (note.code === "phase_strength") {
      for (const { role, value } of note.values) {
        const entry = values.get(role) ?? {};
        entry.strength ??= value;
        values.set(role, entry);
      }
    } else {
      for (const { role, hz } of note.values) {
        const entry = values.get(role) ?? {};
        if (entry.band === undefined) entry.band = hz;
        values.set(role, entry);
      }
    }
  }
  if (values.size === 0) return [];
  return [t("notice.phase_strength", { values: [...values].map(([role, { strength, band }]) => `${roleCode(role)} ${band === null ? t("notice.phase_strength.off") : number(strength ?? band ?? Number.NaN, 2)}`).join(", ") })];
}

function guardText(t: Translate, number: FormatNumber, cause: GuardCause, action: string): string {
  const at = (position: number | null) => position === null ? "" : t("notice.mimo_guard.position", { position: number(position) });
  const causes: string[] = [];
  if (cause.band) causes.push(at(cause.band_position) + t("notice.mimo_guard.band", { lo: number(cause.band.lo_hz), hi: number(cause.band.hi_hz), db: signedNumber(number, cause.band.db, 1) }));
  if (cause.tail) causes.push(at(cause.tail_position) + t("notice.mimo_guard.tail", { hz: number(cause.tail.hz), db: signedNumber(number, cause.tail.db, 1) }));
  return [...causes, action].join(" · ");
}

/** A typed engine note reads its own values and lists, never Notice.params. */
export function noteTexts(t: Translate, number: FormatNumber, note: Note): (string | null)[] {
  const signed = (value: number, digits = 1) => signedNumber(number, value, digits);
  // Some MIMO codes have no catalog sentence today. Keep the existing unknown
  // notice rather than adding copy as part of this wire-only change.
  const catalog = (key: string, params: MessageParams = {}) => isMessageKey(key) ? t(key, params) : null;
  switch (note.code) {
    case "polarity_reversed":
      return [t("notice.polarity_reversed", { code: roleCode(note.role), compared: number(note.compared), opposite: number(note.opposite), confidence: number(note.confidence, 2) })];
    case "polarity_split":
      return [t("notice.polarity_split", { a: note.groups.a.map(roleCode).join("·"), b: note.groups.b.map(roleCode).join("·"), confidence: number(note.confidence, 2) })];
    case "pair_phase": {
      const spans: { lo: number; hi: number; phase: number; loss: number }[] = [];
      for (const { lo_hz: lo, hi_hz: hi, phase_deg: phase, loss_db: loss } of note.bands) {
        const previous = spans.at(-1);
        if (previous && Math.abs(previous.hi - lo) <= 1) {
          previous.hi = hi;
          if (loss < previous.loss) {
            previous.phase = phase;
            previous.loss = loss;
          }
        } else spans.push({ lo, hi, phase, loss });
      }
      return spans.length === 0 ? [] : [t("notice.pair_phase", {
        a: roleCode(note.a), b: roleCode(note.b),
        spans: spans.map(({ lo, hi, phase, loss }) => t("notice.pair_phase.span", { lo: number(lo), hi: number(hi), phase: number(phase), loss: number(loss) })).join(", "),
      })];
    }
    case "lift_capped":
      return [t("notice.lift_capped", { from_ms: number(note.from_ms, 1), taps: number(note.taps), lift_ms: number(note.lift_ms, 1) })];
    case "sub_filters":
      return note.filters.map(({ role, value }) => t("notice.sub_filters", {
        code: roleCode(role), filters: filterSpec(t, number, [value.hp_hz, value.hp_type], [value.lp_hz, value.lp_type], value.peq.map(({ hz, q, gain_db }) => [hz, q, gain_db])),
      }));
    case "low_protect": {
      const roles = note.role.split(" + ").map(roleCode).join(" + ");
      // The automatic limit bounds a main's crossover PEQ at that main's own
      // roll-off, so the sentence names the filter and not the whole channel.
      const code = note.xo_peq ? `${roles} ${t("calibrate.xo.peq")}` : roles;
      const rolloff_hz = note.rolloff_hz === null ? "" : number(note.rolloff_hz);
      const hp_hz = note.hp_hz === null ? "" : number(note.hp_hz);
      const from = note.hp_from ? roleCode(note.hp_from) : "";
      const params = { code, rolloff_hz, hp_hz, from };
      const key: MessageKey = !note.limited
        ? "notice.low_protect.limited"
        : note.hp_hz !== null
          ? note.rolloff_hz === null
            ? (note.hp_from ? "notice.low_protect.hp_inherited" : "notice.low_protect.hp_only")
            : (note.hp_from ? "notice.low_protect.hp_from" : "notice.low_protect.hp")
          : "notice.low_protect";
      const text = t(key, params);
      const changes: string[] = [];
      if (note.reduced > 0) changes.push(t("notice.low_protect.reduced", { count: number(note.reduced) }));
      if (note.cuts > 0) changes.push(t("notice.low_protect.cuts", { count: number(note.cuts) }));
      return [[text, ...changes].join(" · ")];
    }
    case "rc_limit":
      return [rcCeilingText(t, number, note)];
    case "rc_bands":
      return note.bands.length === 0 ? [] : [t("notice.rc_bands", { bands: note.bands.map(({ lo_hz, hi_hz }) => t("notice.rc_bands.band", { lo: number(lo_hz), hi: number(hi_hz) })).join(", ") })];
    case "rc_range_crossed":
      return [t("notice.rc_range_crossed", { lo_hz: number(note.lo_hz), hi_hz: number(note.hi_hz) })];
    case "lf_align": {
      const params = { role: roleCode(note.role), strength: t("calibrate.unit.percent", { value: number(note.strength * 100) }), arrival: note.arrival_ms === null ? "" : signed(note.arrival_ms) };
      const text = t(note.arrival_ms === null ? "notice.lf_align.no_arrival" : "notice.lf_align", params);
      return [note.limited ? `${text}, ${t("notice.lf_align.limited")}` : text];
    }
    case "mode_decay":
      // The old renderer prints a separate sentence for each cut mode.
      return note.modes.length === 0
        ? [t("notice.mode_decay_none", { role: roleCode(note.role), target_s: number(note.target_t60_s, 2) })]
        : note.modes.map((mode) => t("notice.mode_decay", { role: roleCode(note.role), hz: number(mode.hz), t60_s: number(mode.t60_s, 2), target_s: number(note.target_t60_s, 2), depth_db: number(Math.abs(mode.cut_db), 1) }));
    case "hf_phase": {
      if (note.rotation_deg === null) return [t("notice.hf_phase_none", { role: roleCode(note.role) })];
      const text = t("notice.hf_phase", { role: roleCode(note.role), rotation: signed(note.rotation_deg, 0) });
      return [note.limited ? `${text}, ${t("notice.hf_phase.limited")}` : text];
    }
    case "dip_limit":
      return note.dips.length === 0 ? [] : [t("notice.dip_limit", { code: roleCode(note.role), dips: note.dips.map(({ hz, depth_db, fill_db }) => t("notice.dip_limit.dip", { hz: number(hz), depth: number(depth_db, 1), fill: number(fill_db, 1) })).join(", ") })];
    case "input_hp_removed":
      return [t("notice.input_hp_removed")];
    case "latency":
      return [t("notice.latency", { latency_ms: number(note.latency_ms, 1), lift_ms: number(note.lift_ms, 1), main_extra_ms: number(note.main_extra_ms, 1) })];
    case "phase_strength":
    case "phase_band":
      return phaseText(t, number, [note]);
    case "long_mode_boost":
      return note.modes.length === 0 ? [] : [t("notice.long_mode_boost", { cap_db: number(note.cap_db, 1), modes: note.modes.map(({ hz }) => `${number(hz)} Hz`).join(", "), count: note.modes.length })];
    case "gd_cuts":
      return note.cuts.length === 0 ? [] : [t("notice.gd_cuts", { code: roleCode(note.role), count: note.cuts.length })];
    case "ba_cost":
      return [t("notice.ba_cost", { value: number(note.value, 2) })];
    case "ba_bus_pass":
      return [t(note.kept_first ? "notice.ba_bus_pass.kept_first" : "notice.ba_bus_pass", { first: number(note.first, 2), second: number(note.kept_first ? note.first : note.second, 2) })];
    case "ba_manual":
      return [t("notice.ba_manual")];
    case "layout_fallback":
      return [t("notice.layout_fallback", { value: note.value })];
    case "layout":
      return [t("notice.layout", { value: note.value })];
    case "two_way":
      return note.roles.length === 0 ? [] : [t("notice.two_way", { roles: note.roles.map(roleCode).join("·"), gain_db: signed(note.gain_db), xo_hz: number(note.xo_hz) })];
    case "bus_gain_anchored":
      return [t("notice.bus_gain_anchored", { value: signed(note.value) })];
    case "mimo": {
      const mimo = note.note;
      switch (mimo.code) {
        case "iir_seed_fallback": return [t("notice.mimo_iir_seed_fallback", { code: roleCode(mimo.support) })];
        case "insufficient_positions": return [catalog("notice.mimo_insufficient_positions", { measured: number(mimo.measured), required: number(MIMO_MIN_POSITIONS) })];
        case "excluded_supports": return mimo.roles.map((role) => catalog("notice.mimo_support_excluded", { code: roleCode(role) }));
        case "support_ranges": return mimo.ranges.map(({ role, value }) => catalog("notice.mimo_support_range", { code: roleCode(role), enabled: String(value !== null), lo_hz: value === null ? "" : number(value.lo_hz), hi_hz: value === null ? "" : number(value.hi_hz) }));
        case "guard_reduced": return [guardText(t, number, mimo.cause, t("notice.mimo_guard_reduced", { code: roleCode(mimo.role), gain_db: signed(mimo.gain_db) }))];
        case "guard_disabled": return [guardText(t, number, mimo.cause, mimo.support
          ? t("notice.mimo_guard_disabled_support", { code: roleCode(mimo.role), support: roleCode(mimo.support) })
          : t("notice.mimo_guard_disabled", { code: roleCode(mimo.role) }))];
        case "support_limit": return [catalog("notice.mimo_support_limit", { max_supports: number(mimo.max_supports) })];
        case "fir_budget": return [catalog("notice.mimo_fir_budget", { support_count: number(mimo.support_count), taps_total: number(mimo.taps_total), sample_rate_hz: number(DESIGN_RATE) })];
        default: {
          const exhaustive: never = mimo;
          return exhaustive;
        }
      }
    }
    default: {
      const exhaustive: never = note;
      return exhaustive;
    }
  }
}

/** Calculation notes read typed lists. Adjacent long-mode, GD-cut and two-way
 * notes retain their existing shared sentence, as does the explicit phase pair.
 */
export function noteLines(t: Translate, number: FormatNumber, notes: readonly (Notice | Note)[], lfAlign: boolean, lfAlignAvailable = true): string[] {
  const texts: (string | null)[] = [];
  let phase: PhaseNote[] = [];
  const pending: { collection: Extract<Note, { code: "long_mode_boost" | "gd_cuts" | "two_way" }> | null } = { collection: null };
  const flushPhase = () => {
    texts.push(...phaseText(t, number, phase));
    phase = [];
  };
  const flushCollection = () => {
    if (pending.collection) texts.push(...noteTexts(t, number, pending.collection));
    pending.collection = null;
  };
  for (const note of notes) {
    if (!("params" in note)) {
      if (note.code === "phase_strength" || note.code === "phase_band") {
        if (note.values.length > 0) {
          flushCollection();
          phase.push(note);
        }
        continue;
      }
      const lines = noteTexts(t, number, note);
      // Empty lists previously emitted no records and did not split a shared sentence.
      if (lines.length === 0) continue;
      flushPhase();
      const collection = pending.collection;
      if (note.code === "long_mode_boost" && collection?.code === "long_mode_boost") {
        pending.collection = { ...collection, modes: [...collection.modes, ...note.modes] };
      } else if (note.code === "gd_cuts" && collection?.code === "gd_cuts" && note.role === collection.role) {
        pending.collection = { ...collection, cuts: [...collection.cuts, ...note.cuts] };
      } else if (note.code === "two_way" && collection?.code === "two_way") {
        pending.collection = { ...collection, roles: [...collection.roles, ...note.roles] };
      } else {
        flushCollection();
        if (note.code === "long_mode_boost" || note.code === "gd_cuts" || note.code === "two_way") pending.collection = note;
        else texts.push(...lines);
      }
    } else {
      flushPhase();
      flushCollection();
      texts.push(noticeRecordText(t, number, note, [note]));
    }
  }
  flushPhase();
  flushCollection();
  const lines = texts.map((line) => line ?? t("jobs.log.unknown"));
  // The hint names a setting the mode must allow: zero mode has no bass arrival alignment.
  if (!lfAlign && lfAlignAvailable && notes.some((note) => note.code === "pair_phase" && ("params" in note || note.bands.length > 0))) lines.push(t("notice.pair_phase.hint"));
  return lines;
}

/** Service notices remain scalar; engine notes and the RC ceiling read typed fields. */
export function noticeText(t: Translate, number: FormatNumber, note: Notice | Note | RcCeiling, run: readonly (Notice | Note)[] = []): string | null {
  if ("kind" in note) return note.kind === "note" ? noteTexts(t, number, note.note)[0] ?? null : rcCeilingText(t, number, note);
  if (!("params" in note)) return noteTexts(t, number, note)[0] ?? null;
  const records = run.filter((value): value is Notice => "params" in value);
  return noticeRecordText(t, number, note, records.length === 0 ? [note] : records);
}

/** Basis evidence is present only on a typed rc_limit note; legacy ceilings keep their catalog keys. */
function rcCeilingText(t: Translate, number: FormatNumber, limit: Extract<Note, { code: "rc_limit" }> | Extract<RcCeiling, { kind: "legacy" }>): string {
  const params: MessageParams = { hz: number(limit.hz) };
  if (!limit.auto) return t("notice.rc_limit.manual", params);
  if ("code" in limit) {
    const times = limit.factor > 1;
    if (times) params.factor = number(limit.factor);
    if (limit.basis === "agreement" && limit.positions !== null) return t("notice.rc_limit.agreement", { ...params, positions: number(limit.positions) });
    if (limit.basis === "lenient" && limit.band_hz !== null && (limit.schroeder_hz === null || limit.band_hz >= limit.schroeder_hz)) {
      return t(times ? "notice.rc_limit.lenient.factor" : "notice.rc_limit.lenient", { ...params, band_hz: number(limit.band_hz), t60: limit.band_t60_s === null ? "" : number(limit.band_t60_s, 2) });
    }
    if (limit.schroeder_hz === null) return t("notice.rc_limit.auto", params);
    params.schroeder_hz = number(limit.schroeder_hz);
    if (limit.basis === "lenient") return t(times ? "notice.rc_limit.lenient_strict.factor" : "notice.rc_limit.lenient_strict", params);
    if (limit.basis === "strict") return t(times ? "notice.rc_limit.strict.factor" : "notice.rc_limit.strict", params);
  }
  return limit.schroeder_hz === null ? t("notice.rc_limit.auto", params) : t("notice.rc_limit.schroeder", { ...params, schroeder_hz: number(limit.schroeder_hz) });
}

function noticeRecordText(t: Translate, number: FormatNumber, notice: Notice, run: readonly Notice[]): string | null {
  const p = notice.params;
  const f = (key: string, digits = 0) => {
    const value = num(p[key]);
    return Number.isFinite(value) ? number(value, digits) : (p[key] ?? "");
  };
  const signed = (key: string, digits = 1) => {
    const value = num(p[key]);
    return Number.isFinite(value) ? signedNumber(number, value, digits) : (p[key] ?? "");
  };
  const code = (key = "role") => roleCode(p[key] ?? "");
  const hz = (value: string | undefined) => `${number(num(value))} Hz`;
  const params: MessageParams = {};
  let key: string = `notice.${notice.code}`;
  /** A phrase that follows the note's own after a comma (lf_align's pull limit). */
  let after: MessageKey | null = null;
  switch (notice.code) {
    case "mimo_guard_reduced":
    case "mimo_guard_disabled": {
      // Each guard names the position it judged (ADR 0036): the band and the tail can differ.
      const at = (key: string) => (p[key] !== undefined ? t("notice.mimo_guard.position", { position: f(key) }) : "");
      const causes: string[] = [];
      if (p.band_lo_hz !== undefined && p.band_hi_hz !== undefined && p.band_db !== undefined) {
        causes.push(at("band_position") + t("notice.mimo_guard.band", { lo: f("band_lo_hz"), hi: f("band_hi_hz"), db: signed("band_db") }));
      }
      if (p.mode_hz !== undefined && p.tail_db !== undefined) {
        causes.push(at("tail_position") + t("notice.mimo_guard.tail", { hz: f("mode_hz"), db: signed("tail_db") }));
      }
      const action = notice.code === "mimo_guard_reduced"
        ? t("notice.mimo_guard_reduced", { code: code(), gain_db: signed("gain_db") })
        : p.support !== undefined
          ? t("notice.mimo_guard_disabled_support", { code: code(), support: code("support") })
          : t("notice.mimo_guard_disabled", { code: code() });
      return [...causes, action].join(" · ");
    }
    case "measurement_resampled":
      if (num(p.count) === 1) key = "notice.measurement_resampled.one";
      Object.assign(params, { count: f("count"), target_hz: f("target_hz") });
      break;
    case "rc_limit":
      key = rcLimit(p, params, f);
      break;
    case "rc_room_volume":
      params.volume_m3 = f("volume_m3");
      break;
    case "rc_auto_cap":
      params.hz = f("hz");
      break;
    case "rc_bands":
      // The merged correction band set after the calculation (ADR 0024), one record per band: every band of it, the primary's included.
      params.bands = run.map((band) => t("notice.rc_bands.band", { lo: number(num(band.params.lo_hz)), hi: number(num(band.params.hi_hz)) })).join(", ");
      break;
    case "lf_align": {
      // One per main (ADR 0025): the phase correction strength (0–1) as a percentage, the bass arrival left
      // against the treble when the engine could measure it (positive is later), and the pull limit when it cut the correction.
      const strength = num(p.strength);
      Object.assign(params, { role: code(), strength: Number.isFinite(strength) ? t("calibrate.unit.percent", { value: number(strength * 100) }) : (p.strength ?? "") });
      if (p.arrival_ms !== undefined) params.arrival = signed("arrival_ms", 1);
      else key = "notice.lf_align.no_arrival";
      if (p.limited === "true") after = "notice.lf_align.limited";
      break;
    }
    case "mode_decay": {
      // One per cut mode (ADR 0025). The depth reads as a size: the sentence says it is a cut.
      const depth = num(p.depth_db);
      Object.assign(params, {
        role: code(),
        hz: f("hz"),
        t60_s: f("t60_s", 2),
        target_s: f("target_s", 2),
        depth_db: Number.isFinite(depth) ? number(Math.abs(depth), 1) : (p.depth_db ?? ""),
      });
      break;
    }
    case "mode_decay_none":
      Object.assign(params, { role: code(), target_s: f("target_s", 2) });
      break;
    case "hf_phase":
      // One per channel with a FIR (ADR 0030): the constant rotation above the band that was unwound, and the delay limit when it kept part of it.
      Object.assign(params, { role: code(), rotation: signed("rotation_deg", 0) });
      if (p.limited === "true") after = "notice.hf_phase.limited";
      break;
    case "hf_phase_none":
      params.role = code();
      break;
    case "dip_limit":
      // One record per limited dip; a channel with none sends no record.
      params.code = code();
      params.dips = run.map((dip) => t("notice.dip_limit.dip", {
        hz: number(num(dip.params.hz)), depth: number(num(dip.params.depth_db), 1), fill: number(num(dip.params.fill_db), 1),
      })).join(", ");
      break;
    case "pair_phase": {
      // One record per band. Adjacent bands share a span; its phase and loss both come from the band with the worst cancellation (ADR 0035).
      const spans: { lo: number; hi: number; phase: number; loss: number }[] = [];
      for (const band of run) {
        const [lo, hi, phase, loss] = [band.params.lo_hz, band.params.hi_hz, band.params.phase_deg, band.params.loss_db].map(num) as [number, number, number, number];
        const previous = spans.at(-1);
        if (previous && Math.abs(previous.hi - lo) <= 1) {
          previous.hi = hi;
          if (loss < previous.loss) {
            previous.phase = phase;
            previous.loss = loss;
          }
        } else spans.push({ lo, hi, phase, loss });
      }
      Object.assign(params, {
        a: code("a"), b: code("b"),
        spans: spans.map(({ lo, hi, phase, loss }) => t("notice.pair_phase.span", {
          lo: number(lo), hi: number(hi), phase: number(phase), loss: number(loss),
        })).join(", "),
      });
      break;
    }
    case "calibration_roles_unmeasured": {
      // Configured speakers with no measurement at any position: the engine and the exports leave them out (DEVIATIONS D60).
      const roles = (p.roles ?? "").split(",").filter(Boolean);
      if (roles.length === 1) key = "notice.calibration_roles_unmeasured.one";
      params.roles = roles.map(roleCode).join("·");
      break;
    }
    case "calibration_curve_invalid":
      // A curve attached to a measurement's source that could not be read; the calculation left it out.
      Object.assign(params, { code: code(), position: f("position") });
      break;
    case "mimo_iir_seed_fallback":
      // The support fit for one input kept its starting filters (secs-engine mimo/iir.rs, status -1).
      params.code = code("input");
      break;
    case "polarity_reversed":
      Object.assign(params, { code: code(), compared: f("compared"), opposite: f("opposite"), confidence: f("confidence", 2) });
      break;
    case "polarity_split":
      Object.assign(params, {
        a: (p.a ?? "").split(",").map(roleCode).join("·"),
        b: (p.b ?? "").split(",").map(roleCode).join("·"),
        confidence: f("confidence", 2),
      });
      break;
    case "sub_narrow_band":
      Object.assign(params, { code: code(), hp_hz: f("hp_hz"), lp_hz: f("lp_hz") });
      break;
    case "sub_high_gain":
      Object.assign(params, { code: code(), gain_db: signed("gain_db") });
      break;
    case "lift_capped":
      Object.assign(params, { from_ms: f("from_ms", 1), taps: f("taps"), lift_ms: f("lift_ms", 1) });
      break;
    case "latency":
      Object.assign(params, { latency_ms: f("latency_ms", 1), lift_ms: f("lift_ms", 1), main_extra_ms: f("main_extra_ms", 1) });
      break;
    case "phase_strength":
    case "phase_band": {
      // Per main, in the order the records name them: its strength, or 끔 where the band record says there is none.
      key = "notice.phase_strength";
      const roles = [...new Set(run.map((n) => n.params.role ?? ""))];
      params.values = roles
        .map((role) => {
          const strength = run.find((n) => n.code === "phase_strength" && n.params.role === role);
          const band = run.find((n) => n.code === "phase_band" && n.params.role === role);
          const off = band?.params.enabled === "false";
          const value = strength ? strength.params.strength : band?.params.hz;
          return `${roleCode(role)} ${off ? t("notice.phase_strength.off") : number(num(value), 2)}`;
        })
        .join(", ");
      break;
    }
    case "long_mode_boost":
      Object.assign(params, { cap_db: f("cap_db", 1), modes: run.map((n) => hz(n.params.hz)).join(", "), count: run.length });
      break;
    case "gd_cuts":
      Object.assign(params, { code: code(), count: run.length });
      break;
    case "two_way":
      Object.assign(params, { roles: run.map((n) => roleCode(n.params.role ?? "")).join("·"), gain_db: signed("gain_db"), xo_hz: f("xo_hz") });
      break;
    case "sub_filters":
    case "sub_filter_peq": {
      // One line per sub: its HP and LP, then each fixed PEQ (or their count when the PEQ records are not at hand).
      key = "notice.sub_filters";
      const peq = run
        .filter((n) => n.code === "sub_filter_peq")
        .map((n) => [num(n.params.hz), num(n.params.q), num(n.params.gain_db)] as const);
      const high: [number, string] = notice.code === "sub_filters" ? [num(p.hp_hz), p.hp_type ?? ""] : [0, ""];
      const low: [number, string] = notice.code === "sub_filters" ? [num(p.lp_hz), p.lp_type ?? ""] : [0, ""];
      const parts = [filterSpec(t, number, high, low, peq)].filter(Boolean);
      const count = num(p.peq_count);
      if (peq.length === 0 && count > 0) parts.push(t("calibrate.filters.peq", { count: number(count) }));
      Object.assign(params, { code: code(), filters: parts.join(" · ") });
      break;
    }
    case "ba_cost":
      params.value = f("value", 2);
      break;
    case "ba_bus_pass": {
      // Upstream prints the cost it ends with: the second pass's when it is lower, the first's when that is kept.
      const kept = p.kept_first === "true";
      if (kept) key = "notice.ba_bus_pass.kept_first";
      Object.assign(params, { first: f("first", 2), second: kept ? f("first", 2) : f("second", 2) });
      break;
    }
    case "bus_gain_anchored":
      params.value = signed("value");
      break;
    case "layout_fallback":
    case "layout":
      params.value = p.value ?? "";
      break;
    case "low_protect":
      // A sub bus or group note names its subs joined by ' + ' (secs-engine ba.rs).
      Object.assign(params, { code: (p.role ?? "").split(" + ").map(roleCode).join(" + "), rolloff_hz: f("rolloff_hz") });
      if (p.limited === "false") key = "notice.low_protect.limited";
      else if (p.hp_hz !== undefined) {
        params.hp_hz = f("hp_hz");
        if (p.hp_from !== undefined) params.from = roleCode(p.hp_from);
        key = p.rolloff_hz === undefined
          ? (p.hp_from !== undefined ? "notice.low_protect.hp_inherited" : "notice.low_protect.hp_only")
          : (p.hp_from !== undefined ? "notice.low_protect.hp_from" : "notice.low_protect.hp");
      } else key = "notice.low_protect";
      break;
  }
  if (!isMessageKey(key)) return null;
  let text = t(key, params);
  if (notice.code === "low_protect") {
    const changes: string[] = [];
    if (num(p.reduced) > 0) changes.push(t("notice.low_protect.reduced", { count: f("reduced") }));
    if (num(p.cuts) > 0) changes.push(t("notice.low_protect.cuts", { count: f("cuts") }));
    if (changes.length > 0) text = `${text} · ${changes.join(" · ")}`;
  }
  return after ? `${text}, ${t(after)}` : text;
}

/**
 * Protection notes whose realized response still exceeds the bound after
 * the bounded guard (ADR 0022, `limited` "false"): a warning with what to do,
 * never a calculation note.
 */
export function lowProtectFailures(notes: readonly (Notice | Note)[]): (Notice | Note)[] {
  return notes.filter((note) => note.code === "low_protect" && ("params" in note ? note.params.limited === "false" : !note.limited));
}

/** The warning's next step for `lowProtectFailures`. */
export const LOW_PROTECT_NEXT: MessageKey = "notice.low_protect.limited.next";

/** An automatic RC upper limit at or below the low limit (ADR 0064): a warning with what to do, never a calculation note. */
export function rangeWarnings(notes: readonly (Notice | Note)[]): (Notice | Note)[] {
  return notes.filter((note) => note.code === "rc_range_crossed");
}

/** The warning's next step for `rangeWarnings`. */
export const RANGE_CROSSED_NEXT: MessageKey = "notice.rc_range_crossed.next";

/** The polarity notice codes (ADR 0033): one main against the majority, or two groups with no majority. */
export type PolarityCode = "polarity_reversed" | "polarity_split";

/**
 * Polarity verdicts (ADR 0033): a warning with a fix, never a calculation
 * note. `polarity_reversed` names one main; `polarity_split` names two groups.
 */
export function polarityWarnings(notes: readonly (Notice | Note)[]): (Notice | Note)[] {
  return notes.filter((note) => note.code === "polarity_reversed" || note.code === "polarity_split");
}

/** The role a polarity warning's action opens or flips. */
export function polarityRole(note: Notice | Note): string {
  if ("params" in note) return note.code === "polarity_reversed" ? (note.params.role ?? "") : ((note.params.a ?? "").split(",")[0] ?? "");
  if (note.code === "polarity_reversed") return note.role;
  return note.code === "polarity_split" ? (note.groups.a[0] ?? "") : "";
}

/** The warning's next step for each polarity code. */
export const POLARITY_NEXT: Record<PolarityCode, MessageKey> = {
  polarity_reversed: "notice.polarity_reversed.next",
  polarity_split: "notice.polarity_split.next",
};

/** The RC lines about the room volume that follow an automatic upper limit (secs-service `result_lines().rc`). */
const VOLUME_LINES: ReadonlySet<string> = new Set(["rc_room_volume", "rc_no_room_volume", "rc_auto_cap"]);

/**
 * The range card's RC lines. The agreement basis uses no room volume, so the
 * volume lines that follow an automatic limit do not apply to it.
 */
export function rangeNotices(rc: readonly Notice[], limit: RcCeiling | null): (Notice | RcCeiling)[] {
  const note = limit?.kind === "note" ? limit.note : null;
  const agreement = note?.code === "rc_limit" && note.auto && note.basis === "agreement";
  return [...(limit ? [limit] : []), ...(agreement ? rc.filter((n) => !VOLUME_LINES.has(n.code)) : rc)];
}

/**
 * The RC upper limit with what set it (ADR 0021): the basis and its evidence
 * from the note's `basis`, `factor`, `schroeder_hz`, `band_hz`, `band_t60_s`
 * and `positions`. The lenient basis never goes below the strict value, so
 * its line names the band only where the band set the limit. A Schroeder
 * basis without a room volume, a manual limit and a note from before the
 * bases (no `basis`) keep their earlier lines.
 */
function rcLimit(p: Notice["params"], params: MessageParams, f: (key: string, digits?: number) => string): string {
  params.hz = f("hz");
  if (p.auto !== "true") return "notice.rc_limit.manual";
  const factor = num(p.factor);
  const times = Number.isFinite(factor) && factor > 1;
  if (times) params.factor = f("factor");
  const strict = num(p.schroeder_hz);
  const band = num(p.band_hz);
  if (p.basis === "agreement" && p.positions !== undefined) {
    params.positions = f("positions");
    return "notice.rc_limit.agreement";
  }
  if (p.basis === "lenient" && Number.isFinite(band) && !(band < strict)) {
    Object.assign(params, { band_hz: f("band_hz"), t60: f("band_t60_s", 2) });
    return times ? "notice.rc_limit.lenient.factor" : "notice.rc_limit.lenient";
  }
  if (!Number.isFinite(strict)) return "notice.rc_limit.auto";
  params.schroeder_hz = f("schroeder_hz");
  if (p.basis === "lenient") return times ? "notice.rc_limit.lenient_strict.factor" : "notice.rc_limit.lenient_strict";
  if (p.basis === "strict") return times ? "notice.rc_limit.strict.factor" : "notice.rc_limit.strict";
  return "notice.rc_limit.schroeder";
}

/* ── Range edits the service refused (ADR 0024) ─────────────────────────── */

/**
 * Why the service refused an edge or an extra band, as the instruction shown
 * at that input: the range to stay in, the other edge to stay below or
 * above, or how many extra bands there can be.
 */
export function rangeRejectionText(t: Translate, number: FormatNumber, { error }: RangeRejection, place: RejectionPlace): string {
  const p = error.params;
  const plain = (value: string | number | undefined) => {
    const n = Number(value);
    return Number.isFinite(n) ? plainNumber(number, n) : String(value ?? "");
  };
  const range = (min: string | number | undefined, max: string | number | undefined) => t("ui.number.range", { min: plain(min), max: plain(max), unit: "Hz" }).trim();
  const outside = (min: string | number | undefined, max: string | number | undefined) => t("ui.number.out_of_range", { range: range(min, max) });
  const hz = (key: string) => number(num(p[key]));
  switch (p.reason) {
    case "low_limit_range":
    case "rc_hi_range":
      return outside(p.min, p.max);
    case "low_limit_above_hi":
      return t("calibrate.range.rejected.below", { hz: hz("hi_hz") });
    case "rc_hi_below_lo":
      return t("calibrate.range.rejected.above", { hz: hz("lo_hz") });
    case "rc_band_count":
      return t("calibrate.range.rejected.count", { max: p.max ?? String(CALIBRATION_LIMITS.rc_bands_max[1]) });
    default: {
      // rc_band_range: the refused edge outside 20–20000 Hz, or not below (above) the band's other edge.
      const [min, max] = CALIBRATION_LIMITS.rc_band;
      if (place.at !== "band") return t("calibrate.range.rejected.band", { range: range(min, max) });
      const value = num(place.edge === "lower" ? p.lo_hz : p.hi_hz);
      if (!(value >= min && value <= max)) return outside(min, max);
      return place.edge === "lower" ? t("calibrate.range.rejected.below", { hz: hz("hi_hz") }) : t("calibrate.range.rejected.above", { hz: hz("lo_hz") });
    }
  }
}

/* ── Subs ───────────────────────────────────────────────────────────────── */

/** 'LR24' → 'LR 24' (dB/oct), as upstream `band_type_text`. */
export const bandTypeText = (type: string) => `${type.slice(0, 2)} ${type.slice(2)}`;

/** A result row's mode code (`auto`, `fixed`, `bundle:A`, `bundle:A:dba-rear` …) as words. */
export function subModeText(t: Translate, mode: string): string {
  if (mode === "fixed") return t("calibrate.ba.mode.fixed");
  if (mode.startsWith("bundle:")) {
    const [, bundle = "A", place] = mode.split(":");
    if (place === "multi") return t("calibrate.ba.mode.bundle_multi", { bundle });
    if (place === "dba-front") return t("calibrate.ba.mode.bundle_dba_front", { bundle });
    if (place === "dba-rear") return t("calibrate.ba.mode.bundle_dba_rear", { bundle });
    return t("calibrate.ba.mode.bundle", { bundle });
  }
  return t("calibrate.ba.mode.auto");
}

/** "HP 25 Hz LR 24 · LP 80 Hz LR 24 · PEQ 38 Hz Q 5.00 −4.0 dB" for one sub's fixed filters; "" without any. */
export function filterSpec(
  t: Translate,
  number: FormatNumber,
  high: [number, string],
  low: [number, string],
  peq: readonly (readonly [number, number, number])[],
): string {
  const parts: string[] = [];
  if (high[0] > 0) parts.push(t("calibrate.spec.hp", { hz: number(high[0]), type: bandTypeText(high[1]) }));
  if (low[0] > 0) parts.push(t("calibrate.spec.lp", { hz: number(low[0]), type: bandTypeText(low[1]) }));
  for (const [hz, q, gain] of peq) parts.push(t("calibrate.spec.peq", { hz: number(hz), q: number(q, 2), gain: signedNumber(number, gain, 1) }));
  return parts.join(" · ");
}

