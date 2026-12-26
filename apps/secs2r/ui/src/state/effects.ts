import type { JobKind } from "../ipc/bindings/JobKind";
import type { JobStatus } from "../ipc/bindings/JobStatus";
import type { Request } from "../ipc/bindings/Request";
import type { JobStarted } from "../ipc/bindings/JobStarted";
import { IpcFailure, type ResponseOf } from "../ipc/client";
import type { Session } from "./session";
import { exportFinished } from "./exportRun";
import { isMeasurementWarning, type FinishedJob, type JobRequestContext, type LedgerJob } from "./jobLedger";
import type { JobEvent } from "../ipc/bindings/JobEvent";
import { mimoIncluded } from "../screens/calibrate/settingsView";
import { computeUnavailableError, sessionGpuBlocked } from "./calibration";

let gpuFallbackSequence = 0;

export type Trigger =
  | { request: Request["method"] }
  | { finished: JobKind; status: JobStatus }
  | { log: string };

const config = ["config_apply_preset", "config_set_sub_count", "config_set_speaker", "config_add_speaker", "config_remove_speaker", "config_renumber"] as const;
const measurements = ["position_clear", "undo", "layout_set", ...config] as const;
const settings = ["calibration_settings_set", "calibration_settings_edit", "sub_take_values"] as const;
const target = ["target_set_points", "target_apply_preset", "target_load"] as const;
const recorded = ["measure", "sample_load", "mdat_import"] as const;
const inputs = [...measurements, ...settings, ...target, "dsp_set", "measure_configure"] as const;

/** Jobs whose result only the project they started in can take. An export or an apply works from its own copy and goes on (ADR 0009). */
export const PROJECT_JOBS: readonly JobKind[] = [...recorded, "calibrate", "mimo", "recommend_xo"];
/** Project replacement reloads all project resources, including empty results. */
const PROJECT_REPLACED = ["project_new", "project_open"] as const;
const reloads = {
  project: { mutations: [...inputs, "project_save", "levels_fill_defaults", "export_folder_set", "mic_calibration_set", "mic_calibration_clear"], finished: [...recorded, "calibrate", "mimo", "recommend_xo"] },
  config: { mutations: [...config, "undo", "measure_configure"], finished: [] },
  notices: { mutations: [...config, "undo", "measure_configure"], finished: [] },
  dsp: { mutations: ["dsp_set"], finished: [] },
  layout: { mutations: ["layout_set", "undo", ...config], finished: [] },
  estimate: { mutations: [...config, "layout_set", "measure_configure", "undo"], finished: [] },
  methods: { mutations: ["rew_launch", "rew_driver_set"], finished: [] },
  records: { mutations: measurements, finished: recorded },
  curves: { mutations: [...measurements, "mic_calibration_attach"], finished: recorded },
  micCalibration: { mutations: ["mic_calibration_set", "mic_calibration_clear", "mic_calibration_attach", ...measurements], finished: recorded },
  levels: { mutations: ["levels_fill_defaults", "level_play", ...config], finished: [] },
  settings: { mutations: [...settings, ...config, "undo"], finished: ["recommend_xo"] },
  modeSpec: { mutations: settings, finished: [] },
  target: { mutations: target, finished: [] },
  results: { mutations: [...inputs, "app_settings_set", "project_save", "mic_calibration_attach"], finished: [...recorded, "calibrate", "mimo", "recommend_xo"] },
  resultCurves: { mutations: [...inputs, "app_settings_set", "mic_calibration_attach"], finished: [...recorded, "calibrate", "mimo"] },
  lines: { mutations: [...inputs, "app_settings_set", "mic_calibration_attach"], finished: [...recorded, "calibrate", "mimo"] },
  subWarnings: { mutations: [...settings, ...config, "undo"], finished: ["calibrate"] },
  rew: { mutations: ["rew_launch"], finished: [] },
  folder: { mutations: ["export_folder_set", "project_save"], finished: [] },
  computeStatus: { mutations: ["app_settings_set"], finished: ["calibrate", "mimo"] },
  appSettings: { mutations: ["app_settings_set", "apply_settings_set", "project_open", "project_save", "project_new"], finished: [] },
} as const satisfies Record<string, { mutations: readonly Request["method"][]; finished: readonly JobKind[] }>;

