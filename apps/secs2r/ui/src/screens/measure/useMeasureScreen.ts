import { useLayoutEffect, useMemo, useSyncExternalStore } from "react";
import { useHost, useLevelMonitor, useResource, useSession } from "../../state/react";
import { useJobLedger } from "../../state/useJobLedger";
import { MEASURING_KINDS, isActiveJob } from "../../state/jobRetention";
import type { MeasureActions, MeasureView } from "./types";

/** 측정·가져오기's view and actions; `active` while the screen is shown, the only time its curves are read (TD-237). */
export function useMeasureScreen(active: boolean): { view: MeasureView | null; actions: MeasureActions } {
  const session = useSession();
  const host = useHost();
  const ledger = useJobLedger();
  const project = useResource("project");
  const layout = useResource("layout");
  const estimate = useResource("estimate");
  const config = useResource("measurementSettings");
  const records = useResource("records");
  const curves = useResource("curves");
  const curvesReading = useSyncExternalStore(session.stores.curves.reading.subscribe, session.stores.curves.reading.getSnapshot);
  // Before paint, so a first read already shows as loading, never as the empty state.
  useLayoutEffect(() => (active ? session.stores.curves.show() : undefined), [active, session]);
  // A level burst 연결·점검 plays; a boolean, so a Meter event does not run this hook again (TD-176).
  const playing = useLevelMonitor((level) => level.playing !== null || level.playingAll);
  const actions = useMemo<MeasureActions>(() => ({
    measurePosition: (position) => session.run(async () => {
      const guard = session.projectGuard();
      if (!await session.ensureSaved() || !guard.alive()) return;
      await session.monitor(false);
      if (guard.alive()) await session.call({ method: "measure_position", params: { position } });
    }),
    cancelJob: (job) => session.run(() => session.jobs.cancel(job)),
    clearPosition: async (position) => (await session.call({ method: "position_clear", params: { position } })).token,
    // An undo toast can outlive the screen that offered it.
    undo: async (token) => {
      if (host.opened === session.host.getSnapshot().opened) await session.call({ method: "undo", params: { token } });
    },
    selectPosition: (selected) => session.host.set({ selected }),
    setGraphHidden: (graphHidden) => session.host.set({ graphHidden }),
    setPlotRange: (plotRange) => session.host.set({ plotRange }),
    setStartDelay: (start_delay) => session.run(() => session.writers.layout.edit({ start_delay })),
    setSweepLength: (sweep_length) => session.run(() => session.writers.measurement.edit({ sweep_length })),
    setRepetitions: (repetitions) => session.run(() => session.writers.measurement.edit({ repetitions })),
    pickMdat: (position) => session.run(async () => {
      const guard = session.projectGuard();
      const path = await session.call({ method: "dialog_pick_mdat" });
      if (path === null || !guard.alive()) return;
      const scan = await session.call({ method: "mdat_scan", params: { path } });
      if (guard.alive()) session.host.set({ mdat: { path, scan, position } });
    }),
    importMdat: (params) => session.run(async () => {
      const guard = session.projectGuard();
      await session.monitor(false);
      if (!guard.alive()) return;
      await session.call({ method: "mdat_import", params });
      if (guard.alive()) session.host.set({ mdat: null });
    }),
    closeMdat: () => session.host.set({ mdat: null }),
    loadSample: () => session.run(async () => {
      const guard = session.projectGuard();
      await session.monitor(false);
      if (guard.alive()) await session.call({ method: "sample_load", params: { positions: null } });
    }),
    openCalibrate: () => session.navigate("calibrate"),
  }), [session, host.opened]);
  const running = ledger.jobs.find((job) => MEASURING_KINDS.includes(job.kind) && isActiveJob(job.status));
  const request = running?.request;
  return { view: project && layout && config ? {
    project, layout, estimate, config, path: host.path === "mdat" ? "import" : host.path ? "measure" : "none",
    records: records?.records ?? [], curves, curvesLoading: curvesReading,
    sweepOptions: config.sweep_lengths.map((samples) => ({ samples, seconds: samples / config.sample_rate })),
    repetitions: config.repetitions,
    playing,
    job: running ? { job: running.job, kind: running.kind, status: running.status, progress: running.progress, position: request?.method === "measure_position" ? request.params.position : null } : null,
    warnings: host.warnings, selected: host.selected, graphHidden: host.graphHidden, plotRange: host.plotRange, mdat: host.mdat,
  } : null, actions };
}
