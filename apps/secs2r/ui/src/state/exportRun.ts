import type { ExportKind } from "../ipc/bindings/ExportKind";
import type { ExportParams } from "../ipc/bindings/ExportParams";
import { IpcFailure } from "../ipc/client";
import { designNameFor, isFilterKind, mdatScopeFor, type ExportRun, type ExportView } from "../screens/export/types";
import { DESIGN_RATE, countedRate, extraRatesFor } from "../screens/system/outputRate";
import type { EffectContext, Rule } from "./effects";
import type { LedgerState } from "./jobLedger";
import { isActiveJob } from "./jobRetention";
import type { Session } from "./session";

/** The projectScope table resets these together. Jobs and their progress belong to the ledger. */
export type ExportRunState = Pick<ExportView, "runs" | "mdatScope" | "designName">;

export function initialExportRun(): ExportRunState {
  return { runs: {}, mdatScope: "all", designName: "" };
}

/** Only a local request identifies the kind of files being written: one still being answered, or a running job's. */
export function activeExport(ledger: LedgerState): ExportKind | null {
  const request = ledger.starting.find((start) => start.method === "export")
    ?? ledger.jobs.find((job) => job.kind === "export" && job.request?.method === "export" && isActiveJob(job.status))?.request;
  return request?.method === "export" ? request.params.kind : null;
}

function record(host: Session["host"], kind: ExportKind, run: ExportRun) {
  host.set({ runs: { ...host.getSnapshot().runs, [kind]: run } });
}

function exportParams({ host, stores }: Pick<Session, "host" | "stores">, kind: ExportKind): ExportParams {
  const current = host.getSnapshot();
  const name = isFilterKind(kind) ? designNameFor({ designName: current.designName, tutorial: false }) : null;
  const devices = current.camillaDevices;
  // Exclude the rate the DSP currently writes (the design rate for 자동).
  const choice = stores.dsp.getSnapshot()?.fields.output_rate;
  const extra = kind === "convolution" ? extraRatesFor(choice ? countedRate(choice) : DESIGN_RATE, current.extraRates) : [];
  return {
    kind, folder: "",
    ...(name !== null ? { design_name: name } : {}),
    ...(kind === "camilla_dsp" && (devices.capture.type !== "file" || devices.playback.type !== "file") ? { camilla_devices: devices } : {}),
    ...(kind === "before_after_mdat" ? { mdat_scope: mdatScopeFor(stores.results.getSnapshot()?.calibration, current.mdatScope) } : {}),
    ...(extra.length > 0 ? { extra_rates: extra } : {}),
  };
}

const DESIGN_NAME_REASONS = new Set(["design_name_length", "design_name_control", "design_name_character", "design_name_trailing", "design_name_reserved"]);

export function startExport(session: Pick<Session, "host" | "stores" | "jobs" | "run" | "call">, kind: ExportKind) {
  if (session.stores.project.getSnapshot()?.tutorial) {
    record(session.host, kind, { status: "tutorial" });
    return;
  }
  session.run(async () => {
    const epoch = session.jobs.epoch;
    try {
      await session.call({ method: "export", params: exportParams(session, kind) });
    } catch (error) {
      // A refused name has no finished event. Never attach an old project's failure.
      if (epoch === session.jobs.epoch && error instanceof IpcFailure && error.error.code === "invalid_request" && DESIGN_NAME_REASONS.has(error.error.params.reason ?? "")) {
        record(session.host, kind, { status: "failed", error: error.error });
      }
      throw error;
    }
  });
}

function localCompletion(source: EffectContext["source"]) {
  if (!("event" in source) || source.event.event !== "finished" || source.request?.method !== "export") return null;
  const { event, request } = source;
  return {
    kind: request.params.kind,
    result: event.status === "succeeded" && event.result?.kind === "export" ? event.result.data : null,
    error: event.status === "failed" ? event.error : null,
  };
}

/** The session reloads the default folder even for external jobs. It checks the
 * epoch again before running `apply`, and only local requests reach that step. */
export const exportFinished: Rule = {
  name: "export.finished", when: (trigger) => "finished" in trigger && trigger.finished === "export",
  reload: ["folder"],
  beforeReload: ({ source, host }) => {
    const completed = localCompletion(source);
    if (completed?.result) {
      const { files, folder, output_rate, notes } = completed.result;
      record(host, completed.kind, { status: "done", files, folder, rate: output_rate, notes });
    } else if (completed?.error) {
      record(host, completed.kind, { status: "failed", error: completed.error });
    }
  },
  apply: async ({ source, call }) => {
    const result = localCompletion(source)?.result;
    if (result) await call({ method: "open_folder", params: { path: result.folder } }, { keepsErrors: true });
  },
};
