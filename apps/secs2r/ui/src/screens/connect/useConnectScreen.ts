import { useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { IpcFailure } from "../../ipc/client";
import { MEASURING_KINDS, isActiveJob, isMonitorJob } from "../../state/jobRetention";
import { useHost, useLevelMonitor, useResource, useSession } from "../../state/react";
import { isAsio, levelRoles, masterLevelMax, pathReady } from "./state";
import type { ConnectActions, ConnectState, ConnectView, LiveLevel, RewProblem } from "./types";

/** How long a started REW may take to answer before the card says so (upstream step1_devices.py LAUNCH_WAIT_S). */
const LAUNCH_WAIT_MS = 40_000;
/** REW answers before it has listed its audio devices: how often and how many times to read it again (upstream step1_devices.py). */
const DEVICE_RETRY_MS = 2000;
const DEVICE_RETRIES = 15;
/** REW's audio drivers off Windows (REW's API help); this app talks only to a REW on the same computer. */
const JAVA_ONLY = ["Java"] as const;
/** The check output as this path plays it: the stored one can come from REW, which takes more. */
const masterFor = (path: ConnectView["path"], dbfs: number) => Math.min(dbfs, masterLevelMax(path));

/**
 * 연결·점검's state and actions. The level monitor's live fields are not in
 * it: the frame runs this hook with the other screens' hooks, and a Meter
 * event would run them all again (TD-176). `useLiveLevel` reads them where
 * the meter is drawn.
 */
export function useConnectScreen(active: boolean): { view: ConnectState | null; actions: ConnectActions } {
  const session = useSession();
  const host = useHost();
  const playing = useLevelMonitor((level) => level.playing);
  const playingAll = useLevelMonitor((level) => level.playingAll);
  const playFailure = useLevelMonitor((level) => level.playFailure);
  const masterDbfs = useLevelMonitor((level) => level.masterDbfs);
  const bootstrap = useResource("bootstrap");
  const config = useResource("config");
  const methods = useResource("methods");
  const settings = useResource("measurementSettings");
  const levels = useResource("levels");
  const rew = useResource("rew");
  const micCalibration = useResource("micCalibration");
  const reachable = methods?.rew.reachable ?? false;
  const noDevices = reachable && rew !== null && rew.reachable && !(rew.input_devices?.length && rew.output_devices?.length);
  const retries = useRef(0);
  const queue = useRef(0);
  const cancelWait = useRef<(() => void) | null>(null);
  const ready = host.path !== "mdat" && settings !== null && pathReady({ path: host.path, methods });
  useEffect(() => () => { queue.current++; cancelWait.current?.(); }, []);
  // On opening, and when REW starts or stops answering: the status watch says no more than that.
  useEffect(() => {
    retries.current = 0;
    if (active) session.run(() => session.stores.rew.load());
  }, [active, reachable, session]);
  // `rew` is a dependency because every answer, also an empty one, is a new value.
  useEffect(() => {
    if (!active || !noDevices || retries.current >= DEVICE_RETRIES) return;
    const timer = setTimeout(() => { retries.current++; session.run(() => session.stores.rew.load()); }, DEVICE_RETRY_MS);
    return () => clearTimeout(timer);
  }, [active, noDevices, rew, session]);
  useEffect(() => {
    if (active && host.path === "native") session.run(() => session.stores.micCalibration.load());
  }, [active, host.path, session]);
  // A measurement or an import holds the device: the service would refuse the monitor, which starts when that job has ended.
  // One boolean, so a progress event does not run the hook again (TD-176).
  const deviceBusy = useSyncExternalStore(session.jobs.subscribe, () => session.jobs.getSnapshot().jobs
    .some((job) => MEASURING_KINDS.includes(job.kind) && !isMonitorJob(job.kind) && isActiveJob(job.status)));
  // The new project's settings can arrive before the replacement has settled, and a monitor asked for until then is refused.
  const replacing = useSyncExternalStore(session.replacing.subscribe, session.replacing.getSnapshot);
  useEffect(() => {
    if (!active || !ready || deviceBusy || replacing) return;
    session.run(() => session.monitor(true));
    return () => {
      queue.current++;
      cancelWait.current?.();
      session.stores.monitor.set({ playing: null, playingAll: false });
      session.run(() => Promise.all([
        // Leaving the screen or changing a device asked for this, not 정지: it always succeeds, and would clear any notice (audit #266 TD-315).
        session.call({ method: "level_stop" }, { keepsErrors: true }),
        session.monitor(false),
      ]));
    };
  }, [active, ready, deviceBusy, replacing, host.path, settings?.input_device, settings?.input_channel, settings?.output_device, settings?.share_mode, session]);
  useEffect(() => {
    if (methods?.rew.reachable && host.rewLaunch !== "idle") session.host.set({ rewLaunch: "idle", rewProblem: null, rewProblemDetail: null });
  }, [methods?.rew.reachable, host.rewLaunch, session]);
  // A launch that failed or took too long is over once REW answers.
  useEffect(() => {
    if (reachable) session.host.set({ rewProblem: null, rewProblemDetail: null });
  }, [reachable, session]);
  // The frame always runs this hook, so the wait goes on while another screen is open.
  useEffect(() => {
    if (host.rewLaunch !== "launching") return;
    const timer = setTimeout(() => session.host.set({ rewLaunch: "idle", rewProblem: "timed_out", rewProblemDetail: null }), LAUNCH_WAIT_MS);
    return () => clearTimeout(timer);
  }, [host.rewLaunch, session]);
  const actions = useMemo<ConnectActions>(() => {
    const stop = async () => {
      queue.current++;
      cancelWait.current?.();
      session.stores.monitor.set({ playing: null, playingAll: false, playFailure: null });
      await session.call({ method: "level_stop" });
    };
    const play = (roles: string[], all: boolean) => {
      const epoch = ++queue.current;
      cancelWait.current?.();
      // A stop, another play, or the monitor job failing ends the queue; the
      // failure stays on the mic panel until the monitor starts again.
      const ended = () => epoch !== queue.current || session.stores.monitor.getSnapshot().monitorError !== null;
      session.run(async () => {
        session.stores.monitor.set({ playingAll: all, playFailure: null });
        try {
          await session.call({ method: "level_stop" });
          if (epoch !== queue.current) return;
          // Also restarts a monitor that failed, which clears its error.
          await session.monitor(true);
          for (const role of roles) {
            if (ended()) break;
            session.stores.monitor.set({ playing: role });
            // level_play only enqueues the 2.5 s burst; the monitor job says
            // when it ended (level_play_end), after storing the level. Listen
            // before asking, and give up after 8 s so a lost event cannot stall the queue.
            // A failed monitor sends no end: its failure ends the wait.
            let release = () => {};
            const burst = new Promise<Record<string, string> | null>((resolve) => {
              let timer: ReturnType<typeof setTimeout> | undefined;
              let off = () => {};
              let offFailure = () => {};
              const end = (failure: Record<string, string> | null) => { off(); offFailure(); clearTimeout(timer); if (cancelWait.current === finish) cancelWait.current = null; resolve(failure); };
              const finish = () => end(null);
              release = finish;
              off = session.ipc.events.subscribe((event) => {
                if (event.event === "log" && event.code === "level_play_end" && event.params.role === role) end(event.params.outcome === "failed" ? event.params : null);
              });
              offFailure = session.stores.monitor.subscribe(() => { if (session.stores.monitor.getSnapshot().monitorError !== null) finish(); });
              timer = setTimeout(finish, 8000);
              cancelWait.current = finish;
            });
            let failure: Record<string, string> | null;
            try {
              await session.call({ method: "level_play", params: { role, master_dbfs: masterFor(session.host.getSnapshot().path, session.stores.monitor.getSnapshot().masterDbfs) } });
              if (ended()) break;
              failure = await burst;
            } finally { release(); }
            if (ended()) break;
            // Every channel plays on the same output: the first failure ends the queue and is said once.
            // A sound REW did not stop is the session's notice, which outlives this screen.
            if (failure) { if (failure.reason !== "stop") session.stores.monitor.set({ playFailure: failure }); break; }
            await Promise.all([session.stores.levels.load(), session.stores.project.load()]);
          }
        } finally {
          if (epoch === queue.current) session.stores.monitor.set({ playing: null, playingAll: false });
        }
      });
    };
    // REW opens one ASIO device for both directions, so a choice for one is stored for both: the last choice wins.
    const rewAsio = () => session.host.getSnapshot().path === "rew" && isAsio(session.stores.rew.getSnapshot()?.driver);
    const micCal = (busy: NonNullable<ConnectView["micCalibration"]["busy"]>, work: (guard: ReturnType<typeof session.projectGuard>) => Promise<unknown>) => session.run(async () => {
      if (session.host.getSnapshot().micCalBusy !== null) return;
      const guard = session.projectGuard();
      session.host.set({ micCalBusy: busy, micCalError: null });
      try { await work(guard); }
      catch (error) {
        if (!(error instanceof IpcFailure)) throw error;
        if (guard.alive()) session.host.set({ micCalError: error.error });
      } finally {
        if (guard.alive()) session.host.set({ micCalBusy: null });
      }
    });
    return {
      pickMicCalibration: () => micCal("pick", async (guard) => {
        const path = await session.call({ method: "dialog_open_file", params: { kind: "mic_calibration" } });
        if (path !== null && guard.alive()) await session.call({ method: "mic_calibration_set", params: { path } });
      }),
      clearMicCalibration: () => micCal("clear", () => session.call({ method: "mic_calibration_clear" })),
      attachMicCalibration: () => micCal("attach", () => session.call({ method: "mic_calibration_attach" })),
      choosePath: (path) => session.run(async () => {
        await stop();
        if (session.host.getSnapshot().path !== path) await session.monitor(false);
        await session.writers.measurement.edit({ method: path });
      }),
      refreshMethods: () => session.run(() => session.stores.methods.load()),
      launchRew: () => session.run(async () => {
        // The service starts nothing while a REW runs: one open without its API is only looked at again, so there is no start to wait for.
        const open = session.stores.methods.getSnapshot()?.rew;
        const starts = !(open?.running && !open.reachable);
        session.host.set({ rewLaunch: "checking", rewProblem: null, rewProblemDetail: null });
        try {
          // The card says what failed and what to do next.
          const status = await session.call({ method: "rew_launch" }, { ownsFailure: () => true });
          session.host.set({ rewLaunch: starts && !status.reachable ? "launching" : "idle" });
        } catch (error) {
          const reason = error instanceof IpcFailure ? error.error.params.reason : null;
          const problem: RewProblem = reason === "exe_not_found" || reason === "cannot_launch" || reason === "timed_out" ? reason : "launch_failed";
          session.host.set({ rewLaunch: "idle", rewProblem: problem, rewProblemDetail: error instanceof Error ? error.message : String(error) });
          throw error;
        }
      }),
      readRewSettings: () => session.run(async () => {
        session.host.set({ readingRew: true });
        try { await session.stores.rew.load(); }
        finally { session.host.set({ readingRew: false }); }
      }),
      setRewDriver: (driver) => session.run(async () => {
        session.host.set({ switchingRewDriver: true });
        try { await session.call({ method: "rew_driver_set", params: { driver } }); }
        finally { session.host.set({ switchingRewDriver: false }); }
      }),
      // The method the service holds, with the path ("" for the installed REW); a refusal stays at the field.
      // REW's details name the executable that would start, so they are read again.
      setRewExecutable: (rew_executable) => session.run(async () => {
        if (await session.writers.measurement.edit({ rew_executable })) await session.stores.rew.load();
      }),
      // On the REW path measure_configure also opens the device in REW; read REW again for its channels.
      setInputDevice: (input_device) => session.run(async () => {
        if (!await session.writers.measurement.edit(rewAsio() ? { input_device, output_device: input_device } : { input_device })) return;
        if (session.host.getSnapshot().path === "rew") await session.stores.rew.load();
      }),
      setInputChannel: (input_channel) => session.run(() => session.writers.measurement.edit({ input_channel })),
      setOutputDevice: (output_device) => session.run(async () => {
        if (!await session.writers.measurement.edit(rewAsio() ? { input_device: output_device, output_device } : { output_device })) return;
        if (session.host.getSnapshot().path === "rew") await session.stores.rew.load();
      }),
      setShareMode: (share_mode) => session.run(() => session.writers.measurement.edit({ share_mode })),
      playLevel: (role) => play([role], false),
      stopLevel: () => session.run(stop),
      playAllLevels: () => {
        const current = session.stores.config.getSnapshot();
        if (current) play(levelRoles({ config: current }), true);
      },
      setMasterLevel: (masterDbfs) => session.stores.monitor.set({ masterDbfs }),
      skipLevels: () => session.run(() => session.call({ method: "levels_fill_defaults" })),
      next: () => session.navigate("measure"),
    };
  }, [session]);
  const details: ConnectView["rew"]["details"] = rew ? {
    executable: rew.executable_path, version: rew.version, driver: rew.driver, blocking: rew.blocking,
    drivers: !bootstrap ? undefined : bootstrap.platform.os === "windows" ? ["ASIO", "Java"] : JAVA_ONLY,
    micCalibration: rew.input_calibration_file,
    inputs: rew.input_devices?.map((device) => ({ id: device.id, name: device.name, input_channels: device.channels, output_channels: 0 })),
    outputs: rew.output_devices?.map((device) => ({ id: device.id, name: device.name, input_channels: 0, output_channels: device.channels })),
    inputChannelNames: rew.input_channel_names ?? undefined,
    current: rew.reachable ? { inputDevice: rew.input_device, outputDevice: rew.output_device, input: rew.input } : undefined,
    settings: rew.sample_rate !== null && rew.sweep?.length != null ? { sample_rate: rew.sample_rate, sweep_length: rew.sweep.length, level_dbfs: rew.level_dbfs } : null,
  } : {};
  return { view: config ? {
    path: host.path, methods, settings, config, sampleRate: settings?.sample_rate ?? 48000, shareModes: bootstrap?.platform.os === "windows",
    rew: { launch: host.rewLaunch, problem: host.rewProblem, problemDetail: host.rewProblemDetail, readingSettings: host.readingRew, switchingDriver: host.switchingRewDriver, details, executableError: host.rewExecutableError },
    micCalibration: { status: micCalibration, busy: host.micCalBusy, error: host.micCalError },
    levels: levels?.levels ?? {},
    level: { playing, playingAll, playFailure, masterDbfs: masterFor(host.path, masterDbfs) },
  } : null, actions };
}

/** The level monitor's fields the mic meter draws, read in the component that draws it, which alone renders again on a Meter event (TD-176). */
export function useLiveLevel(): LiveLevel {
  const level = useResource("monitor");
  return useMemo(() => ({ monitor: level.monitor, error: level.monitorError, reading: level.meter }), [level.monitor, level.monitorError, level.meter]);
}

/** 연결·점검's whole view: the hook's state with the live level fields. */
export function withLiveLevel(state: ConnectState, live: LiveLevel): ConnectView {
  return { ...state, level: { ...state.level, ...live } };
}
