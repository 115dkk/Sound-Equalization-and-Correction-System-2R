// Fixtures typed by the generated bindings, for the mock service, the
// gallery and the tests. Values are plausible, not measured: the sample room
// is the 7.1.4 project the service creates with `project_new { sample }`.
// Service rules are not copied here (ADR 0014): limits and other constants
// come from the generated `bindings/rules`, presets, mode specs and new-project
// settings from the responses the service recorded (`./recorded`).
import type { AppSettings } from "./bindings/AppSettings";
import type { ApplyStatus } from "./bindings/ApplyStatus";
import type { CamillaApplyStatus } from "./bindings/CamillaApplyStatus";
import type { EqApoApplyStatus } from "./bindings/EqApoApplyStatus";
import type { HostStatus } from "./bindings/HostStatus";
import type { ManagedCamilla } from "./bindings/ManagedCamilla";
import type { ManagedEqApo } from "./bindings/ManagedEqApo";
import type { CalibrationSettings } from "./bindings/CalibrationSettings";
import type { ConfigResult } from "./bindings/ConfigResult";
import type { ConfigSpeaker } from "./bindings/ConfigSpeaker";
import type { DspResult } from "./bindings/DspResult";
import type { LayoutResult } from "./bindings/LayoutResult";
import type { ModeSpecResult } from "./bindings/ModeSpecResult";
import type { Mode } from "./bindings/Mode";
import type { RewInfoResult } from "./bindings/RewInfoResult";
import type { SubEntry } from "./bindings/SubEntry";
import type { TargetResult } from "./bindings/TargetResult";
import type { BootstrapInfo } from "./bindings/BootstrapInfo";
import type { CalibrationSummary } from "./bindings/CalibrationSummary";
import type { ChannelScore } from "./bindings/ChannelScore";
import type { MeasureConfigResult } from "./bindings/MeasureConfigResult";
import type { MeasureMethodsResult } from "./bindings/MeasureMethodsResult";
import type { MetricsSummary } from "./bindings/MetricsSummary";
import type { MimoNote } from "./bindings/MimoNote";
import type { MimoSummary } from "./bindings/MimoSummary";
import type { ProjectInfo } from "./bindings/ProjectInfo";
import type { ResultsSummary } from "./bindings/ResultsSummary";
import type { RewStatusResult } from "./bindings/RewStatusResult";
import type { SignalChain } from "./bindings/SignalChain";
import type { XoRecommendation } from "./bindings/XoRecommendation";

import { ARRANGEMENT_COUNTS, CALIBRATION_LIMITS, CONFIG_GROUPS, ROLE_TABLE } from "./bindings/rules";
import { recorded, recordedCalibration, recordedExportState } from "./recorded";
import { arrangementPoints } from "../ui/maps/geometry";

export const SAMPLE_ROLES = ["L", "R", "C", "SW1", "SW2", "Ls", "Rs", "Lb", "Rb", "Tfl", "Tfr", "Tbl", "Tbr"] as const;
export const SAMPLE_MAINS = SAMPLE_ROLES.filter((role) => !role.startsWith("SW"));
export const SAMPLE_SUBS = SAMPLE_ROLES.filter((role) => role.startsWith("SW"));

export const bootstrapInfo: BootstrapInfo = {
  app_name: "SECS 2R",
  version: __BUILD_INFO__.version,
  // The service's rule: 0.x releases are pre-releases (ADR 0006).
  prerelease: __BUILD_INFO__.version.startsWith("0."),
  upstream: { ...__BUILD_INFO__.upstream, repository: "https://github.com/Kim-O-O/Sound-Equalization-and-Correction-System-2" },
  platform: { os: "windows", arch: "x86_64" },
};

export const projectInfo: ProjectInfo = {
  path: "C:/Users/demo/Documents/SECS/거실 7.1.4.secs",
  name: "거실 7.1.4",
  preset: "7.1.4",
  sub_count: 2,
  positions: [1, 2, 3],
  dirty: true,
  tutorial: false,
  migration_warnings: [],
};

