import type { StepId } from "../app/model";
import { IpcFailure, internalError, type ResponseOf } from "../ipc/client";
import type { Ipc } from "../ipc/context";
import type { ProjectCondition } from "../ipc/bindings/ProjectCondition";
import type { Request } from "../ipc/bindings/Request";
import type { CalibrationSettings } from "../ipc/bindings/CalibrationSettings";
import type { JobEvent } from "../ipc/bindings/JobEvent";
import type { MeasureConfigureParams } from "../ipc/bindings/MeasureConfigureParams";
import type { ResultCurvesParams } from "../ipc/bindings/ResultCurvesParams";
import type { ResultCurvesResult } from "../ipc/bindings/ResultCurvesResult";
import type { CalibrateActions } from "../screens/calibrate/types";
import { isRangeEdit, rangeRejection } from "../screens/calibrate/settingsView";
import { createBandTargets, createSubFilterTargets, settingEdit } from "./settingsEdits";
import { createPatchStore, createResource as resource, createStore, type Failure } from "./store";
import { isActiveJob, isMonitorJob } from "./jobRetention";
import { createJobLedger, type FinishedJob, type JobRequestContext, type LedgerJob } from "./jobLedger";
import { effectsOf, isJobStarted, positionWarnings, PROJECT_JOBS, projectEdits, projectGenerationMethods, projectWrites, refreshInputs, refreshMeasurements, requestSource, type EffectContext } from "./effects";
import { createAutoRefresh } from "./autoRefresh";
import { calibrationGpuBlocked, calibrationMimo, startCalibration } from "./calibration";
import { createWriter, createWriterQueue, type Patch, type Writer, type WriterDeps } from "./writers";
import type { AppSettings } from "../ipc/bindings/AppSettings";
import type { ApplySettings } from "../ipc/bindings/ApplySettings";
import type { DspFields } from "../ipc/bindings/DspFields";
import type { LayoutSetParams } from "../ipc/bindings/LayoutSetParams";
import { runsAfterStatus } from "../screens/export/types";
import { wrongOutput } from "../screens/tutorial/questHost";
import { CURVE_SOURCES, curveSelection, type CurveSources } from "./curveSelection";
import { coalesceExternalChanges, externalRefresh } from "./externalChanges";
import { PROJECT_RESOURCES, projectHostDefaults, replaceProject, type HostState } from "./projectScope";
import type { IpcError } from "../ipc/bindings/IpcError";
import type { MeterReading, MonitorState } from "../screens/connect/types";

/**
 * The level monitor that 연결·점검's level check and the floating mic meter
 * show. A Meter event changes it several times a second, so it is a store of
 * its own and not part of `host`: only what shows a field reads it, and the
 * screens' hooks that run together in the frame do not run again (TD-176).
 */
export type LevelMonitorState = {
  meter: MeterReading | null; monitor: MonitorState; playing: string | null; playingAll: boolean; masterDbfs: number;
  /** Why the level monitor job failed (the level check shows it); null once the monitor starts again or is switched off. */
  monitorError: IpcError | null;
  /** The params of the `level_play_end` that said the last burst could not play (the monitor goes on, P238); null once another play or a stop is asked for. */
  playFailure: Record<string, string> | null;
};

/** A DSP edit: a preset to select, or fields over the latest ones (`preset: null`). */
type DspEdit = DspFields & { preset: string | null };
type LayoutEdit = Pick<LayoutSetParams, "start_delay" | "timing">;
/** UI completion policy stays in the job ledger, never in the IPC payload. */
type SessionCall = <M extends Request["method"]>(
  request: Extract<Request, { method: M }>,
  context?: CallContext,
) => Promise<ResponseOf<M>>;
/**
 * `ownsFailure`: called with this request's typed failure when it arrives, and
 * true when the caller shows it where it was asked (the open project dialog),
 * so it is not also a global notice. The panel can close before the answer,
 * and the notice is then the only place left to show it.
 * `keepsErrors`: nobody asked for this request (a poll, a read or a write that
 * follows another request, the status stream), so its success leaves the
 * global notice up and withdraws only the one its own earlier failure raised.
 * The automatic refresh's calculations (`background`) count as such without it.
 */
export type RequestContext = { ownsFailure?: (error: IpcError) => boolean; keepsErrors?: boolean };
type CallContext = Pick<JobRequestContext, "calibrateOnFailure" | "followsFailure"> & RequestContext & {
  publishEditedSettings?: (settings: CalibrationSettings) => boolean;
};
/** For a request the user did not ask for. */
const AUTOMATIC: RequestContext = { keepsErrors: true };

