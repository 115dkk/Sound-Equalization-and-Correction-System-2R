import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { ApplySettings } from "../../ipc/bindings/ApplySettings";
import { IpcFailure } from "../../ipc/client";
import { managedTargets } from "../../host/model";
import { useHost, useResource, useSession } from "../../state/react";
import type { LedgerState } from "../../state/jobLedger";
import { useJobLedger } from "../../state/useJobLedger";
import { isActiveJob } from "../../state/jobRetention";
import { createStore } from "../../state/store";
import type { Patch } from "../../state/writers";
import { startCalibration } from "../../state/calibration";
import { activeExport, startExport } from "../../state/exportRun";
import { CAMILLA_EXE_FILE, DEFAULT_APPLY, addressProblem, applyWanted, defaultExportTab, withExePath, type ApplyTarget, type ExportActions, type ExportView, type HostFailure } from "./types";

function activeApply(ledger: LedgerState): ApplyTarget | null {
  const request = ledger.starting.find((start) => start.method === "apply_camilla" || start.method === "apply_eqapo")
    ?? ledger.jobs.find((job) => job.kind === "apply" && job.request !== null && isActiveJob(job.status))?.request;
  return request?.method === "apply_camilla" ? "camilla" : request?.method === "apply_eqapo" ? "eqapo" : null;
}