export const emptyProject: ProjectInfo = {
  path: "",
  name: "",
  preset: "2.0",
  sub_count: 0,
  positions: [],
  dirty: false,
  tutorial: false,
  migration_warnings: [],
};

export const rewStatus: RewStatusResult = { running: true, reachable: true, pro: true };

export const measureMethods: MeasureMethodsResult = {
  methods: ["native", "rew", "mock"],
  native_devices: [
    { id: "wasapi:{0.0.1.00000000}.{mic}", name: "UMIK-1", input_channels: 2, output_channels: 0 },
    { id: "wasapi:{0.0.0.00000000}.{out}", name: "MOTU M4", input_channels: 4, output_channels: 4 },
    { id: "wasapi:{0.0.0.00000000}.{hdmi}", name: "AVR (HDMI)", input_channels: 0, output_channels: 16 },
  ],
  native_error: null,
  rew: rewStatus,
  mock_positions: [1, 2, 3, 4, 5, 6, 7, 8, 9],
  mock_roles: [...SAMPLE_ROLES],
};

export const measureConfig: MeasureConfigResult = {
  method: "mock",
  sweep_level_dbfs: -12,
  input_device: "",
  output_device: "",
  input_channel: 1,
  roles: [...SAMPLE_ROLES],
  output_channels: SAMPLE_ROLES.map((_, index) => index + 1),
  sweep_length: 262144,
  repetitions: 1,
  sample_rate: 48000,
  sweep_lengths: [65536, 131072, 262144, 524288, 1048576, 2097152, 4194304],
  timing: "acoustic",
  loopback_input_channel: null,
  timing_ref_output: 2,
  share_mode: "auto",
};

const metrics = (seed: number, after: boolean): MetricsSummary => {
  const j = (k: number) => ((seed * 37 + k * 11) % 17) / 17;
  return {
    level: 82 + j(1) * 4,
    in1_20: after ? 78 + j(2) * 14 : 31 + j(2) * 18,
    in2_20: after ? 92 + j(3) * 6 : 52 + j(3) * 20,
    in1_200: after ? 70 + j(4) * 12 : 38 + j(4) * 14,
    in2_200: after ? 90 + j(5) * 6 : 60 + j(5) * 12,
    in1_2000: after ? 64 + j(6) * 10 : 41 + j(6) * 10,
    in2_2000: after ? 86 + j(7) * 8 : 63 + j(7) * 10,
    turns: after ? 0.4 + j(8) * 0.4 : 1.6 + j(8) * 1.2,
    gd_20: after ? 18 + j(9) * 10 : 64 + j(9) * 40,
    gd_100: after ? 4 + j(10) * 4 : 12 + j(10) * 8,
    gd_500: after ? 1 + j(11) : 2 + j(11) * 2,
    gd24_abs: after ? 6 + j(12) * 6 : 22 + j(12) * 18,
    gd24_abs_hz: 40 + j(13) * 60,
    gd24_max: after ? 5 + j(14) * 4 : 18 + j(14) * 12,
    gd24_span: after ? 9 + j(15) * 6 : 30 + j(15) * 20,
    gd_30: after ? 12 + j(16) * 8 : 48 + j(16) * 30,
    pre_db: after ? -38 - j(1) * 6 : -60,
  };
};

