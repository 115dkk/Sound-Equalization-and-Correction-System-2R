// @vitest-environment happy-dom
import { cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { translate } from "../../i18n";
import { renderWith } from "../../test/render";
import { cpuComputeReport } from "../../ipc/fixtures";
import { ComputeControl, gpuDeviceFailed, isGpuFallbackReport, requestedGpuBlocked } from "./ComputeControl";
import * as fx from "./fixtures";
import { noActions } from "./specimens";

afterEach(cleanup);
describe("compute preference and fallback", () => {
  it("defaults to Automatic with a supported GPU and offers explicit CPU/GPU", () => {
    const changeCompute = vi.fn();
    renderWith(<ComputeControl view={fx.gpuView} actions={{ ...noActions, changeCompute }} />);
    const select = screen.getByRole("combobox") as HTMLSelectElement;
    expect(select.value).toBe("auto");
    expect(select.disabled).toBe(false);
    expect((screen.getByRole("option", { name: "GPU" }) as HTMLOptionElement).disabled).toBe(false);
    expect(screen.getByText(/계산에 GPU 사용 예정 ·/)).toBeTruthy();
    fireEvent.change(select, { target: { value: "cpu" } });
    expect(changeCompute).toHaveBeenCalledWith("cpu");
    fireEvent.change(select, { target: { value: "gpu" } });
    expect(changeCompute).toHaveBeenCalledWith("gpu");
  });
  it("keeps Automatic available and disables unsupported GPU as normal CPU operation", () => {
    renderWith(<ComputeControl view={fx.mimoView} actions={noActions} />);
    expect((screen.getByRole("combobox") as HTMLSelectElement).disabled).toBe(false);
    expect((screen.getByRole("option", { name: "GPU" }) as HTMLOptionElement).disabled).toBe(true);
    expect(screen.getByText("계산에 CPU 사용 예정")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });
  it.each(["ko", "en"] as const)("retains unavailable explicit GPU and offers CPU recovery without claiming automatic fallback (%s)", (locale) => {
    const changeCompute = vi.fn();
    renderWith(<ComputeControl view={fx.requestedGpuUnavailableView} actions={{ ...noActions, changeCompute }} />, { locale });
    const select = screen.getByRole("combobox") as HTMLSelectElement;
    expect(select.value).toBe("gpu");
    expect(select.disabled).toBe(false);
    expect((screen.getByRole("option", { name: "GPU" }) as HTMLOptionElement).disabled).toBe(true);
    expect(screen.getByText(translate(locale, "compute.selected.unavailable"))).toBeTruthy();
    expect(screen.getByText(translate(locale, "compute.selected.unavailable.next"))).toBeTruthy();
    expect(document.getElementById("calibrate.compute.unavailable_reason")?.className).toContain("calibrate-compute__state");
    expect(screen.queryByText(translate(locale, "compute.selected.cpu"))).toBeNull();
    expect(screen.queryByText(translate(locale, "compute.reason.runtime_unavailable"))).toBeNull();
    expect(screen.getByText(translate(locale, "compute.install.title"))).toBeTruthy();
    fireEvent.change(select, { target: { value: "auto" } });
    expect(changeCompute).toHaveBeenCalledWith("auto");
    fireEvent.change(select, { target: { value: "cpu" } });
    expect(changeCompute).toHaveBeenCalledWith("cpu");
  });
  it.each(["ko", "en"] as const)("keeps a GPU preference enabled and shows CPU for IIR without treating it as GPU failure (%s)", (locale) => {
    renderWith(<ComputeControl view={fx.gpuIirReferenceView} actions={noActions} />, { locale });
    expect((screen.getByRole("combobox") as HTMLSelectElement).value).toBe("gpu");
    expect((screen.getByRole("option", { name: "GPU" }) as HTMLOptionElement).disabled).toBe(false);
    expect(screen.getByText(translate(locale, "compute.selected.cpu"))).toBeTruthy();
    expect(screen.getByText(translate(locale, "compute.reason.iir_reference"))).toBeTruthy();
    expect(screen.queryByText(translate(locale, "compute.selected.gpu", { device: "NVIDIA GeForce RTX 2080 SUPER" }))).toBeNull();
  });
  it("shows the available GPU planned copy when FIR is selected", () => {
    const { unmount } = renderWith(<ComputeControl view={fx.gpuIirReferenceView} actions={noActions} />);
    expect(screen.getByText("계산에 CPU 사용 예정")).toBeTruthy();
    unmount();
    renderWith(<ComputeControl view={{ ...fx.gpuIirReferenceView, settings: { ...fx.gpuIirReferenceView.settings, mimo_fir: true } }} actions={noActions} />);
    expect((screen.getByRole("combobox") as HTMLSelectElement).value).toBe("gpu");
    expect(screen.getByText(/계산에 GPU 사용 예정 ·/)).toBeTruthy();
  });
  it("shows persisted manual CPU preference with planned CPU copy", () => {
    renderWith(<ComputeControl view={fx.cpuSelectedView} actions={noActions} />);
    expect((screen.getByRole("combobox") as HTMLSelectElement).value).toBe("cpu");
    expect(screen.getByText("계산에 CPU 사용 예정")).toBeTruthy();
    expect(screen.queryByTestId("calibrate.compute.result")).toBeNull();
  });
  it.each([fx.runningMimoView, fx.computeLoadingView, { ...fx.mimoView, compute: { ...fx.mimoView.compute, saving: true } }])("disables changes while running, loading or saving", (view) => {
    renderWith(<ComputeControl view={view} actions={noActions} />);
    expect((screen.getByRole("combobox") as HTMLSelectElement).disabled).toBe(true);
  });
  it("shows retryable status errors with raw text only in details", () => {
    const refreshCompute = vi.fn();
    renderWith(<ComputeControl view={fx.computeErrorView} actions={{ ...noActions, refreshCompute }} />);
    expect(screen.getByRole("alert").textContent).toContain("계산 장치를 확인하지 못했습니다.");
    expect(screen.getByText(/device probe failed/).closest("details")?.open).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "다시 확인" }));
    expect(refreshCompute).toHaveBeenCalledOnce();
  });
  it("offers explicit GPU setup help for missing components", () => {
    const openGpuHelp = vi.fn();
    renderWith(<ComputeControl view={fx.runtimeMissingView} actions={{ ...noActions, openGpuHelp }} />, { locale: "en" });
    expect(screen.getByText("Will use CPU for calculation")).toBeTruthy();
    fireEvent.click(screen.getByText("GPU setup"));
    fireEvent.click(screen.getByRole("button", { name: "Open installation guide" }));
    expect(openGpuHelp).toHaveBeenCalledOnce();
    expect(screen.getByText(/CUDA Toolkit 13/)).toBeTruthy();
  });
  it.each(["ko", "en"] as const)("disables GPU and shows CPU planned + device_failure reason after a runtime GPU failure (%s)", (locale) => {
    renderWith(<ComputeControl view={fx.gpuFallbackView} actions={noActions} />, { locale });
    expect((screen.getByRole("option", { name: "GPU" }) as HTMLOptionElement).disabled).toBe(true);
    expect(screen.getByText(translate(locale, "compute.selected.cpu"))).toBeTruthy();
    expect(screen.getByText(translate(locale, "compute.reason.device_failure"))).toBeTruthy();
    expect(screen.queryByText(/GPU 사용 예정|Will use GPU/)).toBeNull();
    cleanup();
    // Explicit GPU preference after device failure reports unavailable GPU and prompts recovery.
    renderWith(<ComputeControl view={{ ...fx.gpuFallbackView, compute: { ...fx.gpuFallbackView.compute, preference: "gpu" } }} actions={noActions} />, { locale });
    expect((screen.getByRole("option", { name: "GPU" }) as HTMLOptionElement).disabled).toBe(true);
    expect(screen.getByText(translate(locale, "compute.selected.unavailable"))).toBeTruthy();
    expect(screen.getByText(translate(locale, "compute.selected.unavailable.next"))).toBeTruthy();
    expect(document.getElementById("calibrate.compute.unavailable_reason")?.className).toContain("calibrate-compute__state");
  });
  it("never disables GPU on small_problem or iir_reference reports", () => {
    expect(isGpuFallbackReport(null)).toBe(false);
    expect(isGpuFallbackReport(undefined)).toBe(false);
    expect(isGpuFallbackReport({ ...cpuComputeReport, reason: "small_problem", fallbacks: 0 })).toBe(false);
    expect(isGpuFallbackReport({ ...cpuComputeReport, reason: "small_problem", fallbacks: 1 })).toBe(false);
    expect(isGpuFallbackReport({ ...cpuComputeReport, reason: "iir_reference", fallbacks: 0 })).toBe(false);
    expect(isGpuFallbackReport({ ...cpuComputeReport, reason: "iir_reference", fallbacks: 1 })).toBe(false);
    expect(isGpuFallbackReport({ ...cpuComputeReport, reason: "device_failure", fallbacks: 0 })).toBe(false);
    expect(isGpuFallbackReport({ ...cpuComputeReport, reason: "device_failure", fallbacks: 1 })).toBe(true);
    expect(isGpuFallbackReport({ ...cpuComputeReport, reason: "insufficient_memory", fallbacks: 1 })).toBe(true);
    expect(isGpuFallbackReport({ ...cpuComputeReport, reason: "recommended", fallbacks: 1 })).toBe(true);

    const smallProblemView = {
      ...fx.gpuView,
      results: {
        ...fx.gpuView.results,
        mimo: { ...fx.gpuView.results.mimo!, compute: { ...cpuComputeReport, reason: "small_problem" as const, fallbacks: 0 } },
      },
    };
    expect(gpuDeviceFailed(smallProblemView)).toBe(false);
    expect(gpuDeviceFailed({
      ...fx.gpuView,
      compute: { ...fx.gpuView.compute, status: { ...fx.gpuView.compute.status!, selected: "cpu", reason: "device_failure", gpu_available: false } },
    })).toBe(true);
    expect(gpuDeviceFailed(fx.gpuFallbackView)).toBe(true);
    expect(requestedGpuBlocked(fx.gpuFallbackView)).toBe(false);
    expect(requestedGpuBlocked({ ...fx.gpuFallbackView, compute: { ...fx.gpuFallbackView.compute, preference: "gpu" } })).toBe(true);
    expect(requestedGpuBlocked(fx.requestedGpuUnavailableView)).toBe(true);
    expect(requestedGpuBlocked(fx.gpuSelectedView)).toBe(false);
    renderWith(<ComputeControl view={smallProblemView} actions={noActions} />);
    expect((screen.getByRole("option", { name: "GPU" }) as HTMLOptionElement).disabled).toBe(false);
    expect(screen.getByText(/계산에 GPU 사용 예정 ·/)).toBeTruthy();
  });

  it("never locks GPU from historical saved MIMO fallback results alone", () => {
    const historicalFallbackView = {
      ...fx.gpuView,
      results: fx.gpuFallbackView.results,
    };
    expect(gpuDeviceFailed(historicalFallbackView)).toBe(false);
    expect(requestedGpuBlocked({ ...historicalFallbackView, compute: { ...historicalFallbackView.compute, preference: "gpu" } })).toBe(false);
    renderWith(<ComputeControl view={historicalFallbackView} actions={noActions} />);
    expect((screen.getByRole("option", { name: "GPU" }) as HTMLOptionElement).disabled).toBe(false);
    expect(screen.getByText(/계산에 GPU 사용 예정 ·/)).toBeTruthy();
  });

  it("does not block explicit GPU when compute status is null", () => {
    const unknownStatusGpu = {
      ...fx.computeLoadingView,
      compute: { ...fx.computeLoadingView.compute, preference: "gpu" as const, status: null, loading: false },
    };
    expect(requestedGpuBlocked(unknownStatusGpu)).toBe(false);
    renderWith(<ComputeControl view={unknownStatusGpu} actions={noActions} />);
    expect((screen.getByRole("option", { name: "GPU" }) as HTMLOptionElement).disabled).toBe(false);
    expect(document.getElementById("calibrate.compute.unavailable_reason")).toBeNull();
  });

  it("renders unavailable GPU reason text even when a probe error is present", () => {
    // (a) preference: "gpu", status.reason: "device_failure", error !== null
    renderWith(
      <ComputeControl
        view={{
          ...fx.gpuFallbackView,
          compute: {
            ...fx.gpuFallbackView.compute,
            preference: "gpu",
            status: { ...fx.gpuFallbackView.compute.status!, preference: "gpu" },
            error: fx.computeErrorView.compute.error,
          },
        }}
        actions={noActions}
      />,
    );
    const reasonFailed = document.getElementById("calibrate.compute.unavailable_reason");
    expect(reasonFailed?.textContent).toContain(translate("ko", "compute.selected.unavailable"));
    expect(reasonFailed?.textContent).toContain(translate("ko", "compute.selected.unavailable.next"));
    expect(screen.getByRole("alert").textContent).toContain("계산 장치를 확인하지 못했습니다.");
    cleanup();

    // (b) preference: "gpu", status.gpu_available: false, error !== null
    renderWith(
      <ComputeControl
        view={{
          ...fx.requestedGpuUnavailableView,
          compute: { ...fx.requestedGpuUnavailableView.compute, error: fx.computeErrorView.compute.error },
        }}
        actions={noActions}
      />,
    );
    const reasonErr = document.getElementById("calibrate.compute.unavailable_reason");
    expect(reasonErr?.textContent).toContain(translate("ko", "compute.selected.unavailable"));
    expect(reasonErr?.textContent).toContain(translate("ko", "compute.selected.unavailable.next"));
    expect(screen.getByRole("alert").textContent).toContain("계산 장치를 확인하지 못했습니다.");
  });
});
