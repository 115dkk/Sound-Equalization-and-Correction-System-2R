// 내보내기: what the screen draws and what it reports. Upstream
// src/secs/wizard/step8_mdat.py (the export step) and the hidden export card
// of step_calibration.py (staged mdat, U3).
import type { StepState } from "../../app/model";
import { managedTargets, serviceView, type HostState } from "../../host/model";
import type { ApplyLevel } from "../../ipc/bindings/ApplyLevel";
import type { ApplySettings } from "../../ipc/bindings/ApplySettings";
import type { ApplyStatus } from "../../ipc/bindings/ApplyStatus";
import type { CamillaApply } from "../../ipc/bindings/CamillaApply";
import type { OpenFileKind } from "../../ipc/bindings/OpenFileKind";
import type { ServiceState } from "../../ipc/bindings/ServiceState";
import type { CalibrationSettings } from "../../ipc/bindings/CalibrationSettings";
import type { CamillaCaptureDevice } from "../../ipc/bindings/CamillaCaptureDevice";
import type { CamillaDevices } from "../../ipc/bindings/CamillaDevices";
import type { CamillaPlaybackDevice } from "../../ipc/bindings/CamillaPlaybackDevice";
import type { CamillaWasapiFormat } from "../../ipc/bindings/CamillaWasapiFormat";
import type { CalibrationSummary } from "../../ipc/bindings/CalibrationSummary";
import type { ExportBlock } from "../../ipc/bindings/ExportBlock";
import type { ExportFolderResult } from "../../ipc/bindings/ExportFolderResult";
import type { ExportKind } from "../../ipc/bindings/ExportKind";
import type { IpcError } from "../../ipc/bindings/IpcError";
import type { MdatScope } from "../../ipc/bindings/MdatScope";
import type { MeasureDevice } from "../../ipc/bindings/MeasureDevice";
import type { Notice } from "../../ipc/bindings/Notice";
import type { RcCeiling } from "../../ipc/bindings/RcCeiling";
import type { OutputRateChoice } from "../../ipc/bindings/OutputRateChoice";
import type { ResultsSummary } from "../../ipc/bindings/ResultsSummary";
import { DESIGN_NAME_MAX_CHARS, DESIGN_NAME_FORBIDDEN, DESIGN_NAME_RESERVED } from "../../ipc/bindings/rules";
import type { ExportAvailability } from "../../ipc/bindings/ExportAvailability";

/**
 * The order the export kinds appear in: the filters for the DSP or player
 * (the primary's CamillaDSP first, then the filter text, Equalizer APO and
 * the convolution IR), then the responses for REW (the staged mdat under 고급).
 */
export const EXPORT_KINDS = ["camilla_dsp", "filter_text", "equalizer_apo", "convolution", "before_after_mdat", "staged_mdat"] as const satisfies readonly ExportKind[];

/**
 * The filter exports, in screen order: the kinds that take a design name
 * and write `secs-design.json` (DEVIATIONS F21). The REW mdat exports take
 * neither.
 */
export const FILTER_KINDS = ["camilla_dsp", "filter_text", "equalizer_apo", "convolution"] as const satisfies readonly ExportKind[];

export function isFilterKind(kind: ExportKind): kind is (typeof FILTER_KINDS)[number] {
  return (FILTER_KINDS as readonly ExportKind[]).includes(kind);
}

/**
 * The destinations the export card's tabs name, in screen order: the two
 * programs 적용 reaches, the files a player or a DSP takes, then REW.
 */
export const EXPORT_TABS = ["camilla_dsp", "equalizer_apo", "convolution", "filter_text", "rew"] as const;
export type ExportTab = (typeof EXPORT_TABS)[number];

/** The kinds a tab holds, its main export first: the REW tab keeps the staged mdat under 고급. */
export const TAB_KINDS = {
  camilla_dsp: ["camilla_dsp"],
  equalizer_apo: ["equalizer_apo"],
  convolution: ["convolution"],
  filter_text: ["filter_text"],
  rew: ["before_after_mdat", "staged_mdat"],
} as const satisfies Record<ExportTab, readonly ExportKind[]>;

/** The tab that holds `kind`. */
export function tabOf(kind: ExportKind): ExportTab {
  return kind === "before_after_mdat" || kind === "staged_mdat" ? "rew" : kind;
}

