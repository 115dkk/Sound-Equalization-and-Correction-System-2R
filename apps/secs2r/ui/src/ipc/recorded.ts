// The service's recorded answers (ADR 0014, ADR 0052), written by
// crates/secs-service/tests/recorded.rs, by the crate's own unit tests where
// the answer needs its inner state (recorded_answers.rs: `export_states`,
// `mimo_decisions`, `compute_status`, `fir_fixture_taps`) and by the app
// crate's updater test for `update_transitions.json`. Each file lists `{ params, data }` per
// request. `recorded()` returns the no-input answers (`RECORDED`) as they
// are; the keyed ones are read through `recordedCalibration` (by the
// recorder's `engine_key`), `recordedRefusal` (by the edit) and the export
// and updater tables, and the mock adds only its own state to them (whether
// a result is still current, the folder written to). recorded.test.ts
// replays every file against the mock. Service output: never edit these by
// hand, rerun `SECS_RECORD=1 cargo test -p secs-service --test recorded` (or
// `--lib` for the unit tests').
import { DESIGN_RATE, ENGINE_KEY_FIELDS, MANUAL_KEY_FIELDS } from "./bindings/rules";
import type { ComputePreference } from "./bindings/ComputePreference";
import type { ComputeReason } from "./bindings/ComputeReason";
import type { ComputeStatus } from "./bindings/ComputeStatus";
import type { DspResult } from "./bindings/DspResult";
import type { DspFields } from "./bindings/DspFields";
import type { JobResult } from "./bindings/JobResult";
import type { CalibrationSettings } from "./bindings/CalibrationSettings";
import type { ErrorCode } from "./bindings/ErrorCode";
import type { ExportKind } from "./bindings/ExportKind";
import type { ExportResult } from "./bindings/ExportResult";
import type { IpcError } from "./bindings/IpcError";
import type { Request } from "./bindings/Request";
import type { Response } from "./bindings/Response";
import type { LayoutSetParams } from "./bindings/LayoutSetParams";
import type { LevelsResult } from "./bindings/LevelsResult";
import type { MeasureConfigureParams } from "./bindings/MeasureConfigureParams";
import type { PositionEstimateResult } from "./bindings/PositionEstimateResult";
import type { ResultLinesResult } from "./bindings/ResultLinesResult";
import type { ResultsSummary } from "./bindings/ResultsSummary";
import type { SettingEdit } from "./bindings/SettingEdit";
import type { UpdatePhase } from "./bindings/UpdatePhase";
import type { UpdatePolicy } from "./bindings/UpdatePolicy";
import calibrationSettingsEdit from "./recorded/calibration_settings_edit.json";
import calibrationSettingsGet from "./recorded/calibration_settings_get.json";
import configApplyPreset from "./recorded/config_apply_preset.json";
import firFixtureTaps from "./recorded/fir_fixture_taps.json";
import exportStates from "./recorded/export_states.json";
import applyAddresses from "./recorded/apply_address.json";
import type { MimoExportDecision } from "./bindings/MimoExportDecision";
import exportRecords from "./recorded/export.json";
import modeSpec from "./recorded/mode_spec.json";
import resultLines from "./recorded/result_lines.json";
import results from "./recorded/results.json";
import targetApplyPreset from "./recorded/target_apply_preset.json";
import updateTransitions from "./recorded/update_transitions.json";
import recommendXo from "./recorded/recommend_xo.json";
import levelsFillDefaults from "./recorded/levels_fill_defaults.json";
import positionEstimate from "./recorded/position_estimate.json";
import mimoRefusals from "./recorded/mimo_refusals.json";
import mimoDecisions from "./recorded/mimo_decisions.json";
import computeStatus from "./recorded/compute_status.json";
import calibrationRefusals from "./recorded/calibration_refusals.json";
import dspSet from "./recorded/dsp_set.json";
import dspEdits from "./recorded/dsp_edits.json";

type Method = Request["method"];
type ParamsOf<M extends Method> = Extract<Request, { method: M }> extends { params: infer P } ? P : null;
type RecordedEntry<M extends Method> = { params: ParamsOf<M>; data: Extract<Response, { method: M }>["data"] };
type RecordedTable = { [M in Method]?: readonly RecordedEntry<M>[] };

/** The no-input answers, recorded on a freshly created 2.0 project and keyed by the request's own params. */
export const RECORDED = {
  mode_spec: modeSpec as RecordedEntry<"mode_spec">[],
  config_apply_preset: configApplyPreset as RecordedEntry<"config_apply_preset">[],
  target_apply_preset: targetApplyPreset as RecordedEntry<"target_apply_preset">[],
  calibration_settings_get: calibrationSettingsGet as RecordedEntry<"calibration_settings_get">[],
} satisfies RecordedTable;

/** A copy of the recorded data of the first entry whose params match, if any. */
export function recorded<M extends keyof typeof RECORDED>(
  method: M,
  match: (params: (typeof RECORDED)[M][number]["params"]) => boolean = () => true,
): (typeof RECORDED)[M][number]["data"] | undefined {
  const entries: readonly { params: (typeof RECORDED)[M][number]["params"]; data: (typeof RECORDED)[M][number]["data"] }[] = RECORDED[method];
  const entry = entries.find((e) => match(e.params));
  return entry ? structuredClone(entry.data) : undefined;
}