export function useExportScreen(): { view: ExportView | null; actions: ExportActions } {
  const session = useSession();
  const host = useHost();
  const ledger = useJobLedger();
  const results = useResource("results");
  const settings = useResource("settings");
  const project = useResource("project");
  const lines = useResource("lines");
  const folder = useResource("folder");
  const methods = useResource("methods");
  const bootstrap = useResource("bootstrap");
  const appSettings = useResource("appSettings");
  const applyStatus = useResource("applyStatus");
  const dsp = useResource("dsp");
  // 다시 확인 is busy with its own read only, not with the poll of 관리.
  const [rereading, setRereading] = useState(false);
  const applyStarting = useMemo(() => createStore<ApplyTarget | null>(null), [session]);
  const startingApply = useSyncExternalStore(applyStarting.subscribe, applyStarting.getSnapshot);
  const methodsRead = useRef<typeof session | null>(null);
  useEffect(() => {
    // Session startup normally reads this already. A screen with no snapshot
    // retries once on mount, including StrictMode's repeated setup.
    if (methodsRead.current === session) return;
    methodsRead.current = session;
    if (!session.stores.methods.getSnapshot()) void session.stores.methods.load();
  }, [session]);
  const applySettings = appSettings?.apply ?? DEFAULT_APPLY;
  const windows = bootstrap?.platform.os === "windows";
  const tutorial = project?.tutorial ?? false;
  // 적용's status is read only while 내보내기 is on show (this hook runs on
  // every step) with a target set to 적용 or 관리, since it probes CamillaDSP's
  // websocket and Equalizer APO's install: each time the screen is shown, when
  // a target turns to 적용, when the address changes, for another project, and
  // for a new result (CamillaDSP may now run this design or another). The
  // effect reads scalars, not the results object, which is read again on every
  // edit, and never the status itself, so a read that failed is not repeated.
  const statusWanted = applyWanted({ tutorial, apply: { settings: applySettings, windows } });
  const stillManaged = managedTargets(applyStatus?.host_status ?? null);
  const managing = (statusWanted && (applySettings.camilla.level === "manage" || applySettings.eqapo.level === "manage")) || (!tutorial && (stillManaged.camilla || stillManaged.eqapo));
  const stale = results?.calibration?.stale ?? null;
  const lastResult = ledger.jobs.reduce((last, job) => (job.kind === "calibrate" || job.kind === "mimo") && job.status === "succeeded" ? Math.max(last, job.job) : last, 0);
  const visible = host.current === "export";
  // At 파일만 too the service can still hold a target: one from before 1.0 went
  // on after the level had left 관리 (audit #266 TD-291). Asked once in a run,
  // because the status also probes CamillaDSP.
  const managementUnknown = visible && windows && !tutorial && !statusWanted && appSettings !== null && applyStatus === null;
  useEffect(() => {
    if (managementUnknown) void session.stores.applyStatus.load();
  }, [session, managementUnknown]);
  useEffect(() => {
    if (visible && statusWanted && (!managing || (document.visibilityState === "visible" && !session.host.getSnapshot().applyChecking))) void session.stores.applyStatus.load();
  }, [session, visible, statusWanted, managing, applySettings.camilla.address, stale, lastResult, host.opened]);
  useEffect(() => {
    // 관리, chosen or still in force, is polled only while 내보내기 is the screen on show.
    if (!managing || !visible) return;
    let timer: ReturnType<typeof setInterval> | undefined;
    const refresh = () => {
      // Other refreshes share this busy flag; a slow read never adds polling requests.
      if (document.visibilityState === "visible" && !session.host.getSnapshot().applyChecking) void session.stores.applyStatus.load();
    };
    const restart = () => {
      clearInterval(timer);
      if (document.visibilityState !== "visible") return;
      refresh();
      timer = setInterval(refresh, 3000);
    };
    // The effect above already reads when the screen is shown. Showing the window again reads at once.
    if (document.visibilityState === "visible") timer = setInterval(refresh, 3000);
    document.addEventListener("visibilitychange", restart);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", restart);
    };
  }, [session, managing, visible]);
  const actions = useMemo<ExportActions>(() => {
    // The last ApplySettings save: an apply waits for it, so the service applies with the level and address on screen.
    let saving: Promise<boolean> = Promise.resolve(true);
    const editApply = (patch: Patch<ApplySettings>): Promise<boolean> => {
      const edit = session.writers.apply.edit(patch);
      saving = edit;
      return edit;
    };
    const storedAddress = () => session.stores.appSettings.getSnapshot()?.apply.camilla.address ?? DEFAULT_APPLY.camilla.address;
    const saveAddress = async (): Promise<boolean> => {
      const draft = session.host.getSnapshot().applyAddressDraft;
      if (draft === null) return true;
      if (addressProblem(draft)) return false;
      const address = draft.trim();
      if (address !== storedAddress() && !(await editApply((latest) => ({ camilla: { ...latest.camilla, address } })))) return false;
      if (session.host.getSnapshot().applyAddressDraft === draft) session.host.set({ applyAddressDraft: null });
      return true;
    };
    const storedExe = () => session.stores.appSettings.getSnapshot()?.apply.camilla.exe_path ?? "";
    // 관리's executable: typed freely, stored trimmed (an empty field stores none); any text is a path to the service.
    const saveExe = async (): Promise<boolean> => {
      const draft = session.host.getSnapshot().applyExeDraft;
      if (draft === null) return true;
      const path = draft.trim();
      if (path !== storedExe() && !(await editApply((latest) => ({ camilla: withExePath(latest.camilla, path) })))) return false;
      if (session.host.getSnapshot().applyExeDraft === draft) session.host.set({ applyExeDraft: null });
      return true;
    };
    // A host action in flight, and its typed failure kept for the row it was started from (session.call does not raise the global notice for it).
    // The button stays busy until the status has been read again, so the row never shows the state from before the action.
    const hostAction = (action: HostFailure["action"], target: ApplyTarget, call: () => Promise<unknown>) => session.run(async () => {
      const busy = (on: boolean) => session.host.set(action === "install" ? { hostInstalling: on } : { hostStopping: on });
      session.host.set({ hostFailure: null });
      busy(true);
      try {
        await call();
      } catch (error) {
        if (error instanceof IpcFailure) session.host.set({ hostFailure: { action, target, error: error.error } });
        throw error;
      } finally {
        await session.stores.applyStatus.load();
        busy(false);
      }
    });
    // A refusal before any job starts (no write access, not installed, …) has no
    // finished event to land in the row. Never attach an old project's.
    const refused = (target: ApplyTarget, epoch: number, error: unknown) => {
      if (epoch !== session.jobs.epoch || !(error instanceof IpcFailure)) return;
      session.host.set({ applyRuns: { ...session.host.getSnapshot().applyRuns, [target]: { status: "failed", error: error.error } } });
    };
    const runApply = (target: ApplyTarget, call: () => Promise<unknown>) => {
      if (applyStarting.getSnapshot() !== null || activeApply(session.jobs.getSnapshot()) !== null) return;
      const epoch = session.jobs.epoch;
      const guard = session.projectGuard();
      // The ledger takes over once the service replies; hold from the first press through that reply.
      applyStarting.set(target);
      session.run(async () => {
        try {
          if (!await saving) return;
          // Blurring either field normally saves it; the button also handles drafts still on screen.
          if (target === "camilla" && (!await saveAddress() || !await saveExe() || !await saving)) return;
          if (guard.alive()) await call();
        } catch (error) {
          refused(target, epoch, error);
          throw error;
        } finally {
          applyStarting.set(null);
        }
      });
    };
    return {
      selectTab: (tab) => session.host.set({ exportTab: tab }),
      exportFiles: (kind) => startExport(session, kind),
      setMdatScope: (scope) => session.host.set({ mdatScope: scope }),
      setDesignName: (name) => session.host.set({ designName: name }),
      setCamillaDevices: (devices) => session.host.set({ camillaDevices: devices }),
      setExtraRates: (rates) => session.host.set({ extraRates: rates }),
      refreshDevices: () => void session.stores.methods.load(),
      changeFolder: () => session.run(async () => {
        const guard = session.projectGuard();
        const selected = await session.call({ method: "dialog_pick_folder", params: { start: session.stores.folder.getSnapshot()?.folder ?? null } });
        if (selected !== null && guard.alive()) await session.call({ method: "export_folder_set", params: { folder: selected } });
      }),
      openFolder: (path) => session.run(() => session.call({ method: "open_folder", params: { path } })),
      goToCalibrate: () => session.navigate("calibrate"),
      goToSystem: () => session.navigate("system"),
      recalibrate: () => session.run(() => startCalibration(session)),
      setApplyLevel: (target, level) => {
        const managed = managedTargets(session.stores.applyStatus.getSnapshot()?.host_status ?? null)[target];
        const saved = editApply((latest) => (target === "camilla" ? { camilla: { ...latest.camilla, level } } : { eqapo: { ...latest.eqapo, level } }));
        // The service let go of the target before the level was stored; the row must not go on showing it managed.
        if (managed && level !== "manage") void saved.then(() => session.stores.applyStatus.load());
      },
      setCamillaAddress: (text) => session.host.set({ applyAddressDraft: text === storedAddress() ? null : text }),
      saveCamillaAddress: () => void saveAddress(),
      refreshApplyStatus: () => {
        setRereading(true);
        void session.stores.applyStatus.load().finally(() => setRereading(false));
      },
      applyCamilla: () => runApply("camilla", () => {
        const devices = session.host.getSnapshot().camillaDevices;
        return session.call({ method: "apply_camilla", params: devices.capture.type !== "file" || devices.playback.type !== "file" ? { camilla_devices: devices } : {} });
      }),
      applyEqapo: () => runApply("eqapo", () => session.call({ method: "apply_eqapo" })),
      revertEqapo: () => session.run(async () => {
        const epoch = session.jobs.epoch;
        session.host.set({ applyReverting: true });
        try {
          await session.call({ method: "revert_eqapo" });
          if (epoch === session.jobs.epoch) session.host.set({ applyRuns: { ...session.host.getSnapshot().applyRuns, eqapo: { status: "reverted" } } });
        } catch (error) {
          refused("eqapo", epoch, error);
          throw error;
        } finally {
          session.host.set({ applyReverting: false });
          await session.stores.applyStatus.load();
        }
      }),
      setCamillaExe: (text) => session.host.set({ applyExeDraft: text === storedExe() ? null : text }),
      saveCamillaExe: () => void saveExe(),
      pickCamillaExe: () => session.run(async () => {
        const picked = await session.call({ method: "dialog_open_file", params: { kind: CAMILLA_EXE_FILE } });
        if (picked === null) return;
        session.host.set({ applyExeDraft: null });
        await editApply((latest) => ({ camilla: withExePath(latest.camilla, picked) }));
      }),
      installHost: (target) => hostAction("install", target, () => session.call({ method: "host_install" })),
      stopManaging: (target) => hostAction("stop", target, () => session.call({ method: "host_stop_managing" })),
    };
  }, [session, applyStarting]);
  const jobs = ledger.jobs.filter((job) => isActiveJob(job.status));
  const recalibrating = jobs.some((job) => ["calibrate", "recommend_xo", "mimo"].includes(job.kind));
  return { view: results && settings && project ? {
    tab: host.exportTab ?? defaultExportTab({ tutorial, apply: { settings: applySettings, windows } }),
    results, settings: { mode: results.calibration?.mode ?? settings.mode, ultra_ms: results.calibration?.ultra_ms ?? settings.ultra_ms, mimo_on: settings.mimo_on },
    positions: project.positions.length, rc: [...(lines?.rc_limit ? [lines.rc_limit] : []), ...(lines?.rc ?? [])], folder,
    computing: recalibrating, recalibrating,
    exporting: activeExport(ledger),
    runs: host.runs, mdatScope: host.mdatScope, tutorial: project.tutorial,
    designName: host.designName, camillaDevices: host.camillaDevices,
    nativeDevices: bootstrap?.platform.os === "windows" && !methods?.native_error && methods?.native_devices.length ? methods.native_devices : null,
    outputRate: dsp?.fields.output_rate ?? null, extraRates: host.extraRates,
    apply: {
      settings: applySettings, addressDraft: host.applyAddressDraft, exeDraft: host.applyExeDraft, status: applyStatus, checking: applyStatus === null ? host.applyChecking : rereading, windows,
      host: {
        service: applyStatus?.host ?? null, status: applyStatus?.host === "running" ? applyStatus.host_status ?? null : null,
        installing: host.hostInstalling, stopping: host.hostStopping, failure: host.hostFailure, now: Date.now(),
      },
      applying: startingApply ?? activeApply(ledger),
      reverting: host.applyReverting, runs: host.applyRuns,
    },
  } : null, actions };
}