/** CamillaDSP's WASAPI sample formats, in the order the choice shows them. F32 is the shared-mode format and the default. */
export const WASAPI_FORMATS = ["S16", "S24", "S32", "F32"] as const satisfies readonly CamillaWasapiFormat[];

/** File placeholders on both sides: today's CamillaDSP export (DEVIATIONS F20). */
export const FILE_DEVICES: CamillaDevices = { capture: { type: "file" }, playback: { type: "file" } };

/** One side of the CamillaDSP devices. */
export type DeviceSide = keyof CamillaDevices;
export type CamillaDevice = CamillaCaptureDevice | CamillaPlaybackDevice;

/** What the REW mdat can carry, in the order the choice shows them (`MdatScope`, DEVIATIONS F19). */
export const MDAT_SCOPES = ["all", "measurements", "results"] as const satisfies readonly MdatScope[];

/** Upstream `MIMO_MIN_POSITIONS`: MIMO needs three measured positions (generated, ADR 0052). */
export { MIMO_MIN_POSITIONS } from "../../ipc/bindings/rules";

/** How the last export of one kind ended, for the current result. */
export type ExportRun =
  /**
   * `ExportResult.files`, the folder they went to (the common parent of the
   * files), the rate they were written at (`output_rate`; 48000 for the REW
   * mdat) and what the service noted while it decided that rate (`notes`:
   * `output_rate_fallback` when 자동 could not use the playback device's rate).
   */
  | { status: "done"; files: string[]; folder: string; rate: number; notes: Notice[] }
  /** The job's `IpcError` (export_failed, stale_inputs, cancelled, …). */
  | { status: "failed"; error: IpcError }
  /** In the tutorial nothing is written (upstream `trial`): `exportRun.ts` records this instead of calling `export`. */
  | { status: "tutorial" };

export type ExportView = {
  /** The destination tab on show (session host; `defaultExportTab` until the user picks one). */
  tab: ExportTab;
  /** `results`: the latest correction and MIMO summaries. */
  results: ResultsSummary;
  /**
   * Current `calibration_settings_get` mode, ultra limit and MIMO switch.
   * The computed mode and ultra limit are in `results.calibration.mode`
   * and `results.calibration.ultra_ms`.
   */
  settings: Pick<CalibrationSettings, "mode" | "ultra_ms" | "mimo_on">;
  /** `project_info().positions.length`: MIMO needs three positions or more; none means nothing to put in the 원 측정 mdat. */
  positions: number;
  /** The REW mdat's chosen contents (session host, `all` until changed; a new project starts at `all`). */
  mdatScope: MdatScope;
  /** The typed `result_lines().rc_limit` followed by its room-volume notices (`rc`). */
  rc: (RcCeiling | Notice)[];
  /** `export_folder_get`; null until it arrives. */
  folder: ExportFolderResult | null;
  /** A `calibrate` job runs (job events): the result is about to change. */
  computing: boolean;
  /** A calibration job is running or awaiting cancellation; the recovery action stays busy until it finishes. */
  recalibrating: boolean;
  /** The kind of the running `export` job, or null. Export jobs run one at a time. */
  exporting: ExportKind | null;
  /** The last export of each kind for the current result (session host): `state/exportRun.ts` records it, and the `export.invalidate` rule in `state/effects.ts` clears it when a new result arrives. */
  runs: Partial<Record<ExportKind, ExportRun>>;
  /** Tutorial mode (the demo project): exports write nothing. */
  tutorial: boolean;
  /**
   * The design name field's text (session host), `""` when unset. A valid
   * name sends the filter exports to `SECS_<kind>_<name>` and replaces that
   * folder on the next export with the same name (DEVIATIONS F21).
   */
  designName: string;
  /** The CamillaDSP export's capture and playback (session host), file placeholders until changed (DEVIATIONS F20). */
  camillaDevices: CamillaDevices;
  /**
   * The WASAPI endpoints to choose from (`measure_methods().native_devices`),
   * or null when there is no list (not Windows, or enumeration failed): the
   * user then types a device name.
   */
  nativeDevices: MeasureDevice[] | null;
  /**
   * `dsp_get().fields.output_rate` (ADR 0017): the rate the filter exports
   * write, `"auto"` for the playback device's rate when exporting; null
   * until it arrives. The REW mdat stays at 48 kHz.
   */
  outputRate: OutputRateChoice | null;
  /**
   * The convolution IR's extra rates (session host, none until changed; kept
   * across projects for the session, like the CamillaDSP devices). Only the
   * ones other than the written rate go out (`extraRatesFor`).
   */
  extraRates: number[];
  /** 적용 (ADR 0018): CamillaDSP and Equalizer APO beyond writing files. */
  apply: ApplyView;
};