type Recorded<P, D> = readonly { params: P; data: D }[];

/**
 * `calibration_settings_edit` on the sample room (7.1.4, three subs): one
 * accepted edit of every kind and one outside its limits, keyed by the edit.
 * The data is the whole envelope, a refusal included.
 */
export const RECORDED_EDITS = calibrationSettingsEdit as unknown as Recorded<
  { edit: SettingEdit },
  { ok: true; data: Extract<Response, { method: "calibration_settings_edit" }> } | { ok: false; error: IpcError }
>;

/**
 * `results` and `result_lines` after a calibration of the sample room at
 * nine positions, keyed by the `engine_key` of the settings it ran on: the
 * defaults, then one edit each (ADR 0052).
 */
type CalibrationInput = { case: string; settings: CalibrationSettings; edits: SettingEdit[]; engine_key: string };
export const RECORDED_RESULTS = results as unknown as Recorded<CalibrationInput, ResultsSummary>;
export const RECORDED_RESULT_LINES = resultLines as unknown as Recorded<CalibrationInput, ResultLinesResult>;
export const RECORDED_XO = recommendXo as unknown as Recorded<{ settings: CalibrationSettings }, { result: Extract<JobResult, { kind: "xo" }>; settings: CalibrationSettings }>;
/** The level the service fills in for each role that has none, every role in one answer. */
export const RECORDED_LEVELS = (levelsFillDefaults as Recorded<null, LevelsResult>)[0]!.data;
/** Estimates that vary each input of the sum: the mock computes its own (`position_estimate`), and these hold it to the service's. */
export const RECORDED_POSITION_ESTIMATES = positionEstimate as Recorded<{ sample: boolean; configure: MeasureConfigureParams; layout: LayoutSetParams }, PositionEstimateResult>;
/** ResultBook's place for MIMO in an export, in every state it is decided from (`results_tests.rs`). */
export type MimoState = { mimo_on: boolean; enough_positions: boolean; has_result: boolean; stale: boolean; has_supports: boolean };
export const RECORDED_MIMO_DECISIONS = mimoDecisions as Recorded<MimoState, MimoExportDecision>;
/** What a device failure leaves of the compute status, per preference (`GpuFailure::apply`). */
export const RECORDED_COMPUTE_STATUS = computeStatus as Recorded<{ preference: ComputePreference; gpu_failed: boolean }, Pick<ComputeStatus, "selected" | "reason" | "gpu_available">>;
/** The device check's refusals first, then the prerequisites': the service asks for the open project in between. */
export const RECORDED_MIMO_REFUSALS = mimoRefusals as Recorded<Partial<{
  fir: boolean; preference: ComputePreference; gpu_available: boolean; reason: ComputeReason;
  enabled: boolean; positions: number; live: boolean; stale: boolean; matches: boolean;
}>, IpcError>;
export const RECORDED_CALIBRATION_REFUSALS = calibrationRefusals as Recorded<{ rc_hi: number | null; rc_hi_basis: CalibrationSettings["rc_hi_basis"]; positions: number }, IpcError>;
export const RECORDED_DSP = dspSet as Recorded<{ preset: string }, DspResult>;
export const RECORDED_DSP_EDITS = dspEdits as unknown as Recorded<{ profile: string; changes: (keyof DspFields)[] }, {
  answer: { ok: true; data: { method: "dsp_set"; data: DspResult } } | { ok: false; error: IpcError }; stale: boolean;
}>;

/**
 * One `export` of every kind from that calibration into an explicit folder:
 * `folder` is that folder's name and `files` are relative to it.
 */
export const RECORDED_EXPORTS = exportRecords as unknown as Recorded<
  { kind: ExportKind; design_name: string | null; extra_rates: number[] },
  ExportResult
>;

/** The updater's next phase (by kind) for each request in each policy and phase, or the refusal. */
export const RECORDED_UPDATE_TRANSITIONS = updateTransitions as unknown as Recorded<
  { method: "app_settings_set" | "update_check" | "update_download" | "update_restart" | "update_notice_dismiss"; policy: UpdatePolicy; phase: UpdatePhase["kind"] },
  { policy: UpdatePolicy; phase: UpdatePhase["kind"] } | { error: { code: ErrorCode; detail: string } }
>;

const byKey = ([a]: [string, unknown], [b]: [string, unknown]) => (a < b ? -1 : a > b ? 1 : 0);
/** A value with its object keys sorted, so that two equal values print the same. */
export const ordered = (value: unknown): unknown => Array.isArray(value) ? value.map(ordered)
  : value !== null && typeof value === "object" ? Object.fromEntries(Object.entries(value).sort(byKey).map(([key, item]) => [key, ordered(item)]))
  : value;
export const same = (a: unknown, b: unknown) => JSON.stringify(ordered(a)) === JSON.stringify(ordered(b));

