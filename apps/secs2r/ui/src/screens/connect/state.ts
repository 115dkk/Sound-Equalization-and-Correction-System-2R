// What the rail shows for 연결·점검, decided like upstream steps 1 and 3:
// a path that is ready (REW answering with Pro, native devices, or the
// sample room) and a level for every channel.
//
// Blocked means an earlier step must act first (no speakers on 시스템).
// Choosing a method, getting it ready and the missing levels are this
// step's own work, so the step stays `ready` and carries the reason
// (`no_path`, `path_not_ready`, `no_levels` with the count) for the steps
// after it to show.
import type { StepState } from "../../app/model";
import type { MeasureConfigResult } from "../../ipc/bindings/MeasureConfigResult";
import type { RewDeviceInfo } from "../../ipc/bindings/RewDeviceInfo";
import { orderRoles } from "../../ui/maps/geometry";
import { levelState } from "../../ui/meters";
import type { ConnectView } from "./types";

/** Whether the chosen path can measure now. */
export function pathReady(view: Pick<ConnectView, "path" | "methods">): boolean {
  switch (view.path) {
    case "mock":
    case "mdat":
      return true;
    case "native":
    case "rew":
      return view.methods?.methods.includes(view.path) ?? false;
    default:
      return false;
  }
}

/** The channels the level check plays, in row order (role order, as upstream ordered_speakers). */
export function levelRoles(view: Pick<ConnectView, "config">): string[] {
  return orderRoles(view.config.speakers.map((speaker) => speaker.role));
}

/**
 * The highest level-check output a path plays, in dBFS. The service refuses
 * band noise that would clip (secs-audio level.rs: above about −12.6 dBFS on
 * mains and −10.9 on subs), and one limit for both keeps the channels
 * comparable. REW plays its own signals and has no such limit here.
 */
export const masterLevelMax = (path: ConnectView["path"]): number => (path === "native" || path === "mock" ? -13 : 0);

export function missingLevels(view: Pick<ConnectView, "config" | "levels">): string[] {
  return levelRoles(view).filter((role) => view.levels[role] === undefined);
}

/** Every channel has a level in the recommended range: the check ended without a problem. */
export function levelsPassed(view: Pick<ConnectView, "config" | "levels">): boolean {
  const roles = levelRoles(view);
  return roles.length > 0 && roles.every((role) => levelState(view.levels[role] ?? null) === "ok");
}

export function connectStepState(view: Pick<ConnectView, "path" | "methods" | "config" | "levels">): StepState {
  if (view.config.speakers.length === 0) return { status: "blocked", reason: "no_speakers" };
  if (view.path === "mdat") return { status: "skipped" };
  if (view.path === null) return { status: "ready", reason: "no_path" };
  if (!pathReady(view)) return { status: "ready", reason: "path_not_ready" };
  const missing = missingLevels(view).length;
  if (missing > 0) return { status: "ready", reason: "no_levels", count: missing };
  return { status: "done" };
}

/** Whether REW runs on its ASIO driver, which opens one device for both directions. */
export const isAsio = (driver: string | null | undefined): boolean => driver?.trim().toUpperCase() === "ASIO";

type RewDeviceList = readonly Pick<RewDeviceInfo, "name">[] | null | undefined;
type RewAudio = {
  driver?: string | null | undefined;
  inputs?: RewDeviceList;
  outputs?: RewDeviceList;
  current?: { inputDevice: string | null; outputDevice: string | null } | undefined;
};

/** Use the stored name REW will open before each sweep (R7, R11), or the device it has open now. */
export function selectedRewDevices(
  settings: Pick<MeasureConfigResult, "input_device" | "output_device"> | null,
  audio: RewAudio,
): { input: string | null; output: string | null } {
  const listed = (name: string | undefined, devices: RewDeviceList) =>
    name && devices?.some((device) => device.name === name) ? name : null;
  const storedInput = listed(settings?.input_device, audio.inputs);
  const storedOutput = listed(settings?.output_device, audio.outputs);
  const shared = isAsio(audio.driver) ? (storedOutput ?? storedInput) : null;
  return {
    input: shared ?? storedInput ?? audio.current?.inputDevice ?? null,
    output: shared ?? storedOutput ?? audio.current?.outputDevice ?? null,
  };
}