// Same reference figures as screens/calibrate/fixtures.ts: before, after, after MIMO.
const FIGURES: Record<string, { within: [number, number, number]; gd: [number, number, number]; late: [number, number, number] }> = {
  L: { within: [38, 64, 54], gd: [88.4, 47.5, 41.1], late: [-23.9, -16.3, -23.1] },
  R: { within: [41, 65, 56], gd: [85.2, 47.3, 45.2], late: [-24.0, -17.0, -21.6] },
  C: { within: [36, 62, 55], gd: [90.6, 47.7, 45.1], late: [-17.0, -16.0, -18.7] },
  Ls: { within: [44, 71, 66], gd: [76.3, 39.8, 36.2], late: [-21.4, -18.2, -22.5] },
  Rs: { within: [42, 69, 63], gd: [79.1, 41.2, 37.9], late: [-20.8, -17.6, -21.9] },
  Lb: { within: [39, 67, 61], gd: [82.5, 43.6, 40.3], late: [-19.7, -16.9, -20.4] },
  Rb: { within: [40, 66, 60], gd: [81.0, 44.1, 41.0], late: [-20.2, -17.3, -20.8] },
  Tfl: { within: [47, 74, 70], gd: [68.4, 35.2, 33.6], late: [-22.6, -19.8, -22.1] },
  Tfr: { within: [46, 73, 69], gd: [70.2, 36.0, 34.1], late: [-22.1, -19.4, -21.7] },
  Tbl: { within: [43, 70, 67], gd: [72.9, 37.4, 35.8], late: [-21.0, -18.7, -20.9] },
  Tbr: { within: [45, 72, 68], gd: [71.5, 36.8, 35.0], late: [-21.3, -18.9, -21.2] },
};

/** Roles outside the sample room use L's synthetic figures. */
export const scoreFigures = (role: string) => FIGURES[role] ?? FIGURES.L!;
const round1 = (value: number) => Math.round(value * 10) / 10;

export const scorecard: ChannelScore[] = SAMPLE_MAINS.map((role, index) => {
  const figures = scoreFigures(role);
  return { role,
    before: { ...metrics(index + 1, false), in1_20: figures.within[0], gd_20: figures.gd[0] },
    after: { ...metrics(index + 1, true), in1_20: figures.within[1], gd_20: figures.gd[1] },
  };
});

/** Late bass before, after and after MIMO; the gallery's offsets repeat for larger arrangements. */
export function lateAt(role: string, position: number): [number, number, number] {
  const [before, after, mimo] = scoreFigures(role).late;
  if (position === 1) return [before, after, mimo];
  const k = Math.max(0, SAMPLE_MAINS.indexOf(role as (typeof SAMPLE_MAINS)[number]));
  const shift = [2.1, -1.4, 1.2][(position - 2) % 3]! + (((k * 7 + position * 3) % 5) - 2) * 0.4;
  return [round1(before + shift), round1(after + shift * 0.6 + 0.9), round1(mimo + shift * 0.8 + 1.6)];
}

export const lateEnergy = (roles: readonly string[], positions: readonly number[]): CalibrationSummary["late_energy"] =>
  positions.flatMap((position) => roles.map((role) => {
    const [before_db, after_db] = lateAt(role, position);
    return { role, position, before_db, after_db };
  }));

export const signalChain: SignalChain = {
  sample_rate: 48000,
  mains: SAMPLE_MAINS.map((role, index) => ({
    role,
    input_peq: [
      [42 + index * 3, 4.2, -5.5],
      [118 + index * 5, 6.1, -3.0],
    ],
    fir: [],
    gain_db: -1.5 - (index % 4) * 0.5,
    delay_ms: 0.4 + index * 0.21,
    xo_hz: 80,
    top_peq: [],
    align_delay_ms: 0,
  })),
  subs: SAMPLE_SUBS.map((role, index) => ({
    role,
    gain_db: -3 + index,
    delay_ms: 2.1 + index * 1.3,
    polarity: index === 1 ? -1 : 1,
    allpass: [],
    hp_hz: 0,
    hp_type: "LR24",
    lp_hz: 80,
    lp_type: "LR24",
    peq: [[38, 5, -4]],
    mode: "auto",
  })),
  sub_bus_peq: [[31, 4, -3.5]],
  main_extra_ms: 0,
  lift_ms: 7.5,
  latency_ms: 9.8,
};