/** The mock's state identity, not a port of Rust's engine-key serialization. */
export const settingsProjection = (settings: CalibrationSettings, fields: readonly (keyof CalibrationSettings)[]) => JSON.stringify(fields.map((field) => ordered(settings[field])));
export const correctionKey = (settings: CalibrationSettings) => settingsProjection(settings, [...ENGINE_KEY_FIELDS, ...MANUAL_KEY_FIELDS]);

/** Resolve the generated-field projection to the opaque key written by Rust. */
export function recordedEngineKey(settings: CalibrationSettings): string {
  const key = correctionKey(settings);
  return RECORDED_RESULTS.find((entry) => correctionKey(entry.params.settings) === key)?.params.engine_key ?? "";
}

/** Partial selectors are stored in priority order by the recorder; an entry that selects by something `state` leaves out does not match. */
export function recordedState<P extends object, D>(entries: Recorded<P, D>, state: NoInfer<Partial<P>>): D | undefined {
  const entry = entries.find(({ params }) => Object.entries(params).every(([key, value]) => same(value, state[key as keyof P])));
  return entry && structuredClone(entry.data);
}

/** The service decides profile, editability and freshness for each changed-field set. */
export function recordedDspEdit(current: DspResult, fields: DspFields) {
  const changes = (Object.keys(fields) as (keyof DspFields)[]).filter((key) => !same(fields[key], current.fields[key])).sort();
  const entry = RECORDED_DSP_EDITS.find(({ params }) => params.profile === current.profile && same([...params.changes].sort(), changes));
  if (!entry) throw new Error(`Unrecorded DSP transition: ${current.profile}, ${changes.join(",")}`);
  const { answer, stale } = structuredClone(entry.data);
  if (!answer.ok) return { error: answer.error };
  const data = answer.data.data;
  const returned = { ...fields, output_rate_editable: data.fields.output_rate_editable };
  // The recording was made with its own tap count, so the window and the
  // resolution follow the returned fields: secs-service project_edit.rs
  // `dsp_result` divides the taps by the output rate, `auto` being DESIGN_RATE.
  const rate = returned.output_rate === "auto" ? DESIGN_RATE : returned.output_rate.fixed;
  const window_ms = (returned.fir_taps / rate) * 1000;
  const resolution_hz = rate / Math.max(returned.fir_taps, 1);
  return { data: { ...data, fields: returned, window_ms, resolution_hz }, stale };
}

/**
 * Copies of the recorded summary and lines of a calibration on settings with
 * this key. A combination that was not recorded gets the first record, the
 * defaults' (ADR 0052).
 */
export function recordedCalibration(key: string): { results: ResultsSummary; lines: ResultLinesResult } {
  const entry = RECORDED_RESULTS.find((entry) => entry.params.engine_key === key) ?? RECORDED_RESULTS[0]!;
  const lines = RECORDED_RESULT_LINES.find((lines) => lines.params.engine_key === entry.params.engine_key)!;
  return { results: structuredClone(entry.data), lines: structuredClone(lines.data) };
}

/**
 * A copy of the service's recorded refusal of this edit, or with `ofKind` of
 * the refused edit of the same kind (a value outside its limits refuses with
 * the same params whatever the value).
 */
export function recordedRefusal(edit: SettingEdit, ofKind = false): IpcError | undefined {
  const refusals = RECORDED_EDITS.flatMap((entry) => entry.params.edit.kind === edit.kind && !entry.data.ok ? [{ edit: entry.params.edit, error: entry.data.error }] : []);
  const refusal = refusals.find((entry) => same(entry.edit, edit)) ?? (ofKind ? refusals[0] : undefined);
  return refusal && structuredClone(refusal.error);
}

/** ResultBook's scope answers, recorded by results_tests.rs with SECS_RECORD=1. */
export function recordedExportState(decision: MimoExportDecision, hasSubs: boolean, staleCache = false): Pick<ResultsSummary, "mimo_shown" | "exports"> {
  const row = exportStates.find(({ params }) => params.mimo_export === decision && params.has_subs === hasSubs && params.stale_cache === staleCache);
  if (!row) throw new Error(`Unrecorded export state: ${decision}, ${hasSubs}, ${staleCache}`);
  return structuredClone(row.data) as Pick<ResultsSummary, "mimo_shown" | "exports">;
}

/** Recorded refusals, not a second address parser. Unknown addresses are mock fixtures, not validation coverage. */
export function recordedAddressRefusal(address: string): IpcError | undefined {
  const row = applyAddresses.find(({ params }) => params.camilla.address === address);
  return row && !row.data.ok ? structuredClone(row.data.error) as IpcError : undefined;
}

/** Sum identical synthetic support paths after the service rounded each one. */
export function recordedFirTaps(taps: number, paths = 1) {
  const row = firFixtureTaps.find((entry) => entry.params.taps === taps);
  if (!row) throw new Error(`Unrecorded FIR fixture: ${taps}`);
  return row.data.map((entry) => ({ ...entry, taps: entry.taps * paths }));
}
