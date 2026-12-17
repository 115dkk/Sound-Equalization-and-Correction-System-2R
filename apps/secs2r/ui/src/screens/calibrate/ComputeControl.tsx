import type { MessageKey } from "../../i18n";
import { useT } from "../../i18n/react";
import type { ComputeReason } from "../../ipc/bindings/ComputeReason";
import type { ComputeReport } from "../../ipc/bindings/ComputeReport";
import { Button, ErrorNotice, Select } from "../../ui";
import type { CalibrateActions, CalibrateView } from "./types";

const REASONS: Record<ComputeReason, MessageKey> = {
  recommended: "compute.reason.recommended", user_cpu: "compute.reason.user_cpu", user_gpu: "compute.reason.user_gpu",
  no_device: "compute.reason.no_device", runtime_unavailable: "compute.reason.runtime_unavailable",
  unsupported_platform: "compute.reason.unsupported_platform", integrated: "compute.reason.integrated",
  legacy: "compute.reason.legacy", low_performance: "compute.reason.low_performance",
  insufficient_memory: "compute.reason.insufficient_memory", device_failure: "compute.reason.device_failure",
  small_problem: "compute.reason.small_problem", iir_reference: "compute.reason.iir_reference",
};

/** Whether a MIMO compute report recorded a runtime GPU failure/fallback (not a small CPU job or IIR reference). */
export function isGpuFallbackReport(report: ComputeReport | null | undefined): boolean {
  if (!report || report.reason === "small_problem" || report.reason === "iir_reference") return false;
  return report.reason === "device_failure" || report.fallbacks > 0;
}

/** Whether the GPU has failed in this session or in the current device status (never historical results). */
export function gpuDeviceFailed(view: Pick<CalibrateView, "compute">): boolean {
  return view.compute.deviceFailed === true || view.compute.status?.reason === "device_failure";
}

/** Whether an explicit GPU preference is blocked because GPU is unavailable or has failed. */
export function requestedGpuBlocked(view: Pick<CalibrateView, "compute">): boolean {
  return view.compute.preference === "gpu" && (view.compute.status?.gpu_available === false || gpuDeviceFailed(view));
}

/** Availability describes the next run; runtime GPU failures disable GPU until the app restarts. */
export function ComputeControl({ view, actions }: { view: CalibrateView; actions: CalibrateActions }) {
  const t = useT();
  const { preference, status, loading, saving, error, locked } = view.compute;
  const gpuFailed = gpuDeviceFailed(view);
  const gpuDisabled = status?.gpu_available === false || gpuFailed;
  const requestedGpuUnavailable = requestedGpuBlocked(view);
  const iirReference = !view.settings.mimo_fir;
  const busy = locked || view.running !== null || view.measuring;
  const disabled = busy || loading || saving || error !== null || status === null;
  return (
    <div className="calibrate-compute" data-ui="calibrate.compute" aria-busy={loading || saving}>
      <Select id="calibrate.compute.preference" label={t("compute.label")} value={preference}
        options={[{ value: "auto", label: t("compute.auto") }, { value: "cpu", label: "CPU" },
          { value: "gpu", label: "GPU", disabled: gpuDisabled }]}
        disabled={disabled} onChange={actions.changeCompute} help={t("compute.hint")} />
      <div className="calibrate-compute__state" id={requestedGpuUnavailable ? "calibrate.compute.unavailable_reason" : undefined} role="status" aria-live="polite">
        {loading ? <p>{t("compute.loading")}</p> : saving ? <p>{t("compute.saving")}</p> : requestedGpuUnavailable ? <>
          <p className="calibrate-compute__device">{t("compute.selected.unavailable")}</p>
          <p className="calibrate-hint">{t("compute.selected.unavailable.next")}</p>
        </> : !error && status ? <>
          <p className="calibrate-compute__device">{!gpuFailed && !iirReference && status.selected === "cuda"
            ? t("compute.selected.gpu", { device: status.device?.name ?? "GPU" }) : t("compute.selected.cpu")}</p>
          <p className="calibrate-hint">{t(gpuFailed ? "compute.reason.device_failure" : iirReference ? "compute.reason.iir_reference" : REASONS[status.reason])}</p>
        </> : null}
        {busy && <p className="calibrate-hint">{t("compute.locked")}</p>}
      </div>
      {error && <ErrorNotice id="calibrate.compute.error" cause={t("compute.error")} next={t("compute.error.next")}
        detail={error.detail} code={error.code}
        action={<Button disabled={busy || loading} onClick={actions.refreshCompute}>{t("compute.retry")}</Button>} />}
      {!loading && !error && status?.reason === "runtime_unavailable" && <details className="ui-details calibrate-compute__help">
        <summary>{t("compute.install.title")}</summary>
        <p>{t("compute.install.description")}</p>
        <Button variant="quiet" onClick={actions.openGpuHelp}>{t("compute.install.open")}</Button>
      </details>}
    </div>
  );
}