export function createSession(ipc: Ipc) {
  let pending = 0;
  let autoRefresh: ReturnType<typeof createAutoRefresh> | null = null;
  let lastAutoRefreshGpuBlockKey: string | null = null;
  let savePromptOpen = false;
  let saveDialogs = 0;
  const canContinueRefresh = (revision: number) => {
    if (!autoRefresh?.canContinue(revision)) return false;
    if (savePromptOpen || saveDialogs > 0 || jobs.getSnapshot().jobs.some((job) => job.kind !== "status_watch" && isActiveJob(job.status))) {
      autoRefresh.defer(); return false;
    }
    return true;
  };
  const waiters = new Set<() => void>();
  async function track<T>(work: () => Promise<T>): Promise<T> {
    pending++;
    try { return await work(); }
    finally {
      if (--pending === 0) { autoRefresh?.check(); for (const resolve of waiters) resolve(); waiters.clear(); }
    }
  }
  // Wait for session work already started, not service jobs or future timer/events.
  // A tracked task must never await this barrier (it would wait for itself).
  const settled = (): Promise<void> => pending === 0 ? Promise.resolve() : new Promise((resolve) => waiters.add(resolve));
  function createResource<T>(read: () => Promise<T>, failed: (error: unknown) => void, answered?: () => void) {
    const store = resource(read, failed, answered);
    return { ...store, load: () => track(() => store.load()) };
  }
  /**
   * A resource one screen alone draws, read only while that screen is shown
   * (TD-237). A reload while it is hidden marks the held value stale and
   * reads nothing; showing the screen reads a stale value again. `reading`
   * says a read is in flight, so the screen can tell a first read from a
   * reread of the value it still draws.
   */
  function createShownResource<T>(read: () => Promise<T>, failed: (error: unknown) => void, answered?: () => void) {
    let shown = 0;
    let stale = true;
    let reads = 0;
    const store = createResource(async () => {
      try { return await read(); } catch (error) { stale = true; throw error; }
    }, failed, answered);
    const reading = createStore(false);
    async function readNow() {
      stale = false;
      const ticket = ++reads;
      reading.set(true);
      try { await store.load(); } finally { if (ticket === reads) reading.set(false); }
    }
    return { ...store, reading,
      load: () => {
        if (shown > 0) return readNow();
        stale = true; store.invalidate();
        return Promise.resolve();
      },
      set: (value: T | null) => { if (value === null) stale = true; store.set(value); },
      invalidate: () => { stale = true; store.invalidate(); },
      /** The screen is shown: a stale value is read again at once. The returned function hides it. */
      show: () => {
        shown++;
        if (stale) void readNow();
        return () => { shown--; };
      },
    };
  }
  const host = createPatchStore<HostState>({
    computeLoading: true, computeSaving: false, computeError: null,
    ...projectHostDefaults(),
    current: "system", graphHidden: false, plotRange: { x: null, y: null },
    tab: "spl",
    camillaDevices: { capture: { type: "file" }, playback: { type: "file" } }, extraRates: [], exportTab: null,
    applyAddressDraft: null, applyChecking: false, applyReverting: false,
    applyExeDraft: null, hostInstalling: false, hostStopping: false, hostFailure: null,
    rewLaunch: "idle", rewProblem: null, rewProblemDetail: null, readingRew: false, switchingRewDriver: false, opened: 0,
    rewStopFailure: null,
  });
  const level = createPatchStore<LevelMonitorState>({ meter: null, monitor: "off", playing: null, playingAll: false, masterDbfs: -20, monitorError: null, playFailure: null });
  const errors = createStore<Failure | null>(null);
  const ready = createStore(false);
  const tutorialReady = createStore(false);
  let tutorialStart: Promise<void> | null = null;
  let errorId = 0;
  let rewStopFailureId = 0;
  const report = (error: unknown) => {
    const value = error instanceof IpcFailure ? error.error : internalError(String(error));
    if (value.code !== "project_not_open") errors.set({ id: ++errorId, error: value });
  };
  /** The global notice as one read or automatic request uses it: what works again withdraws the notice its own failure raised, and a newer one stays. */
  function ownNotice() {
    let raised: number | null = null;
    return {
      raise(error: unknown) {
        const before = errorId;
        report(error);
        raised = errorId === before ? null : errorId;
      },
      withdraw() {
        if (raised !== null && errors.getSnapshot()?.id === raised) errors.set(null);
        raised = null;
      },
    };
  }
  const automaticNotices = new Map<Request["method"], ReturnType<typeof ownNotice>>();
  /** A resource's `failed` and `answered`. */
  const noticed = () => { const notice = ownNotice(); return [notice.raise, notice.withdraw] as const; };
  const read = <M extends Request["method"]>(request: Extract<Request, { method: M }>) => createResource(() => ipc.request(request), ...noticed());
  const curveState = createStore<{ params: ResultCurvesParams; curves: ResultCurvesResult | null; pending: ResultCurvesParams | null } | null>(null);
  let curveVersion = 0;
  const curveNotice = ownNotice();
  const resultCurves = { ...curveState, load: () => refreshCurves(curveParams()) };
  let computeVersion = 0;
  let applyVersion = 0;
  const stores = {
    computeStatus: createResource(async () => {
      const ticket = ++computeVersion;
      host.set({ computeLoading: true, computeError: null });
      try { return await ipc.request({ method: "compute_status" }); }
      finally { if (ticket === computeVersion) host.set({ computeLoading: false }); }
    }, (error) => {
      const value = error instanceof IpcFailure ? error.error : internalError(String(error), true);
      host.set({ computeError: value });
    }),
    bootstrap: read({ method: "bootstrap" }), project: read({ method: "project_info" }),
    config: read({ method: "config_get" }), notices: read({ method: "config_validate" }), dsp: read({ method: "dsp_get" }),
    layout: read({ method: "layout_get" }), estimate: read({ method: "position_estimate" }), methods: read({ method: "measure_methods" }),
    measurementSettings: createStore<import("../ipc/bindings/MeasureConfigResult").MeasureConfigResult | null>(null),
    records: read({ method: "measurement_records" }),
    // 측정·가져오기 alone draws every position's curves (TD-237).
    curves: createShownResource(() => ipc.request({ method: "measurement_curves", params: { positions: null, roles: null } }), ...noticed()),
    levels: read({ method: "levels_get" }), settings: read({ method: "calibration_settings_get" }),
    micCalibration: read({ method: "mic_calibration_get" }),
    modeSpec: createResource(async (): Promise<import("../ipc/bindings/ModeSpecResult").ModeSpecResult> => {
      const settings = stores.settings.getSnapshot();
      if (!settings) throw new Error("calibration settings have not loaded");
      return ipc.request({ method: "mode_spec", params: { mode: settings.mode, ultra_ms: settings.ultra_ms, mimo_fir: settings.mimo_fir } });
    }, ...noticed()),
    target: read({ method: "target_get" }), results: read({ method: "results" }),
    resultCurves,
    lines: read({ method: "result_lines" }), subWarnings: read({ method: "sub_warnings" }), rew: read({ method: "rew_info" }),
    folder: read({ method: "export_folder_get" }),
    monitor: level,
    // Read only while 내보내기 is on show (useExportScreen): with a target set to 적용 or 관리,
    // and once at 파일만 for what the service still manages. Never at startup: it probes
    // CamillaDSP's websocket and Equalizer APO's install.
    applyStatus: createResource(async () => {
      const ticket = ++applyVersion;
      host.set({ applyChecking: true });
      try {
        const status = await ipc.request({ method: "apply_status" });
        if (ticket === applyVersion) host.set({ applyRuns: runsAfterStatus(host.getSnapshot().applyRuns, status) });
        return status;
      } finally { if (ticket === applyVersion) host.set({ applyChecking: false }); }
    }, ...noticed()),
    appSettings: read({ method: "app_settings_get" }),
  };
  const autoRefreshGpuKey = () => {
    const compute = stores.appSettings.getSnapshot()?.compute ?? null;
    const status = stores.computeStatus.getSnapshot();
    const mimoFir = stores.settings.getSnapshot()?.mimo_fir ?? null;
    return `${compute}:${status?.gpu_available ?? "null"}:${status?.reason ?? "null"}:${mimoFir}`;
  };
  /** The session's own part of a project replacement (ADR 0056); `replaceProject` empties the table's stores and host fields after it. */
  function resetProjectRuntime() {
    jobs.replaceProject();
    // Both local and external replacements retire work tied to the previous project.
    for (const job of jobs.getSnapshot().jobs) cancelReplacedJob(job);
    projectFailures.clear();
    invalidateProjectFollowUps();
    lastAutoRefreshGpuBlockKey = null;
    autoRefresh?.changed();
    curveVersion++;
    tutorialReady.set(false);
    // An external replacement sends no request that would clear it; the reads that follow raise their own.
    errors.set(null);
  }
  function cancelReplacedJob({ job, kind, epoch, status, cancellable }: LedgerJob) {
    if (epoch < jobs.epoch && status === "running" && cancellable && PROJECT_JOBS.includes(kind)) run(() => jobs.cancel(job));
  }
  const scope = { host, stores, resetProjectRuntime };
  const curveSources = (): CurveSources => ({
    results: stores.results.getSnapshot(), lines: stores.lines.getSnapshot(), config: stores.config.getSnapshot(), records: stores.records.getSnapshot(),
  });
  function curveParams(): ResultCurvesParams {
    const h = host.getSnapshot();
    return { ...curveSelection(h, curveSources()), group: h.xoGroup, xo_hz: h.previewHz, corrected: null };
  }
  async function reload(keys: (keyof typeof stores)[]) {
    // mode_spec depends on the settings read, not a potentially stale snapshot, and the curves on the channels read.
    const load = (key: keyof typeof stores) => { const store = stores[key]; return "load" in store ? store.load() : Promise.resolve(); };
    const reads = new Map<keyof typeof stores, Promise<unknown>>(keys.filter((key) => key !== "modeSpec" && key !== "measurementSettings" && key !== "resultCurves").map((key) => [key, load(key)]));
    if (keys.includes("resultCurves")) reads.set("resultCurves", Promise.all(CURVE_SOURCES.map((key) => reads.get(key))).then(() => load("resultCurves")));
    await Promise.all(reads.values());
    if (keys.includes("modeSpec") && stores.settings.getSnapshot()) await stores.modeSpec.load();
  }
  const jobs = createJobLedger({ request: (request) => ipc.request(request), now: Date.now, finished: completeJob, started: (job, request) => {
    // A start reply can identify an old job after the replacement's cancellation pass.
    if (job.epoch < jobs.epoch) { cancelReplacedJob(job); return; }
    if ((job.measurementWarnings?.length || job.recordedRoles) && isActiveJob(job.status)) positionWarnings(host, job, request);
    if (job.kind === "level_monitor" && monitorWanted) monitorJob = job.job;
    if (job.epoch === jobs.epoch && ["calibrate", "mimo", "recommend_xo"].includes(job.kind) && !request?.followsFailure) host.set({ failure: null });
  } });
  let pendingProjectEdits = 0;
  /** An edit is waiting for its answer, which the project's `dirty` does not show yet. */
  const editsPending = createStore(false);
  function countProjectEdit(by: 1 | -1) {
    pendingProjectEdits += by;
    editsPending.set(pendingProjectEdits > 0);
  }
  const projectWork = new Map<Promise<boolean>, number>();
  /** An edit refused while the save question is open stops that save; an earlier refusal was already shown. */
  const projectFailures = new Set<number>();
  const projectReplacements = new Set<() => void>();
  function trackProjectEdit<T>(work: Promise<T>, epoch: number): Promise<T> {
    const done = work.then((value) => value !== false, () => false);
    projectWork.set(done, epoch);
    void done.then((ok) => {
      projectWork.delete(done);
      if (!ok && savePromptOpen && epoch === jobs.epoch) projectFailures.add(epoch);
    });
    return work;
  }
  // Only a replacement may change the owner. A routine project_info reload
  // can already describe B before A has received the external notification.
  let projectGeneration = 0;
  let projectVersion = 0;
  /** Another client replaced the project and its state is still being read: requests bound to the project are refused. */
  const replacing = createStore(false);
  let replacementsAnnounced = 0;
  function onProjectReplacement(listener: () => void) {
    projectReplacements.add(listener);
    return () => { projectReplacements.delete(listener); };
  }
  function invalidateProjectFollowUps() {
    projectVersion++;
    for (const replaced of projectReplacements) replaced();
  }
  function projectGuard() {
    const epoch = jobs.epoch;
    const version = projectVersion;
    const pending = replacing.getSnapshot();
    return {
      alive: () => !pending && !replacing.getSnapshot() && epoch === jobs.epoch && version === projectVersion,
      replacedOnce: () => !pending && !replacing.getSnapshot() && epoch + 1 === jobs.epoch && version + 1 === projectVersion,
    };
  }
  async function projectEditsSettled(): Promise<boolean> {
    const epoch = jobs.epoch;
    const guard = projectGuard();
    let replaced!: () => void;
    const replacement = new Promise<null>((resolve) => { replaced = () => resolve(null); });
    projectReplacements.add(replaced);
    let succeeded = true;
    try {
      while (guard.alive()) {
        const edits = [...projectWork].filter(([, owner]) => owner === epoch).map(([work]) => work);
        if (!edits.length) {
          const failed = projectFailures.delete(epoch);
          return succeeded && !failed;
        }
        const results = await Promise.race([Promise.all(edits), replacement]);
        if (results === null) return false;
        succeeded = results.every(Boolean) && succeeded;
      }
      return false;
    } finally { projectReplacements.delete(replaced); }
  }
  /** The project_open and project_new requests sent from here and not answered yet. */
  const openings = new Set<Promise<void>>();
  const call: SessionCall = (request, context) => {
    const owner = jobs.epoch;
    let generation = projectGeneration;
    const work = track(async () => {
      let epoch = jobs.epoch;
      const saveDialog = request.method === "dialog_save_project" || request.method === "dialog_save_file";
      if (saveDialog) saveDialogs++;
      const projectEdit = request.method !== "project_save" && projectEdits.includes(request.method);
      if (projectEdit) countProjectEdit(1);
      const pendingStart = jobs.begin(request);
      if (pendingStart?.context.method === "recommend_xo") {
        pendingStart.context.mimo = calibrationMimo(stores);
        if (context?.calibrateOnFailure) pendingStart.context.calibrateOnFailure = true;
      }
      if (pendingStart && context?.followsFailure) pendingStart.context.followsFailure = true;
      if (pendingStart?.context.background && autoRefresh) pendingStart.context.autoRefreshRevision = autoRefresh.revision;
      const keepsErrors = context?.keepsErrors || pendingStart?.context.background;
      if (refreshInputs.includes(request.method)) autoRefresh?.changed();
      const xoWasIncluded = stores.settings.getSnapshot()?.xo_rec_include !== false;
      const edit = request.method === "target_set_points" ? "targetEdit" : request.method === "calibration_settings_edit" && (request as Extract<Request, { method: "calibration_settings_edit" }>).params.edit.kind === "xo" ? "xoEdit" : null;
      if (edit) host.set({ [edit]: "saving" });
      const opens = request.method === "project_new" || request.method === "project_open";
      let opened = () => {};
      let answered = false;
      try {
        if (opens) {
          const earlier = [...openings];
          const announced = replacementsAnnounced;
          const opening = new Promise<void>((resolve) => { opened = resolve; });
          openings.add(opening);
          void opening.then(() => openings.delete(opening));
          // Two explicit opens are ordered. Only the next open may follow the
          // local predecessor, never a creation or a write owned by A.
          if (request.method === "project_open" && earlier.length) {
            await Promise.all(earlier);
            if (announced !== replacementsAnnounced) throw new IpcFailure({ code: "stale_inputs", params: {}, retryable: false, detail: "project replaced while waiting to open" });
            generation = projectGeneration;
          }
        } else if (projectGenerationMethods.includes(request.method)) {
          const guard = projectGuard();
          if (projectWrites.includes(request.method)) {
            // The previous project's screens stay usable until the next one is there, and the service
            // would give it a write sent meanwhile. It waits: sent when the opening fails, dropped otherwise.
            while (guard.alive() && openings.size) await Promise.all(openings);
          }
          if (epoch !== jobs.epoch || !guard.alive()) throw new IpcFailure({ code: "project_not_open", params: {}, retryable: false, detail: "the project was replaced before this request was sent" });
        }
        // A monitor that cannot be stopped must not keep the next project from opening.
        if (opens) {
          const guard = projectGuard();
          await monitor(false).catch(() => {});
          if (!guard.alive()) throw new IpcFailure({ code: "stale_inputs", params: {}, retryable: false, detail: "project replaced while stopping the monitor" });
        }
        const condition: ProjectCondition = opens || projectGenerationMethods.includes(request.method)
          ? { project_generation: generation } : {};
        const wire: typeof request = { ...request, ...condition };
        const sentVersion = projectVersion;
        const data = await ipc.request(wire);
        answered = true;
        const source = requestSource(request, data);
        if (source.method === "project_new" || source.method === "project_open") {
          // A response delayed past another replacement no longer owns the session.
          if (sentVersion !== projectVersion) return data;
          projectGeneration = source.data.generation ?? 0;
        }
        const started: unknown = data;
        if (pendingStart && isJobStarted(started)) jobs.reply(pendingStart, started);
        if (epoch !== jobs.epoch && !opens) return data;
        if (keepsErrors) automaticNotices.get(request.method)?.withdraw();
        else errors.set(null);
        if (source.method === "calibration_settings_edit" || source.method === "calibration_settings_set") {
          const settings = source.data;
          const includeEdit = source.method === "calibration_settings_edit" && source.request.params.edit.kind === "xo_rec_include";
          if (includeEdit || settings.xo_rec_include !== false) host.set({ xoRecTurnedOffByEdit: false });
          else if (edit === "xoEdit" && xoWasIncluded) host.set({ xoRecTurnedOffByEdit: true });
        }
        // Undo restores saved settings; the previous manual-edit notice is no longer current.
        if (request.method === "undo") host.set({ xoRecTurnedOffByEdit: false });
        // A REW executable path taken clears the refusal shown at its field.
        if (request.method === "measure_configure" && (request as Extract<Request, { method: "measure_configure" }>).params.rew_executable !== undefined) host.set({ rewExecutableError: null });
        const effects = effectsOf({ request: request.method });
        const ctx: EffectContext = { host, stores, jobs, call, report, configure, run, canContinueRefresh, source,
          replaceProject: () => { replaceProject(scope, "request"); epoch = jobs.epoch; },
          onAutoRefreshGpuBlocked: () => { lastAutoRefreshGpuBlockKey = autoRefreshGpuKey(); },
        };
        for (const rule of effects.rules) rule.beforeReload?.(ctx);
        opened();
        // A queued filter edit publishes its row identities and settings together.
        const published = source.method === "calibration_settings_edit" && context?.publishEditedSettings?.(source.data);
        await reload(published ? effects.reload.filter((key) => key !== "settings") : effects.reload);
        if (epoch !== jobs.epoch) return data;
        for (const rule of effects.rules) if (rule.apply) await rule.apply(ctx);
        if (edit && epoch === jobs.epoch) host.set({ [edit]: "idle" });
        return data;
      } catch (error) {
        if (epoch === jobs.epoch || (opens && !answered)) {
          if (edit) host.set({ [edit]: "failed" });
          // The mic calibration field owns typed action failures, including its
          // file dialog. Do not publish a second copy as a global notice.
          const micCalAction = request.method === "mic_calibration_set" || request.method === "mic_calibration_clear" || request.method === "mic_calibration_attach"
            || (request.method === "dialog_open_file" && (request as Extract<Request, { method: "dialog_open_file" }>).params.kind === "mic_calibration");
          // The export screen's service block owns the host actions' typed failures the same way.
          const hostAction = request.method === "host_install" || request.method === "host_uninstall" || request.method === "host_stop_managing";
          // The range card shows a refused edge or extra band at its input (ADR 0024).
          const rangeEdit = request.method === "calibration_settings_edit" && error instanceof IpcFailure
            && rangeRejection((request as Extract<Request, { method: "calibration_settings_edit" }>).params.edit, error.error) !== null;
          // 연결·점검 shows a refused REW executable path at its field (TD-221).
          const rewExecutable = request.method === "measure_configure" && error instanceof IpcFailure && error.error.params.field === "rew_executable";
          if (rewExecutable) host.set({ rewExecutableError: error.error });
          const shown = error instanceof IpcFailure && (micCalAction || hostAction || rangeEdit || rewExecutable || context?.ownsFailure?.(error.error));
          if (!shown && keepsErrors) {
            const notice = automaticNotices.get(request.method) ?? ownNotice();
            automaticNotices.set(request.method, notice);
            notice.raise(error);
          } else if (!shown) report(error);
        }
        throw error;
      } finally {
        opened();
        if (projectEdit) countProjectEdit(-1);
        if (saveDialog) saveDialogs--;
        jobs.settle(pendingStart);
      }
    });
    return request.method !== "project_save" && projectEdits.includes(request.method) ? trackProjectEdit(work, owner) : work;
  };
  const run = (work: () => Promise<unknown>) => { void track(work).catch(() => { /* call reports the typed cause once */ }); };
  autoRefresh = createAutoRefresh({
    enabled: () => stores.appSettings.getSnapshot()?.auto_refresh === true,
    stale: () => stores.results.getSnapshot()?.calibration?.stale === true,
    blocked: () => pending > 0 || pendingProjectEdits > 0 || savePromptOpen,
    jobs: () => jobs.getSnapshot().jobs,
    start: () => run(async () => {
      const blocked = calibrationGpuBlocked(stores);
      lastAutoRefreshGpuBlockKey = blocked ? autoRefreshGpuKey() : null;
      try {
        await startCalibration({ stores, call, report }, true);
      } catch (error) {
        if (error instanceof IpcFailure && error.error.code === "compute_unavailable") {
          lastAutoRefreshGpuBlockKey = autoRefreshGpuKey();
        }
        throw error;
      }
    }),
    cancel: (job) => run(() => jobs.cancel(job)),
  });
  const checkAfterComputeChange = () => {
    if (lastAutoRefreshGpuBlockKey !== null && !calibrationGpuBlocked(stores) && autoRefreshGpuKey() !== lastAutoRefreshGpuBlockKey) {
      lastAutoRefreshGpuBlockKey = null;
      autoRefresh?.defer();
      return;
    }
    autoRefresh?.check();
  };
  jobs.subscribe(() => { queueMicrotask(() => autoRefresh?.check()); });
  stores.appSettings.subscribe(checkAfterComputeChange);
  stores.computeStatus.subscribe(checkAfterComputeChange);
  stores.results.subscribe(() => autoRefresh?.check());
  // One ordered writer per settings bundle (A-80, TD-68; see writers.ts). A
  // project bundle's edit counts as a pending project edit from the moment it
  // is queued, and one queued for a project that has since been replaced is
  // dropped (it resolves false) instead of landing in the new project.
  function writer<T>(deps: WriterDeps<T>, projectBundle: boolean, queue?: ReturnType<typeof createWriterQueue>): Writer<T> {
    const ordered = createWriter(deps, queue);
    return {
      edit(patch, context) {
        const epoch = jobs.epoch;
        const guard = projectBundle ? projectGuard() : null;
        if (projectBundle) countProjectEdit(1);
        const work = track(async () => {
          try {
            return await ordered.edit((latest) => {
              if (guard && !guard.alive()) throw new Error("the project was replaced before this edit was sent");
              return typeof patch === "function" ? patch(latest) : patch;
            }, context);
          } finally { if (projectBundle) countProjectEdit(-1); }
        });
        return projectBundle ? trackProjectEdit(work, epoch) : work;
      },
    };
  }
  // measure_configure and layout_set leave a field sent as null as stored, so
  // their edits start from all-null params and carry only what they change.
  const measurementParams = (): MeasureConfigureParams => ({
    method: stores.measurementSettings.getSnapshot()?.method ?? "none", input_device: null, output_device: null, input_channel: null,
    output_channels: [], sweep_length: null, repetitions: null, sweep_level_dbfs: null, timing: null,
    loopback_input_channel: null, timing_ref_output: null, share_mode: null,
  });
  const layoutParams = (): LayoutEdit => ({ start_delay: null, timing: null });
  // AppSettings.apply and the whole AppSettings object share one read/write queue.
  const appQueue = createWriterQueue();
  const writers = {
    /** app_settings_set replaces the whole object, which the compute choice, display settings and recent projects share. */
    app: writer<AppSettings>({
      latest: async (context) => {
        if (!stores.appSettings.getSnapshot()) return null;
        // External clients can save between notifications. Read inside the
        // ordered writer, so queued UI edits also use the current settings.
        const latest = await call({ method: "app_settings_get" }, context);
        stores.appSettings.set(latest);
        return latest;
      },
      write: async (settings, context) => {
        const accepted = await call({ method: "app_settings_set", params: { settings } }, context);
        stores.appSettings.set(accepted);
        return accepted;
      },
    }, false, appQueue),
    /** apply_settings_set replaces AppSettings.apply as a whole: levels and the CamillaDSP address, built from the latest stored value. */
    apply: writer<ApplySettings>({
      latest: async (context) => {
        if (!stores.appSettings.getSnapshot()) return null;
        const latest = await call({ method: "app_settings_get" }, context);
        stores.appSettings.set(latest);
        return latest.apply;
      },
      write: async (settings, context) => {
        const accepted = await call({ method: "apply_settings_set", params: settings }, context);
        const current = stores.appSettings.getSnapshot();
        if (current) stores.appSettings.set({ ...current, apply: accepted });
        return accepted;
      },
    }, false, appQueue),
    /** dsp_set takes a preset or the complete fields: `{ preset }` selects one, a field edit applies to the latest fields. */
    dsp: writer<DspEdit>({
      latest: () => {
        const dsp = stores.dsp.getSnapshot();
        return dsp ? { ...dsp.fields, preset: null } : null;
      },
      write: async ({ preset, ...fields }, context) => {
        const epoch = jobs.epoch;
        const accepted = await call({ method: "dsp_set", params: preset === null ? { preset: null, fields } : { preset, fields: null } }, context);
        if (epoch === jobs.epoch) stores.dsp.set(accepted);
        return { ...accepted.fields, preset: null };
      },
    }, true),
    /** Start delay and timing reference; an arrangement change answers an undo token and stays a direct call. */
    layout: writer<LayoutEdit>({
      latest: layoutParams,
      write: async ({ start_delay, timing }, context) => {
        await call({ method: "layout_set", params: { count: null, start_delay, timing, confirm: false } }, context);
        return layoutParams();
      },
    }, true),
    /** The method is the one the service last answered when the edit is sent. */
    measurement: writer<MeasureConfigureParams>({
      latest: measurementParams,
      write: async (params, context) => {
        await call({ method: "measure_configure", params }, context);
        return measurementParams();
      },
    }, true),
  };
  const settingsQueue = createWriterQueue();
  const bandTargets = createBandTargets();
  let subFilterTargets = createSubFilterTargets();
  let subFilterProject = projectVersion;
  const editSetting: CalibrateActions["changeSetting"] = (change, accepted) => {
    const epoch = jobs.epoch;
    const guard = projectGuard();
    const target = change.kind === "rc_band_edge" || change.kind === "rc_band_remove" ? bandTargets.get(change.band) : null;
    if (subFilterProject !== projectVersion) {
      subFilterProject = projectVersion;
      subFilterTargets = createSubFilterTargets();
    }
    const filterTarget = change.kind === "sub_filter" ? subFilterTargets.get(change) : undefined;
    countProjectEdit(1);
    const work = track(async () => {
      try {
        return await settingsQueue.enqueue(async () => {
          const latest = stores.settings.getSnapshot();
          if (!guard.alive() || !latest) return false;
          const index = target ? bandTargets.index(latest.rc_bands, target) : -1;
          const filterEdit = change.kind === "sub_filter" ? subFilterTargets.resolve(change, latest, filterTarget) : null;
          const edit = filterEdit?.edit ?? settingEdit(change, latest, index);
          if (!edit) return false;
          const range = isRangeEdit(edit);
          host.set({ previewHz: null, ...(range || edit.kind === "rc_hi_basis" ? { rangeRejection: null } : {}) });
          try {
            const settings = await call({ method: "calibration_settings_edit", params: { edit } }, filterEdit ? {
              publishEditedSettings: (settings) => {
                if (!guard.alive()) return false;
                const observed = stores.settings.getSnapshot();
                filterEdit.accept(settings, observed);
                const unchanged = observed === latest;
                // Another entry point may have published a newer settings reply.
                if (unchanged) stores.settings.set(settings);
                accepted?.(edit);
                return unchanged;
              },
            } : undefined);
            if (!guard.alive()) return false;
            if (filterEdit) return true;
            bandTargets.commit(latest.rc_bands, edit, change, index, settings.rc_bands);
            stores.settings.set(settings);
            accepted?.(edit);
            return true;
          } catch (error) {
            const rejected = range && error instanceof IpcFailure ? rangeRejection(edit, error.error) : null;
            if (rejected && guard.alive()) host.set({ rangeRejection: rejected });
            return false;
          }
        });
      } finally { countProjectEdit(-1); }
    });
    return trackProjectEdit(work, epoch);
  };
  /** The measurement writer's edit, under the name its many callers use. */
  function configure(patch: Patch<MeasureConfigureParams>) { return writers.measurement.edit(patch); }
  function startTutorial({ quest }: { quest?: string } = {}): Promise<void> {
    if (tutorialStart) return tutorialStart;
    // A gallery/reopened tutorial already has its fixture data. Prepare it
    // once without replacing it; a ready tutorial starts over on restart.
    const prepareExisting = stores.project.getSnapshot()?.tutorial && !tutorialReady.getSnapshot();
    tutorialReady.set(false);
    tutorialStart = track(async () => {
      let epoch = jobs.epoch;
      await monitor(false);
      if (epoch !== jobs.epoch) return;
      if (!prepareExisting) {
        await call({ method: "project_new", params: { path: "", preset: "7.1.4", sub_count: 3, sample: true, tutorial: true } });
        epoch++;
      }
      // project_new answered the user; what follows it leaves up the notice of a read that failed with it.
      const context = prepareExisting ? undefined : AUTOMATIC;
      if (epoch !== jobs.epoch || !stores.project.getSnapshot()?.tutorial) return;
      const systemQuest = !quest || quest.startsWith("system.");
      // No device or REW is opened as a side effect of a tutorial card.
      const configured = await writers.measurement.edit({ method: systemQuest || quest === "connect.retry" ? "none" : "mock" }, context);
      if (epoch !== jobs.epoch) return;
      // The request reported its failure; the tutorial is not ready and can be started again.
      if (!configured) throw new IpcFailure(errors.getSnapshot()?.error ?? internalError("tutorial measurement settings were not saved", true));
      const config = stores.config.getSnapshot();
      const index = systemQuest && config ? wrongOutput(config) : null;
      if (index !== null) await call({ method: "config_set_speaker", params: { index, role: null, size: null, band_index: 0, out: 16, pol: null } }, context);
      if (epoch === jobs.epoch) tutorialReady.set(true);
    }).finally(() => { tutorialStart = null; });
    return tutorialStart;
  }
  function ensureSaved() { return track(async () => {
    const guard = projectGuard();
    const project = stores.project.getSnapshot();
    // A tutorial measures into its own folder and cannot be saved.
    if (project?.path || project?.tutorial) return true;
    const path = await call({ method: "dialog_save_project", params: { suggested: "" } });
    if (!path || !guard.alive()) return false;
    await call({ method: "project_save", params: { path } }); return guard.alive();
  }); }
  function refreshCurves(params: ResultCurvesParams) { return track(async () => {
    const ticket = ++curveVersion;
    const previous = curveState.getSnapshot();
    curveState.set({ params: previous?.params ?? params, curves: previous?.curves ?? null, pending: params });
    try {
      const curves = await ipc.request({ method: "result_curves", params });
      if (ticket === curveVersion) { curveState.set({ params, curves, pending: null }); curveNotice.withdraw(); }
    } catch (error) {
      if (ticket === curveVersion) {
        curveState.set({ params, curves: null, pending: null });
        curveNotice.raise(error);
      }
    }
  }); }
  let monitorQueue = Promise.resolve();
  let monitoring = false;
  let monitorWanted = false;
  let monitorEpoch = 0;
  let monitorJob: number | null = null;
  let restartingMonitor = false;
  let meterTimer: ReturnType<typeof setTimeout> | undefined;
  // upstream wizard/mic_meter.py: POLL_S (0.25) * STALE_POLLS (4). Only REW
  // restarts on silence (monitor.rs rew_loop forwards its 0.25 s level
  // callbacks). The native monitor streams 0.1 s readings while idle (P138)
  // but pauses them for the length of a play, and the mock reads only during
  // a play, so a gap there is normal and never restarts them. REW's loop
  // sends no reading while it asks REW to set up a play (play_pink), so a
  // play holds this watch off, and its end (at most the queue's 8 s) starts it.
  const staleMeterMs = 1000;
  /** The first reading waits for the requests that start REW's meter; one of them alone may take this long (secs-rew READ_TIMEOUT). */
  const firstMeterMs = 5000;
  /** A failed monitor finish that carries no error of its own. */
  const unknownMonitorFailure = internalError("level monitor failed without an error", true);
  function clearMeterTimer() { clearTimeout(meterTimer); meterTimer = undefined; }
  function armMeterTimer(silence = staleMeterMs) {
    clearMeterTimer();
    if (!monitorWanted || meterHeld || stores.measurementSettings.getSnapshot()?.method !== "rew") return;
    const epoch = monitorEpoch;
    meterTimer = setTimeout(() => {
      meterTimer = undefined;
      if (!monitorWanted || epoch !== monitorEpoch) return;
      level.set({ monitor: "stalled" });
      restartingMonitor = true;
      monitorQueue = monitorQueue.catch(() => {}).then(async () => {
        if (!monitorWanted || epoch !== monitorEpoch) return;
        await stopMonitor();
        if (monitorWanted && epoch === monitorEpoch) await startMonitor();
      }).catch((error) => {
        if (monitorWanted && epoch === monitorEpoch) level.set({ monitor: "offline" });
        throw error;
      }).finally(() => { restartingMonitor = false; });
      run(() => monitorQueue);
    }, silence);
  }
  /** A play is on: no reading is expected until it ends. */
  let meterHeld = false;
  level.subscribe(() => {
    const held = level.getSnapshot().playing !== null;
    if (held === meterHeld) return;
    meterHeld = held;
    if (held) clearMeterTimer();
    else if (monitoring) armMeterTimer(firstMeterMs);
  });
  async function startMonitor() {
    const started = await call({ method: "level_monitor_start", params: { role: null } }, AUTOMATIC);
    monitorJob = started.job;
    monitoring = !jobs.getSnapshot().jobs.some((job) => job.job === started.job && !isActiveJob(job.status));
    if (!monitoring) return;
    armMeterTimer(firstMeterMs);
    // The mock reads only during a play, so no reading would ever say that it runs.
    if (stores.measurementSettings.getSnapshot()?.method === "mock") level.set({ monitor: "receiving" });
  }
  async function stopMonitor() {
    clearMeterTimer();
    if (monitoring) {
      const stopped = await call({ method: "level_monitor_stop" }, AUTOMATIC);
      if (stopped && isActiveJob(stopped.status)
          && !jobs.getSnapshot().jobs.some((job) => job.job === stopped.job && !isActiveJob(job.status))) {
        const finished = await new Promise<boolean>((resolve) => {
          const finish = (received: boolean) => { off(); clearTimeout(timer); resolve(received); };
          const off = ipc.events.subscribe((event) => {
            if (event.event === "finished" && event.job === stopped.job) finish(true);
          });
          const timer = setTimeout(() => finish(false), 5000);
        });
        if (!finished) {
          await jobs.readSnapshots({ reconcile: stopped.job });
          const current = jobs.getSnapshot().jobs.find((job) => job.job === stopped.job);
          if (current && isActiveJob(current.status)) {
            throw new IpcFailure({ code: "job_busy", params: {}, retryable: true, detail: "Level monitor is still stopping." });
          }
        }
      }
    }
    monitoring = false;
    monitorJob = null;
  }
  /**
   * A window loaded again finds the monitors of the page before it: they hold
   * their job groups and send their events to a channel nobody reads. They end
   * before this page starts its own, and their end is polled for that reason.
   */
  async function endLeftMonitors(left: readonly LedgerJob[]) {
    for (const { job, kind } of left) {
      await call({ method: kind === "level_monitor" ? "level_monitor_stop" : "status_watch_stop" }, AUTOMATIC);
      for (let waited = 0; waited < 5000; waited += 100) {
        await jobs.readSnapshots({ reconcile: job });
        if (!jobs.getSnapshot().jobs.some((known) => known.job === job && isActiveJob(known.status))) break;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }
  }
  function monitor(active: boolean) {
    if (active !== monitorWanted) { monitorEpoch++; monitorWanted = active; }
    if (!active) clearMeterTimer();
    const epoch = monitorEpoch;
    monitorQueue = monitorQueue.catch(() => {}).then(async () => {
      if (active && (!monitorWanted || epoch !== monitorEpoch)) return;
      if (active && monitoring) return;
      if (active) {
        // Starting again (a play pressed while offline) drops the last failure.
        level.set({ monitor: "starting", monitorError: null });
        try { await startMonitor(); }
        catch (error) { level.set({ monitor: "offline" }); throw error; }
      } else {
        await stopMonitor();
        level.set({ monitor: "off", meter: null, playing: null, playingAll: false, monitorError: null, playFailure: null });
      }
    });
    return track(() => monitorQueue);
  }
  function event(event: JobEvent) {
    if (event.event === "measure_status") { stores.methods.set(event.status); return; }
    if (event.event === "meter") {
      if (monitorWanted && event.job === monitorJob) {
        level.set({ meter: event, monitor: "receiving" });
        armMeterTimer();
      }
      return;
    }
    jobs.event(event);
    if (event.event !== "log") return;
    // REW may still be playing. Said for the whole app: a stop has already ended the screen's wait for the play.
    // Kept outside `errors` so a following request or project switch does not wipe the warning away.
    const stopFailed = event.code === "level_play_end" && event.params.outcome === "failed" && event.params.reason === "stop";
    if (stopFailed || event.code === "measurement_cancel_failed") {
      const reason = stopFailed ? "stop" : "cancel";
      host.set({
        rewStopFailure: {
          id: ++rewStopFailureId,
          reason,
          error: { code: "rew_failed", params: { ...event.params, reason }, detail: event.params.detail ?? "", retryable: false },
        },
      });
    }
    const job = jobs.getSnapshot().jobs.find((candidate) => candidate.job === event.job);
    if (!job || !isActiveJob(job.status)) return;
    const effects = effectsOf({ log: event.code });
    const current = () => job.epoch === jobs.epoch;
    const rules = current() ? effects.rules : effects.rules.filter((rule) => rule.outlivesProject);
    const ctx: EffectContext = { host, stores, jobs, call, report, configure, run, canContinueRefresh, source: { job, event, request: job.request }, replaceProject: () => {} };
    run(async () => {
      for (const rule of rules) rule.beforeReload?.(ctx);
      if (current()) await reload(effects.reload);
      if (!current()) return;
      for (const rule of rules) if (rule.apply) await rule.apply(ctx);
    });
  }
  function completeJob(job: LedgerJob, event: FinishedJob, request: JobRequestContext | null) {
    if (job.kind === "level_monitor" && event.job === monitorJob) {
      monitoring = false;
      clearMeterTimer();
      if (event.status === "failed") {
        // Nothing plays any more and the last reading is not current; the
        // job's error says why on the level check (#120). Not a global
        // notice: the monitor is hidden from the job tray and the panel owns it.
        level.set({ monitor: "offline", monitorError: event.error ?? unknownMonitorFailure, meter: null, playing: null, playingAll: false });
      } else if (!restartingMonitor) level.set({ monitor: "off" });
    }
    if ((request?.epoch ?? job.epoch) !== jobs.epoch) return;
    const effects = effectsOf({ finished: job.kind, status: event.status });
    const ctx: EffectContext = { host, stores, jobs, call, report, configure, run, canContinueRefresh, source: { job, event, request }, replaceProject: () => {},
      onAutoRefreshGpuBlocked: () => { lastAutoRefreshGpuBlockKey = autoRefreshGpuKey(); },
    };
    // A failed/cancelled job may already have committed some measurements.
    run(async () => {
      for (const rule of effects.rules) rule.beforeReload?.(ctx);
      await reload(effects.reload);
      if (job.epoch !== jobs.epoch) return;
      if (refreshMeasurements.includes(job.kind)) autoRefresh?.changed();
      // External jobs refresh state, but do not repeat the UI's chained writes.
      if (request) for (const rule of effects.rules) if (rule.apply) await rule.apply(ctx);
    });
  }

  let externalBatch: ReturnType<typeof coalesceExternalChanges> | null = null;
  let offExternal: (() => void) | null = null;
  let externalPoll: ReturnType<typeof setTimeout> | undefined;
  // A replaced project's job counts too: it holds the device until it ends, and nothing else reports that end.
  const hasExternalJobs = () => jobs.getSnapshot().jobs.some((job) => !job.request && isActiveJob(job.status) && !isMonitorJob(job.kind));
  async function refreshExternal(methods: readonly string[]) {
    clearTimeout(externalPoll);
    const plans = methods.map(externalRefresh);
    if (methods.some((method) => refreshInputs.includes(method as Request["method"]))) autoRefresh?.changed();
    const replacesProject = plans.some((plan) => plan.replaceProject);
    if (replacesProject) {
      replaceProject(scope, "external");
    }
    const announced = replacementsAnnounced;
    const version = projectVersion;
    const keys = [...new Set(plans.flatMap((plan) => plan.resources))];
    await Promise.all([
      reload(keys),
      call({ method: "measure_config_get" }, AUTOMATIC).catch(() => {}),
      jobs.readSnapshots({ external: true }).catch(report),
    ]);
    // A project opened here meanwhile moves projectVersion too, and nothing else would clear the flag.
    if (replacesProject && announced === replacementsAnnounced) {
      if (version === projectVersion) projectGeneration = stores.project.getSnapshot()?.generation ?? 0;
      replacing.set(false);
    }
    // The shell sends external mutations, but external jobs have no UI
    // Channel. Poll only while such jobs run, to recover their final results.
    if (externalBatch && hasExternalJobs()) {
      externalPoll = setTimeout(() => externalBatch?.push("jobs"), 1000);
    }
  }

  let off: (() => void) | null = null;
  let startPromise: Promise<void> | null = null;
  let lifecycle = 0;
  async function start() {
    lifecycle++;
    autoRefresh?.start();
    if (startPromise) return startPromise;
    off = ipc.events.subscribe(event);
    startPromise = track(async () => {
      if (ipc.externalChanges) {
        externalBatch = coalesceExternalChanges((methods) => track(() => refreshExternal(methods)), report);
        try { offExternal = await ipc.externalChanges.subscribe((method) => {
          if (externalRefresh(method).replaceProject) {
            replacing.set(true);
            replacementsAnnounced++;
            invalidateProjectFollowUps();
          }
          externalBatch?.push(method);
        }); }
        catch (error) { report(error); }
      }
      await Promise.all([stores.bootstrap.load(), stores.appSettings.load(), stores.computeStatus.load(), stores.methods.load(),
        jobs.readSnapshots().catch(report),
      ]);
      const left = jobs.getSnapshot().jobs.filter((job) => isMonitorJob(job.kind) && isActiveJob(job.status) && job.job !== monitorJob);
      if (left.length) monitorQueue = monitorQueue.catch(() => {}).then(() => endLeftMonitors(left)).catch(report);
      const initial = projectGuard();
      try {
        const project = await ipc.request({ method: "project_info" });
        if (initial.alive()) {
          projectGeneration = project.generation ?? 0;
          stores.project.set(project);
        }
      }
      catch (error) { report(error); }
      if (stores.project.getSnapshot()) {
        // The project's resources: measurementSettings comes from measure_config_get below, apply_status only when a target is set to 적용.
        await reload(PROJECT_RESOURCES.filter((key) => key !== "measurementSettings" && key !== "applyStatus"));
        // A window reloaded over a project the service still holds reads its
        // stored method, as opening it does; call() reports a failure.
        await call({ method: "measure_config_get" }, AUTOMATIC).catch(() => {});
      }
      ready.set(true);
      if (hasExternalJobs()) externalBatch?.push("jobs");
      run(async () => { await monitorQueue.catch(() => {}); await call({ method: "status_watch_start" }, AUTOMATIC); });
    });
    return startPromise;
  }
  function dispose() {
    autoRefresh?.dispose();
    const ticket = ++lifecycle;
    // StrictMode's immediate setup/cleanup/setup must not stop the new watch.
    run(async () => {
      await new Promise<void>((resolve) => queueMicrotask(resolve));
      if (ticket !== lifecycle) return;
      await Promise.resolve(startPromise).catch(() => {});
      if (ticket !== lifecycle) return;
      off?.(); off = null;
      offExternal?.(); offExternal = null;
      externalBatch?.dispose(); externalBatch = null;
      clearTimeout(externalPoll); externalPoll = undefined;
      await monitor(false).catch(() => {});
      await ipc.request({ method: "status_watch_stop" }).catch(() => {});
      startPromise = null;
    });
  }
  return { ipc, stores, host, jobs, errors, ready, tutorialReady, call, report, run, settled, writers, configure, startTutorial, refreshCurves, curveParams, curveSources, ensureSaved, monitor, start, dispose, resetProjectRuntime,
    canContinueRefresh, projectEditsSettled, projectGuard, onProjectReplacement, editSetting,
    setSavePromptOpen: (open: boolean) => { if (open !== savePromptOpen) projectFailures.clear(); savePromptOpen = open; autoRefresh?.check(); },
    replacing, editsPending, hasPendingProjectEdits: editsPending.getSnapshot,
    navigate: (current: StepId) => host.set({ current }) };
}
export type Session = ReturnType<typeof createSession>;