export const calibrationSummary: CalibrationSummary = {
  cached: false,
  stale: false,
  stale_reason: null,
  mode: "mixed",
  ultra_ms: 100,
  verdict: {
    within_1db_before_pct: 41.9,
    within_1db_after_pct: 68.6,
    low_band_time_spread_before_ms: 78.7,
    low_band_time_spread_after_ms: 41.5,
    added_delay_ms: 9.8,
    position_spread_db: 2.1,
  },
  scorecard,
  late_energy: lateEnergy(SAMPLE_MAINS, projectInfo.positions),
  latency_ms: 9.8,
  notes: [{ code: "rc_limit", hz: 310, auto: true, schroeder_hz: 310, basis: "strict", factor: 1, band_hz: null, band_t60_s: null, positions: null }],
  notices: [],
  main_roles: signalChain.mains.map((main) => main.role),
  sub_roles: signalChain.subs.map((sub) => sub.role),
};

export const computeStatus: import("./bindings/ComputeStatus").ComputeStatus = {
  preference: "auto", selected: "cpu", reason: "no_device", gpu_available: false, device: null, devices: [],
};
export const gpuDevice: import("./bindings/GpuDeviceInfo").GpuDeviceInfo = {
  id: 0, name: "NVIDIA GeForce RTX 2080 SUPER", compute_major: 7, compute_minor: 5, multiprocessors: 48,
  memory_bytes: 8589934592, integrated: false, supported: true, recommended: true, reason: "recommended",
};
export const gpuComputeStatus: import("./bindings/ComputeStatus").ComputeStatus = {
  preference: "auto", selected: "cuda", reason: "recommended", gpu_available: true, device: gpuDevice, devices: [gpuDevice],
};
export const cpuComputeReport: import("./bindings/ComputeReport").ComputeReport = {
  requested: "auto", backend: "cpu", device: null, stage: null, accelerated_systems: 0, cpu_systems: 11, fallbacks: 0, reason: "no_device",
};

/**
 * The notes a MIMO run leaves in this order (secs-engine mimo/design.rs, mimo/run.rs): the support band of every
 * main and sub (the heights here have no bass to give), the limit per input when there is one, and the FIR budget.
 */
export function mimoNotes(roles: readonly string[], run: { fsiso: number; maxSupports: number; fir: { supports: number; taps: number } | null }): MimoSummary["notes"] {
  const lowest = (role: string) => (role.startsWith("SW") ? 22 : 60);
  const notes: MimoNote[] = [{
    code: "support_ranges",
    ranges: [...roles.filter((role) => !role.startsWith("SW")), ...roles.filter((role) => role.startsWith("SW"))]
      .map((role) => ({ role, value: role.startsWith("T") ? null : { lo_hz: lowest(role), hi_hz: run.fsiso } })),
  }];
  if (run.maxSupports > 0) notes.push({ code: "support_limit", max_supports: run.maxSupports });
  if (run.fir) notes.push({ code: "fir_budget", support_count: run.fir.supports, taps_total: run.fir.taps });
  return notes.map((note) => ({ code: "mimo", note }));
}

// Synthetic MIMO: no service recording has this room's MIMO scores and supports.
export const mimoSummary: MimoSummary = {
  compute: cpuComputeReport,
  stale: false,
  kind: "iir",
  fsiso: 150,
  support_count: 24,
  fir_taps_total: 0,
  fir_taps_by_rate: [],
  notes: mimoNotes(SAMPLE_ROLES, { fsiso: 150, maxSupports: 4, fir: null }),
  notices: [],
  input_count: SAMPLE_MAINS.length,
  scorecard: scorecard.map((score) => ({ role: score.role,
    after_mimo: { ...score.after, in1_20: scoreFigures(score.role).within[2], gd_20: scoreFigures(score.role).gd[2] },
  })),
  late_energy: projectInfo.positions.flatMap((position) => SAMPLE_MAINS.map((role) => ({ role, position, after_mimo_db: lateAt(role, position)[2] }))),
};

