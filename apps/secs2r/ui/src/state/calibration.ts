import type { IpcError } from "../ipc/bindings/IpcError";
import { IpcFailure } from "../ipc/client";
import { recommendXoRequest } from "../ipc/recommendXo";
import { mimoIncluded, xoRecInclude } from "../screens/calibrate/settingsView";
import { subRoles } from "../screens/calibrate/text";
import type { Session } from "./session";

export function calibrationMimo(stores: Session["stores"]): boolean {
  const settings = stores.settings.getSnapshot();
  return !!settings && mimoIncluded(settings, stores.project.getSnapshot()?.positions.length ?? 0);
}

/** Whether an explicit GPU preference is blocked because FIR MIMO cannot use an unavailable or failed GPU in this session. */
export function sessionGpuBlocked(stores: Session["stores"]): boolean {
  if (!stores.settings.getSnapshot()?.mimo_fir) return false;
  if (stores.appSettings.getSnapshot()?.compute !== "gpu") return false;
  const status = stores.computeStatus.getSnapshot();
  return status?.gpu_available === false || status?.reason === "device_failure";
}

/** Whether a full calibration would run MIMO on a blocked explicit GPU preference. */
export function calibrationGpuBlocked(stores: Session["stores"]): boolean {
  return calibrationMimo(stores) && sessionGpuBlocked(stores);
}

/** Typed error surfaced when an explicit GPU preference cannot run MIMO. */
export function computeUnavailableError(stores: Session["stores"]): IpcError {
  const status = stores.computeStatus.getSnapshot();
  const reason = status?.reason ?? "no_device";
  return {
    code: "compute_unavailable",
    params: { reason },
    retryable: false,
    detail: "no supported GPU is available",
  };
}

/** Manual and automatic full correction use the same routing and MIMO choice. */
export function startCalibration(
  { stores, call, report }: Pick<Session, "stores" | "call"> & { report?: Session["report"] },
  background = false,
) {
  if (calibrationGpuBlocked(stores)) {
    report?.(new IpcFailure(computeUnavailableError(stores)));
    return Promise.resolve(null);
  }
  const settings = stores.settings.getSnapshot();
  const config = stores.config.getSnapshot();
  if (settings && config && subRoles(config).length > 0 && xoRecInclude(settings)) return call(recommendXoRequest(background), { calibrateOnFailure: true });
  return call({ method: "calibrate", params: { settings: null, subs_only: false, mimo: calibrationMimo(stores), ...(background ? { background: true } : {}) } });
}
