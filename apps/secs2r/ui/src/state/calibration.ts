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

/** Whether an explicit GPU preference is blocked because GPU is unavailable or failed in this session. */
export function sessionGpuBlocked(stores: Session["stores"], host?: Session["host"]): boolean {
  if (stores.appSettings.getSnapshot()?.compute !== "gpu") return false;
  const status = stores.computeStatus.getSnapshot();
  return status?.gpu_available === false || status?.reason === "device_failure" || host?.getSnapshot().computeDeviceFailed === true;
}

/** Whether a full calibration would run MIMO on a blocked explicit GPU preference. */
export function calibrationGpuBlocked(stores: Session["stores"], host?: Session["host"]): boolean {
  return calibrationMimo(stores) && sessionGpuBlocked(stores, host);
}

/** Typed error surfaced when an explicit GPU preference cannot run MIMO. */
export function computeUnavailableError(stores: Session["stores"], host?: Session["host"]): IpcError {
  const status = stores.computeStatus.getSnapshot();
  const reason = host?.getSnapshot().computeDeviceFailed ? "device_failure" : (status?.reason ?? "no_device");
  return {
    code: "compute_unavailable",
    params: { reason },
    retryable: false,
    detail: "no supported GPU is available",
  };
}

/** Manual and automatic full correction use the same routing and MIMO choice. */
export function startCalibration(
  { stores, host, call, report }: Pick<Session, "stores" | "call"> & { host?: Session["host"]; report?: Session["report"] },
  background = false,
) {
  if (calibrationGpuBlocked(stores, host)) {
    report?.(new IpcFailure(computeUnavailableError(stores, host)));
    return Promise.resolve(null);
  }
  const settings = stores.settings.getSnapshot();
  const config = stores.config.getSnapshot();
  if (settings && config && subRoles(config).length > 0 && xoRecInclude(settings)) return call(recommendXoRequest(background), { calibrateOnFailure: true });
  return call({ method: "calibrate", params: { settings: null, subs_only: false, mimo: calibrationMimo(stores), ...(background ? { background: true } : {}) } });
}