export const resultsSummary: ResultsSummary = { ...recordedCalibration("").results, ...recordedExportState("off", true), calibration: calibrationSummary, mimo: mimoSummary, mimo_export: "off" };
export const noResults: ResultsSummary = { ...recordedCalibration("").results, ...recordedExportState("off", false), calibration: null, mimo: null, mimo_export: "off" };

/**
 * A plausible comparison behind `best`: each group's score peaks at its best
 * candidate and falls off on both sides, unevenly, so `best` is the row's
 * maximum; the metrics move the way the score does (flatter, shorter group
 * delay, less late energy at the best). `score` is `flat_pct` less a
 * group-delay and a late-energy penalty, the shape the service computes.
 */
export function xoScoreTable(best: readonly (readonly [string, number])[], candidates: readonly number[]): XoRecommendation["table"] {
  return best.map(([group, top], g) => ({
    group,
    rows: candidates.map((hz) => {
      const off = (hz - top) / 20;
      const away = Math.abs(off);
      const gd_ms = round1(6.4 + g * 0.7 + away * (off < 0 ? 2.6 : 1.4));
      const late_db = round1(-13.5 + g * 0.6 + away * (off < 0 ? 0.9 : 1.6));
      const flat_pct = round1(91.2 - g * 1.8 - away * (off < 0 ? 4.1 : 6.3) - away * away * 0.8);
      const score = round1(flat_pct - 0.5 * (gd_ms - 6) - 0.4 * (late_db + 14));
      return { hz, flat_pct, gd_ms, late_db, score };
    }),
  }));
}

const XO_BEST: [string, number][] = [
  ["프론트", 80],
  ["센터", 100],
  ["서라운드", 80],
  ["백", 80],
  ["탑", 100],
];
const XO_CANDIDATES = [60, 80, 100, 120];

export const xoRecommendation: XoRecommendation = { best: XO_BEST, candidates: XO_CANDIDATES, table: xoScoreTable(XO_BEST, XO_CANDIDATES) };

/** Presentation group id → upstream group name (`ConfigGroup.key`), in the service's order. */
export const GROUP_KEYS: Readonly<Record<string, string>> = Object.fromEntries(CONFIG_GROUPS.map(([key, id]) => [id, key]));
const configGroupKey = (role: string): string => {
  const group: string = ROLE_TABLE.find((row) => row.id === role)?.group ?? "기타";
  return group === "sub" ? "서브" : group;
};
/** Presentation id for the mock's XO lookup, from the same generated groups as configOf. */
export const groupOf = (role: string): string => CONFIG_GROUPS.find(([key]) => key === configGroupKey(role))?.[1] ?? "other";
export const speaker = (role: string, out: number): ConfigSpeaker => ({
  role, size: role.startsWith("SW") ? "sub" : "small",
  bands: [{ band: role.startsWith("SW") ? "SUB" : "FULL", out, pol: "+" }],
});
/** A ConfigResult with the group order and band outputs that the service's config_result sends. */
export function configOf(preset: string, speakers: ConfigSpeaker[], device = ""): ConfigResult {
  const grouped = new Map<string, number[]>();
  speakers.forEach((speaker, index) => {
    const key = configGroupKey(speaker.role);
    const indices = grouped.get(key) ?? [];
    indices.push(index);
    grouped.set(key, indices);
  });
  const groups: ConfigResult["groups"] = [];
  for (const [key, id] of CONFIG_GROUPS) {
    const speaker_indices = grouped.get(key);
    if (speaker_indices) groups.push({ id, key, speaker_indices });
  }
  for (const [key, speaker_indices] of grouped) {
    if (!CONFIG_GROUPS.some(([known]) => known === key)) groups.push({ id: "other", key, speaker_indices });
  }
  const outputs = speakers.flatMap((s) => s.bands.map((b) => b.out));
  const seen = new Set<number>();
  const duplicates = new Set<number>();
  for (const out of outputs) {
    if (seen.has(out)) duplicates.add(out);
    seen.add(out);
  }
  return {
    preset, speakers, device, groups,
    summary: {
      speaker_count: speakers.length, outputs,
      max_channel: outputs.length ? Math.max(...outputs) : 0,
      sub_count: speakers.filter((s) => ROLE_TABLE.find((row) => row.id === s.role)?.kind === "sub").length,
      duplicate_outputs: [...duplicates].sort((a, b) => a - b),
    },
  };
}
/** Where subwoofers go among a layout's mains: after L, R and C, as in upstream model.PRESETS. */
export function subsAt(roles: readonly string[]): number {
  const at = roles.findIndex((role) => role !== "L" && role !== "R" && role !== "C");
  return at < 0 ? roles.length : at;
}

