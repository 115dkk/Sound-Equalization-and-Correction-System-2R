import { useMemo, useRef } from "react";
import { useHost, useResource, useSession } from "../../state/react";
import { curveChannels, curveSelection } from "../../state/curveSelection";
import { useJobLedger } from "../../state/useJobLedger";
import { isActiveJob, isMonitorJob } from "../../state/jobRetention";
import type { ResultCurvesParams } from "../../ipc/bindings/ResultCurvesParams";
import type { CalibrateActions, CalibrateJob, CalibrateView } from "./types";
import { groupOf, xoGroups } from "./text";
import { DESIGN_RATE, countedRate } from "../system/outputRate";
import { mimoIncluded, xoDiffering } from "./settingsView";
import { IpcFailure } from "../../ipc/client";
import { computeUnavailableError, sessionGpuBlocked, startCalibration } from "../../state/calibration";

const withoutStage = ({ stage: _stage, ...params }: Record<string, string>): Record<string, string> => params;

export function useCalibrateScreen(goToMeasurements?: () => void, openPolarity?: (role: string) => void): { view: CalibrateView | null; actions: CalibrateActions } {
  const session = useSession();
  const host = useHost();
  const ledger = useJobLedger();
  const appSettings = useResource("appSettings");
  const computeStatus = useResource("computeStatus");
  const results = useResource("results");
  const lines = useResource("lines");
  const curves = useResource("resultCurves");
  const settings = useResource("settings");
  const modeSpec = useResource("modeSpec");
  const target = useResource("target");
  const config = useResource("config");
  const project = useResource("project");
  const records = useResource("records");
  const dsp = useResource("dsp");
  const subWarnings = useResource("subWarnings");
  const previewRef = useRef<{
    session: typeof session;
    running: boolean;
    runningGuard: ReturnType<typeof session.projectGuard> | null;
    token: number;
    queued: { xoGroup: string; previewHz: number; guard: ReturnType<typeof session.projectGuard> } | null;
  }>({ session, running: false, runningGuard: null, token: 0, queued: null });
  if (previewRef.current.session !== session) {
    previewRef.current = { session, running: false, runningGuard: null, token: 0, queued: null };
  }
  const actions = useMemo<CalibrateActions>(() => {
    const selectedGroup = (channel: string | null) => {
      const config = session.stores.config.getSnapshot();
      if (!config) return null;
      const channels = curveChannels(session.curveSources());
      const role = channel && channels.includes(channel) ? channel : channels[0];
      const group = role ? groupOf(config, role) : null;
      return group && xoGroups(config).includes(group) ? group : null;
    };
    const refresh = () => session.run(() => session.refreshCurves(session.curveParams()));
    const clearQueuedPreview = () => { previewRef.current.queued = null; };
    /** The graph shows, or is waiting for, the curves the selection asks for. A read that failed left none. */
    const curvesAsked = () => {
      const held = session.stores.resultCurves.getSnapshot();
      const asked = held?.pending ?? (held?.curves ? held.params : null);
      const wanted = session.curveParams();
      return asked !== null && (Object.keys(wanted) as (keyof ResultCurvesParams)[]).every((key) => asked[key] === wanted[key]);
    };
    return {
      goToMeasurements: goToMeasurements ?? (() => session.navigate("measure")),
      goToExport: () => session.navigate("export"),
      openGpuHelp: () => session.run(() => session.call({ method: "open_gpu_help" })),
      refreshCompute: () => session.run(() => session.stores.computeStatus.load()),
      changeCompute: (compute) => session.run(async () => {
        const h = session.host.getSnapshot();
        const settings = session.stores.appSettings.getSnapshot();
        if (!settings || h.computeSaving || h.computeLoading || h.computeError || session.jobs.getSnapshot().jobs.some((job) => isActiveJob(job.status) && !isMonitorJob(job.kind))) return;
        session.host.set({ computeSaving: true });
        try { await session.writers.app.edit({ compute }); }
        finally { session.host.set({ computeSaving: false }); }
      }),
      calibrate: () => session.run(() => startCalibration(session)),
      calibrateSubs: () => session.run(() => session.call({ method: "calibrate", params: { settings: null, subs_only: true } })),
      recommendXo: () => session.run(() => session.call({ method: "recommend_xo" })),
      applyXoRecommendation: async () => {
        const settings = session.stores.settings.getSnapshot();
        const config = session.stores.config.getSnapshot();
        if (!settings || !config) return;
        for (const group of xoDiffering(settings, xoGroups(config))) {
          if (!(await session.editSetting({ kind: "xo", group, hz: settings.xo_rec[group]! }))) return;
        }
      },
      computeMimo: () => session.run(() => {
        if (sessionGpuBlocked(session.stores)) {
          session.report(new IpcFailure(computeUnavailableError(session.stores)));
          return Promise.resolve();
        }
        return session.call({ method: "mimo", params: { settings: null } });
      }),
      selectTab: (tab) => {
        clearQueuedPreview();
        session.host.set({ tab, previewHz: null, ...(tab === "xo" ? { xoGroup: selectedGroup(session.host.getSnapshot().channel) } : {}) });
        // The tutorial chooses its card's tab over and over; pressing a tab again retries a failed read.
        if (!curvesAsked()) refresh();
      },
      selectChannel: (channel) => {
        clearQueuedPreview();
        session.host.set({ channel, previewHz: null, ...(session.host.getSnapshot().tab === "xo" ? { xoGroup: selectedGroup(channel) } : {}) });
        refresh();
      },
      selectXoGroup: (xoGroup) => { clearQueuedPreview(); session.host.set({ xoGroup, previewHz: null }); refresh(); },
      previewXo: (xoGroup, previewHz) => {
        const guard = session.projectGuard();
        if (!guard.alive()) return;
        session.host.set({ tab: "xo", xoGroup, previewHz });
        const state = previewRef.current;
        if (state.running && state.runningGuard?.alive()) {
          state.queued = { xoGroup, previewHz, guard };
          return;
        }
        const myToken = ++state.token;
        state.running = true;
        state.runningGuard = guard;
        state.queued = null;
        session.run(async () => {
          try {
            await session.refreshCurves(session.curveParams());
            while (state.token === myToken && state.queued) {
              const next = state.queued;
              state.queued = null;
              const h = session.host.getSnapshot();
              if (!next.guard.alive() || h.tab !== "xo" || h.xoGroup !== next.xoGroup || h.previewHz !== next.previewHz) continue;
              state.runningGuard = next.guard;
              await session.refreshCurves(session.curveParams());
            }
          } finally {
            if (state.token === myToken) {
              state.running = false;
              state.runningGuard = null;
            }
          }
        });
      },
      changeSetting: session.editSetting,
      takeSubValues: () => session.run(() => session.call({ method: "sub_take_values" })),
      flipPolarity: (role) => session.run(async () => {
        const guard = session.projectGuard();
        const config = await session.call({ method: "config_get" });
        const index = config.speakers.findIndex((speaker) => speaker.role === role);
        if (index < 0 || !guard.alive()) return;
        const band = config.speakers[index]?.bands[0];
        if (!band) return;
        await session.call({ method: "config_set_speaker", params: { index, role: null, size: null, band_index: null, out: null, pol: band.pol === "-" ? "+" : "-" } });
      }),
      openPolarity: openPolarity ?? (() => session.navigate("system")),
      setTargetPoints: async (points) => {
        try { await session.call({ method: "target_set_points", params: { points } }); return true; }
        catch { return false; }
      },
      applyTargetPreset: (preset) => session.run(() => session.call({ method: "target_apply_preset", params: { preset } })),
      saveTarget: () => session.run(async () => {
        const guard = session.projectGuard();
        const path = await session.call({ method: "dialog_save_file", params: { kind: "target", suggested: "target.json" } });
        if (path !== null && guard.alive()) await session.call({ method: "target_save", params: { path } });
      }),
      loadTarget: () => session.run(async () => {
        const guard = session.projectGuard();
        const path = await session.call({ method: "dialog_open_file", params: { kind: "target" } });
        if (path !== null && guard.alive()) await session.call({ method: "target_load", params: { path } });
      }),
    };
  }, [session, goToMeasurements, openPolarity]);
  const jobs = ledger.jobs.filter((job) => isActiveJob(job.status));
  const runningJob = jobs.find((job) => ["calibrate", "recommend_xo", "mimo"].includes(job.kind));
  const request = runningJob?.request;
  const running: CalibrateJob | null = runningJob ? request?.method === "calibrate" && request.params.subs_only ? "calibrate_subs" : runningJob.kind as CalibrateJob : null;
  // The request says whether the run includes MIMO; a job found only in a snapshot (no request) is
  // read from what 보정 계산 sends (`mimoIncluded`) for the settings and positions shown.
  const runningMimo = running === "calibrate" && (request?.method === "calibrate"
    ? request.params.mimo
    : !!settings && !!project && mimoIncluded(settings, project.positions.length));
  // A MIMO failure after the correction was kept belongs to the MIMO card; the job's name says MIMO there.
  const failure = host.failure?.job === "calibrate" && host.failure.error.params.stage === "mimo"
    ? { job: "mimo" as const, error: { ...host.failure.error, params: withoutStage(host.failure.error.params) } }
    : host.failure;
  // The roles recorded at position 1, from measurement_records: the curves are read only for the measure screen.
  const measuredRoles = new Set(records?.records.find((record) => record.position === 1)?.roles);
  const { tab, channel } = curveSelection(host, { results, lines, config, records });
  return { view: results && lines && settings && modeSpec && target && config && project ? {
    compute: { preference: appSettings?.compute ?? "auto", status: computeStatus, loading: host.computeLoading || !appSettings, saving: host.computeSaving, error: host.computeError,
      locked: jobs.some((job) => !isMonitorJob(job.kind)) },
    results, lines, curves: curves?.curves ?? null, settings, modeSpec, target, config, positions: project.positions,
    measuredRoles: config.speakers.map((speaker) => speaker.role).filter((role) => measuredRoles.has(role)),
    firBudget: dsp?.fields.fir_budget ?? 0, firTaps: dsp?.fields.fir_taps ?? 0, outputRate: dsp ? countedRate(dsp.fields.output_rate) : DESIGN_RATE,
    xoRecommendation: host.xoRecommendation, xoRecTurnedOffByEdit: host.xoRecTurnedOffByEdit, running, runningMimo,
    measuring: jobs.some((job) => ["measure", "sample_load", "mdat_import"].includes(job.kind)),
    failure, targetEdit: host.targetEdit, xoEdit: host.xoEdit,
    staleReason: results.calibration?.stale_reason === "settings" || results.calibration?.stale_reason === "target" || results.calibration?.stale_reason === "measurements" || results.calibration?.stale_reason === "config" ? results.calibration.stale_reason : null,
    resultMode: results.calibration ? { mode: results.calibration.mode, ultra_ms: results.calibration.ultra_ms } : null,
    tab, channel, xoGroup: host.xoGroup, subWarnings: subWarnings ?? [], rangeRejection: host.rangeRejection,
    curvesLoading: curves?.pending != null && curves.pending.tab === tab && curves.pending.channel === channel && curves.pending.group === host.xoGroup,
  } : null, actions };
}