export type ResourceKey = keyof typeof reloads;
export const projectEdits: readonly Request["method"][] = reloads.project.mutations;
export const refreshInputs: readonly Request["method"][] = [...inputs, "mic_calibration_attach"];
/** What writes to the project the service holds: the edits, and the jobs whose result it stores. */
export const projectWrites: readonly Request["method"][] = [...projectEdits, "mic_calibration_attach", "measure_position", "sample_load", "mdat_import", "calibrate", "mimo", "recommend_xo"];
/** Requests bound to the active project generation (writes plus the level monitor, which must not wait on `openings`). */
export const projectGenerationMethods: readonly Request["method"][] = [...projectWrites, "level_monitor_start"];
export const refreshMeasurements: readonly JobKind[] = recorded;
/** A request with its response, keyed by `method` so a rule that checks the method reads the response's own type. */
export type RequestSource = { [M in Request["method"]]: { method: M; request: Extract<Request, { method: M }>; data: ResponseOf<M> } }[Request["method"]];
/** The one place a generic request and its response become a `RequestSource`. */
export const requestSource = <M extends Request["method"]>(request: Extract<Request, { method: M }>, data: ResponseOf<M>): RequestSource =>
  ({ method: request.method, request, data }) as RequestSource;
/** A job's start reply: what every job-starting method answers. */
export const isJobStarted = (value: unknown): value is JobStarted =>
  typeof value === "object" && value !== null && "job" in value && "kind" in value;
export type EffectContext = Pick<Session, "host" | "stores" | "jobs" | "call" | "report" | "configure" | "run" | "canContinueRefresh"> & {
  source:
    | RequestSource
    | { job: LedgerJob; event: FinishedJob; request: JobRequestContext | null }
    | { job: LedgerJob; event: Extract<JobEvent, { event: "log" }>; request: JobRequestContext | null };
  replaceProject: () => void;
  onAutoRefreshGpuBlocked?: () => void;
};
export type Rule = {
  name: string;
  when: (trigger: Trigger) => boolean;
  /** `beforeReload` also runs when the job's project was replaced meanwhile. */
  outlivesProject?: true;
  reload?: readonly ResourceKey[];
  /** Response/finish state was committed synchronously before any reads. */
  beforeReload?: (ctx: EffectContext) => void;
  apply?: (ctx: EffectContext) => void | Promise<void>;
};
/** New notices can be shown during a sweep. Only a committed replacement retires the old ones. */
export function positionWarnings(host: Session["host"], job: LedgerJob, request: JobRequestContext | null) {
  if (request?.method !== "measure_position") return;
  const { position } = request.params;
  const warnings = host.getSnapshot().warnings;
  const notices = job.measurementWarnings ?? [];
  const previous = warnings.find((w) => w.position === position)?.notices ?? [];
  const old = previous.filter((notice) => !notices.includes(notice));
  // The first streaming commit clears the old position, including unmeasured roles.
  // A later cancellation keeps only warnings for this job’s committed recordings.
  const committed = job.recordedRoles;
  const replaced = committed && Object.keys(committed).some((key) => key.startsWith(position + ":"));
  const current = replaced ? notices.filter(({ params }) =>
    params.position === String(position) && !!params.measurement_id &&
    committed[position + ":" + params.role] === params.measurement_id)
    : job.status === "succeeded" ? notices
    : job.status === "failed" || job.status === "cancelled" ? old
    : [...old, ...notices];
  const other = warnings.filter((w) => w.position !== position);
  host.set({ warnings: current.length ? [...other, { position, notices: current }] : other });
}

const requested = (...methods: Request["method"][]) => (trigger: Trigger) => "request" in trigger && methods.includes(trigger.request);
/** Preserve the old synchronous response/finish commits, then reload resources,
 * then apply follow-up requests in table order. The session owns epoch checks. */