/** A preset's configuration as `config_apply_preset` answers it on a new project (recorded). */
export function presetConfig(preset: string): ConfigResult | undefined {
  return recorded("config_apply_preset", (params) => params.preset === preset)?.config;
}

/** A preset's mains with `subs` subwoofers after L, R and C, outputs numbered in order (the sample room, new projects). */
export function configPreset(preset: string, subs: number): ConfigResult {
  const base = presetConfig(preset) ?? presetConfig("2.0")!;
  const mains = base.speakers.map((s) => s.role).filter((role) => !role.startsWith("SW"));
  const at = subsAt(mains);
  const roles = [...mains.slice(0, at), ...Array.from({ length: subs }, (_, i) => `SW${i + 1}`), ...mains.slice(at)];
  return configOf(preset, roles.map((role, i) => speaker(role, i + 1)));
}

/** Output rates of the presets (ADR 0017): `camilla` and `custom` choose theirs, the hardware DSPs run at their own. */
const pcRate = { output_rate: { fixed: 48000 }, output_rate_editable: true } as const;
const deviceRate = (fixed: number) => ({ output_rate: { fixed }, output_rate_editable: false });
export const dsp: DspResult = {
  profile: "camilla", name: "PC · CamillaDSP",
  fields: { ...pcRate, fir_taps: 65536, fir_budget: 2097152, iir_bands: 64, allpass_bands: 64, bm_path_delays: 64 },
  presets: [
    { key: "camilla", name: "PC · CamillaDSP", fields: { ...pcRate, fir_taps: 65536, fir_budget: 2097152, iir_bands: 64, allpass_bands: 64, bm_path_delays: 64 } },
    { key: "custom", name: "Custom", fields: { ...pcRate, fir_taps: 2048, fir_budget: 32768, iir_bands: 16, allpass_bands: 16, bm_path_delays: 16 } },
    { key: "minidsp", name: "miniDSP Flex / 2x4 HD", fields: { ...deviceRate(96000), fir_taps: 2048, fir_budget: 4096, iir_bands: 10, allpass_bands: 0, bm_path_delays: 0 } },
    { key: "qsys", name: "Q-SYS Core", fields: { ...deviceRate(48000), fir_taps: 16384, fir_budget: 65536, iir_bands: 24, allpass_bands: 16, bm_path_delays: 16 } },
    { key: "tesira", name: "Biamp Tesira", fields: { ...deviceRate(48000), fir_taps: 2048, fir_budget: 51200, iir_bands: 16, allpass_bands: 16, bm_path_delays: 16 } },
    { key: "tesira_forte", name: "Biamp TesiraFORTÉ VI / VT", fields: { ...deviceRate(48000), fir_taps: 2048, fir_budget: 12288, iir_bands: 16, allpass_bands: 16, bm_path_delays: 16 } },
  ],
  window_ms: 65536 / 48, resolution_hz: 48000 / 65536,
};
export const layout: LayoutResult = {
  count: 9, start_delay: "끄기", timing: { reference: "acoustic", role: "R", output: 2 },
  arrangements: ARRANGEMENT_COUNTS.map((count) => ({ count, points: arrangementPoints(count).map((p, i) => ({ position: i + 1, x_cm: p.x, y_cm: p.y, height: p.h })) })),
};
/** The sample room's target: the harman preset as `target_apply_preset` answers it (recorded). */
export const target: TargetResult = recorded("target_apply_preset", (params) => params.preset === "harman")!;
/** A new project's target: the curve the service calls `default` (recorded). */
export const newProjectTarget: TargetResult = recorded("target_apply_preset", (params) => params.preset === "default")!;
/** A new project's calibration settings (recorded `calibration_settings_get`). */
export const newProjectSettings: CalibrationSettings = recorded("calibration_settings_get")!;
/** The sample room's settings: a new project's, with the room, crossovers and MIMO filter the sample sets. */
export const calibrationSettings: CalibrationSettings = {
  ...newProjectSettings,
  room_volume_m3: 62.6, room_dims_m: [5.2, 4.3, 2.8],
  xo: { 프론트: 80, 센터: 100, 서라운드: 80, 백: 80, 탑: 100 },
  mimo_fir: false,
};
export const subEntry: SubEntry = {
  mode: "auto", bundle: "A", gain_db: 0, delay_ms: 0, polarity: 1, allpass: [], mimo_support: true,
  hp_hz: 0, lp_hz: 0, peq: [], hp_type: "LR24", lp_type: "LR24", dba_row: "front",
};
export const appSettings: AppSettings = { auto_refresh: false, updates: "auto", compute: "auto", language: "ko", theme: "system", icon: "expert", skin: "default", local_api: { enabled: false, port: 4712 }, apply: { camilla: { level: "files", address: "127.0.0.1:1234" }, eqapo: { level: "files" } }, recent_projects: [], last_window_size: null };
/** CamillaDSP is not running at the default address (`secs_apply::ApplyError::Connect` as `apply_failed`). */
export const camillaUnreachable: CamillaApplyStatus = {
  reachable: false,
  error: { code: "apply_failed", params: {}, retryable: true, detail: "connect 127.0.0.1:1234: No connection could be made because the target machine actively refused it. (os error 10061)" },
  status: null,
  design: { kind: "unknown" },
};
/** No Equalizer APO install in the registry. */
export const eqapoMissing: EqApoApplyStatus = { installed: false, variant: "unknown", config_path: null, include: "absent", applied_design_id: null };
/** Equalizer APO XT installed (Velopack package `EqualizerAPO-XT-x64`), SECS 2R's line not added yet. */
export const eqapoXt: EqApoApplyStatus = { installed: true, variant: "xt", config_path: "C:/Program Files/EqualizerAPO-XT-x64/config", include: "absent", applied_design_id: null };
/** `apply_status` on a PC with neither: what the mock answers until a test or specimen flips it. */
export const applyStatus: ApplyStatus = { camilla: camillaUnreachable, eqapo: eqapoMissing, host: "not_installed", current_design_id: null };
/** The design id the mock's apply jobs report (`secs_graph::design::design_id`: lowercase hex SHA-256 of the design). */
export const MOCK_DESIGN_ID = "9f3c2a61d0b84e5713a6c0f2e8d47b95c1a0e3f6d82b4c7a5e9f01d3b6c8a2e4";
/** The camilladsp.exe the mock's open-file dialog picks for 관리. */
export const CAMILLA_EXE = "C:/Program Files/CamillaDSP/camilladsp.exe";
/** The SECS 2R Host service right after `host_install` (ADR 0018): running, nothing managed yet. */
export const hostIdle: HostStatus = {
  version: __BUILD_INFO__.version,
  managed: {},
  camilla: { state: { kind: "stopped" }, pid: null, restarts_in_window: 0 },
  eqapo_include: "absent",
  last_repair: null,
};
/** The CamillaDSP the service runs once 관리 starts: the chosen executable, the applied configuration and the address's port. */
export const managedCamilla: ManagedCamilla = {
  exe_path: CAMILLA_EXE,
  config_path: "C:/Users/demo/AppData/Roaming/SECS2R/applied/camilladsp/configs/secs_mixed.yml",
  port: 1234,
  design_id: MOCK_DESIGN_ID,
};
/** The Equalizer APO config folder the service keeps SECS 2R's line in. */
export const managedEqapo: ManagedEqApo = { config_path: eqapoXt.config_path!, design_id: MOCK_DESIGN_ID };
/** The service managing both targets: CamillaDSP running, SECS 2R's line in config.txt. */
export const hostManaging: HostStatus = {
  ...hostIdle,
  managed: { camilla: managedCamilla, eqapo: managedEqapo },
  camilla: { state: { kind: "running" }, pid: 4812, restarts_in_window: 0 },
  eqapo_include: "present",
};
export const rewInfo: RewInfoResult = {
  executable_path: "C:/Program Files/REW/roomeqwizard.exe", ...rewStatus, version: "5.40", driver: "Java", blocking: false,
  input_device: "UMIK-1", output_device: "AVR (HDMI)", input: "Input 1",
  // Java: REW knows the channel count only of the device it has open (0 = unknown).
  input_calibration_file: "UMIK-1.txt", input_devices: [{ id: "mic", name: "UMIK-1", channels: 2 }, { id: "line", name: "Line In (Realtek)", channels: 0 }],
  output_devices: [{ id: "hdmi", name: "AVR (HDMI)", channels: 16 }, { id: "speakers", name: "Speakers (Realtek)", channels: 0 }], input_channel_names: ["Input 1", "Input 2"],
  sample_rate: 48000, sweep: { start_hz: 10, end_hz: 20000, length: "256k" }, level_dbfs: -12,
};
/** File label from secs_types::mode_label, not the localized screen label. */
export function modeLabel(mode: Mode, ultra: number): string {
  const [lo, hi] = CALIBRATION_LIMITS.ultra_ms;
  if (mode === "ultra") return `초고지연 모드 ${Number(Math.min(hi, Math.max(lo, ultra)).toPrecision(6))} ms`;
  return { zero: "최소 지연 모드", mixed: "저지연 모드", linear: "표준 모드" }[mode];
}