/* ── 적용 (ADR 0018) ────────────────────────────────────────────────────── */

/** The two programs 적용 reaches: a running CamillaDSP, an installed Equalizer APO. */
export type ApplyTarget = "camilla" | "eqapo";

/** The levels, in the order the choice shows them: files, 적용 while the app is open, 관리 by the service (Windows only). */
export const APPLY_LEVELS = ["files", "apply", "manage"] as const satisfies readonly ApplyLevel[];
export type ScreenApplyLevel = (typeof APPLY_LEVELS)[number];

/** `secs_types` `ApplySettings::default()`: both targets write files only, CamillaDSP on its default port. */
export const DEFAULT_APPLY: ApplySettings = { camilla: { level: "files", address: "127.0.0.1:1234" }, eqapo: { level: "files" } };

/** The open-file dialog kind for the CamillaDSP executable. */
export const CAMILLA_EXE_FILE = "camilla_exe" satisfies OpenFileKind;

/** `camilla` with its executable set to `path`, or without one when `path` is empty. */
export function withExePath(camilla: CamillaApply, path: string): CamillaApply {
  const { exe_path: _previous, ...rest } = camilla;
  return path === "" ? rest : { ...rest, exe_path: path };
}

/** How the last 적용 (or 빼기) of a target ended, for the current result. */
export type ApplyRun =
  /**
   * `ApplyResult` with `outcome: applied`: the design now runs there, its
   * files in `folder`. `handedOver`: 관리 found no CamillaDSP running
   * (`outcome: handed_over`), so the service starts one with the design.
   * `managed`: the service keeps it, until a status says it let go.
   */
  | { status: "applied"; designId: string; folder: string; handedOver?: true; managed?: true }
  /** CamillaDSP refused the new configuration and went back to the previous one (`outcome: rolled_back`). */
  | { status: "rolled_back"; error: IpcError }
  /** The job failed, or the service refused the call before a job started (`permission_denied`, `apply_failed`, `unsupported`, …). */
  | { status: "failed"; error: IpcError }
  /** `revert_eqapo` took SECS 2R's lines out of `config.txt`. */
  | { status: "reverted" };

/**
 * The runs after a status read. Once the service has let a target go it no
 * longer keeps the run: it ended CamillaDSP, so that run is over; Equalizer
 * APO's line stays in config.txt, so that one is a plain 적용.
 */
export function runsAfterStatus(runs: ApplyView["runs"], status: ApplyStatus): ApplyView["runs"] {
  // A service that is stopped or does not answer says nothing about its targets.
  if (!status.host_status && status.host !== "not_installed") return runs;
  const managed = managedTargets(status.host_status ?? null);
  const { camilla, eqapo, ...rest } = runs;
  const camillaOver = camilla?.status === "applied" && camilla.managed && !managed.camilla;
  const eqapoPlain = eqapo?.status === "applied" && eqapo.managed && !managed.eqapo;
  if (!camillaOver && !eqapoPlain) return runs;
  return {
    ...rest,
    ...(camilla && !camillaOver ? { camilla } : {}),
    ...(eqapo ? { eqapo: eqapoPlain ? { status: "applied", designId: eqapo.designId, folder: eqapo.folder } : eqapo } : {}),
  };
}

export type ApplyView = {
  /** `AppSettings.apply`: each target's level, CamillaDSP's websocket address and, for 관리, its executable. */
  settings: ApplySettings;
  /** The address field's text while it differs from the stored address (session host), or null. */
  addressDraft: string | null;
  /** The CamillaDSP executable field's text while it differs from the stored path (session host), or null. */
  exeDraft: string | null;
  /** 관리: the SECS 2R Host service, read with `apply_status`. */
  host: HostView;
  /** `apply_status`, read while a target is set to 적용; null until the first answer. */
  status: ApplyStatus | null;
  /** `apply_status` is being read for the first time, or again with 다시 확인; a poll in the background does not count. */
  checking: boolean;
  /** Equalizer APO runs on Windows only (`bootstrap.platform.os`). */
  windows: boolean;
  /** The target of the running `apply` job, or null. It shares the export jobs' one-at-a-time rule (`JobGroup::Export`). */
  applying: ApplyTarget | null;
  /** `revert_eqapo` is in flight. */
  reverting: boolean;
  /** The last 적용 of each target for the current result (session host; cleared with the export runs). */
  runs: Partial<Record<ApplyTarget, ApplyRun>>;
};