export const RULES: readonly Rule[] = [
  {
    name: "measurement.response", when: requested("measure_configure", "measure_config_get"),
    beforeReload: ({ source, stores, host }) => {
      if (!("method" in source) || (source.method !== "measure_configure" && source.method !== "measure_config_get")) return;
      stores.measurementSettings.set(source.data);
      const method = stores.measurementSettings.getSnapshot()!.method;
      host.set({ path: method === "none" ? null : method as import("../screens/connect/types").ConnectPath });
    },
  },
  {
    name: "project.replace", when: requested("project_new", "project_open"),
    // The epoch, curve generation, project resources and host fields reset before reloads (projectScope.ts, ADR 0056).
    beforeReload: ({ replaceProject }) => replaceProject(),
    // Project replacement reads the stored method; tutorial setup owns writes.
    apply: async ({ call }) => { await call({ method: "measure_config_get" }, { keepsErrors: true }); },
  },
  {
    name: "warnings.replace-position", when: requested("position_clear", "undo", "config_apply_preset", "config_set_sub_count", "layout_set"),
    beforeReload: ({ source, host }) => {
      if (!("method" in source)) return;
      const warnings = host.getSnapshot().warnings;
      if (source.method === "position_clear") {
        host.set({ warnings: warnings.filter((w) => w.position !== source.request.params.position) });
      } else if (source.method === "undo") {
        host.set({ warnings: warnings.filter((w) => source.data.positions.includes(w.position)) });
      } else if (source.method === "layout_set") {
        host.set({ warnings: source.data.undo_token ? [] : warnings.filter((w) => w.position <= source.data.layout.count) });
      } else if ((source.method === "config_apply_preset" || source.method === "config_set_sub_count") && source.data.undo_token) {
        host.set({ warnings: [] });
      }
    },
  },
  {
    name: "warnings.replace-sample",
    when: (trigger) => "finished" in trigger && trigger.status === "succeeded" && (trigger.finished === "sample_load" || trigger.finished === "mdat_import"),
    beforeReload: ({ source, host }) => {
      if (!("job" in source)) return;
      const request = source.request;
      const warnings = host.getSnapshot().warnings;
      if (request?.method === "sample_load") host.set({ warnings: warnings.filter((w) => w.position > request.count) });
      if (request?.method === "mdat_import") host.set({ warnings: warnings.filter((w) => !request.positions.includes(w.position)) });
    },
  },
  {
    name: "rew.driver-response", when: requested("rew_driver_set"),
    beforeReload: ({ source, stores }) => {
      if (!("method" in source) || source.method !== "rew_driver_set") return;
      stores.rew.set(source.data);
    },
  },
  {
    name: "measurement.refresh", when: requested(...config, "layout_set", "undo"),
    apply: async ({ stores, call }) => { if (stores.measurementSettings.getSnapshot()) await call({ method: "measure_config_get" }, { keepsErrors: true }); },
  },
  {
    name: "warnings.position",
    when: (trigger) => ("log" in trigger && (isMeasurementWarning(trigger.log) || trigger.log === "measurement_recorded")) || ("finished" in trigger && trigger.finished === "measure"),
    beforeReload: ({ source, host }) => {
      if ("job" in source) positionWarnings(host, source.job, source.request);
    },
  },
  {
    // The run that recomputed inputs on the CPU says so itself, once its MIMO result is stored.
    name: "compute.gpu_fallback", when: (trigger) => "log" in trigger && trigger.log === "compute_fallback",
    beforeReload: ({ host }) => { host.set({ gpuFallbackEventId: ++gpuFallbackSequence }); },
  },
  {
    name: "project.side_mdat_kept", when: (trigger) => "log" in trigger && trigger.log === "side_mdat_kept",
    // "Save and continue" opens the next project before the save's job has written the file.
    outlivesProject: true,
    beforeReload: ({ source, host }) => {
      if ("event" in source && source.event.event === "log" && source.event.params.path) host.set({ sideMdatKept: source.event.params.path });
    },
  },
  {
    name: "compute.failure", when: (trigger) => "finished" in trigger && trigger.status === "failed" && ["calibrate", "mimo", "recommend_xo"].includes(trigger.finished),
    beforeReload: ({ source, host }) => {
      if (!("event" in source) || source.event.event !== "finished" || !source.event.error) return;
      const { job, event, request } = source;
      // Cancelled jobs carry an error too; only the failed trigger reaches here.
      host.set({ failure: { job: request?.method === "calibrate" && request.params.subs_only ? "calibrate_subs" : job.kind as "calibrate" | "mimo" | "recommend_xo", error: event.error! } });
    },
  },
  { name: "measurement.finished", when: (trigger) => "finished" in trigger && trigger.finished === "measure", beforeReload: ({ host }) => { host.set({ selected: null }); } },
  {
    name: "xo.result", when: (trigger) => "finished" in trigger,
    beforeReload: ({ source, host }) => {
      if ("event" in source && source.event.event === "finished" && source.event.result?.kind === "xo") host.set({ xoRecommendation: source.event.result.data });
    },
  },
  { name: "export.invalidate", when: (trigger) => "finished" in trigger && trigger.status === "succeeded" && ["calibrate", "mimo"].includes(trigger.finished), beforeReload: ({ host }) => { host.set({ runs: {}, applyRuns: {} }); } },
  exportFinished,
  {
    // 적용 (ADR 0018): the row records how it ended; the status is read again
    // either way, also after an apply another client started.
    name: "apply.finished", when: (trigger) => "finished" in trigger && trigger.finished === "apply",
    beforeReload: ({ source, host, run, stores }) => {
      if (!("event" in source) || source.event.event !== "finished") return;
      const { event, request } = source;
      if (request?.method === "apply_camilla" || request?.method === "apply_eqapo") {
        const target = request.method === "apply_camilla" ? "camilla" : "eqapo";
        const h = host.getSnapshot();
        if (event.result?.kind === "apply") {
          const { outcome, design_id, folder, notes = [] } = event.result.data;
          // 관리 with no CamillaDSP running hands the design to the service, which starts one with it.
          const managed = stores.appSettings.getSnapshot()?.apply[target].level === "manage";
          const run = outcome.kind === "rolled_back"
            ? { status: "rolled_back" as const, error: outcome.error, notes }
            : { status: "applied" as const, designId: design_id, folder, notes, ...(outcome.kind === "handed_over" ? { handedOver: true as const } : {}), ...(managed ? { managed: true as const } : {}) };
          host.set({ applyRuns: { ...h.applyRuns, [target]: run } });
        } else if (event.status === "failed" && event.error) host.set({ applyRuns: { ...h.applyRuns, [target]: { status: "failed", error: event.error } } });
      }
      run(() => stores.applyStatus.load());
    },
  },
  {
    name: "xo.recalibrate", when: (trigger) => "finished" in trigger && trigger.finished === "recommend_xo" && ["succeeded", "failed"].includes(trigger.status),
    // Recommended settings must be reloaded before starting the full calibration.
    // The same MIMO choice 보정 계산 sends (P142): on, with three or more positions.
    apply: async ({ call, stores, report, source, canContinueRefresh, onAutoRefreshGpuBlocked }) => {
      if (!("event" in source) || source.event.event !== "finished") return;
      const request = source.request;
      // Full correction can use the current XO when scoring fails. The dedicated
      // recommendation button still stops on failure; cancellation never chains.
      if (source.event.status === "failed" && !request?.calibrateOnFailure) return;
      if (request?.autoRefreshRevision !== undefined && !canContinueRefresh(request.autoRefreshRevision)) return;
      const settings = stores.settings.getSnapshot();
      const mimo = request?.mimo ?? (!!settings && mimoIncluded(settings, stores.project.getSnapshot()?.positions.length ?? 0));
      if (mimo && sessionGpuBlocked(stores)) {
        if (request?.autoRefreshRevision !== undefined) onAutoRefreshGpuBlocked?.();
        report(new IpcFailure(computeUnavailableError(stores)));
        return;
      }
      try {
        await call({ method: "calibrate", params: { settings: null, subs_only: false, mimo, ...(request?.background ? { background: true } : {}) } }, { keepsErrors: true, followsFailure: source.event.status === "failed" });
      } catch (error) {
        if (request?.autoRefreshRevision !== undefined && error instanceof IpcFailure && error.error.code === "compute_unavailable") {
          onAutoRefreshGpuBlocked?.();
        }
        throw error;
      }
    },
  },
  ...(Object.keys(reloads) as ResourceKey[]).map((key): Rule => {
    const row: { mutations: readonly Request["method"][]; finished: readonly JobKind[] } = reloads[key];
    return {
      name: `reload.${key}`,
      when: (trigger) => "request" in trigger
        ? (PROJECT_REPLACED as readonly string[]).includes(trigger.request) || row.mutations.includes(trigger.request)
        : "finished" in trigger && row.finished.includes(trigger.finished),
      reload: [key],
    };
  }),
];

export function effectsOf(trigger: Trigger): { reload: ResourceKey[]; rules: Rule[] } {
  const rules = RULES.filter((rule) => rule.when(trigger));
  return { reload: [...new Set(rules.flatMap((rule) => rule.reload ?? []))], rules };
}