/**
 * A mode's spec as `mode_spec` answers it (recorded). The ultra mode is
 * recorded at a new project's budget; other budgets get that spec too, a
 * sample rather than the service's taps and latency for them.
 */
export function modeSpec(mode: Mode, mimoFir = false): ModeSpecResult {
  return (recorded("mode_spec", (params) => params.mode === mode && (params.mimo_fir ?? false) === mimoFir)
    ?? recorded("mode_spec", (params) => params.mode === mode))!;
}
// Synthetic IPC values, not a numerical-engine implementation.
export const curveGrid = Array.from({ length: 280 }, (_, i) => 5 * (20000 / 5) ** (i / 279));
export const curveValues = (seed: number, scale = 1): number[] => curveGrid.map((_, i) => scale * (4 * Math.sin(i / 13 + seed) + 2 * Math.cos(i / 7 + seed)));

/** A UMIK-1 90° file as the service describes it (serial and gains are invented). */
export const umikFile: import("./bindings/MicCalibrationFile").MicCalibrationFile = {
  name: "7000001_90deg.txt",
  path: "C:\\Users\\demo\\Documents\\UMIK-1\\7000001_90deg.txt",
  serial: "7000001",
  sens_factor_db: -0.7312,
  analog_gain_db: null,
  sensitivity_dbfs: null,
  notes: ["Auto-generated 90-degree calibration file for use with nanoAVR DL"],
  points: 615,
  min_hz: 10.062,
  max_hz: 20011.3,
  has_phase: false,
};


/** A synthetic result with the service-recorded presentation fields for that state. */
export function resultFixture(result: Pick<ResultsSummary, "calibration" | "mimo" | "mimo_export"> & Partial<ResultsSummary>): ResultsSummary {
  const calibration = result.calibration;
  return { ...noResults, ...result, ...recordedExportState(result.mimo_export, (calibration?.sub_roles.length ?? 0) > 0, !!calibration?.cached && calibration.stale) };
}