/** A host action that failed, shown in the service block of the row it was started from. */
export type HostFailure = { action: "install" | "stop"; target: ApplyTarget; error: IpcError };

/** Whether a failed host action still says something: not once the service runs (서비스 설치), nor once it has let the target go (관리 끄기). */
export function hostFailureStands({ failure, service, status }: HostView): boolean {
  if (!failure) return false;
  if (failure.action === "install") return service !== "running";
  return service !== "not_installed" && (status === null || managedTargets(status)[failure.target]);
}

export type HostView = {
  /** `apply_status.host`; null until the first answer. */
  service: ServiceState | null;
  /** `apply_status.host_status` while the service runs and answers, else null. */
  status: HostState | null;
  /** `host_install` is in flight: Windows asks for administrator approval. */
  installing: boolean;
  /** `host_stop_managing` is in flight. */
  stopping: boolean;
  failure: HostFailure | null;
  /** When the view was drawn: a repair time names its date only when it is not today. */
  now: number;
};

/**
 * The level the screen draws for `target`: Equalizer APO off Windows and
 * anything in the tutorial as 파일만. A 관리 stored off Windows stays 관리,
 * its action off with the reason.
 */
type LevelInputs = { tutorial: boolean; apply: Pick<ApplyView, "settings" | "windows"> };

export function applyLevel(view: LevelInputs, target: ApplyTarget): ScreenApplyLevel {
  if (view.tutorial || (target === "eqapo" && !view.apply.windows)) return "files";
  return view.apply.settings[target].level;
}

/** Whether either target is set to 적용 or 관리, so its status is worth reading. */
export function applyWanted(view: LevelInputs): boolean {
  return applyLevel(view, "camilla") !== "files" || applyLevel(view, "eqapo") !== "files";
}

/** The program a tab's 적용 reaches, for the two tabs that have one. */
export const TAB_TARGET: Partial<Record<ExportTab, ApplyTarget>> = { camilla_dsp: "camilla", equalizer_apo: "eqapo" };

/**
 * The tab the screen opens on until the user picks one: Equalizer APO's
 * when it alone is set beyond 파일만 (that is where this user applies),
 * else CamillaDSP's.
 */
export function defaultExportTab(view: LevelInputs): ExportTab {
  return applyLevel(view, "eqapo") !== "files" && applyLevel(view, "camilla") === "files" ? "equalizer_apo" : "camilla_dsp";
}

/** The CamillaDSP executable the field shows: the draft while there is one, else the stored path. */
export function exeText(view: Pick<ExportView, "apply">): string {
  return view.apply.exeDraft ?? view.apply.settings.camilla.exe_path ?? "";
}

/** Why the service cannot take a target over now: its state is not known yet, it is not installed, stopped, or does not answer. */
export type HostProblem = "checking" | "not_installed" | "stopped" | "unreachable";

export function hostProblem(host: HostView): HostProblem | null {
  const service = serviceView(host.service, host.status);
  return service === "running" ? null : service;
}

/**
 * Why a typed CamillaDSP address cannot be stored, checked on the trimmed
 * text like the service's `validate_address` (crates/secs-service/src/apply.rs):
 * `host:port`, or `[host]:port` for IPv6, with a host and a port 1–65535.
 */
export type AddressProblem = "format" | "port" | "remote";

/** Rust's `u16::from_str`: ASCII digits after an optional `+`. */
const PORT = /^\+?\d+$/;

/** Live hint only. The service's validate_address decides; its refusal is shown in the row after submission. */
export function addressProblem(text: string): AddressProblem | null {
  const value = text.trim();
  let host: string;
  let port: string;
  if (value.startsWith("[")) {
    const end = value.indexOf("]:");
    if (end < 0) return "format";
    host = value.slice(1, end);
    port = value.slice(end + 2);
  } else {
    const colon = value.lastIndexOf(":");
    if (colon < 0) return "format";
    host = value.slice(0, colon);
    port = value.slice(colon + 1);
    if (host.includes(":") || /\s/.test(host)) return "format";
  }
  if (host === "") return "format";
  if (!PORT.test(port)) return port === "" ? "format" : "port";
  const number = Number(port);
  return number >= 1 && number <= 65535 ? null : "port";
}

/** Whether a valid address stays on this computer (`localhost`, `127.x.x.x`, `[::1]`). */
export function isLoopback(address: string): boolean {
  const value = address.trim();
  const host = value.startsWith("[") ? value.slice(1, value.indexOf("]")) : value.slice(0, value.lastIndexOf(":"));
  const lower = host.toLowerCase();
  return lower === "localhost" || /^127(?:\.\d{1,3}){3}$/.test(lower) || lower === "::1" || lower === "0:0:0:0:0:0:0:1";
}

/** The address the CamillaDSP field shows: the draft while there is one, else the stored address. */
export function addressText(view: Pick<ExportView, "apply">): string {
  return view.apply.addressDraft ?? view.apply.settings.camilla.address;
}

/**
 * What holds `target`'s 적용 or 관리 off, or null when nothing on this
 * screen does. CamillaDSP: the address field, then a side it cannot open,
 * an ASIO one without a driver or a file placeholder (the design name does
 * not matter: 적용 writes to its own folder).
 * Equalizer APO: Windows only, then the install, while the status is unknown
 * or says it is missing. 관리 then needs Windows, CamillaDSP's executable,
 * and a running service.
 */
export type ApplyProblem =
  | { field: "address"; problem: AddressProblem }
  | { field: DeviceSide; problem: DeviceProblem | "file" }
  | { field: "eqapo"; problem: "windows" | "checking" | "not_installed" }
  | { field: "manage"; problem: "windows" }
  | { field: "exe_path"; problem: "missing" }
  | { field: "host"; problem: HostProblem };

export function applyProblem(view: ExportView, target: ApplyTarget): ApplyProblem | null {
  if (target === "camilla") {
    const address = view.apply.addressDraft === null ? null : addressProblem(view.apply.addressDraft);
    if (address) return { field: "address", problem: address };
    // The service starts CamillaDSP on this PC.
    if (applyLevel(view, target) === "manage" && !isLoopback(addressText(view))) return { field: "address", problem: "remote" };
    for (const side of ["capture", "playback"] as const) {
      const device = view.camillaDevices[side];
      const problem = deviceProblem(device) ?? (device.type === "file" ? "file" : null);
      if (problem) return { field: side, problem };
    }
    return manageProblem(view, target);
  }
  if (!view.apply.windows) return { field: "eqapo", problem: "windows" };
  const eqapo = view.apply.status?.eqapo;
  if (!eqapo) return { field: "eqapo", problem: "checking" };
  return eqapo.installed ? manageProblem(view, target) : { field: "eqapo", problem: "not_installed" };
}

function manageProblem(view: ExportView, target: ApplyTarget): ApplyProblem | null {
  if (applyLevel(view, target) !== "manage") return null;
  if (!view.apply.windows) return { field: "manage", problem: "windows" };
  if (target === "camilla" && exeText(view).trim() === "") return { field: "exe_path", problem: "missing" };
  const host = hostProblem(view.apply.host);
  return host ? { field: "host", problem: host } : null;
}

/** An export or an apply job runs (one at a time, `JobGroup::Export`), or `config.txt` is being edited. */
export function exportGroupBusy(view: ExportView): boolean {
  return view.exporting !== null || view.apply.applying !== null || view.apply.reverting;
}

/**
 * Whether `target`'s 적용 (or 관리, which applies first) can start now: it
 * is set to either, there is a result and nothing computes it, no export or
 * apply job runs, the format can carry the result, and nothing on this
 * screen holds it off.
 */
export function canApply(view: ExportView, target: ApplyTarget): boolean {
  if (applyLevel(view, target) === "files" || exportGroupBusy(view)) return false;
  if (!view.results.calibration || view.computing) return false;
  if (exportBlock(view, target === "camilla" ? "camilla_dsp" : "equalizer_apo") !== null) return false;
  return applyProblem(view, target) === null;
}

/**
 * The current result's design id from apply_status. Only when it is absent,
 * fall back to an apply in this session or CamillaDSP running this design.
 */
export function currentDesignId(view: Pick<ExportView, "apply">): string | null {
  const current = view.apply.status?.current_design_id;
  if (current != null) return current;
  for (const target of ["camilla", "eqapo"] as const) {
    const run = view.apply.runs[target];
    if (run?.status === "applied") return run.designId;
  }
  const design = view.apply.status?.camilla.design;
  return design?.kind === "this" ? design.design_id : null;
}

/** The design in Equalizer APO's SECS2R folder against this one: none there, this one, another one, or not known yet. */
export type EqApoDesign = "none" | "this" | "other" | "unknown";

export function eqapoDesign(view: Pick<ExportView, "apply">): EqApoDesign {
  const applied = view.apply.status?.eqapo.applied_design_id ?? null;
  if (applied === null) return "none";
  const current = currentDesignId(view);
  if (current === null) return "unknown";
  return applied === current ? "this" : "other";
}

export type ExportActions = {
  /** Host: the destination tab on show. */
  selectTab: (tab: ExportTab) => void;
  /**
   * `export { kind, folder: "" }` (job; the service picks the subfolder). The
   * REW mdat adds `mdat_scope: mdatScopeFor(results.calibration, mdatScope)`;
   * the convolution IR adds `extra_rates` when any other rate is chosen.
   * In the tutorial `{ status: "tutorial" }` is recorded instead. As
   * upstream, the written folder opens after a successful export
   * (`open_folder`, `exportRun.ts`).
   */
  exportFiles: (kind: ExportKind) => void;
  /** Host: what the REW mdat carries. */
  setMdatScope: (scope: MdatScope) => void;
  /** Host: the design name field's text, as typed (the service trims it). */
  setDesignName: (name: string) => void;
  /** Host: the CamillaDSP export's capture and playback. */
  setCamillaDevices: (devices: CamillaDevices) => void;
  /** Host: the convolution IR's extra rates, in Hz. */
  setExtraRates: (rates: number[]) => void;
  /** `measure_methods` again, when the devices disclosure opens: an interface plugged in since startup shows up. */
  refreshDevices: () => void;
  /** `dialog_pick_folder { start: folder }`, then `export_folder_set { folder }` when one was picked. */
  changeFolder: () => void;
  /** `open_folder { path }`: the export folder, or the folder a run wrote. */
  openFolder: (path: string) => void;
  /** Host: the frame goes to 보정. */
  goToCalibrate: () => void;
  /** Host: the frame goes to 시스템, where the DSP card sets the output rate. */
  goToSystem: () => void;
  /** `calibrate { settings: null, subs_only: false }`: recompute with current settings without leaving export. */
  recalibrate: () => void;
  /** `apply_settings_set` with the whole `ApplySettings`, `target`'s level changed (the latest settings, ordered). */
  setApplyLevel: (target: ApplyTarget, level: ScreenApplyLevel) => void;
  /** Host: the CamillaDSP address field's text, as typed. */
  setCamillaAddress: (text: string) => void;
  /** `apply_settings_set` with the address field's trimmed text, when it is valid and differs from the stored one (Enter, leaving the field). */
  saveCamillaAddress: () => void;
  /** `apply_status` again (the quiet 다시 확인). */
  refreshApplyStatus: () => void;
  /** `apply_camilla { camilla_devices }` (job `apply`) after any pending address or level save. */
  applyCamilla: () => void;
  /** `apply_eqapo` (job `apply`) after any pending level save. */
  applyEqapo: () => void;
  /** `revert_eqapo`, after the screen's one-sentence confirm. */
  revertEqapo: () => void;
  /** Host: the CamillaDSP executable field's text, as typed. */
  setCamillaExe: (text: string) => void;
  /** `apply_settings_set` with the executable field's trimmed text (none when empty), when it differs from the stored one (Enter, leaving the field). */
  saveCamillaExe: () => void;
  /** `dialog_open_file` for camilladsp.exe, then `apply_settings_set` with the picked path. */
  pickCamillaExe: () => void;
  /** `host_install` from `target`'s row (Windows asks for administrator approval), then `apply_status` again. */
  installHost: (target: ApplyTarget) => void;
  /** `host_stop_managing` from `target`'s row after the one-sentence confirm, then `apply_status` again. */
  stopManaging: (target: ApplyTarget) => void;
};

/** The MIMO result shown in the export summary; exports carry support paths only when mimo_export is included. */
export type MimoInclusion =
  | { included: true; kind: string; supports: number; channels: number }
  | { included: false; reason: "off" | "positions" | "none" | "stale" };

export function mimoInclusion(view: ExportView): MimoInclusion {
  const { mimo, mimo_shown, mimo_export } = view.results;
  if (mimo_shown && mimo) return { included: true, kind: mimo.kind, supports: mimo.support_count, channels: mimo.input_count };
  return { included: false, reason: mimo_export === "too_few_positions" ? "positions" : mimo_export === "off" || mimo_export === "stale" ? mimo_export : "none" };
}

/** The service's decision for this kind, with the selected measurements-only scope applied. */
export function exportAvailability(view: ExportView, kind: ExportKind): ExportAvailability {
  if (kind === "before_after_mdat" && mdatScopeFor(view.results.calibration, view.mdatScope) === "measurements") {
    return { kind, block: null, warning: null };
  }
  return view.results.exports.find((entry) => entry.kind === kind) ?? { kind, block: null, warning: null };
}

export function exportBlock(view: ExportView, kind: ExportKind): ExportBlock | null {
  return exportAvailability(view, kind).block;
}

/**
 * The mode in the filter files' names (upstream `_filter_plan`): the mode,
 * and for 초고지연 its limit in ms as Python's `:g` writes it (`ultra200`,
 * `ultra62.5`; six significant digits cover the 30–200 ms the limit takes).
 * Folder names keep the bare mode (`SECS_<kind>_<what>_ultra_…`).
 */
export function filterModeName(settings: Pick<CalibrationSettings, "mode" | "ultra_ms">): string {
  return settings.mode === "ultra" ? `ultra${Number(settings.ultra_ms.toPrecision(6))}` : settings.mode;
}

/**
 * The contents the REW mdat is written with: the choice, or the original
 * measurements alone while there is no result to carry (the service needs
 * none for them).
 */
export function mdatScopeFor(result: CalibrationSummary | null | undefined, chosen: MdatScope): MdatScope {
  return result ? chosen : "measurements";
}

/**
 * Whether `kind`'s button can start an export now (upstream `ready()`: a
 * result and no correction running). A stale result exports as it is, as
 * upstream does; the screen warns about it. The REW mdat of the original
 * measurements needs measurements only. Export jobs run one at a time.
 */
export function canExport(view: ExportView, kind?: ExportKind): boolean {
  if (view.exporting !== null || view.apply.applying !== null) return false;
  if (kind === "before_after_mdat" && mdatScopeFor(view.results.calibration, view.mdatScope) === "measurements") return view.positions > 0;
  return !!view.results.calibration && !view.computing;
}

/**
 * Why a design name cannot name a folder, one value per rule of the
 * service's `validate_design_name` (crates/secs-service/src/design_export.rs),
 * checked in its order on the trimmed name: 1 to 64 characters, no control
 * characters, none of `\ / : * ? " < > |`, no `.` or space at the end, and
 * not a Windows device name (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`,
 * `LPT1`–`LPT9`) before the first dot, in any case.
 */
export type DesignNameProblem = "length" | "control" | "character" | "trailing" | "reserved";

/** Rust's `str::trim`: Unicode White_Space at both ends (JS `trim` also strips U+FEFF and keeps U+0085). */
const EDGE_SPACE = /^\p{White_Space}+|\p{White_Space}+$/gu;
const CONTROL = /\p{Cc}/u;

/**
 * The problem the service named when it refused a design name
 * (`invalid_request` with `params.reason` `design_name_<problem>`), so the
 * row can say what the field says; null for any other error.
 */
export function designNameRejection(error: IpcError): DesignNameProblem | null {
  if (error.code !== "invalid_request") return null;
  const reason = error.params.reason ?? "";
  const problem = reason.startsWith("design_name_") ? reason.slice("design_name_".length) : "";
  return (["length", "control", "character", "trailing", "reserved"] as const).find((value) => value === problem) ?? null;
}

/**
 * What is wrong with the design name field's text, or null when it can
 * name a folder. An empty field is no problem: it means no name, and the
 * filter exports go to timestamped folders as before.
 */
export function designNameProblem(name: string): DesignNameProblem | null {
  if (name === "") return null;
  const value = name.replace(EDGE_SPACE, "");
  const count = [...value].length;
  if (count < 1 || count > DESIGN_NAME_MAX_CHARS) return "length";
  if (CONTROL.test(value)) return "control";
  if ([...value].some((ch) => DESIGN_NAME_FORBIDDEN.includes(ch))) return "character";
  if (value.endsWith(".") || value.endsWith(" ")) return "trailing";
  // `to_ascii_uppercase`: only a–z change case.
  const stem = (value.split(".")[0] ?? value).replace(/[a-z]/g, (ch) => ch.toUpperCase());
  if ((DESIGN_NAME_RESERVED as readonly string[]).includes(stem)) return "reserved";
  return null;
}

/**
 * The design name the service will use (trimmed), or null when there is
 * none, it cannot name a folder, or the tutorial writes nothing (it has no
 * export folder and so no name field).
 */
export function designNameFor(view: Pick<ExportView, "designName" | "tutorial">): string | null {
  if (view.tutorial || view.designName === "" || designNameProblem(view.designName)) return null;
  return view.designName.replace(EDGE_SPACE, "");
}

/** Why one side of the CamillaDSP devices cannot be written: an ASIO driver needs a name (the service's `camilla_asio_device`). */
type DeviceProblem = "asio_device";

export function deviceProblem(device: CamillaDevice): DeviceProblem | null {
  return device.type === "asio" && device.device.trim() === "" ? "asio_device" : null;
}

/**
 * What the user has to fix on this screen before `kind` can export: the
 * design name for the filter exports, then the CamillaDSP devices for
 * CamillaDSP. Null when nothing blocks it. The field shows the message;
 * the buttons it blocks point at it.
 */
export type InputProblem =
  | { field: "design_name"; problem: DesignNameProblem }
  | { field: DeviceSide; problem: DeviceProblem };

export function inputProblem(view: ExportView, kind: ExportKind): InputProblem | null {
  if (!isFilterKind(kind)) return null;
  // The tutorial has no name field and writes nothing.
  const name = view.tutorial ? null : designNameProblem(view.designName);
  if (name) return { field: "design_name", problem: name };
  if (kind !== "camilla_dsp") return null;
  for (const side of ["capture", "playback"] as const) {
    const problem = deviceProblem(view.camillaDevices[side]);
    if (problem) return { field: side, problem };
  }
  return null;
}

/**
 * The devices a side can choose from: inputs for capture (or every output
 * when it records an output by loopback), outputs for playback. One entry
 * per name, since CamillaDSP opens a WASAPI device by its name.
 */
export function devicesFor(devices: readonly MeasureDevice[], side: DeviceSide, loopback = false): MeasureDevice[] {
  const outputs = side === "playback" || loopback;
  const seen = new Set<string>();
  return devices.filter((device) => {
    if ((outputs ? device.output_channels : device.input_channels) <= 0 || seen.has(device.name)) return false;
    seen.add(device.name);
    return true;
  });
}

/**
 * The `output_rate_fallback` note of a finished export, or null: 자동 could
 * not read the playback device's rate, or read one the DSP cannot run at,
 * and the files were written at 48 kHz.
 */
export function rateFallback(run: ExportRun | undefined): Notice | null {
  return run?.status === "done" ? run.notes.find((note) => note.code === "output_rate_fallback") ?? null : null;
}

/**
 * What a tab says beside its name, for the current result: one of its jobs
 * runs, its last export or apply failed, it ended well, or its format
 * cannot carry the result (`exportBlock` of its main export). An apply in
 * flight is busy whatever the level is turned to meanwhile (the job still
 * runs); how an apply ended counts while the target is set beyond 파일만,
 * as its outcome shows only then.
 */
export type TabState = "idle" | "busy" | "done" | "failed" | "blocked";

export function tabState(view: ExportView, tab: ExportTab): TabState {
  const kinds: readonly ExportKind[] = TAB_KINDS[tab];
  const target = TAB_TARGET[tab];
  const applying = target !== undefined && applyLevel(view, target) !== "files";
  const apply = applying ? view.apply.runs[target] : undefined;
  if ((view.exporting !== null && kinds.includes(view.exporting)) || (target !== undefined && view.apply.applying === target)) return "busy";
  if (kinds.some((kind) => view.runs[kind]?.status === "failed") || apply?.status === "failed" || apply?.status === "rolled_back") return "failed";
  if (kinds.some((kind) => view.runs[kind]?.status === "done") || apply?.status === "applied") return "done";
  return exportBlock(view, kinds[0]!) !== null ? "blocked" : "idle";
}

/** The rail state of 내보내기: blocked while there is no result or one is being computed, done after an export or an apply of the result. */
export function exportStepState(view: ExportView): StepState {
  const result = view.results.calibration;
  if (view.computing) return { status: "blocked", reason: "computing" };
  if (!result) return { status: "blocked", reason: "no_result" };
  if (Object.values(view.runs).some((run) => run?.status === "done")) return { status: "done" };
  if (Object.values(view.apply.runs).some((run) => run?.status === "applied")) return { status: "done" };
  return { status: "ready" };
}
