// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { act, useState } from "react";
import { describe, expect, it, vi, type Mock } from "vitest";
import { JobTray } from "../../app/jobs/JobTray";
import { PrefsScope } from "../../app/prefs";
import { T0, replay, staticApi } from "../../gallery/frameSpecimens";
import { translate } from "../../i18n";
import { createMockService, ipcError } from "../../ipc/mock";
import { recordedRefusal } from "../../ipc/recorded";
import { createSession } from "../../state/session";
import type { RcBand } from "../../ipc/bindings/RcBand";
import type { Translate } from "../../i18n/react";
import { renderWith } from "../../test/render";
import { createSubFilterTargets, settingEdit } from "../../state/settingsEdits";
import type { PlotScale, ToastInput } from "../../ui";
import { CalibrateScreen, calibrateHeader } from "./CalibrateScreen";
import { LOADING_DELAY_MS } from "./ResultGraph";
import { CALIBRATION_LIMITS } from "../../ipc/bindings/rules";
import * as fx from "./fixtures";
import { SETTING_ROWS } from "./settingRows";
import { LOW_LIMIT_MANUAL_START_HZ, normalizeSub, rangeRejection, type RangeRejection } from "./settingsView";
import { calibrateStepState, type CalibrateActions, type CalibrateView } from "./types";

// uPlot needs a canvas; a stub draws the figure, its toolbar and the overlay
// (target handles, XO line, band labels) on a fixed scale, and turns a
// double-click into the plot's double-click callback.
vi.mock("../../ui/plot/LogPlot", () => ({
  LogPlot: (props: {
    id: string;
    label: string;
    curves: readonly { id: string }[];
    overlay?: (scale: PlotScale) => ReactNode;
    toolbar?: ReactNode;
    stale?: boolean;
    band?: unknown;
    onDoubleClick?: (point: { hz: number; value: number }) => void;
  }) => {
    const scale: PlotScale = {
      xToPx: (hz) => Math.log10(hz) * 100,
      pxToX: (px) => 10 ** (px / 100),
      yToPx: (value) => 100 - value,
      pxToY: (px) => 100 - px,
      width: 500,
      height: 300,
      x: [5, 20000],
      y: [-30, 15],
    };
    return (
      <figure data-ui={props.id} aria-label={props.label} className={props.stale ? "plot plot--stale" : "plot"} data-curves={props.curves.map((c) => c.id).join(",")} data-band={JSON.stringify(props.band ?? null)}>
        {props.toolbar}
        <div className="u-over" data-testid="plot-area" onDoubleClick={() => props.onDoubleClick?.({ hz: 300, value: 2 })}>
          {props.overlay?.(scale)}
        </div>
      </figure>
    );
  },
}));

type MockActions = { [K in keyof CalibrateActions]: Mock<CalibrateActions[K]> };

function mockActions(): MockActions {
  return {
    goToMeasurements: vi.fn(),
    goToExport: vi.fn(),
    calibrate: vi.fn(),
    calibrateSubs: vi.fn(),
    recommendXo: vi.fn(),
    applyXoRecommendation: vi.fn(async () => {}),
    computeMimo: vi.fn(),
    changeCompute: vi.fn(),
    refreshCompute: vi.fn(),
    openGpuHelp: vi.fn(),
    selectTab: vi.fn(),
    selectChannel: vi.fn(),
    selectXoGroup: vi.fn(),
    previewXo: vi.fn(),
    changeSetting: vi.fn(async () => true),
    takeSubValues: vi.fn(),
    flipPolarity: vi.fn(),
    openPolarity: vi.fn(),
    setTargetPoints: vi.fn(async () => true),
    applyTargetPreset: vi.fn(),
    saveTarget: vi.fn(),
    loadTarget: vi.fn(),
  };
}

const cleanupAll = cleanup;
const ui = (id: string) => document.querySelector<HTMLElement>(`[data-ui="${id}"]`);
const must = (id: string) => {
  const element = ui(id);
  if (!element) throw new Error(`missing [data-ui="${id}"]`);
  return element;
};

function setup(
  view: CalibrateView,
  options: {
    locale?: "ko" | "en";
    initial?: {
      targetMenu?: boolean;
      editSub?: string;
      latePositions?: boolean;
      modeAdvanced?: boolean;
      rangeAdvanced?: boolean;
      xoAdvanced?: boolean;
      baAdvanced?: boolean;
      mimoAdvanced?: boolean;
      notesOpen?: boolean;
    };
  } = {},
) {
  const actions = mockActions();
  const filters = createSubFilterTargets();
  const changeSetting: CalibrateActions["changeSetting"] = async (change, accepted) => {
    const edit = change.kind === "sub_filter"
      ? filters.resolve(change, view.settings, filters.get(change))?.edit
      : settingEdit(change, view.settings);
    if (!edit || !await actions.changeSetting(edit)) return false;
    accepted?.(edit);
    return true;
  };
  renderWith(<CalibrateScreen view={view} actions={{ ...actions, changeSetting }} initial={options.initial} />, { locale: options.locale ?? "ko" });
  return actions;
}

function openAdvanced() {
  for (const toggle of document.querySelectorAll<HTMLButtonElement>(".ui-advanced__toggle[aria-expanded='false']")) fireEvent.click(toggle);
}

function commitNumber(id: string, value: string) {
  const input = must(id) as HTMLInputElement;
  fireEvent.change(input, { target: { value } });
  fireEvent.keyDown(input, { key: "Enter" });
}

const t: Translate = (key, params) => translate("ko", key, params);

const STATES: Record<string, CalibrateView> = {
  empty: fx.emptyView,
  computing: fx.computingView,
  spl: fx.splView,
  gd: fx.gdView,
  xo: fx.xoView,
  ba: fx.baView,
  stale: fx.staleView,
  failed: fx.failedView,
  subsOnly: fx.subsOnlyView,
  mimo: fx.mimoView,
  mimoStale: fx.mimoStaleView,
  onePosition: fx.onePositionView,
  noSubs: fx.noSubsView,
  ultra: fx.ultraView,
  runningMimo: fx.runningMimoView,
  loading: fx.loadingView,
  loadingEmpty: fx.loadingEmptyView,
  noPosition1: fx.noPosition1View,
  readyMimo: fx.readyMimoView,
  readyMimoTwo: fx.readyMimoTwoView,
  computingMimo: fx.computingMimoView,
  mimoFailed: fx.mimoFailedView,
  mimoBehindCorrection: fx.mimoBehindCorrectionView,
  lowProtect: fx.lowProtectViews.on,
  lowLimitManual: fx.lowProtectViews.manual,
  lowProtectUnheld: fx.lowProtectViews.unheld,
  polarityDip: fx.polarityDipView,
  lfOn: fx.lfViews.on,
  lfMixed: fx.lfViews.mixed,
  lfZero: fx.lfViews.zero,
};

describe("보정 screen", () => {
  it("renders every fixture state in both languages", () => {
    for (const [name, view] of Object.entries(STATES)) {
      for (const locale of ["ko", "en"] as const) {
        const { unmount } = renderWith(<CalibrateScreen view={view} actions={mockActions()} />, { locale });
        expect(ui("calibrate.verdict"), `${name} ${locale}`).not.toBeNull();
        expect(ui("calibrate.graph"), `${name} ${locale}`).not.toBeNull();
        expect(ui("calibrate.settings"), `${name} ${locale}`).not.toBeNull();
        unmount();
      }
    }
    // Every fixture twice: about 3 s alone, past the 5 s default on a loaded runner.
  }, 30_000);

  it("puts results first: verdict, then the scorecard beside the graph, then the six settings sections in order", () => {
    setup(fx.splView);
    const order = [...document.querySelectorAll("[data-ui]")].map((n) => n.getAttribute("data-ui"));
    const at = (id: string) => order.indexOf(id);
    expect(at("calibrate.verdict")).toBeLessThan(at("calibrate.scorecard.card"));
    expect(at("calibrate.scorecard.card")).toBeLessThan(at("calibrate.graph"));
    const sections = ["target", "mode", "range", "xo", "ba", "mimo"].map((s) => at(`calibrate.settings.${s}`));
    expect(sections.every((v, i) => v > at("calibrate.graph") && (i === 0 || v > sections[i - 1]!))).toBe(true);
    expect(ui("calibrate.settings.lf")).toBeNull();
  });

  it("shows the verdict numbers and the plan before the first run", () => {
    // The recorded verdict (with dip_limit default on): 81.5 % within ±1 dB, 50.1 ms of low-band spread, 8.0 ms added.
    setup(fx.splView);
    expect(must("calibrate.verdict.within").textContent).toContain("81");
    expect(must("calibrate.verdict.gd").textContent).toContain("50.1");
    expect(must("calibrate.verdict.delay").textContent).toContain("8.0 ms");
    cleanupAll();
    setup(fx.emptyView);
    expect(must("calibrate.verdict.plan").textContent).toContain("9곳에서");
    expect(must("calibrate.plot.preview").textContent).toContain("위치 1");
    expect(ui("calibrate.scorecard.card")).toBeNull();
  });

  it("keeps every engine note available as a sentence in the collapsed notes", () => {
    setup(fx.splView);
    const notes = must("calibrate.verdict.notes") as HTMLDetailsElement;
    expect(notes.tagName).toBe("DETAILS");
    expect(notes.open).toBe(false);
    expect(must("calibrate.verdict.delay").compareDocumentPosition(notes) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // rc_limit is the RC card's line; the per-main phase records and the room modes read as one line each.
    const lines = [...notes.querySelectorAll("li")].map((li) => li.textContent ?? "");
    // The recorded calculation's notes (results.json, the defaults' record with dip_limit on).
    expect(notes.querySelector("summary")?.textContent).toBe("계산 메모 26개");
    expect(lines).toContain("BA 평가값 153.00 (낮을수록 좋음)");
    expect(lines).toContain("전체 지연 8.0 ms: 위상 보정 8.0 ms, 메인 추가 딜레이 0.0 ms");
    expect(lines.some((line) => line.startsWith("딥 보정 제한(L):"))).toBe(true);
    expect(lines.some((line) => line.startsWith("위상 보정 세기:"))).toBe(true);
    // No raw code or parameter list reaches the screen.
    for (const line of lines) expect(line).not.toMatch(/[a-z]+_[a-z]+|[{}[\]]/);
  });

  it("says position 1 is not measured where the channel would be chosen before a run, and that there is nothing to preview", () => {
    setup(fx.noPosition1View);
    expect(ui("calibrate.channel")).toBeNull();
    expect(must("calibrate.channel.none").textContent).toBe("채널위치 1 측정 없음");
    expect(must("calibrate.plot.preview").textContent).toBe("위치 1의 측정이 없어 미리 볼 곡선이 없습니다.");
    cleanupAll();
    // With position 1 measured the box is there and the preview hint says what is shown.
    setup(fx.emptyView);
    expect(ui("calibrate.channel.none")).toBeNull();
    expect((must("calibrate.channel") as HTMLSelectElement).value).toBe("L");
    expect(must("calibrate.plot.preview").textContent).toContain("위치 1");
    expect(must("calibrate.plot.preview").textContent).not.toBe("위치 1의 측정이 없어 미리 볼 곡선이 없습니다.");
  });

  it("does not say the BA curves are pending while a subs-only run draws them (numbers-08)", () => {
    setup({ ...fx.emptyView, tab: "ba", curves: fx.subsOnlyView.curves, lines: { ...fx.emptyView.lines, ba: fx.subsOnlyView.lines.ba } });
    expect(must("calibrate.ba.subs_only").textContent).toBe("서브만 계산한 결과");
    expect(ui("calibrate.plot.preview")).toBeNull();
  });

  it("distinguishes zero seat spread from an unavailable measurement", () => {
    const withSpread = (sub_roles: string[], position_spread_db: number | null): CalibrateView => {
      const calibration = fx.splView.results.calibration!;
      return { ...fx.splView, results: { ...fx.splView.results, calibration: { ...calibration, sub_roles, verdict: { ...calibration.verdict, position_spread_db } } } };
    };
    const spread = (view: CalibrateView, locale: "ko" | "en" = "ko") => {
      cleanupAll();
      setup(view, { locale });
      return must("calibrate.verdict.spread").textContent;
    };
    expect(fx.splView.positions.length).toBeGreaterThan(2);
    expect(spread(withSpread([], null))).toBe("좌석 편차서브 2대부터");
    expect(spread(withSpread(["SW1"], null))).toBe("좌석 편차서브 2대부터");
    expect(spread(withSpread(["SW1"], null), "en")).toBe("Seat spreadNeeds two subs");
    // Two subs, but only one position has both.
    expect(spread(withSpread(["SW1", "SW2"], null))).toBe("좌석 편차서브를 모두 측정한 위치 1곳");
    expect(spread({ ...withSpread(["SW1", "SW2"], null), positions: [1] })).toBe("좌석 편차측정 위치 1곳");
    expect(spread(withSpread(["SW1", "SW2"], 0))).toBe("좌석 편차0.0 dB");
    const legacy = withSpread(["SW1", "SW2"], null);
    legacy.results.calibration!.notices = [{ code: "legacy_spread_unknown", params: {} }];
    expect(spread(legacy)).toBe("좌석 편차확인하려면 다시 계산하십시오.");
    expect(spread(legacy, "en")).toBe("Seat spreadRecalculate to check seat spread.");
    for (const roles of [[], ["SW1"]]) {
      const legacyFewSubs = withSpread(roles, null);
      legacyFewSubs.results.calibration!.notices = [{ code: "legacy_spread_unknown", params: {} }];
      expect(spread(legacyFewSubs)).toBe("좌석 편차서브 2대부터");
      expect(spread(legacyFewSubs, "en")).toBe("Seat spreadNeeds two subs");
    }
    expect(spread(withSpread(["SW1", "SW2"], 2.1))).toBe("좌석 편차2.1 dB");
  });

  it("says one position has every sub when the BA seat spread is missing (numbers-09)", () => {
    const lines = { ...fx.baTwoSubsView.lines, ba: { ...fx.baTwoSubsView.lines.ba!, seat_spread_db: null, positions: 1 } };
    setup({ ...fx.baTwoSubsView, tab: "ba", positions: [1, 2, 3], lines });
    expect(must("calibrate.ba.metrics").textContent).toContain("좌석 편차 없음(서브를 모두 측정한 위치 1곳)");
  });

  it("keeps the last curves while new ones load: busy at once, dimmed with a status only after the delay", () => {
    vi.useFakeTimers();
    try {
      const actions = mockActions();
      const screenOf = (view: CalibrateView) => (
        <PrefsScope initial={{ locale: "ko", theme: "light", accent: "default" }}>
          <CalibrateScreen view={view} actions={actions} />
        </PrefsScope>
      );
      const { rerender } = render(screenOf(fx.loadingView));
      const box = must("calibrate.graph.plot");
      const status = must("calibrate.graph.loading");
      // At once: busy for readers, the previous channel's curves as they were (a quick reply never flashes).
      expect(box.getAttribute("aria-busy")).toBe("true");
      expect(must("calibrate.plot").className).not.toContain("plot--stale");
      expect(status.textContent).toBe("");
      act(() => vi.advanceTimersByTime(LOADING_DELAY_MS - 1));
      expect(must("calibrate.plot").className).not.toContain("plot--stale");
      act(() => vi.advanceTimersByTime(1));
      // Slow: dimmed like a stale result, and the status says so (outside the busy box, so it is heard).
      expect(must("calibrate.plot").className).toContain("plot--stale");
      expect(status.getAttribute("role")).toBe("status");
      expect(status.textContent).toBe("곡선 불러오는 중");
      expect(box.contains(status)).toBe(false);
      // The curves arrive.
      rerender(screenOf({ ...fx.loadingView, curvesLoading: false }));
      expect(must("calibrate.graph.plot").hasAttribute("aria-busy")).toBe(false);
      expect(must("calibrate.plot").className).not.toContain("plot--stale");
      expect(must("calibrate.graph.loading").textContent).toBe("");
      // Nothing yet to keep: the empty slot, with the status once slow.
      rerender(screenOf(fx.loadingEmptyView));
      expect(ui("calibrate.plot")).toBeNull();
      expect(document.querySelector(".calibrate-graph__loading")).not.toBeNull();
      act(() => vi.advanceTimersByTime(LOADING_DELAY_MS));
      expect(must("calibrate.graph.loading").textContent).toBe("곡선 불러오는 중");
    } finally {
      vi.useRealTimers();
    }
  });

  it("says why a result is stale and why a run failed", () => {
    setup(fx.staleView);
    expect(must("calibrate.verdict.stale").textContent).toContain("보정 설정이 바뀌었습니다");
    cleanupAll();
    const actions = setup(fx.failedView);
    const failed = must("calibrate.verdict.failed");
    expect(failed.getAttribute("role")).toBe("alert");
    expect(failed.querySelector(".ui-error__cause")?.textContent).toContain("SW2");
    expect(failed.querySelector(".ui-error__cause")?.textContent).not.toContain("empty or nonfinite IR");
    expect(failed.querySelector("details")?.textContent).toContain("invalid input: position 2 SW2: empty or nonfinite IR");
    fireEvent.click(must("calibrate.verdict.failed.measurements"));
    expect(actions.goToMeasurements).toHaveBeenCalledOnce();
  });

  it.each(["ko", "en"] as const)("shows generic failures once and offers measurement review only for structured errors (%s)", (locale) => {
    for (const job of ["calibrate", "recommend_xo"] as const) {
      const id = job === "calibrate" ? "calibrate.verdict.failed" : "calibrate.xo.failed";
      setup({ ...fx.emptyView, failure: { job, error: ipcError("engine_input", "unknown solver diagnostic") } }, { locale });
      expect(must(id).querySelector(".ui-error__cause")?.textContent).toBe(translate(locale, `calibrate.failed.${job}`));
      expect(ui(`${id}.measurements`)).toBeNull();
      expect(ui(`${id}.sample_rate`)).toBeNull();
      cleanupAll();
    }
    const actions = setup({ ...fx.emptyView, failure: { job: "recommend_xo", error: ipcError("engine_input", "invalid input: position 1 SW3: sample rate 44100 (expected 48000)", {
      reason: "measurement_sample_rate", position: "1", role: "SW3", actual_hz: "44100", expected_hz: "48000",
    }) } }, { locale });
    const cause = must("calibrate.xo.failed").querySelector(".ui-error__cause")?.textContent ?? "";
    expect(cause.split(translate(locale, "calibrate.failed.recommend_xo"))).toHaveLength(2);
    for (const value of ["SW3", "44,100", "48,000"]) expect(cause).toContain(value);
    expect(must("calibrate.input.details").getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(must("calibrate.xo.failed.sample_rate"));
    expect(must("calibrate.input.details").getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(must("calibrate.sample_rate_policy.reject"));
    expect(actions.goToMeasurements).not.toHaveBeenCalled();
    expect(actions.changeSetting).not.toHaveBeenCalled();
    expect(actions.calibrate).not.toHaveBeenCalled();
    fireEvent.click(must("calibrate.input.details"));
    fireEvent.click(must("calibrate.xo.failed.sample_rate"));
    expect(document.activeElement).toBe(must("calibrate.sample_rate_policy.reject"));
  });

  it("restores the saved conversion policy and forwards an explicit choice without starting a calculation", () => {
    const actions = setup({ ...fx.emptyView, settings: { ...fx.emptyView.settings, sample_rate_policy: "resample" } });
    expect(must("calibrate.input.details").getAttribute("aria-expanded")).toBe("true");
    expect(must("calibrate.sample_rate_policy.resample").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(must("calibrate.sample_rate_policy.reject"));
    expect(actions.changeSetting).toHaveBeenCalledWith({ kind: "sample_rate_policy", policy: "reject" });
    expect(actions.calibrate).not.toHaveBeenCalled();
  });

  it("keeps the experimental derivative choice folded until used and sets both parts in one edit", () => {
    let actions = setup(fx.emptyView);
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("false");
    cleanup();
    actions = setup({ ...fx.emptyView, settings: { ...fx.emptyView.settings, peq_analytic_derivatives: true } });
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("true");
    expect(must("calibrate.analytic.peq").getAttribute("aria-checked")).toBe("true");
    // MIMO is off in this view; only a choice that includes MIMO IIR says that part does not apply.
    expect(screen.queryByText(translate("ko", "calibrate.analytic.mimo_off"))).toBeNull();
    fireEvent.click(must("calibrate.analytic.both"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "analytic_derivatives", peq: true, mimo_iir: true });
    fireEvent.click(must("calibrate.analytic.off"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "analytic_derivatives", peq: false, mimo_iir: false });
    expect(actions.calibrate).not.toHaveBeenCalled();
    cleanup();
    setup({ ...fx.emptyView, settings: { ...fx.emptyView.settings, mimo_iir_analytic_derivatives: true } });
    expect(must("calibrate.analytic.mimo").getAttribute("aria-checked")).toBe("true");
    expect(screen.getByText(translate("ko", "calibrate.analytic.mimo_off"))).toBeTruthy();
  });

  it.each([
    ["MIMO off", { mimo_on: false, mimo_fir: false }, "calibrate.analytic.mimo_off"],
    ["supports as FIR", { mimo_on: true, mimo_fir: true }, "calibrate.analytic.mimo_fir"],
    ["MIMO IIR applies", { mimo_on: true, mimo_fir: false }, null],
  ] as const)("names the one cause that keeps the MIMO IIR part from applying: %s", (_, mimo, key) => {
    for (const scope of ["mimo", "both"] as const) {
      setup({ ...fx.emptyView, settings: { ...fx.emptyView.settings, ...mimo, peq_analytic_derivatives: scope === "both", mimo_iir_analytic_derivatives: true } });
      const group = must("calibrate.analytic");
      const hint = document.getElementById("calibrate.analytic-hint");
      if (key === null) {
        expect(hint).toBeNull();
        expect(group.getAttribute("aria-describedby") ?? "").not.toContain("calibrate.analytic-hint");
      } else {
        expect(hint?.textContent).toBe(translate("ko", key));
        expect(group.getAttribute("aria-describedby")).toContain("calibrate.analytic-hint");
      }
      for (const other of ["calibrate.analytic.mimo_off", "calibrate.analytic.mimo_fir"] as const) {
        if (other !== key) expect(screen.queryByText(translate("ko", other))).toBeNull();
      }
      cleanup();
    }
  });

  it("keeps primary range controls (including unified low limit and 4 upper-limit bases) in the body and groups secondary range options under 고급", () => {
    const actions = setup(fx.splView);
    const advanced = must("calibrate.range.advanced");
    expect(advanced.getAttribute("aria-expanded")).toBe("false");
    expect(advanced.querySelector(".ui-advanced__count")?.textContent).toBe("5개");
    expect(must("calibrate.range.low_limit").closest(".ui-advanced")).toBeNull();
    expect(must("calibrate.range.basis").closest(".ui-advanced")).toBeNull();
    expect(must("calibrate.range.volume").closest(".ui-advanced")).toBeNull();
    expect(must("calibrate.range.dims").closest(".ui-advanced")).toBeNull();
    expect(must("calibrate.range.dip_limit").closest(".ui-advanced")).toBeNull();
    expect(ui("calibrate.range.transition")).toBeNull();
    expect(ui("calibrate.range.boost")).toBeNull();
    // Opened in Schroeder mode: all five groups are present, starting with transition zone only (no basis or low_end under 고급).
    fireEvent.click(advanced);
    const panel = advanced.closest(".ui-advanced")!.querySelector(".ui-advanced__panel")!;
    expect(panel.querySelectorAll(":scope > .calibrate-advanced-group")).toHaveLength(5);
    for (const id of ["calibrate.range.transition", "calibrate.range.extra", "calibrate.range.boost", "calibrate.range.lf", "calibrate.analytic"]) {
      expect(panel.querySelector(`[data-ui="${id}"]`), id).not.toBeNull();
    }
    expect(panel.querySelector('[data-ui="calibrate.range.basis"]')).toBeNull();
    commitNumber("calibrate.range.boost", "6");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "boost_max", db: 6 });
    cleanupAll();
    // In manual mode: all 5 groups stay rendered (zero vertical shift) with transition disabled.
    setup(fx.rangeViews.manual);
    const manualAdv = must("calibrate.range.advanced");
    expect(manualAdv.getAttribute("aria-expanded")).toBe("false");
    expect(manualAdv.querySelector(".ui-advanced__count")?.textContent).toBe("5개");
    fireEvent.click(manualAdv);
    expect(ui("calibrate.range.transition")).not.toBeNull();
    expect(manualAdv.closest(".ui-advanced")!.querySelectorAll(".ui-advanced__panel > .calibrate-advanced-group")).toHaveLength(5);
  });

  it("sends unsupported resampling rates to measurements instead of reopening the conversion choice", () => {
    const actions = setup({ ...fx.emptyView, failure: { job: "recommend_xo", error: ipcError("engine_input", "unsupported rate", {
      reason: "unsupported_resampling_rate", position: "1", role: "SW3", actual_hz: "4000", min_hz: "8000", max_hz: "384000",
    }) } });
    expect(ui("calibrate.xo.failed.sample_rate")).toBeNull();
    fireEvent.click(must("calibrate.xo.failed.measurements"));
    expect(actions.goToMeasurements).toHaveBeenCalledOnce();
    expect(must("calibrate.input.details").getAttribute("aria-expanded")).toBe("false");
  });

  it("selects tabs and channels, and on XO the channel's group", () => {
    const actions = setup(fx.splView);
    fireEvent.click(must("calibrate.tab.gd"));
    expect(actions.selectTab).toHaveBeenCalledWith("gd");
    fireEvent.change(must("calibrate.channel"), { target: { value: "R" } });
    expect(actions.selectChannel).toHaveBeenLastCalledWith("R", null);
    const row = must("calibrate.scorecard").querySelector<HTMLElement>('[data-row="C"]')!;
    fireEvent.click(row);
    expect(actions.selectChannel).toHaveBeenLastCalledWith("C", null);
    cleanupAll();
    const xo = setup(fx.xoView);
    fireEvent.change(must("calibrate.channel"), { target: { value: "C" } });
    expect(xo.selectChannel).toHaveBeenLastCalledWith("C", "센터");
  });

  it("disables the channel on BA and offers BA only with two subs", () => {
    setup(fx.baView);
    expect((must("calibrate.channel") as HTMLSelectElement).disabled).toBe(true);
    expect(must("calibrate.ba.table").textContent).toContain("반전");
    expect(must("calibrate.ba.warnings").textContent).toContain("두 필터 사이가 좁아 소리가 거의 나지 않습니다");
    expect(must("calibrate.ba.warnings").textContent).toContain("+13.4 dB");
    cleanupAll();
    setup(fx.noSubsView);
    expect(ui("calibrate.tab.ba")).toBeNull();
    expect(must("calibrate.xo.none").textContent).toBe("서브가 없어 XO가 없습니다.");
    expect(must("calibrate.ba.none").textContent).toContain("0대");
  });

  it("edits the target on SPL: keys move a point, a double-click adds one, the menu applies presets, saves and loads", () => {
    const actions = setup(fx.splView);
    // Two nudges and the key's release store the target once.
    const point = must("calibrate.target.point.2");
    fireEvent.keyDown(point, { key: "ArrowUp" });
    fireEvent.keyDown(must("calibrate.target.point.2"), { key: "ArrowUp" });
    expect(actions.setTargetPoints).not.toHaveBeenCalled();
    fireEvent.keyUp(must("calibrate.target.point.2"), { key: "ArrowUp" });
    expect(actions.setTargetPoints).toHaveBeenCalledTimes(1);
    expect(actions.setTargetPoints).toHaveBeenLastCalledWith([
      [25, 6],
      [60, 6],
      [120, 1],
      [1000, 0],
      [16000, -3],
    ]);
    fireEvent.doubleClick(screen.getByTestId("plot-area"));
    expect(actions.setTargetPoints.mock.lastCall?.[0]).toContainEqual([300, 2]);
    fireEvent.click(must("calibrate.target.menu"));
    const menu = must("calibrate.target.menu.list");
    // The current preset is the checked choice; 사용자 지정 is a state, not a command.
    expect(within(menu).getByRole("menuitemradio", { name: "하만" }).getAttribute("aria-checked")).toBe("true");
    expect(within(menu).getByRole("menuitemradio", { name: "플랫" }).getAttribute("aria-checked")).toBe("false");
    expect(must("calibrate.target.custom").getAttribute("aria-checked")).toBe("false");
    expect((must("calibrate.target.custom") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(must("calibrate.target.preset.flat"));
    expect(actions.applyTargetPreset).toHaveBeenCalledWith("flat");
    fireEvent.click(must("calibrate.target.menu"));
    fireEvent.click(must("calibrate.target.save"));
    expect(actions.saveTarget).toHaveBeenCalled();
    fireEvent.click(must("calibrate.target.menu"));
    fireEvent.click(must("calibrate.target.load"));
    expect(actions.loadTarget).toHaveBeenCalled();
  });

  it("previews the XO while the line moves and stores it on release", () => {
    const actions = setup(fx.xoView);
    const handle = must("calibrate.xo.line.handle");
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(actions.previewXo).toHaveBeenLastCalledWith("프론트", 85);
    expect(actions.changeSetting).not.toHaveBeenCalled();
    fireEvent.keyUp(handle, { key: "ArrowRight" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo", group: "프론트", hz: 85 });
  });

  it("puts the target back when its save fails, says so next to the graph and saves the same draft again", async () => {
    vi.useFakeTimers();
    try {
      const actions = mockActions();
      const replies: ((saved: boolean) => void)[] = [];
      actions.setTargetPoints.mockImplementation(() => new Promise<boolean>((reply) => replies.push(reply)));
      const screenOf = (view: CalibrateView) => (
        <PrefsScope initial={{ locale: "ko", theme: "light", accent: "default" }}>
          <CalibrateScreen view={view} actions={actions} />
        </PrefsScope>
      );
      const { rerender } = render(screenOf(fx.splView));
      const point = () => must("calibrate.target.point.2").getAttribute("aria-label");
      const stored = point();
      fireEvent.keyDown(must("calibrate.target.point.2"), { key: "ArrowUp" });
      fireEvent.keyUp(must("calibrate.target.point.2"), { key: "ArrowUp" });
      const draft = actions.setTargetPoints.mock.lastCall?.[0];
      expect(draft).toContainEqual([60, 5.5]);
      expect(point()).not.toBe(stored);
      // Saving: the draft stays; the state shows once the save is slow.
      rerender(screenOf({ ...fx.splView, targetEdit: "saving" }));
      expect(ui("calibrate.graph.save")).toBeNull();
      act(() => vi.advanceTimersByTime(LOADING_DELAY_MS));
      expect(must("calibrate.graph.save").textContent).toBe("타겟 저장 중");
      expect(ui("calibrate.graph.save.retry")).toBeNull();
      // Refused: the graph shows the stored target again, the state and 다시 저장 beside it.
      await act(async () => replies[0]!(false));
      rerender(screenOf({ ...fx.splView, targetEdit: "failed" }));
      expect(point()).toBe(stored);
      expect(must("calibrate.graph.save").getAttribute("role")).toBe("status");
      expect(must("calibrate.graph.save").textContent).toContain("타겟 저장 실패");
      fireEvent.click(must("calibrate.graph.save.retry"));
      expect(actions.setTargetPoints).toHaveBeenCalledTimes(2);
      expect(actions.setTargetPoints.mock.lastCall?.[0]).toEqual(draft);
      expect(point()).not.toBe(stored);
      // Stored: the state goes away with the new target.
      await act(async () => replies[1]!(true));
      rerender(screenOf({ ...fx.splView, targetEdit: "idle", target: { ...fx.splView.target, points: draft! } }));
      expect(ui("calibrate.graph.save")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("puts the XO line and curves back when its save fails and saves the same crossover again", async () => {
    const actions = mockActions();
    actions.changeSetting.mockResolvedValueOnce(false);
    const screenOf = (view: CalibrateView) => (
      <PrefsScope initial={{ locale: "ko", theme: "light", accent: "default" }}>
        <CalibrateScreen view={view} actions={actions} />
      </PrefsScope>
    );
    const { rerender } = render(screenOf(fx.xoView));
    const handle = () => must("calibrate.xo.line.handle");
    fireEvent.keyDown(handle(), { key: "ArrowRight" });
    fireEvent.keyUp(handle(), { key: "ArrowRight" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo", group: "프론트", hz: 85 });
    await act(async () => {});
    rerender(screenOf({ ...fx.xoView, xoEdit: "failed" }));
    expect(handle().getAttribute("aria-valuenow")).toBe("80");
    // The curves are asked for the stored crossover again.
    expect(actions.selectXoGroup).toHaveBeenLastCalledWith("프론트");
    expect(must("calibrate.graph.save").textContent).toContain("크로스오버 저장 실패");
    fireEvent.click(must("calibrate.graph.save.retry"));
    expect(actions.previewXo).toHaveBeenLastCalledWith("프론트", 85);
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo", group: "프론트", hz: 85 });
    expect(handle().getAttribute("aria-valuenow")).toBe("85");
  });

  it("clears partial room dimensions on a null-to-null project replacement", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    const actions = mockActions();
    try {
      await session.start(); await session.settled();
      // Keep the screen mounted: both projects supply the same null dimensions.
      renderWith(<CalibrateScreen view={fx.rangeViews.strict} actions={actions} />, { session });
      commitNumber("calibrate.range.dims.w", "5");
      expect(actions.changeSetting).not.toHaveBeenCalled();
      await act(async () => { await session.call({ method: "project_open", params: { path: "/B.secs" } }); });
      expect(Number((must("calibrate.range.dims.w") as HTMLInputElement).value)).toBe(0);
      commitNumber("calibrate.range.dims.d", "4");
      commitNumber("calibrate.range.dims.h", "3");
      expect(actions.changeSetting).not.toHaveBeenCalled();
      commitNumber("calibrate.range.dims.w", "6");
      expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "room_dims", dims: [6, 4, 3] });
    } finally { cleanup(); session.dispose(); await session.settled(); mock.dispose(); }
  });

  it("sends every setting through changeSetting", () => {
    const actions = setup(fx.splView);
    fireEvent.click(must("calibrate.mode.linear"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "mode", mode: "linear" });
    fireEvent.click(must("calibrate.range.low_limit.manual"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "low_limit", value: { kind: "manual", hz: LOW_LIMIT_MANUAL_START_HZ } });
    fireEvent.click(must("calibrate.range.low_limit.auto"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "low_limit", value: { kind: "auto" } });
    // 직접 입력 starts from the recorded RC line's 500 Hz.
    fireEvent.click(must("calibrate.range.basis.manual"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi", hz: 500 });
    commitNumber("calibrate.range.volume", "80");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "room_volume", m3: 80 });
    commitNumber("calibrate.range.dims.w", "5.2");
    commitNumber("calibrate.range.dims.d", "4.3");
    commitNumber("calibrate.range.dims.h", "3");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "room_dims", dims: [5.2, 4.3, 3] });
    commitNumber("calibrate.xo.hz", "90");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo", group: "프론트", hz: 90 });
    fireEvent.change(must("calibrate.xo.group"), { target: { value: "센터" } });
    expect(actions.selectXoGroup).toHaveBeenCalledWith("센터");
    fireEvent.change(must("calibrate.ba.mode.SW1"), { target: { value: "bundle:A" } });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub_mode", role: "SW1", mode: "bundle:A" });
    fireEvent.click(must("calibrate.mimo.on"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "mimo_on", on: true });
    openAdvanced();
    commitNumber("calibrate.range.boost", "6");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "boost_max", db: 6 });
    fireEvent.click(must("calibrate.xo.peq"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo_peq", on: false });
    fireEvent.change(must("calibrate.ba.infra"), { target: { value: "SW1" } });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "infra", role: "SW1", hz: 25, type: "LR24", subs: ["SW1", "SW2", "SW3"] });
    fireEvent.change(must("calibrate.ba.hp_type"), { target: { value: "BW12" } });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub_band_type", role: "SW1", band: "hp", type: "BW12" });
    commitNumber("calibrate.ba.peq.1.hz", "40");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub", role: "SW1", patch: { peq: [[40, 1, 0]] } });
    fireEvent.click(must("calibrate.ba.mimo_support"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub", role: "SW1", patch: { mimo_support: false } });
  });

  /** The screen with replies the test publishes itself: an edit is only recorded. */
  function renderLagging(initial: CalibrateView, options: { editSub?: string } = {}) {
    const actions = mockActions();
    let setView!: (value: CalibrateView) => void;
    function Harness() {
      const [view, set] = useState(initial);
      setView = set;
      return <CalibrateScreen view={view} actions={actions} initial={options} />;
    }
    renderWith(<Harness />);
    return { actions, show: (value: CalibrateView) => act(() => setView(value)) };
  }

  it("drops a crossover step not stored yet when another group is chosen", () => {
    const settings = { ...fx.splView.settings, xo: { ...fx.splView.settings.xo, 프론트: 80, 센터: 80 } };
    const front = { ...fx.splView, settings, xoGroup: "프론트" };
    const { actions, show } = renderLagging(front);
    const input = must("calibrate.xo.hz") as HTMLInputElement;
    fireEvent.keyDown(input, { key: "ArrowUp" });
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo", group: "프론트", hz: 90 });
    show({ ...front, xoGroup: "센터" });
    expect((must("calibrate.xo.hz") as HTMLInputElement).value).toBe("80");
    fireEvent.keyDown(must("calibrate.xo.hz"), { key: "ArrowUp" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo", group: "센터", hz: 85 });
  });

  const withPeq = (peq: [number, number, number][]): CalibrateView => ({
    ...fx.baView, settings: { ...fx.baView.settings, subs_manual: { ...fx.baView.settings.subs_manual, SW2: normalizeSub({ ...fx.baView.settings.subs_manual.SW2, peq }) } },
  });

  it("keeps the typed text and the step not stored yet in the filter rows above a removed one", () => {
    const { actions, show } = renderLagging(withPeq([[30, 1, 0], [40, 1, 0], [50, 1, 0]]), { editSub: "SW2" });
    commitNumber("calibrate.ba.peq.3.hz", "0");
    const typed = must("calibrate.ba.peq.1.q") as HTMLInputElement;
    fireEvent.change(typed, { target: { value: "2.5" } });
    fireEvent.keyDown(must("calibrate.ba.peq.2.q"), { key: "ArrowUp" });
    show(withPeq([[30, 1, 0], [40, 1, 0]]));
    expect(typed.value).toBe("2.5");
    expect((must("calibrate.ba.peq.2.q") as HTMLInputElement).value).toBe("1.01");
    fireEvent.keyDown(typed, { key: "Enter" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith(expect.objectContaining({ kind: "sub_filter", field: "q", value: 2.5, row: expect.objectContaining({ index: 0 }) }));
    fireEvent.keyDown(must("calibrate.ba.peq.2.q"), { key: "ArrowUp" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith(expect.objectContaining({ kind: "sub_filter", field: "q", value: 1.02, row: expect.objectContaining({ index: 1 }) }));
  });

  it("drops a filter step not stored yet when a removal moves an equal row into its field", () => {
    const { actions, show } = renderLagging(withPeq([[30, 1, 0], [40, 1, 0], [50, 1, 0]]), { editSub: "SW2" });
    fireEvent.keyDown(must("calibrate.ba.peq.2.q"), { key: "ArrowUp" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith(expect.objectContaining({ kind: "sub_filter", field: "q", value: 1.01 }));
    show(withPeq([[40, 1, 0], [50, 1, 0]]));
    expect((must("calibrate.ba.peq.2.q") as HTMLInputElement).value).toBe("1.00");
    fireEvent.keyDown(must("calibrate.ba.peq.2.q"), { key: "ArrowUp" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith(expect.objectContaining({ kind: "sub_filter", field: "q", value: 1.01 }));
  });

  it("edits a fixed sub's values and a group's layout", () => {
    const actions = setup(fx.baView, { initial: { editSub: "SW2" } });
    // The sub asked for is chosen first, its editor and the main delay in the card's body; 고급 stays folded (ADR 0038).
    expect(must("calibrate.ba.advanced").getAttribute("aria-expanded")).toBe("false");
    expect(must("calibrate.ba.edit.SW2").getAttribute("aria-checked")).toBe("true");
    for (const id of ["calibrate.ba.edit", "calibrate.ba.editor", "calibrate.ba.main_delay"]) expect(must(id).closest(".ui-advanced"), id).toBeNull();
    commitNumber("calibrate.ba.gain", "6");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub", role: "SW2", patch: { gain_db: 6 } });
    fireEvent.click(must("calibrate.ba.polarity.normal"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub", role: "SW2", patch: { polarity: 1 } });
    commitNumber("calibrate.ba.allpass.1.hz", "60");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub", role: "SW2", patch: { allpass: [[60, 0.71]] } });
    commitNumber("calibrate.ba.main_delay", "1.5");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "main_delay", ms: 1.5 });
    expect(must("calibrate.ba.settings_warnings").textContent).toContain("SW2");
    cleanupAll();
    const group = setup(fx.subsOnlyView, { initial: { editSub: "SW2" } });
    // A group and no fixed sub: no main delay.
    expect(ui("calibrate.ba.main_delay")).toBeNull();
    fireEvent.change(must("calibrate.ba.layout"), { target: { value: "multi" } });
    expect(group.changeSetting).toHaveBeenLastCalledWith({ kind: "sub_layout", bundle: "A", layout: "multi" });
    commitNumber("calibrate.ba.rear_trim", "-1.25");
    expect(group.changeSetting).toHaveBeenLastCalledWith({ kind: "rear_trim", bundle: "A", ms: -1.25 });
    expect(must("calibrate.ba.subs_only").textContent).toBe("서브만 계산한 결과");
    expect(must("calibrate.ba.filters").textContent).toContain("묶음 A DBA");
  });

  it("opens the BA card's 고급 for the tutorial's infra quest", () => {
    setup(fx.baView, { initial: { editSub: "SW3", baAdvanced: true } });
    expect(must("calibrate.ba.advanced").getAttribute("aria-expanded")).toBe("true");
    expect(ui("calibrate.ba.infra")).not.toBeNull();
  });

  it("shows the sub to set, its editor and the main delay in the BA card's body and keeps only the infra sub under 고급 (ADR 0038)", () => {
    setup(fx.baView);
    const advanced = must("calibrate.ba.advanced");
    expect(advanced.getAttribute("aria-expanded")).toBe("false");
    expect(advanced.querySelector(".ui-advanced__count")?.textContent).toBe("1개");
    const edit = must("calibrate.ba.edit");
    for (const id of ["calibrate.ba.edit", "calibrate.ba.editor", "calibrate.ba.main_delay"]) expect(must(id).closest(".ui-advanced"), id).toBeNull();
    // Right under the warnings, right above 고급.
    expect(must("calibrate.ba.settings_warnings").compareDocumentPosition(edit) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(must("calibrate.ba.main_delay").compareDocumentPosition(advanced) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // The first sub is automatic: fixed filters and MIMO support, no values. Choosing the fixed SW2 shows its values.
    expect(must("calibrate.ba.editor").querySelector('[data-ui="calibrate.ba.mimo_support"]')).not.toBeNull();
    expect(ui("calibrate.ba.values")).toBeNull();
    fireEvent.click(must("calibrate.ba.edit.SW2"));
    expect(must("calibrate.ba.values").closest(".ui-advanced")).toBeNull();
    expect(advanced.getAttribute("aria-expanded")).toBe("false");
    // Opened, 고급 holds the infra sub alone.
    fireEvent.click(advanced);
    const panel = advanced.closest(".ui-advanced")!.querySelector(".ui-advanced__panel")!;
    expect(panel.querySelector('[data-ui="calibrate.ba.infra"]')).not.toBeNull();
    expect([...panel.querySelectorAll("[data-ui]")].map((n) => n.getAttribute("data-ui") ?? "").filter((id) => !id.startsWith("calibrate.ba.infra"))).toEqual([]);
    expect(edit.closest(".ui-advanced")).toBeNull();
    cleanupAll();
    // Every sub automatic: the editor still shows, the main delay does not.
    setup(fx.splView);
    expect(must("calibrate.ba.editor").closest(".ui-advanced")).toBeNull();
    expect(ui("calibrate.ba.main_delay")).toBeNull();
  });

  it("starts the screen's jobs and disables the others while one runs", () => {
    const actions = setup(fx.mimoView);
    fireEvent.click(must("calibrate.xo.recommend"));
    expect(actions.recommendXo).toHaveBeenCalled();
    fireEvent.click(must("calibrate.ba.compute_subs"));
    expect(actions.calibrateSubs).toHaveBeenCalled();
    fireEvent.click(must("calibrate.ba.take_values"));
    expect(actions.takeSubValues).toHaveBeenCalled();
    fireEvent.click(must("calibrate.mimo.compute"));
    expect(actions.computeMimo).toHaveBeenCalled();
    expect(must("calibrate.mimo.state").textContent).toContain("IIR 서포트 24개");
    cleanupAll();
    setup(fx.runningMimoView);
    expect(must("calibrate.mimo.compute").getAttribute("aria-busy")).toBe("true");
    for (const id of ["calibrate.xo.recommend", "calibrate.ba.compute_subs", "calibrate.ba.take_values"]) {
      expect((must(id) as HTMLButtonElement).disabled, id).toBe(true);
    }
  });

  it("shows the FIR taps the design takes on the DSP: channel FIRs plus current FIR supports, against the budget", () => {
    // miniDSP at 96 kHz: each measured main's 2,048-tap FIR becomes 4,096, the supports' 3,072 become 6,144.
    setup(fx.minidspView);
    const mains = fx.minidspView.measuredRoles.filter((role) => !role.startsWith("SW")).length;
    const line = must("calibrate.mode.fir_total");
    expect(line.closest("[data-ui='calibrate.settings.mode']")).not.toBeNull();
    const total = (mains * 4096 + 6144).toLocaleString("en-US");
    expect(line.textContent).toBe([
      translate("ko", "calibrate.mode.fir_total.supports", { total, count: mains, taps: "4,096", supports: "6,144" }),
      translate("ko", "calibrate.mode.fir_total.rate", { rate: "96 kHz" }),
      translate("ko", "calibrate.mode.fir_total.budget_over", { budget: "4,096" }),
    ].join(" · "));
    expect(line.className).toContain("calibrate-hint--warning");
    cleanupAll();
    // Supports the export leaves out are not counted: the budget verdict follows what is exported.
    setup({ ...fx.minidspView, results: { ...fx.minidspView.results, mimo_export: "off" } });
    expect(must("calibrate.mode.fir_total").textContent).toContain(translate("ko", "calibrate.mode.fir_total", { total: (mains * 4096).toLocaleString("en-US"), count: mains, taps: "4,096", supports: "0" }));
    cleanupAll();
    // Stale supports are not counted, 48 kHz names no rate, and an unknown budget adds no verdict.
    setup({ ...fx.minidspView, outputRate: 48000, firBudget: 0, results: { ...fx.minidspView.results, mimo: { ...fx.minidspView.results.mimo!, stale: true }, mimo_export: "stale" } });
    expect(must("calibrate.mode.fir_total").textContent).toBe(
      translate("ko", "calibrate.mode.fir_total", { total: (mains * 2048).toLocaleString("en-US"), count: mains, taps: "2,048", supports: "0" }),
    );
    expect(must("calibrate.mode.fir_total").className).not.toContain("calibrate-hint--warning");
    cleanupAll();
    // A mode without FIR counts only the supports; with neither there is no line.
    setup({ ...fx.minidspView, outputRate: 48000, firBudget: 65536, modeSpec: { ...fx.minidspView.modeSpec, fir_taps: 0, fir_taps_by_rate: [] } });
    expect(must("calibrate.mode.fir_total").textContent).toBe([
      translate("ko", "calibrate.mode.fir_total.supports_only", { total: "3,072", count: 0, taps: "0", supports: "3,072" }),
      translate("ko", "calibrate.mode.fir_total.budget", { budget: "65,536" }),
    ].join(" · "));
    cleanupAll();
    setup({ ...fx.minidspView, modeSpec: { ...fx.minidspView.modeSpec, fir_taps: 0, fir_taps_by_rate: [] }, results: { ...fx.minidspView.results, mimo: null } });
    expect(ui("calibrate.mode.fir_total")).toBeNull();
  });

  it("shows the service's 96 kHz tap counts without recomputing from 48 kHz", () => {
    const view = { ...fx.minidspView,
      modeSpec: { ...fx.minidspView.modeSpec, fir_taps_by_rate: [{ rate: 96000, taps: 4321 }] },
      results: { ...fx.minidspView.results, mimo: { ...fx.minidspView.results.mimo!, fir_taps_by_rate: [{ rate: 96000, taps: 7654 }] } },
    };
    setup(view);
    const count = view.measuredRoles.filter((role) => !role.startsWith("SW")).length;
    expect(must("calibrate.mode.fir_total").textContent).toContain(translate("ko", "calibrate.mode.fir_total.supports", {
      total: (count * 4321 + 7654).toLocaleString("en-US"), count, taps: "4,321", supports: "7,654",
    }));
    expect(must("calibrate.mimo.state").textContent).toContain("7,654");
  });

  it("counts the FIR taps at the DSP's output rate before comparing them, and names a rate that is not 48 kHz (ADR 0017)", () => {
    // miniDSP at 96 kHz: supports of 3,072 taps at 48 kHz become 6,144, past the 4,096 budget.
    setup(fx.minidspView);
    const budget = translate("ko", "calibrate.mimo.state.budget_over.rate", { taps: "6,144", budget: "4,096", rate: "96 kHz" });
    expect(must("calibrate.mimo.state").textContent).toContain(budget);
    // The mixed mode's 2,048 taps become 4,096, past 2,048 per channel: one warning line in the mode card.
    const over = must("calibrate.mode.fir_over");
    expect(over.closest("[data-ui='calibrate.settings.mode']")).not.toBeNull();
    expect(over.textContent).toBe(translate("ko", "calibrate.mode.fir_over.rate", { rate: "96 kHz", taps: "4,096", limit: "2,048", mode: "최소 지연" }));
    cleanupAll();
    // The same supports at 48 kHz fit, and the line names no rate.
    setup({ ...fx.minidspView, outputRate: 48000 });
    expect(must("calibrate.mimo.state").textContent).toContain(translate("ko", "calibrate.mimo.state.budget", { taps: "3,072", budget: "4,096" }));
    expect(ui("calibrate.mode.fir_over")).toBeNull();
    cleanupAll();
    // At 48 kHz a DSP with fewer taps than the mode still gets the warning, without a rate.
    setup({ ...fx.minidspView, outputRate: 48000, firTaps: 1024 });
    expect(must("calibrate.mode.fir_over").textContent).toBe(translate("ko", "calibrate.mode.fir_over", { taps: "2,048", limit: "1,024", mode: "최소 지연" }));
    cleanupAll();
    // A mode without FIR and an unknown DSP never warn.
    setup({ ...fx.minidspView, modeSpec: { ...fx.minidspView.modeSpec, fir_taps: 0, fir_taps_by_rate: [] } });
    expect(ui("calibrate.mode.fir_over")).toBeNull();
    cleanupAll();
    setup({ ...fx.minidspView, firTaps: 0 });
    expect(ui("calibrate.mode.fir_over")).toBeNull();
  });

  it("requires recovery from an unavailable explicit GPU while Automatic remains calculable", () => {
    const actions = setup(fx.requestedGpuUnavailableView);
    expect((must("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(true);
    expect((must("calibrate.compute.preference") as HTMLSelectElement).disabled).toBe(false);
    fireEvent.click(must("calibrate.mimo.compute"));
    expect(actions.computeMimo).not.toHaveBeenCalled();
    cleanupAll();
    setup(fx.runtimeMissingView);
    expect((must("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(false);
  });

  it("asks for a result and three positions before MIMO", () => {
    setup({ ...fx.emptyView, settings: { ...fx.emptyView.settings, mimo_on: true } });
    expect(must("calibrate.mimo.reason").textContent).toBe("'보정 계산'을 누르면 MIMO도 함께 계산합니다.");
    cleanupAll();
    setup({ ...fx.splView, positions: [1, 2] });
    const toggle = must("calibrate.mimo.on") as HTMLButtonElement;
    expect(toggle.disabled).toBe(true);
    expect(document.getElementById("calibrate.mimo.on-hint")?.textContent).toBe("측정 위치가 2곳입니다. MIMO는 3곳 이상 필요합니다.");
  });

  it("offers all four modes and shows the saved ultra delay at its own control", () => {
    const actions = setup(fx.splView);
    for (const mode of ["zero", "mixed", "linear", "ultra"]) expect(ui(`calibrate.mode.${mode}`)).not.toBeNull();
    fireEvent.click(must("calibrate.mode.ultra"));
    expect(actions.changeSetting).toHaveBeenCalledWith({ kind: "mode", mode: "ultra" });
    expect(ui("calibrate.verdict.notes")).not.toBeNull();
    cleanupAll();
    const ultraActions = setup(fx.ultraView);
    expect(ui("calibrate.mode.ultra")?.getAttribute("aria-checked")).toBe("true");
    expect(ui("calibrate.mode.ultra_ms")).not.toBeNull();
    commitNumber("calibrate.mode.ultra_ms", "150");
    expect(ultraActions.changeSetting).toHaveBeenCalledWith({ kind: "ultra_ms", ms: 150 });
  });

  it("runs the correction from the result card, beside what it computes from", () => {
    // Before a result: the plan sentence, then 보정 계산 right after it.
    let actions = setup(fx.emptyView);
    expect(must("calibrate.verdict.plan").textContent).toContain("9곳에서 측정한 값으로 보정합니다.");
    const compute = must("calibrate.compute") as HTMLButtonElement;
    expect(compute.textContent).toBe("보정 계산");
    expect(compute.disabled).toBe(false);
    fireEvent.click(compute);
    expect(actions.calibrate).toHaveBeenCalledOnce();
    cleanupAll();
    // No measurement: one sentence and nothing to press.
    setup({ ...fx.emptyView, positions: [] });
    expect(must("calibrate.verdict.plan").textContent).toBe("측정값이 없어 보정할 수 없습니다.");
    expect(ui("calibrate.compute")).toBeNull();
    cleanupAll();
    // While it runs: a spinner and what it corrects from, in place of the button.
    setup(fx.computingView);
    expect(must("calibrate.verdict.computing").textContent).toBe("9점 측정값을 기반으로 보정 중…");
    expect(must("calibrate.verdict.computing").querySelector(".ui-spinner")).not.toBeNull();
    expect(ui("calibrate.compute")).toBeNull();
    cleanupAll();
    // With a result: the figures, then 다시 측정하기 and 다시 보정하기 after them.
    actions = setup(fx.splView);
    const again = must("calibrate.compute") as HTMLButtonElement;
    expect(again.textContent).toBe("다시 보정하기");
    expect(again.closest(".calibrate-run")?.querySelector(".calibrate-stats")).not.toBeNull();
    fireEvent.click(again);
    expect(actions.calibrate).toHaveBeenCalledOnce();
    // Measuring again can change the result; correcting again cannot, so the emphasis is on the first.
    expect(must("calibrate.remeasure").className).toContain("ui-button--primary");
    expect(again.className).not.toContain("ui-button--primary");
    fireEvent.click(must("calibrate.remeasure"));
    expect(actions.goToMeasurements).toHaveBeenCalledOnce();
    // On a current result the way on to 내보내기 comes last, in the go colour.
    const onward = must("calibrate.export");
    expect(onward.textContent).toBe("보정값 내보내기");
    expect(onward.className).toContain("ui-button--go");
    // After 다시 보정하기 and MIMO 함께 계산, which wrap together.
    expect(onward.previousElementSibling).toBe(again.closest(".calibrate-run__compute"));
    expect(again.nextElementSibling).toBeNull();
    fireEvent.click(onward);
    expect(actions.goToExport).toHaveBeenCalledOnce();
    cleanupAll();
    // A stale result is not exported from here: 다시 보정하기 comes first.
    setup(fx.staleView);
    expect(ui("calibrate.export")).toBeNull();
    cleanupAll();
    // Another job of this screen runs: the button stays, off, and the header pill says why.
    setup(fx.runningMimoView);
    expect((must("calibrate.compute") as HTMLButtonElement).disabled).toBe(true);
    expect(must("calibrate.compute").getAttribute("aria-describedby")).toBe("frame.header.calibrate.status");
    cleanupAll();
    // A blocked step (a measurement runs) turns it off and points at the header's reason.
    renderWith(<CalibrateScreen view={{ ...fx.emptyView, measuring: true }} actions={mockActions()} />, { locale: "ko" });
    expect((must("calibrate.compute") as HTMLButtonElement).disabled).toBe(true);
    expect(must("calibrate.compute").getAttribute("aria-describedby")).toBe("frame.header.calibrate.blocked");
  });

  it("has a header with the running job or the stale result and no primary", () => {
    const idle = calibrateHeader(fx.splView, t);
    expect(idle.primary).toBeUndefined();
    expect(idle.status).toBeUndefined();
    renderWith(<>{calibrateHeader(fx.runningMimoView, t).status}</>);
    expect(must("calibrate.running").textContent).toBe("MIMO 계산 중");
    cleanupAll();
    renderWith(<>{calibrateHeader(fx.staleView, t).status}</>);
    expect(must("calibrate.stale").textContent).toBe("다시 계산 필요");
  });

  it("computes the step state like upstream: blocked without measurements or while measuring, done with a current result", () => {
    expect(calibrateStepState({ ...fx.emptyView, positions: [] })).toEqual({ status: "blocked", reason: "no_measurements" });
    expect(calibrateStepState({ ...fx.splView, measuring: true })).toEqual({ status: "blocked", reason: "measuring" });
    expect(calibrateStepState(fx.emptyView)).toEqual({ status: "ready" });
    expect(calibrateStepState(fx.staleView)).toEqual({ status: "ready" });
    expect(calibrateStepState(fx.splView)).toEqual({ status: "done" });
  });
});

/* ── MIMO 함께 계산 (P142) ──────────────────────────────────────────────── */

/** The screen with its settings held in state: changeSetting applies mimo_on, as the service's reply would. */
function SettingsHarness({ initial, actions }: { initial: CalibrateView; actions: MockActions }) {
  const [view, setView] = useState(initial);
  const changeSetting: CalibrateActions["changeSetting"] = async (edit) => {
    await actions.changeSetting(edit);
    if (edit.kind === "mimo_on") setView((v) => ({ ...v, settings: { ...v.settings, mimo_on: edit.on } }));
    return true;
  };
  return <CalibrateScreen view={view} actions={{ ...actions, changeSetting }} />;
}

describe("MIMO 함께 계산", () => {
  it("sits right before 보정 계산, names MIMO in the plan and switches mimo_on", () => {
    const actions = setup(fx.readyMimoView);
    const toggle = must("calibrate.run.mimo") as HTMLButtonElement;
    expect(toggle.getAttribute("role")).toBe("switch");
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    expect(toggle.disabled).toBe(false);
    expect(toggle.textContent).toBe("MIMO 함께 계산");
    expect(toggle.closest(".calibrate-run__mimo")?.nextElementSibling).toBe(must("calibrate.compute"));
    expect(toggle.closest("[data-ui='calibrate.verdict.plan']")).not.toBeNull();
    expect(ui("calibrate.run.mimo.help")).not.toBeNull();
    expect(must("calibrate.verdict.plan").querySelector("p")?.textContent).toBe("9곳에서 측정한 값으로 보정하고 MIMO를 함께 계산합니다.");
    fireEvent.click(toggle);
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "mimo_on", on: false });
    cleanupAll();
    // Off: the plan is the correction's alone.
    setup(fx.emptyView);
    expect(must("calibrate.run.mimo").getAttribute("aria-checked")).toBe("false");
    expect(must("calibrate.verdict.plan").querySelector("p")?.textContent).toBe("9곳에서 측정한 값으로 보정합니다.");
  });

  it("sits right before 다시 보정하기 after a result, after 다시 측정하기", () => {
    const actions = setup(fx.splView);
    const toggle = must("calibrate.run.mimo");
    const slot = toggle.closest(".calibrate-run__mimo");
    // One unit with the button it changes, after 다시 측정하기 (and XO 추천 포함, with subs).
    expect(slot?.previousElementSibling).toBe(must("calibrate.run.xo_rec_include").closest(".calibrate-run__xo"));
    expect(slot?.previousElementSibling?.previousElementSibling).toBeNull();
    expect(slot?.nextElementSibling).toBe(must("calibrate.compute"));
    expect(slot?.parentElement?.previousElementSibling).toBe(must("calibrate.remeasure"));
    expect(must("calibrate.compute").textContent).toBe("다시 보정하기");
    fireEvent.click(toggle);
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "mimo_on", on: true });
  });

  it("hides the per-position guard when MIMO is off or fewer than three positions are measured", () => {
    for (const view of [fx.splView, fx.readyMimoTwoView, fx.onePositionView]) {
      setup(view);
      expect(ui("calibrate.mimo.seat_guard")).toBeNull();
      cleanupAll();
    }
  });

  it("is off below three positions and says why on its own line, and 보정 계산 stays on", () => {
    const actions = setup(fx.readyMimoTwoView);
    const toggle = must("calibrate.run.mimo") as HTMLButtonElement;
    expect(toggle.disabled).toBe(true);
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    const hint = document.getElementById("calibrate.run.mimo-hint");
    expect(hint?.textContent).toBe("측정 위치 3곳 이상 필요");
    expect(hint?.closest(".calibrate-run__mimo")).toBe(toggle.closest(".calibrate-run__mimo"));
    // On its own line under the switch (user report, 2026-10-31), not at the end of it before 보정 계산.
    expect(hint?.previousElementSibling).toBe(toggle.closest(".ui-control-help-row"));
    expect(toggle.getAttribute("aria-describedby")).toContain("calibrate.run.mimo-hint");
    expect(must("calibrate.verdict.plan").querySelector("p")?.textContent).toBe("2곳에서 측정한 값으로 보정합니다.");
    fireEvent.click(toggle);
    expect(actions.changeSetting).not.toHaveBeenCalled();
    fireEvent.click(must("calibrate.compute"));
    expect(actions.calibrate).toHaveBeenCalledOnce();
    cleanupAll();
    // In English too, and after a result with one position.
    setup(fx.onePositionView, { locale: "en" });
    expect((must("calibrate.run.mimo") as HTMLButtonElement).disabled).toBe(true);
    expect(document.getElementById("calibrate.run.mimo-hint")?.textContent).toBe("Needs 3 or more positions");
  });

  it("is the MIMO card's switch: either one moves both", async () => {
    const actions = mockActions();
    renderWith(<SettingsHarness initial={fx.splView} actions={actions} />, { locale: "ko" });
    const run = () => must("calibrate.run.mimo").getAttribute("aria-checked");
    const card = () => must("calibrate.mimo.on").getAttribute("aria-checked");
    expect([run(), card()]).toEqual(["false", "false"]);
    await act(async () => { fireEvent.click(must("calibrate.run.mimo")); });
    expect([run(), card()]).toEqual(["true", "true"]);
    await act(async () => { fireEvent.click(must("calibrate.mimo.on")); });
    expect([run(), card()]).toEqual(["false", "false"]);
    expect(actions.changeSetting.mock.calls).toEqual([[{ kind: "mimo_on", on: true }], [{ kind: "mimo_on", on: false }]]);
  });

  it("keeps the controls' height while 보정 계산 runs when a switch gives its reason", () => {
    setup({ ...fx.readyMimoTwoView, running: "calibrate" });
    expect(must("calibrate.verdict.computing").className).toBe("calibrate-run__busy calibrate-run__busy--hint");
  });

  it("names MIMO in the busy line and the header pill while 보정 계산 computes it, in the controls' place", () => {
    setup(fx.computingMimoView);
    expect(must("calibrate.verdict.computing").textContent).toBe("9곳의 측정값으로 보정과 MIMO 계산 중…");
    expect(must("calibrate.verdict.computing").className).toBe("calibrate-run__busy");
    expect(ui("calibrate.run.mimo")).toBeNull();
    // The button (the MIMO card's compute device block shares its data-ui).
    expect(document.getElementById("calibrate.compute")).toBeNull();
    // The MIMO card's state line waits for the run.
    expect(ui("calibrate.mimo.state")).toBeNull();
    cleanupAll();
    renderWith(<>{calibrateHeader(fx.computingMimoView, t).status}</>);
    expect(must("calibrate.running").textContent).toBe("보정과 MIMO 계산 중");
    cleanupAll();
    renderWith(<>{calibrateHeader(fx.computingView, t).status}</>);
    expect(must("calibrate.running").textContent).toBe("보정 계산 중");
  });

  it("shows a MIMO failure after the correction in the MIMO card, with the result kept", () => {
    setup(fx.mimoFailedView);
    expect(ui("calibrate.verdict.failed")).toBeNull();
    expect(ui("calibrate.scorecard.card")).not.toBeNull();
    expect(must("calibrate.verdict.mimo").textContent).toContain("계산 실패");
    const failed = must("calibrate.mimo.failed");
    expect(failed.closest("[data-ui='calibrate.settings.mimo']")).not.toBeNull();
    expect(failed.querySelector(".ui-error__cause")?.textContent).toBe("MIMO 계산이 실패했습니다.");
    expect(failed.querySelector("details")?.textContent).toContain("MIMO support design produced nonfinite filters");
    expect(ui("calibrate.mimo.state")).toBeNull();
  });

  it("recomputes MIMO alone after a MIMO-only change, and asks for 다시 보정하기 when the correction changed", () => {
    const actions = setup(fx.mimoStaleView);
    const alone = must("calibrate.mimo.compute") as HTMLButtonElement;
    expect(alone.textContent).toBe("MIMO만 계산");
    expect(alone.disabled).toBe(false);
    expect(must("calibrate.mimo.state").textContent).toBe("MIMO를 계산한 뒤 MIMO 설정이나 보정 결과가 바뀌었습니다. 'MIMO만 계산'을 누르십시오.");
    fireEvent.click(alone);
    expect(actions.computeMimo).toHaveBeenCalledOnce();
    cleanupAll();
    setup(fx.mimoBehindCorrectionView);
    expect((must("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(true);
    expect(must("calibrate.mimo.state").textContent).toBe("보정 결과부터 다시 계산해야 합니다. '다시 보정하기'를 누르면 MIMO도 함께 계산합니다.");
  });
});

describe("MIMO on a reopened result (mimo-03)", () => {
  const reopened = (view: CalibrateView, results: Partial<CalibrateView["results"]> = {}): CalibrateView => ({
    ...view, results: { ...view.results, ...results, calibration: { ...view.results.calibration!, cached: true } },
  });
  const recalculate = "보정 결과부터 다시 계산해야 합니다. '다시 보정하기'를 누르면 MIMO도 함께 계산합니다.";

  it.each([
    ["stale", reopened(fx.mimoStaleView)],
    ["missing", reopened(fx.mimoStaleView, { mimo: null, mimo_export: "none" })],
  ] as const)("asks for 다시 보정하기 instead of MIMO만 계산 while MIMO is %s", (_, view) => {
    const actions = setup(view);
    const alone = must("calibrate.mimo.compute") as HTMLButtonElement;
    expect(alone.disabled).toBe(true);
    fireEvent.click(alone);
    expect(actions.computeMimo).not.toHaveBeenCalled();
    expect(must("calibrate.mimo.state").textContent).toBe(recalculate);
    expect(document.getElementById(alone.getAttribute("aria-describedby")!)?.textContent).toBe(recalculate);
  });

  it("keeps the figures of a current MIMO result and says why MIMO만 계산 is off", () => {
    setup(reopened(fx.mimoView));
    const alone = must("calibrate.mimo.compute") as HTMLButtonElement;
    expect(alone.disabled).toBe(true);
    expect(must("calibrate.mimo.state").textContent).toContain("IIR 서포트 24개");
    expect(document.getElementById(alone.getAttribute("aria-describedby")!)?.textContent).toBe("'MIMO만 계산'은 프로젝트를 연 뒤 보정을 계산해야 쓸 수 있습니다. '다시 보정하기'는 MIMO도 함께 계산합니다.");
  });
});

/* ── XO 추천 포함 and the stale recommendation (ADR 0028) ───────────────── */

describe("XO 추천 포함", () => {
  it("sits before MIMO 함께 계산 in the run and in the crossover card, on when the setting is missing, and switches xo_rec_include", () => {
    const actions = setup(fx.readyMimoView);
    const run = must("calibrate.run.xo_rec_include") as HTMLButtonElement;
    const card = must("calibrate.xo_rec_include") as HTMLButtonElement;
    expect(fx.readyMimoView.settings.xo_rec_include).toBeUndefined();
    expect([run.getAttribute("aria-checked"), card.getAttribute("aria-checked")]).toEqual(["true", "true"]);
    expect(run.textContent).toBe("XO 추천 포함");
    expect(run.closest(".calibrate-run__xo")?.nextElementSibling).toBe(must("calibrate.run.mimo").closest(".calibrate-run__mimo"));
    expect(card.closest("[data-ui='calibrate.settings.xo']")).not.toBeNull();
    expect(ui("calibrate.run.xo_rec_include.help")).not.toBeNull();
    fireEvent.click(run);
    fireEvent.click(card);
    expect(actions.changeSetting.mock.calls).toEqual([[{ kind: "xo_rec_include", on: false }], [{ kind: "xo_rec_include", on: false }]]);
    cleanupAll();
    // Off as stored: both off, and a click turns it on.
    const off = setup({ ...fx.splView, settings: { ...fx.splView.settings, xo_rec_include: false } });
    expect(must("calibrate.run.xo_rec_include").getAttribute("aria-checked")).toBe("false");
    fireEvent.click(must("calibrate.xo_rec_include"));
    expect(off.changeSetting).toHaveBeenLastCalledWith({ kind: "xo_rec_include", on: true });
  });

  it("is not drawn without subs", () => {
    setup(fx.noSubsView);
    expect(ui("calibrate.run.xo_rec_include")).toBeNull();
    expect(ui("calibrate.xo_rec_include")).toBeNull();
    expect(ui("calibrate.run.mimo")).not.toBeNull();
  });

  it("says under both switches that a manual XO edit turned it off, and only then", () => {
    setup(fx.xoRecManualOffView);
    for (const id of ["calibrate.run.xo_rec_include", "calibrate.xo_rec_include"]) {
      const hint = document.getElementById(`${id}-hint`);
      expect(hint?.textContent, id).toBe("XO를 직접 바꿔 꺼짐");
      expect(must(id).getAttribute("aria-describedby"), id).toContain(`${id}-hint`);
    }
    expect(document.getElementById("calibrate.run.xo_rec_include-hint")?.closest(".calibrate-run__xo")).not.toBeNull();
    cleanupAll();
    // Turned off by the user, or on again: no reason line.
    setup({ ...fx.xoRecManualOffView, xoRecTurnedOffByEdit: false });
    expect(document.getElementById("calibrate.run.xo_rec_include-hint")).toBeNull();
    cleanupAll();
    setup({ ...fx.xoRecManualOffView, settings: { ...fx.xoRecManualOffView.settings, xo_rec_include: true } });
    expect(document.getElementById("calibrate.xo_rec_include-hint")).toBeNull();
  });

  it("keeps a stale recommendation's values and says to recommend again", () => {
    setup(fx.xoRecStaleView);
    expect(must("calibrate.xo.recommended").textContent).toBe("추천 80 Hz");
    // The grid stays, quieter, with the warning under it.
    const grid = must("calibrate.xo.rec");
    expect(grid.tagName).toBe("TABLE");
    expect(grid.closest(".calibrate-xo-rec")?.className).toContain("calibrate-xo-rec--stale");
    const stale = must("calibrate.xo.rec_stale");
    expect(stale.textContent).toBe(translate("ko", "calibrate.xo.rec_stale"));
    expect(stale.className).toContain("calibrate-hint--warning");
    expect(grid.compareDocumentPosition(stale) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    cleanupAll();
    setup(fx.splView);
    expect(ui("calibrate.xo.rec_stale")).toBeNull();
    expect(must("calibrate.xo.rec").closest(".calibrate-xo-rec")?.className).not.toContain("--stale");
  });
});

/* ── XO recommendation grid ─────────────────────────────────────────────── */

describe("XO recommendation grid", () => {
  const cellOf = (group: string, hz: number) => must(`calibrate.xo.rec.${group}.${hz}`);
  const rowOf = (group: string) => must("calibrate.xo.rec").querySelector<HTMLElement>(`tr[data-group="${group}"]`)!;
  const frontScores = () => fx.splView.xoRecommendation!.table[0]!.rows;

  it("compares every candidate of every group in a table: a caption, column and row headers, each score as a number and a bar", () => {
    setup(fx.splView);
    const table = must("calibrate.xo.rec");
    expect(table.querySelector("caption")?.textContent).toContain(translate("ko", "calibrate.xo.rec.caption"));
    const heads = [...table.querySelectorAll("thead th")];
    expect(heads.map((th) => th.textContent)).toEqual(["그룹", "60 Hz", "80 Hz", "100 Hz", "120 Hz"]);
    expect(heads.every((th) => th.getAttribute("scope") === "col")).toBe(true);
    const rows = [...table.querySelectorAll("tbody tr")];
    expect(rows.map((tr) => tr.querySelector('th[scope="row"]')?.textContent)).toEqual(["프론트", "센터", "서라운드", "백", "탑"]);
    expect([...rowOf("프론트").querySelectorAll(".calibrate-xo-rec__score")].map((n) => n.textContent)).toEqual(frontScores().map((row) => row.score.toFixed(1)));
    // The bar is scaled within the row: the best fills it, the lowest keeps a sliver.
    const widths = [...rowOf("프론트").querySelectorAll<HTMLElement>(".calibrate-xo-rec__fill")].map((n) => parseFloat(n.style.width));
    expect(Math.max(...widths)).toBe(100);
    expect(Math.min(...widths)).toBe(12);
    expect(table.textContent).not.toContain("·");
  });

  it("marks the recommended cell with the accent and the word, and a group on it as one pressed cell, not two marks", () => {
    setup(fx.splView);
    const best = cellOf("프론트", 80);
    expect(best.className).toContain("calibrate-xo-rec__cell--best");
    expect(best.getAttribute("aria-pressed")).toBe("true");
    expect(best.querySelectorAll(".calibrate-xo-rec__mark")).toHaveLength(1);
    expect(best.querySelector(".calibrate-xo-rec__mark")?.textContent).toBe("추천");
    expect(best.getAttribute("aria-label")).toBe(`프론트 80 Hz, 점수 ${frontScores()[1]!.score.toFixed(1)}, 추천, 현재`);
    expect(cellOf("프론트", 100).getAttribute("aria-pressed")).toBe("false");
    expect(cellOf("프론트", 100).querySelector(".calibrate-xo-rec__mark")).toBeNull();
    // The metrics behind a score ride on the cell as its description.
    const tip = document.getElementById(cellOf("프론트", 100).getAttribute("aria-describedby")!.split(" ").at(-1)!);
    expect(tip?.textContent).toContain("평탄도");
    expect(tip?.textContent).toContain("GD 폭");
    expect(tip?.textContent).toContain("후기 에너지");
    // Every group on its recommendation: no apply button.
    expect(ui("calibrate.xo.rec.apply")).toBeNull();
    // The group chosen above is the highlighted row.
    expect(rowOf("프론트").className).toContain("calibrate-xo-rec__row--selected");
    expect(rowOf("센터").className).not.toContain("--selected");
  });

  it("presses another chosen candidate with the word 현재 and offers 추천값 적용 as a secondary action", () => {
    const actions = setup(fx.xoRecOtherCandidateView);
    const current = cellOf("프론트", 100);
    expect(current.getAttribute("aria-pressed")).toBe("true");
    expect(current.querySelector(".calibrate-xo-rec__mark")?.textContent).toBe("현재");
    expect(cellOf("프론트", 80).getAttribute("aria-pressed")).toBe("false");
    expect(cellOf("프론트", 80).querySelector(".calibrate-xo-rec__mark")?.textContent).toBe("추천");
    const apply = must("calibrate.xo.rec.apply");
    expect(apply.textContent).toBe("추천값 적용");
    expect(apply.className).not.toContain("primary");
    fireEvent.click(apply);
    expect(actions.applyXoRecommendation).toHaveBeenCalledOnce();
  });

  it("names a crossover typed in between the candidates at the row's end", () => {
    setup(fx.xoRecManualOffView);
    const heads = [...must("calibrate.xo.rec").querySelectorAll("thead th")].map((th) => th.textContent);
    expect(heads.at(-1)).toBe("현재");
    expect(rowOf("프론트").querySelector(".calibrate-xo-rec__off")?.textContent).toBe("90 Hz");
    expect(rowOf("센터").querySelector(".calibrate-xo-rec__off")?.textContent).toBe("");
    expect([...rowOf("프론트").querySelectorAll("button")].every((cell) => cell.getAttribute("aria-pressed") === "false")).toBe(true);
    expect(ui("calibrate.xo.rec.apply")).not.toBeNull();
  });

  it("sets a group's crossover from its cell, the recommended one included", () => {
    const actions = setup(fx.xoRecOtherCandidateView);
    fireEvent.click(cellOf("센터", 120));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo", group: "센터", hz: 120 });
    fireEvent.click(cellOf("프론트", 80));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo", group: "프론트", hz: 80 });
  });

  it("waits while a job runs: the cells and 추천값 적용 are off; hidden while recommending", () => {
    setup({ ...fx.xoRecOtherCandidateView, running: "calibrate" });
    expect((must("calibrate.xo.rec.apply") as HTMLButtonElement).disabled).toBe(true);
    expect((cellOf("센터", 120) as HTMLButtonElement).disabled).toBe(true);
    cleanupAll();
    setup({ ...fx.xoRecOtherCandidateView, running: "recommend_xo" });
    expect(ui("calibrate.xo.rec")).toBeNull();
    expect(ui("calibrate.xo.rec.apply")).toBeNull();
  });

  it("falls back to the stored values after a reopen: the same rows, the value a button only where it differs", () => {
    const actions = setup(fx.xoRecReopenedView);
    const table = must("calibrate.xo.rec");
    expect(table.querySelector("caption")?.textContent).toBe(translate("ko", "calibrate.xo.rec.caption.values"));
    expect([...table.querySelectorAll("thead th")].map((th) => th.textContent)).toEqual(["그룹", "추천", "현재"]);
    expect([...table.querySelectorAll("tbody th")].map((th) => th.textContent)).toEqual(["프론트", "센터", "서라운드", "백", "탑"]);
    expect(table.querySelectorAll("button")).toHaveLength(1);
    expect(rowOf("프론트").querySelector(".calibrate-xo-rec__off")?.textContent).toBe("90 Hz");
    expect(rowOf("센터").querySelector(".calibrate-xo-rec__mark")?.textContent).toBe("현재");
    expect(table.textContent).not.toMatch(/[·()]/);
    fireEvent.click(cellOf("프론트", 80));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "xo", group: "프론트", hz: 80 });
    expect(ui("calibrate.xo.rec.apply")).not.toBeNull();
  });

  it("drops the manual-edit line once every recommended group is back on its value", () => {
    setup({ ...fx.xoRecManualOffView, settings: { ...fx.xoRecManualOffView.settings, xo: fx.xoRecManualOffView.settings.xo_rec } });
    for (const id of ["calibrate.run.xo_rec_include", "calibrate.xo_rec_include"]) {
      expect(document.getElementById(`${id}-hint`), id).toBeNull();
      expect(must(id).getAttribute("aria-checked"), id).toBe("false");
    }
    expect(ui("calibrate.xo.rec.apply")).toBeNull();
  });
});

/* ── Scorecard: late bass and MIMO (P110) ───────────────────────────────── */

/** What the screen reader hears in each figure cell of a scorecard row (the channel cell left out). */
function heard(table: string, role: string): string[] {
  const row = must(table).querySelector<HTMLElement>(`[data-row="${role}"]`);
  if (!row) throw new Error(`no row ${role} in ${table}`);
  return [...row.querySelectorAll("td")].slice(1).map((cell) => cell.querySelector(".visually-hidden")?.textContent ?? "");
}

describe("scorecard after MIMO", () => {
  // Before and after are the recorded calculation's figures; the MIMO ones are the fixture's, drawn on them.
  it("shows before → after → MIMO in all three figures with a current MIMO result, and a key that names the third", () => {
    setup(fx.mimoView);
    expect(heard("calibrate.scorecard", "L")).toEqual([
      "보정 전 14, 보정 후 91, MIMO 후 95",
      "보정 전 39.7, 보정 후 51.8, MIMO 후 44.0",
      "보정 전 −0.7, 보정 후 −13.9, MIMO 후 −16.4",
    ]);
    expect(heard("calibrate.scorecard", "R")[2]).toBe("보정 전 −0.7, 보정 후 −14.1, MIMO 후 −16.6");
    // The arrows and the MIMO mark are for the eye; the third value carries the MIMO curve's mark.
    const cell = must("calibrate.scorecard").querySelector('[data-row="C"]')!.querySelectorAll("td")[1]!;
    expect(cell.querySelector('[aria-hidden="true"]')?.textContent).toBe("22 → 77→ 83");
    expect(cell.querySelector(".calibrate-mimo")?.textContent).toBe("83");
    expect(must("calibrate.scorecard.key").textContent).toBe("보정 전 → 보정 후 → MIMO 후");
    expect(must("calibrate.scorecard.key").querySelector(".calibrate-mimo")?.textContent).toBe("MIMO 후");
    expect(must("calibrate.scorecard").querySelector("caption")?.textContent).toContain("MIMO 후");
    cleanupAll();
    setup(fx.mimoView, { locale: "en" });
    expect(heard("calibrate.scorecard", "L")[0]).toBe("Before 14, after 91, after MIMO 95");
    expect(must("calibrate.scorecard.key").textContent).toBe("Before → After → After MIMO");
  });

  it("keeps two values and does not mention MIMO when the MIMO result is stale or absent", () => {
    for (const view of [fx.mimoStaleView, fx.splView, { ...fx.mimoView, results: { ...fx.mimoView.results, mimo_export: "off" as const, mimo_shown: false } }]) {
      setup(view);
      expect(heard("calibrate.scorecard", "L")).toEqual(["보정 전 14, 보정 후 91", "보정 전 39.7, 보정 후 51.8", "보정 전 −0.7, 보정 후 −13.9"]);
      const card = must("calibrate.scorecard.card");
      expect(card.textContent).not.toContain("MIMO");
      expect(card.querySelector(".calibrate-mimo")).toBeNull();
      expect(ui("calibrate.scorecard.key")).toBeNull();
      cleanupAll();
    }
  });

  it("keeps 낮은 순 on the share after correction, not after MIMO", () => {
    setup(fx.mimoView);
    fireEvent.click(must("calibrate.scorecard.sort"));
    const order = [...must("calibrate.scorecard").querySelectorAll<HTMLElement>("tbody tr")].map((row) => row.dataset.row);
    // After correction Lb 69 < Ls 75 < C 77; after MIMO the order would change.
    expect(order.slice(0, 3)).toEqual(["Lb", "Ls", "C"]);
  });

  it("adds the 늦은 저음 column at the main position, explained once under the table", () => {
    setup(fx.splView);
    const heads = [...must("calibrate.scorecard").querySelectorAll("th[scope=col]")].map((th) => th.textContent);
    expect(heads[3]).toBe("늦은 저음 (dB)20–150 Hz");
    expect(heard("calibrate.scorecard", "C")[2]).toBe("보정 전 −0.8, 보정 후 −12.4");
    expect(must("calibrate.scorecard.late").textContent).toContain("낮을수록 울림이 짧습니다.");
    cleanupAll();
    // A channel without an entry has an empty cell; without any entry there is no column.
    const calibration = fx.splView.results.calibration!;
    setup({ ...fx.splView, results: { ...fx.splView.results, calibration: { ...calibration, late_energy: calibration.late_energy.filter((e) => e.role !== "C") } } });
    const empty = must("calibrate.scorecard").querySelector('[data-row="C"]')!.querySelectorAll("td")[3]!;
    expect(empty.textContent).toBe("");
    cleanupAll();
    setup({ ...fx.splView, results: { ...fx.splView.results, calibration: { ...calibration, late_energy: [] } } });
    expect(must("calibrate.scorecard").querySelectorAll("th[scope=col]")).toHaveLength(3);
    expect(ui("calibrate.scorecard.late")).toBeNull();
    expect(ui("calibrate.scorecard.positions")).toBeNull();
  });

  it("lists the late bass by position, collapsed, only with more than one position, the main position marked", () => {
    setup(fx.mimoView);
    const details = must("calibrate.scorecard.positions") as HTMLDetailsElement;
    expect(details.open).toBe(false);
    expect(details.querySelector("summary")?.textContent).toBe("위치별 늦은 저음");
    const heads = [...must("calibrate.scorecard.positions.table").querySelectorAll("th[scope=col]")].map((th) => th.textContent);
    // The recorded calculation's nine positions.
    expect(heads).toEqual(["채널", "위치 1기준", ...[2, 3, 4, 5, 6, 7, 8, 9].map((position) => `위치 ${position}`)]);
    // Rows in main_roles order; each position before → after → MIMO.
    const rows = [...must("calibrate.scorecard.positions.table").querySelectorAll<HTMLElement>("tbody tr")].map((row) => row.dataset.row);
    expect(rows).toEqual(fx.mimoView.results.calibration!.main_roles);
    expect(heard("calibrate.scorecard.positions.table", "L")).toEqual(Array(9).fill("보정 전 −0.7, 보정 후 −13.9, MIMO 후 −16.4"));
    cleanupAll();
    setup(fx.mimoStaleView);
    expect(heard("calibrate.scorecard.positions.table", "L")[1]).toBe("보정 전 −0.7, 보정 후 −13.9");
    cleanupAll();
    setup(fx.onePositionView);
    expect(ui("calibrate.scorecard.card")).not.toBeNull();
    expect(ui("calibrate.scorecard.positions")).toBeNull();
  });

  it("opens the positions from the start when asked (gallery), the way a click does", async () => {
    setup(fx.mimoView, { initial: { latePositions: true } });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    expect((must("calibrate.scorecard.positions") as HTMLDetailsElement).open).toBe(true);
    // The channel table's height was kept before it opened.
    expect(document.querySelector<HTMLElement>(".calibrate-scorecard__main")!.style.getPropertyValue("--calibrate-score-main-h")).toMatch(/px$/);
  });
});

/* ── RC upper limit basis (ADR 0021, P140) ──────────────────────────────── */

const checked = (id: string) => must(id).getAttribute("aria-checked") === "true";
const basisHint = () => document.getElementById("calibrate.range.basis-hint")?.textContent ?? null;

describe("RC upper limit basis and display", () => {
  it("restores all four upper-limit bases in the range card body and submits upperEdits cleanly", async () => {
    let actions = setup(fx.rangeViews.strict);
    expect(must("calibrate.range.basis").closest(".ui-advanced")).toBeNull();
    expect(checked("calibrate.range.basis.strict")).toBe(true);
    fireEvent.click(must("calibrate.range.basis.lenient"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi_basis", basis: "lenient" });
    fireEvent.click(must("calibrate.range.basis.agreement"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi_basis", basis: "agreement" });
    // 직접 입력 starts from the limit in force, the recorded RC line's 500 Hz.
    fireEvent.click(must("calibrate.range.basis.manual"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi", hz: 500 });
    // The current choice sends nothing.
    actions.changeSetting.mockClear();
    fireEvent.click(must("calibrate.range.basis.strict"));
    expect(actions.changeSetting).not.toHaveBeenCalled();
    cleanupAll();
    // 직접 입력: sends the entered frequency, and switching back to an automatic basis stores basis then clears rc_hi.
    actions = setup({ ...fx.rangeViews.manual, settings: { ...fx.rangeViews.manual.settings, rc_hi_basis: "lenient" } });
    expect(checked("calibrate.range.basis.manual")).toBe(true);
    commitNumber("calibrate.range.upper", "400");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi", hz: 400 });
    actions.changeSetting.mockClear();
    await act(async () => {
      fireEvent.click(must("calibrate.range.basis.strict"));
    });
    expect(actions.changeSetting.mock.calls).toEqual([[{ kind: "rc_hi_basis", basis: "strict" }], [{ kind: "rc_hi", hz: null }]]);
  });

  it("keeps room volume and dimensions in the body for Schroeder bases and moves only transition under 고급", () => {
    const actions = setup(fx.rangeViews.strict, { initial: { rangeAdvanced: true } });
    for (const id of ["calibrate.range.volume", "calibrate.range.dims.w"]) expect(ui(id), id).not.toBeNull();
    expect(ui("calibrate.range.upper")).toBeNull();
    expect(must("calibrate.range.transition").closest(".ui-advanced")).not.toBeNull();
    expect(checked("calibrate.range.transition.1")).toBe(true);
    expect(must("calibrate.range.transition").textContent).toBe("×1×2×4");
    fireEvent.click(must("calibrate.range.transition.2"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi_transition", factor: 2 });
    fireEvent.click(must("calibrate.range.transition.4"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi_transition", factor: 4 });
    cleanupAll();
    setup(fx.rangeViews.strictTimes2, { initial: { rangeAdvanced: true } });
    expect(ui("calibrate.range.transition")).not.toBeNull();
    expect(checked("calibrate.range.transition.2")).toBe(true);
    cleanupAll();
    setup(fx.rangeViews.lenient, { initial: { rangeAdvanced: true } });
    expect(ui("calibrate.range.transition")).not.toBeNull();
    cleanupAll();
    setup(fx.rangeViews.strictTimes4, { initial: { rangeAdvanced: true } });
    expect(checked("calibrate.range.transition.4")).toBe(true);
    cleanupAll();
    for (const view of [fx.rangeViews.agreement, fx.rangeViews.manual]) {
      setup(view, { initial: { rangeAdvanced: true } });
      expect(ui("calibrate.range.transition")).not.toBeNull();
      for (const factor of ["1", "2", "4"]) {
        expect((must(`calibrate.range.transition.${factor}`) as HTMLButtonElement).disabled, factor).toBe(true);
      }
      expect(ui("calibrate.range.volume")).toBeNull();
      cleanupAll();
    }
    setup(fx.rangeViews.manual);
    expect(ui("calibrate.range.upper")).not.toBeNull();
    cleanupAll();
    setup(fx.rangeViews.agreement);
    expect(ui("calibrate.range.agreement")).not.toBeNull();
    expect(must("calibrate.range.agreement.positions").textContent).toBe("측정 위치 9곳");
    expect(must("calibrate.range.agreement").textContent).toContain(t("calibrate.range.agreement.note"));
  });

  it("renders only the selected basis panel without inert panels", () => {
    const panels = () => [...document.querySelectorAll(".calibrate-upper > .calibrate-upper__panel")].map((panel) => panel.getAttribute("data-ui"));
    const assertNoInertPanel = () => expect(document.querySelector(".calibrate-upper [inert]")).toBeNull();
    setup(fx.rangeViews.strict);
    expect(panels()).toEqual(["calibrate.range.schroeder"]);
    expect(ui("calibrate.range.agreement")).toBeNull();
    expect(ui("calibrate.range.manual")).toBeNull();
    expect(ui("calibrate.range.volume_warning")).not.toBeNull();
    assertNoInertPanel();
    cleanupAll();

    setup(fx.rangeViews.strictWithVolume);
    expect(panels()).toEqual(["calibrate.range.schroeder"]);
    expect(ui("calibrate.range.volume_warning")).toBeNull();
    expect(document.querySelector(".calibrate-rc-upper__strip-warn")).toBeNull();
    assertNoInertPanel();
    cleanupAll();

    setup(fx.rangeViews.agreement);
    expect(panels()).toEqual(["calibrate.range.agreement"]);
    expect(ui("calibrate.range.schroeder")).toBeNull();
    expect(ui("calibrate.range.manual")).toBeNull();
    assertNoInertPanel();
    cleanupAll();

    setup(fx.rangeViews.manual);
    expect(panels()).toEqual(["calibrate.range.manual"]);
    expect(ui("calibrate.range.schroeder")).toBeNull();
    expect(ui("calibrate.range.agreement")).toBeNull();
    assertNoInertPanel();
  });

  it("turns agreement off below three measured positions with the reason, and warns in the body when short agreement is selected", () => {
    setup(fx.rangeViews.agreementUnavailable);
    expect((must("calibrate.range.basis.agreement") as HTMLButtonElement).disabled).toBe(true);
    expect(basisHint()).toBe("측정 위치가 2곳입니다. 측정 위치 일치도는 3곳 이상 필요합니다.");
    expect(must("calibrate.range.basis").getAttribute("aria-describedby")).toContain("calibrate.range.basis-hint");
    cleanupAll();
    // Chosen before a position was cleared: shows disabled styling (aria-disabled) while remaining keyboard-escapable without opening 고급.
    const actions = setup(fx.rangeViews.agreementShort);
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("false");
    const chosen = must("calibrate.range.basis.agreement") as HTMLButtonElement;
    expect(chosen.disabled).toBe(false);
    expect(chosen.getAttribute("aria-checked")).toBe("true");
    expect(chosen.getAttribute("aria-disabled")).toBe("true");
    expect(chosen.className).toContain("ui-segmented__option--disabled");
    expect(chosen.tabIndex).toBe(0);
    expect(basisHint()).toBe("측정 위치가 2곳이라 측정 위치 일치도로는 보정을 계산할 수 없습니다. 위치를 3곳 이상 측정하거나 다른 기준을 고르십시오.");
    fireEvent.click(chosen);
    expect(actions.changeSetting).not.toHaveBeenCalled();
    fireEvent.keyDown(chosen, { key: "ArrowLeft" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi_basis", basis: "lenient" });
    fireEvent.keyDown(chosen, { key: "ArrowRight" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi", hz: 500 });
    fireEvent.click(must("calibrate.range.basis.strict"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi_basis", basis: "strict" });
    cleanupAll();
    // Three or more positions: on, and no reason.
    setup(fx.rangeViews.strict);
    expect((must("calibrate.range.basis.agreement") as HTMLButtonElement).disabled).toBe(false);
    expect(basisHint()).toBeNull();
    cleanupAll();
    setup(fx.rangeViews.agreementUnavailable, { locale: "en" });
    expect(basisHint()).toBe("Measured positions: 2. Position agreement needs 3 or more.");
  });

  it("renders dedicated RC upper-limit display with warning state only for Schroeder without room volume, and never shows basis name in the box", () => {
    // 1) Schroeder without room volume -> warning box, 500 Hz, no 기본값 tag (the warning says what is wrong), warning border on volume, missing-volume prompt.
    setup(fx.rangeViews.strict);
    const warnBox = must("calibrate.range.upper_display");
    expect(warnBox.className).toContain("calibrate-rc-upper--warning");
    expect(must("calibrate.range.upper_display.value").textContent).toBe("500 Hz");
    expect(ui("calibrate.range.upper_display.default")).toBeNull();
    expect(warnBox.textContent).not.toContain("기본값");
    expect(warnBox.textContent).toContain("방 부피나 방 크기를 입력하십시오.");
    expect(warnBox.textContent).not.toContain("엄격한 슈뢰더");
    expect(warnBox.textContent).not.toContain("자동");
    expect(must("calibrate.range.volume").closest(".ui-number")?.className).toContain("ui-number--warning");
    expect(must("calibrate.range.volume_warning").textContent).toContain("방 부피나 방 크기를 입력하십시오.");
    fireEvent.click(must("calibrate.range.upper_display.help"));
    expect(document.getElementById("calibrate.range.upper_display.help-content")?.textContent).toBe(
      "방 부피를 입력하지 않아 500 Hz를 씁니다. 방 부피를 넣으면 슈뢰더 주파수로 정합니다.",
    );
    cleanupAll();

    // 2) Schroeder with room volume -> neutral box, 154 Hz, no 기본값 tag, no warning border.
    setup(fx.rangeViews.strictWithVolume);
    const okBox = must("calibrate.range.upper_display");
    expect(okBox.className).not.toContain("calibrate-rc-upper--warning");
    expect(must("calibrate.range.upper_display.value").textContent).toBe("154 Hz");
    expect(ui("calibrate.range.upper_display.default")).toBeNull();
    expect(ui("calibrate.range.volume_warning")).toBeNull();
    expect(must("calibrate.range.volume").closest(".ui-number")?.className).not.toContain("ui-number--warning");
    expect(okBox.textContent).not.toContain("엄격한 슈뢰더");
    fireEvent.click(must("calibrate.range.upper_display.help"));
    expect(document.getElementById("calibrate.range.upper_display.help-content")?.textContent).toBe(
      "방 부피와 중역 잔향으로 구한 슈뢰더 주파수입니다.",
    );
    cleanupAll();

    // 3) Schroeder with room volume before calibration -> "—", no warning.
    setup({ ...fx.emptyView, settings: { ...fx.emptyView.settings, room_volume_m3: 42 } });
    expect(must("calibrate.range.upper_display").className).not.toContain("calibrate-rc-upper--warning");
    expect(must("calibrate.range.upper_display.value").textContent).toBe("—");
    expect(ui("calibrate.range.upper_display.default")).toBeNull();
    cleanupAll();

    // 4) Agreement & manual NEVER show warning state, even when room_volume_m3 is null.
    setup(fx.rangeViews.agreement);
    expect(must("calibrate.range.upper_display").className).not.toContain("calibrate-rc-upper--warning");
    expect(must("calibrate.range.upper_display.value").textContent).toBe("2,000 Hz");
    expect(ui("calibrate.range.upper_display.default")).toBeNull();
    expect(ui("calibrate.range.volume_warning")).toBeNull();
    cleanupAll();

    setup(fx.rangeViews.manual);
    expect(must("calibrate.range.upper_display").className).not.toContain("calibrate-rc-upper--warning");
    expect(must("calibrate.range.upper_display.value").textContent).toBe("500 Hz");
    expect(ui("calibrate.range.upper_display.default")).toBeNull();
    expect(ui("calibrate.range.volume_warning")).toBeNull();
    fireEvent.click(must("calibrate.range.upper_display.help"));
    expect(document.getElementById("calibrate.range.upper_display.help-content")?.textContent).toBe(
      "직접 입력한 보정 상한입니다.",
    );
    cleanupAll();

    // 5) English locale copy for warning box and tooltip.
    setup(fx.rangeViews.strict, { locale: "en" });
    expect(ui("calibrate.range.upper_display.default")).toBeNull();
    expect(must("calibrate.range.upper_display").textContent).not.toContain("Default");
    expect(must("calibrate.range.volume_warning").textContent).toContain("Enter the room volume or room dimensions.");
    fireEvent.click(must("calibrate.range.upper_display.help"));
    expect(document.getElementById("calibrate.range.upper_display.help-content")?.textContent).toBe(
      "Uses 500 Hz because no room volume was entered. Enter a room volume to calculate the Schroeder frequency.",
    );
    cleanupAll();

    // 6) Stale result keeps the last calculated upper limit with '다시 계산 필요' / 'Recalculate' + tooltip note and hands off that Hz to manual,
    //    while mismatched transition factor or basis still hides as "—".
    const withStaleCap: CalibrateView = {
      ...fx.rangeViews.strictWithVolume,
      lines: {
        ...fx.rangeViews.strictWithVolume.lines,
        stale: true,
        rc: [{ code: "rc_auto_cap", params: { hz: "500" } }],
      },
    };
    const staleActions = setup(withStaleCap);
    expect(must("calibrate.range.upper_display.value").textContent).toBe("154 Hz");
    expect(must("calibrate.range.upper_display.stale").textContent).toBe("다시 계산 필요");
    fireEvent.click(must("calibrate.range.upper_display.help"));
    const staleHelp = document.getElementById("calibrate.range.upper_display.help-content")?.textContent ?? "";
    expect(staleHelp).toContain("방 부피와 중역 잔향으로 구한 슈뢰더 주파수입니다.");
    expect(staleHelp).toContain("마지막으로 계산한 상한입니다. 설정이 바뀌었으므로 다시 계산해야 현재 설정에 맞는 값이 반영됩니다.");
    // Switching to manual from stale strictWithVolume starts from 154 Hz, NOT 500 Hz.
    fireEvent.click(must("calibrate.range.basis.manual"));
    expect(staleActions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_hi", hz: 154 });
    cleanupAll();

    // English stale label & tooltip.
    setup(withStaleCap, { locale: "en" });
    expect(must("calibrate.range.upper_display.value").textContent).toBe("154 Hz");
    expect(must("calibrate.range.upper_display.stale").textContent).toBe("Recalculate");
    fireEvent.click(must("calibrate.range.upper_display.help"));
    expect(document.getElementById("calibrate.range.upper_display.help-content")?.textContent).toContain(
      "Last calculated upper limit. Settings changed; recalculate to update it for the current settings.",
    );
    cleanupAll();

    // Calibration stale flag keeps last calculated Hz for strict, lenient, and agreement.
    setup({
      ...fx.rangeViews.strictWithVolume,
      results: { ...fx.rangeViews.strictWithVolume.results, calibration: { ...fx.rangeViews.strictWithVolume.results.calibration!, stale: true } },
    });
    expect(must("calibrate.range.upper_display.value").textContent).toBe("154 Hz");
    expect(must("calibrate.range.upper_display.stale").textContent).toBe("다시 계산 필요");
    cleanupAll();

    setup({
      ...fx.rangeViews.strictWithVolume,
      settings: { ...fx.rangeViews.strictWithVolume.settings, rc_hi_basis: "lenient" },
      lines: {
        ...fx.rangeViews.strictWithVolume.lines,
        stale: true,
        rc_limit: {
          kind: "note",
          note: { code: "rc_limit", hz: 200, auto: true, schroeder_hz: null, basis: "lenient", factor: 1, band_hz: 200, band_t60_s: 0.5, positions: null },
        },
      },
    });
    expect(must("calibrate.range.upper_display.value").textContent).toBe("200 Hz");
    expect(must("calibrate.range.upper_display.stale").textContent).toBe("다시 계산 필요");
    cleanupAll();

    setup({
      ...fx.rangeViews.agreement,
      lines: { ...fx.rangeViews.agreement.lines, stale: true },
    });
    expect(must("calibrate.range.upper_display.value").textContent).toBe("2,000 Hz");
    expect(must("calibrate.range.upper_display.stale").textContent).toBe("다시 계산 필요");
    cleanupAll();

    // Mismatched transition factor or basis still hides as "—" with no stale tag.
    setup({
      ...fx.rangeViews.strictWithVolume,
      lines: { ...fx.rangeViews.strictWithVolume.lines, stale: true },
      settings: { ...fx.rangeViews.strictWithVolume.settings, rc_hi_transition: 2 },
    });
    expect(must("calibrate.range.upper_display.value").textContent).toBe("—");
    expect(ui("calibrate.range.upper_display.stale")).toBeNull();
    cleanupAll();

    // Legacy auto ceiling only matches strict ×1, not lenient or ×2.
    setup({
      ...fx.rangeViews.strictWithVolume,
      lines: { ...fx.rangeViews.strictWithVolume.lines, stale: true, rc_limit: { kind: "legacy", hz: 180, auto: true, schroeder_hz: 180 } },
    });
    expect(must("calibrate.range.upper_display.value").textContent).toBe("180 Hz");
    expect(must("calibrate.range.upper_display.stale").textContent).toBe("다시 계산 필요");
    cleanupAll();
    setup({
      ...fx.rangeViews.strictWithVolume,
      settings: { ...fx.rangeViews.strictWithVolume.settings, rc_hi_transition: 2 },
      lines: { ...fx.rangeViews.strictWithVolume.lines, stale: true, rc_limit: { kind: "legacy", hz: 180, auto: true, schroeder_hz: 180 } },
    });
    expect(must("calibrate.range.upper_display.value").textContent).toBe("—");
    expect(ui("calibrate.range.upper_display.stale")).toBeNull();
    cleanupAll();

    // 7) Lenient with schroeder_hz: null and band_hz: 200 displays 200 Hz (not "—").
    setup({
      ...fx.rangeViews.strictWithVolume,
      settings: { ...fx.rangeViews.strictWithVolume.settings, rc_hi_basis: "lenient" },
      lines: {
        ...fx.rangeViews.strictWithVolume.lines,
        rc_limit: {
          kind: "note",
          note: { code: "rc_limit", hz: 200, auto: true, schroeder_hz: null, basis: "lenient", factor: 1, band_hz: 200, band_t60_s: 0.5, positions: null },
        },
      },
    });
    expect(must("calibrate.range.upper_display.value").textContent).toBe("200 Hz");
    expect(ui("calibrate.range.upper_display.default")).toBeNull();
    cleanupAll();

    // 8) Schroeder with room volume + schroeder_hz: null & band_hz: null (RT60 failed) displays 500 Hz WITHOUT missing-volume warning; the help says why.
    setup({
      ...fx.rangeViews.strictWithVolume,
      lines: {
        ...fx.rangeViews.strictWithVolume.lines,
        rc_limit: {
          kind: "note",
          note: { code: "rc_limit", hz: 500, auto: true, schroeder_hz: null, basis: "strict", factor: 1, band_hz: null, band_t60_s: null, positions: null },
        },
      },
    });
    expect(must("calibrate.range.upper_display").className).not.toContain("calibrate-rc-upper--warning");
    expect(must("calibrate.range.upper_display.value").textContent).toBe("500 Hz");
    expect(ui("calibrate.range.upper_display.default")).toBeNull();
    // The fallback is abnormal, so it is said on the display itself, not only in the tooltip.
    expect(must("calibrate.range.upper_display.fallback").textContent).toBe("잔향 시간 없음");
    expect(ui("calibrate.range.volume_warning")).toBeNull();
    expect(must("calibrate.range.volume").closest(".ui-number")?.className).not.toContain("ui-number--warning");
    fireEvent.click(must("calibrate.range.upper_display.help"));
    expect(document.getElementById("calibrate.range.upper_display.help-content")?.textContent).toBe(
      "잔향 시간을 구할 수 없어 기본값 500 Hz를 씁니다.",
    );
    cleanupAll();

    // 8b) Room volume just entered after a no-volume calculation (lines.rc has rc_no_room_volume, stale):
    //     tooltip explains previous calculation lacked room volume + stale note, NEVER falsely blames RT60.
    const enteredVolumeAfterNoVolume: CalibrateView = {
      ...fx.rangeViews.strictWithVolume,
      lines: {
        ...fx.rangeViews.strictWithVolume.lines,
        stale: true,
        rc: [{ code: "rc_no_room_volume", params: {} }],
        rc_limit: {
          kind: "note",
          note: { code: "rc_limit", hz: 500, auto: true, schroeder_hz: null, basis: "strict", factor: 1, band_hz: null, band_t60_s: null, positions: null },
        },
      },
    };
    for (const locale of ["ko", "en"] as const) {
      setup(enteredVolumeAfterNoVolume, { locale });
      expect(must("calibrate.range.upper_display").className).not.toContain("calibrate-rc-upper--warning");
      expect(must("calibrate.range.upper_display.value").textContent).toBe("500 Hz");
      expect(ui("calibrate.range.upper_display.default")).toBeNull();
      expect(must("calibrate.range.upper_display.stale").textContent).toBe(translate(locale, "calibrate.range.upper_display.stale"));
      fireEvent.click(must("calibrate.range.upper_display.help"));
      const help = document.getElementById("calibrate.range.upper_display.help-content")?.textContent ?? "";
      expect(help).toContain(translate(locale, "calibrate.range.upper_display.help.no_volume_prev", { hz: "500" }));
      expect(help).toContain(translate(locale, "calibrate.range.upper_display.help.stale"));
      expect(help).not.toContain(translate(locale, "calibrate.range.upper_display.help.fallback_default", { hz: "500" }));
      cleanupAll();
    }

    // 9) Reopened cached project (lines.rc_limit: null, results.calibration.notes has rc_limit, !stale) displays cached Hz.
    setup({
      ...fx.rangeViews.strictWithVolume,
      lines: { ...fx.rangeViews.strictWithVolume.lines, rc_limit: null },
      results: {
        ...fx.rangeViews.strictWithVolume.results,
        calibration: {
          ...fx.rangeViews.strictWithVolume.results.calibration!,
          stale: false,
          notes: [
            { code: "rc_limit", hz: 154, auto: true, schroeder_hz: 154, basis: "strict", factor: 1, band_hz: null, band_t60_s: null, positions: null },
          ],
        },
      },
    });
    expect(must("calibrate.range.upper_display.value").textContent).toBe("154 Hz");
    expect(ui("calibrate.range.upper_display.default")).toBeNull();
  });
});

/* ── Reach table (docs/M5-reach.md §6–8, P31b rows) ─────────────────────── */

// Every id the reach rows cite, with <role>, <n> and <key> filled in, and
// every row of the settings table with its choices (ADR 0055). The ids
// written out are the rest of the screen and the structured editors'.
const ROW_IDS = SETTING_ROWS.flatMap((row) => [row.id, ...(row.control === "segmented" ? row.choices.map((choice) => `${row.id}.${choice.value}`) : [])]);
const REACH_IDS = [
  "calibrate.compute",
  "calibrate.compute.gpu_blocked",
  "calibrate.compute.fallback_toast",
  "calibrate.running",
  "calibrate.stale",
  "calibrate.verdict.plan",
  "calibrate.verdict.within",
  "calibrate.verdict.gd",
  "calibrate.verdict.spread",
  "calibrate.verdict.delay",
  "calibrate.verdict.mimo",
  "calibrate.verdict.notes",
  "calibrate.verdict.stale",
  "calibrate.verdict.failed",
  "calibrate.scorecard",
  "calibrate.scorecard.sort",
  "calibrate.channel",
  "calibrate.tab.spl",
  "calibrate.tab.gd",
  "calibrate.tab.xo",
  "calibrate.tab.ba",
  "calibrate.plot",
  "calibrate.plot.preview",
  "calibrate.plot.filters",
  "calibrate.plot.band.lower",
  "calibrate.plot.band.upper",
  "calibrate.plot.band.extra.1",
  ...["before", "after", "target", "mimo", "measured", "main", "sub", "sum", "align_before", "align_after", "sub_sum"].map((key) => `calibrate.plot.legend.${key}`),
  "calibrate.target.point.1",
  "calibrate.target.menu",
  "calibrate.target.preset.default",
  "calibrate.target.preset.flat",
  "calibrate.target.preset.harman",
  "calibrate.target.preset.cinema",
  "calibrate.target.custom",
  "calibrate.target.save",
  "calibrate.target.load",
  "calibrate.settings.target",
  ...["", ".default", ".flat", ".harman", ".cinema", ".custom"].map((option) => `calibrate.target.choice${option}`),
  "calibrate.target.effect",
  "calibrate.target.levels",
  "calibrate.target.adjust",
  "calibrate.target.adjust.open",
  "calibrate.settings.target.save",
  "calibrate.settings.target.load",
  "calibrate.xo.line.handle",
  "calibrate.ba.metrics",
  "calibrate.ba.table",
  "calibrate.ba.filters",
  "calibrate.ba.warnings",
  "calibrate.ba.subs_only",
  ...ROW_IDS,
  "calibrate.mode.advanced",
  "calibrate.mode.advanced.summary",
  "calibrate.mode.spec",
  "calibrate.range.advanced",
  "calibrate.range.advanced.summary",
  ...["", ".off", ".auto", ".manual"].map((option) => `calibrate.range.low_limit${option}`),
  "calibrate.range.low_limit.off_notice",
  "calibrate.range.low_limit.auto_hint",
  "calibrate.range.lower",
  ...["", ".strict", ".lenient", ".agreement", ".manual"].map((option) => `calibrate.range.basis${option}`),
  "calibrate.range.dims.w",
  "calibrate.range.dims.d",
  "calibrate.range.dims.h",
  "calibrate.range.agreement.positions",
  "calibrate.range.upper_display",
  "calibrate.range.upper_display.stale",
  "calibrate.range.extra.add",
  ...["", ".lower", ".upper", ".remove"].map((part) => `calibrate.range.extra.1${part}`),
  "calibrate.analytic",
  "calibrate.xo.advanced",
  "calibrate.xo.group",
  "calibrate.xo.hz",
  "calibrate.xo.recommended",
  "calibrate.xo.recommend",
  "calibrate.xo.rec",
  "calibrate.xo.none",
  "calibrate.xo.peq",
  "calibrate.xo.peq_lo",
  "calibrate.xo.peq_hi",
  "calibrate.ba.advanced",
  "calibrate.ba.single_notice",
  "calibrate.ba.infra",
  "calibrate.ba.infra_hz",
  "calibrate.ba.infra_type",
  "calibrate.ba.infra_note",
  "calibrate.ba.mode.SW1",
  "calibrate.ba.subs",
  "calibrate.ba.edit",
  "calibrate.ba.layout",
  "calibrate.ba.dba_row",
  "calibrate.ba.rear_trim",
  "calibrate.ba.gain",
  "calibrate.ba.delay",
  "calibrate.ba.polarity",
  "calibrate.ba.allpass.1.hz",
  "calibrate.ba.allpass.1.q",
  "calibrate.ba.hp_type",
  "calibrate.ba.hp",
  "calibrate.ba.lp_type",
  "calibrate.ba.lp",
  "calibrate.ba.peq.1.hz",
  "calibrate.ba.peq.1.q",
  "calibrate.ba.peq.1.gain",
  "calibrate.ba.mimo_support",
  "calibrate.ba.compute_subs",
  "calibrate.ba.take_values",
  "calibrate.ba.settings_warnings",
  "calibrate.ba.none",
  "calibrate.mimo.advanced",
  "calibrate.mimo.advanced.summary",
  "calibrate.mimo.compute",
  "calibrate.mimo.reason",
  "calibrate.mimo.state",
  "jobs.cancel.calibrate",
  "jobs.cancel.recommend_xo",
  "jobs.cancel.mimo",
  "jobs.history",
] as const;

/** The ids drawn by one render (both folded 고급 summaries and expanded 고급 + target menu). */
function idsOf(node: ReactNode, initialToasts?: ToastInput[]): Set<string> {
  const { unmount } = render(<PrefsScope initial={{ locale: "ko", theme: "light", accent: "default" }} initialToasts={initialToasts}>{node}</PrefsScope>);
  const ids = new Set([...document.querySelectorAll("[data-ui]")].map((n) => n.getAttribute("data-ui") ?? ""));
  openAdvanced();
  const menu = ui("calibrate.target.menu");
  if (menu) fireEvent.click(menu);
  for (const n of document.querySelectorAll("[data-ui]")) ids.add(n.getAttribute("data-ui") ?? "");
  unmount();
  return ids;
}

describe("타겟 곡선 카드 (ADR 0065)", () => {
  const choices = () => within(must("calibrate.target.choice")).getAllByRole("radio");

  it("is the first card of the settings, with no filled action of its own", () => {
    setup(fx.targetViews.default);
    const cards = [...must("calibrate.settings").querySelectorAll(".calibrate-settings__card")].map((card) => card.getAttribute("data-ui"));
    expect(cards.slice(0, 2)).toEqual(["calibrate.settings.target", "calibrate.settings.mode"]);
    expect(must("calibrate.settings.target").querySelector(".ui-button--primary")).toBeNull();
  });

  it("starts a new project on 기본 and applies the preset the user picks, not the one already chosen", () => {
    const actions = setup(fx.targetViews.default);
    expect(checked("calibrate.target.choice.default")).toBe(true);
    expect(choices().map((choice) => choice.textContent)).toEqual(["기본", "플랫", "하만", "시네마"]);
    fireEvent.click(must("calibrate.target.choice.default"));
    expect(actions.applyTargetPreset).not.toHaveBeenCalled();
    fireEvent.click(must("calibrate.target.choice.harman"));
    expect(actions.applyTargetPreset).toHaveBeenCalledTimes(1);
    expect(actions.applyTargetPreset).toHaveBeenCalledWith("harman");
  });

  it("lists 사용자 지정 only while the target is none of the presets, as a state that sends nothing", () => {
    for (const name of ["default", "flat", "harman", "cinema"] as const) {
      setup(fx.targetViews[name]);
      expect(checked(`calibrate.target.choice.${name}`), name).toBe(true);
      expect(ui("calibrate.target.choice.custom"), name).toBeNull();
      cleanupAll();
    }
    const actions = setup(fx.targetViews.custom);
    expect(choices().at(-1)).toBe(must("calibrate.target.choice.custom"));
    expect(choices().filter((choice) => choice.getAttribute("aria-checked") === "true")).toEqual([must("calibrate.target.choice.custom")]);
    fireEvent.click(must("calibrate.target.choice.custom"));
    expect(actions.applyTargetPreset).not.toHaveBeenCalled();
    fireEvent.click(must("calibrate.target.choice.flat"));
    expect(actions.applyTargetPreset).toHaveBeenCalledWith("flat");
  });

  it("names and orders the presets like the graph's target menu, in the service's order", () => {
    const { target } = fx.targetViews.custom;
    setup({ ...fx.targetViews.custom, target: { ...target, presets: [...target.presets].reverse() } });
    fireEvent.click(must("calibrate.target.menu"));
    const menu = within(must("calibrate.target.menu.list")).getAllByRole("menuitemradio").map((item) => item.textContent);
    expect(choices().map((choice) => choice.textContent)).toEqual(menu);
    expect(menu).toEqual(["시네마", "하만", "플랫", "기본", "사용자 지정"]);
  });

  it("says the bass and treble levels of the target's own points, on screen and in the group's description", () => {
    const levels = { default: "+2 dB, 고음(16,000 Hz) −2 dB", flat: "0 dB, 고음(16,000 Hz) 0 dB", harman: "+6 dB, 고음(16,000 Hz) −3 dB", cinema: "+4 dB, 고음(16,000 Hz) −5 dB" };
    for (const [name, text] of Object.entries(levels)) {
      setup(fx.targetViews[name as keyof typeof levels]);
      expect(must("calibrate.target.levels").textContent, name).toBe(`저음(25 Hz) ${text}`);
      cleanupAll();
    }
    setup(fx.targetViews.custom);
    expect(must("calibrate.target.levels").textContent).toBe("점 6개 · 저음(20 Hz) +8.5 dB, 고음(16,000 Hz) −2.5 dB");
    expect(document.getElementById("calibrate.target.choice-hint")?.textContent).toContain("+8.5 dB");
    expect(must("calibrate.target.choice").getAttribute("aria-describedby")).toContain("calibrate.target.choice-hint");
    cleanupAll();
    setup(fx.targetViews.custom, { locale: "en" });
    expect(must("calibrate.target.levels").textContent).toBe("Points: 6 · Bass (20 Hz) +8.5 dB, treble (16,000 Hz) −2.5 dB");
  });

  it("opens the SPL tab, focuses it and scrolls the graph into view; saves and loads like the menu", () => {
    for (const view of [fx.gdView, fx.splView]) {
      const actions = mockActions();
      renderWith(<div className="app-content"><CalibrateScreen view={view} actions={actions} /></div>);
      const content = document.querySelector<HTMLElement>(".app-content")!;
      content.getBoundingClientRect = () => ({ top: 100 }) as DOMRect;
      must("calibrate.graph").getBoundingClientRect = () => ({ top: -300 }) as DOMRect;
      content.scrollTop = 900;
      fireEvent.click(must("calibrate.target.adjust.open"));
      expect(actions.selectTab.mock.calls).toEqual(view.tab === "spl" ? [] : [["spl"]]);
      expect(document.activeElement).toBe(must("calibrate.tab.spl"));
      expect(content.scrollTop).toBe(484);
      fireEvent.click(must("calibrate.settings.target.save"));
      expect(actions.saveTarget).toHaveBeenCalledTimes(1);
      fireEvent.click(must("calibrate.settings.target.load"));
      expect(actions.loadTarget).toHaveBeenCalledTimes(1);
      cleanupAll();
    }
  });
});

describe("통합 저역 하한 컨트롤 (ADR 0064)", () => {
  it("renders a unified 3-way control in the Range card body above basis in Korean and English with contextual notices", () => {
    const actions = setup(fx.lowProtectViews.off);
    const control = must("calibrate.range.low_limit");
    expect(control.closest(".ui-advanced")).toBeNull();
    expect(control.compareDocumentPosition(must("calibrate.range.basis")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(must("calibrate.range.low_limit.off").textContent).toBe("꺼짐");
    expect(must("calibrate.range.low_limit.auto").textContent).toBe("자동 하한");
    expect(must("calibrate.range.low_limit.manual").textContent).toBe("수동");
    expect(checked("calibrate.range.low_limit.off")).toBe(true);
    expect(must("calibrate.range.low_limit.off_notice").textContent).toBe("저역 부스트를 제한하지 않고 20 Hz부터 보정합니다.");
    fireEvent.click(must("calibrate.range.low_limit.help"));
    const koHelpText = document.getElementById("calibrate.range.low_limit.help-content")?.textContent;
    expect(koHelpText).toContain("꺼짐: 기본값입니다.");
    expect(koHelpText).not.toContain("저역 부스트를 제한하지 않고 20 Hz부터 보정합니다.");
    expect(ui("calibrate.range.low_limit.auto_hint")).toBeNull();
    expect(ui("calibrate.range.lower")).toBeNull();
    expect(ui("calibrate.range.low_limit.help")).not.toBeNull();
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    // Clicking the current choice sends nothing.
    fireEvent.click(must("calibrate.range.low_limit.off"));
    expect(actions.changeSetting).not.toHaveBeenCalled();
    // Switching off -> auto and off -> manual sends the right tagged edits.
    fireEvent.click(must("calibrate.range.low_limit.auto"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "low_limit", value: { kind: "auto" } });
    fireEvent.click(must("calibrate.range.low_limit.manual"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "low_limit", value: { kind: "manual", hz: LOW_LIMIT_MANUAL_START_HZ } });
    cleanupAll();

    // Auto state: shows hint, hides frequency input, stays out of Range 고급 summary.
    const autoActions = setup(fx.lowProtectViews.on);
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("false");
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    expect(checked("calibrate.range.low_limit.auto")).toBe(true);
    expect(must("calibrate.range.low_limit.auto_hint").textContent).toContain("롤오프");
    expect(ui("calibrate.range.low_limit.off_notice")).toBeNull();
    expect(ui("calibrate.range.lower")).toBeNull();
    fireEvent.click(must("calibrate.range.low_limit.off"));
    expect(autoActions.changeSetting).toHaveBeenLastCalledWith({ kind: "low_limit", value: { kind: "off" } });
    fireEvent.click(must("calibrate.range.low_limit.manual"));
    expect(autoActions.changeSetting).toHaveBeenLastCalledWith({ kind: "low_limit", value: { kind: "manual", hz: LOW_LIMIT_MANUAL_START_HZ } });
    cleanupAll();

    // English labels and notices.
    setup(fx.lowProtectViews.off, { locale: "en" });
    expect(must("calibrate.range.low_limit.off").textContent).toBe("Off");
    expect(must("calibrate.range.low_limit.auto").textContent).toBe("Automatic lower limit");
    expect(must("calibrate.range.low_limit.manual").textContent).toBe("Manual");
    expect(must("calibrate.range.low_limit.off_notice").textContent).toBe("Corrects from 20 Hz without limiting low-frequency boost.");
    fireEvent.click(must("calibrate.range.low_limit.help"));
    const enHelpText = document.getElementById("calibrate.range.low_limit.help-content")?.textContent;
    expect(enHelpText).toContain("Off: This is the default.");
    expect(enHelpText).not.toContain("Corrects from 20 Hz without limiting low-frequency boost.");
    cleanupAll();

    setup(fx.lowProtectViews.on, { locale: "en" });
    expect(must("calibrate.range.low_limit.auto_hint").textContent).toContain("high-pass");
  });

  it("handles manual frequency edits, preserves manual 20 Hz, ignores no-op manual clicks, and displays legacy 15 Hz without mutating", () => {
    const actions = setup(fx.lowProtectViews.manual);
    expect(checked("calibrate.range.low_limit.manual")).toBe(true);
    expect(ui("calibrate.range.low_limit.off_notice")).toBeNull();
    expect(ui("calibrate.range.low_limit.auto_hint")).toBeNull();
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    const input = must("calibrate.range.lower") as HTMLInputElement;
    expect(input.value).toBe("25");
    // Committing 20 Hz in manual mode sends manual 20 Hz, NEVER off.
    commitNumber("calibrate.range.lower", "20");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "low_limit", value: { kind: "manual", hz: 20 } });
    // Committing a custom Hz sends manual Hz.
    commitNumber("calibrate.range.lower", "40");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "low_limit", value: { kind: "manual", hz: 40 } });
    cleanupAll();

    // Clicking manual while already manual at a custom Hz is a no-op (never resets to 25 Hz).
    const customActions = setup({ ...fx.lowProtectViews.manual, settings: { ...fx.lowProtectViews.manual.settings, low_limit: { kind: "manual", hz: 45 } } });
    expect((must("calibrate.range.lower") as HTMLInputElement).value).toBe("45");
    fireEvent.click(must("calibrate.range.low_limit.manual"));
    expect(customActions.changeSetting).not.toHaveBeenCalled();
    cleanupAll();

    // Legacy 15 Hz project displays "15" without mutating on mount, untouched blur, or ArrowDown.
    const legacyActions = setup({ ...fx.lowProtectViews.manual, settings: { ...fx.lowProtectViews.manual.settings, low_limit: { kind: "manual", hz: 15 } } });
    const legacyInput = must("calibrate.range.lower") as HTMLInputElement;
    expect(legacyInput.value).toBe("15");
    fireEvent.keyDown(legacyInput, { key: "ArrowDown" });
    fireEvent.blur(legacyInput);
    expect(legacyActions.changeSetting).not.toHaveBeenCalled();
    expect(legacyInput.value).toBe("15");
    cleanupAll();

    // Legacy fractional 19.6 Hz project shows "19.6" (not rounded to "20") and never mutates on untouched blur or ArrowDown.
    const fracActions = setup({ ...fx.lowProtectViews.manual, settings: { ...fx.lowProtectViews.manual.settings, low_limit: { kind: "manual", hz: 19.6 } } });
    const fracInput = must("calibrate.range.lower") as HTMLInputElement;
    expect(fracInput.value).toBe("19.6");
    fireEvent.keyDown(fracInput, { key: "ArrowDown" });
    fireEvent.blur(fracInput);
    expect(fracActions.changeSetting).not.toHaveBeenCalled();
    expect(fracInput.value).toBe("19.6");
    cleanupAll();

    // ArrowUp refused by upper limit snaps back to stored 95 Hz and does not resend on blur.
    const base95: CalibrateView = {
      ...fx.rangeViews.manual,
      settings: { ...fx.rangeViews.manual.settings, rc_hi: 100, low_limit: { kind: "manual", hz: 95 } },
    };
    const arrowActions = mockActions();
    let setView!: (next: CalibrateView) => void;
    function ArrowHarness() {
      const [current, setCurrent] = useState(base95);
      setView = setCurrent;
      return <CalibrateScreen view={current} actions={arrowActions} />;
    }
    renderWith(<ArrowHarness />);
    const input95 = must("calibrate.range.lower") as HTMLInputElement;
    expect(input95.value).toBe("95");
    fireEvent.keyDown(input95, { key: "ArrowUp" });
    expect(arrowActions.changeSetting).toHaveBeenCalledTimes(1);
    expect(arrowActions.changeSetting).toHaveBeenLastCalledWith({ kind: "low_limit", value: { kind: "manual", hz: 100 } });
    const refused95: CalibrateView = {
      ...base95,
      rangeRejection: {
        edit: { kind: "low_limit", value: { kind: "manual", hz: 100 } },
        error: ipcError("invalid_request", "", { field: "low_limit", reason: "low_limit_above_hi", hi_hz: "100" }),
      },
    };
    act(() => setView(refused95));
    expect(input95.value).toBe("95");
    expect(errorOf("calibrate.range.lower")).toBe("상한 100 Hz보다 낮은 값을 넣으십시오.");
    fireEvent.blur(input95);
    expect(arrowActions.changeSetting).toHaveBeenCalledTimes(1);
    act(() => setView({ ...base95, settings: { ...base95.settings, rc_hi: 150 }, rangeRejection: null }));
    expect(input95.value).toBe("95");
    expect(errorOf("calibrate.range.lower")).toBeNull();
  });

  it("lists each protected channel in the collapsed notes, and puts the bus that could not hold in a warning with what to do", () => {
    setup(fx.lowProtectViews.unheld);
    const warning = must("calibrate.verdict.low_protect");
    expect(warning.className).toContain("ui-error--warning");
    expect(warning.textContent).toContain("저역 하한: SW1 + SW2 + SW3 채널의 22 Hz 아래 일부 주파수가 부스트 한도를 넘습니다.");
    expect(warning.textContent).toContain("부스트 상한을 낮춘 뒤 '다시 보정하기'를 누르십시오.");
    const lines = [...must("calibrate.verdict.notes").querySelectorAll("li")].map((li) => li.textContent ?? "");
    expect(lines).toContain("저역 하한(SW1): 22 Hz 아래 부스트 안 함, 16 Hz 하이패스");
    expect(lines).toContain("저역 하한(L): 28 Hz 아래 부스트 안 함");
    expect(lines.filter((line) => line.startsWith("저역 하한"))).toHaveLength(14);
    // The warning is not repeated as a note.
    expect(lines.some((line) => line.includes("SW1 + SW2"))).toBe(false);
    cleanupAll();
    // The recorded calculation with it on: no channel noted, no warning, the defaults' notes.
    setup(fx.lowProtectViews.on);
    expect(ui("calibrate.verdict.low_protect")).toBeNull();
    expect(must("calibrate.verdict.notes").querySelector("summary")?.textContent).toBe("계산 메모 26개");
    cleanupAll();
    setup(fx.lowProtectViews.unheld, { locale: "en" });
    expect(must("calibrate.verdict.low_protect").textContent).toContain("Lower the boost limit, then press 'Correct again'.");
  });

  it("warns when the automatic upper limit is far below the low limit, with what to change", () => {
    const { off } = fx.lowProtectViews;
    const calibration = off.results.calibration!;
    setup({ ...off, results: { ...off.results, calibration: { ...calibration, notes: [...calibration.notes, { code: "rc_range_crossed", lo_hz: 200, hi_hz: 149.4 }] } } });
    const warning = must("calibrate.verdict.rc_range_crossed");
    expect(warning.className).toContain("ui-error--warning");
    expect(warning.textContent).toContain("자동 RC 상한(149 Hz)이 저역 하한(200 Hz)보다 낮아, 하한과 상한으로 정한 범위에서는 메인의 크기 보정이 절반도 들어가지 않았습니다.");
    expect(warning.textContent).toContain("저역 하한을 낮추거나 상한 기준을 바꾼 뒤 '다시 보정하기'를 누르십시오.");
    const lines = [...must("calibrate.verdict.notes").querySelectorAll("li")].map((li) => li.textContent ?? "");
    expect(lines.some((line) => line.includes("자동 RC 상한"))).toBe(false);
  });

  it("opens the notes and the range card's 고급 from the start when asked (gallery)", () => {
    setup(fx.lowProtectViews.off, { initial: { rangeAdvanced: true, notesOpen: true } });
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("true");
    expect((must("calibrate.verdict.notes") as HTMLDetailsElement).open).toBe(true);
  });
});

describe("polarity warning and dip-limit line specimens (ADR 0033, 0034)", () => {
  it("shows the reversed main as a warning with its flip button and the limited dips as one note line", () => {
    setup(fx.polarityDipView, { initial: { notesOpen: true } });
    expect(must("calibrate.verdict.polarity_reversed").textContent).toContain("Rs의 직접음이 비교한 스피커 3개 가운데 3개와 반대 부호입니다");
    expect(must("calibrate.polarity.flip.Rs")).toBeTruthy();
    const lines = [...must("calibrate.verdict.notes").querySelectorAll("li")].map((li) => li.textContent ?? "");
    expect(lines).toContain("딥 보정 제한(L): 94 Hz 7.5 dB 딥을 4.8 dB까지, 137 Hz 9.2 dB 딥을 5.6 dB까지");
    expect(lines.some((line) => line.includes("극성"))).toBe(false);
  });
});

/* ── 저음 도착 맞추기, 방 울림 줄이기 (ADR 0025) ─────────────────────────── */

describe("저음 도착 맞추기, 고역 위상 맞추기 and 방 울림 줄이기 (ADR 0025, 0030)", () => {
  it("integrates into Range 고급 without a standalone LF card, all off by default, and sends each edit", () => {
    const actions = setup(fx.lfViews.off);
    expect(ui("calibrate.settings.lf")).toBeNull();
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(must("calibrate.range.advanced"));
    const group = must("calibrate.range.lf");
    expect(group.closest("[data-ui='calibrate.settings.range']")).not.toBeNull();
    expect(group.closest(".ui-advanced")).not.toBeNull();
    expect(within(group).getByText("도착 시간, 위상, 울림")).toBeTruthy();
    const align = within(group).getByRole("switch", { name: "저음 도착 맞추기" });
    const decay = within(group).getByRole("switch", { name: "방 울림 줄이기" });
    const phase = within(group).getByRole("switch", { name: "고역 위상 맞추기" });
    expect(align.getAttribute("data-ui")).toBe("calibrate.lf_align");
    expect(decay.getAttribute("data-ui")).toBe("calibrate.mode_decay");
    expect(phase.getAttribute("data-ui")).toBe("calibrate.hf_phase");
    // The two phase switches sit together, before 방 울림 줄이기.
    expect(align.compareDocumentPosition(phase) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(phase.compareDocumentPosition(decay) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    for (const toggle of [align, decay, phase]) {
      expect(toggle.closest(".ui-advanced")).not.toBeNull();
      expect(toggle.getAttribute("aria-checked")).toBe("false");
      expect((toggle as HTMLButtonElement).disabled).toBe(false);
    }
    expect(ui("calibrate.lf_align.help")).not.toBeNull();
    expect(ui("calibrate.mode_decay.help")).not.toBeNull();
    expect(ui("calibrate.hf_phase.help")).not.toBeNull();
    expect(ui("calibrate.lf_align.unavailable")).toBeNull();
    expect(ui("calibrate.lf_align.partial")).toBeNull();
    expect(ui("calibrate.hf_phase.unavailable")).toBeNull();
    fireEvent.click(align);
    expect(actions.changeSetting).toHaveBeenCalledWith({ kind: "lf_align", on: true });
    fireEvent.click(decay);
    expect(actions.changeSetting).toHaveBeenCalledWith({ kind: "mode_decay", on: true });
    fireEvent.click(phase);
    expect(actions.changeSetting).toHaveBeenCalledWith({ kind: "hf_phase", on: true });
  });

  it("turns 고역 위상 맞추기 off in 표준 mode with nothing said under it", () => {
    const actions = setup(fx.lfViews.on, { initial: { rangeAdvanced: true } });
    const phase = must("calibrate.hf_phase");
    expect(phase.getAttribute("aria-checked")).toBe("true");
    expect(phase.getAttribute("aria-describedby") ?? "").not.toContain("calibrate.hf_phase-hint");
    fireEvent.click(phase);
    expect(actions.changeSetting).toHaveBeenCalledWith({ kind: "hf_phase", on: false });
  });

  it("in 최소 지연 mode shows 고역 위상 맞추기 off and disabled with the reason whatever is stored", () => {
    expect(fx.lfViews.zero.settings.hf_phase).toBe(true);
    const actions = setup(fx.lfViews.zero, { initial: { rangeAdvanced: true } });
    const phase = must("calibrate.hf_phase") as HTMLButtonElement;
    expect(phase.getAttribute("aria-checked")).toBe("false");
    expect(phase.disabled).toBe(true);
    expect(phase.getAttribute("aria-describedby")).toContain("calibrate.hf_phase-hint");
    expect(must("calibrate.hf_phase.unavailable").textContent).toBe("최소 지연 모드는 위상을 바꾸지 않아 쓸 수 없습니다.");
    fireEvent.click(phase);
    expect(actions.changeSetting).not.toHaveBeenCalled();
    cleanupAll();
    setup(fx.lfViews.zero, { locale: "en", initial: { rangeAdvanced: true } });
    expect(must("calibrate.hf_phase.unavailable").textContent).toBe("Not available in Minimum latency mode, which does not change phase.");
  });

  it("turns both off in 표준 mode, where the alignment is whole and nothing is said under it", () => {
    const actions = setup(fx.lfViews.on, { initial: { rangeAdvanced: true } });
    const align = must("calibrate.lf_align");
    expect(align.getAttribute("aria-checked")).toBe("true");
    expect(must("calibrate.mode_decay").getAttribute("aria-checked")).toBe("true");
    expect(align.getAttribute("aria-describedby") ?? "").not.toContain("calibrate.lf_align-hint");
    fireEvent.click(align);
    expect(actions.changeSetting).toHaveBeenCalledWith({ kind: "lf_align", on: false });
    fireEvent.click(must("calibrate.mode_decay"));
    expect(actions.changeSetting).toHaveBeenCalledWith({ kind: "mode_decay", on: false });
  });

  it("in 최소 지연 mode shows 저음 도착 맞추기 off and disabled with the reason whatever is stored, and keeps 방 울림 줄이기", () => {
    expect(fx.lfViews.zero.settings.lf_align).toBe(true);
    const actions = setup(fx.lfViews.zero, { initial: { rangeAdvanced: true } });
    const align = must("calibrate.lf_align") as HTMLButtonElement;
    expect(align.getAttribute("aria-checked")).toBe("false");
    expect(align.disabled).toBe(true);
    expect(align.getAttribute("aria-describedby")).toContain("calibrate.lf_align-hint");
    expect(must("calibrate.lf_align.unavailable").textContent).toBe("최소 지연 모드는 위상을 바꾸지 않아 쓸 수 없습니다.");
    fireEvent.click(align);
    expect(actions.changeSetting).not.toHaveBeenCalled();
    const decay = must("calibrate.mode_decay") as HTMLButtonElement;
    expect(decay.disabled).toBe(false);
    expect(decay.getAttribute("aria-checked")).toBe("true");
    cleanupAll();
    setup(fx.lfViews.zero, { locale: "en", initial: { rangeAdvanced: true } });
    expect(must("calibrate.lf_align.unavailable").textContent).toBe("Not available in Minimum latency mode, which does not change phase.");
  });

  it("in 저지연 mode says under the switch, as a hint and not a warning, that it aligns only part of the way", () => {
    setup(fx.lfViews.mixed, { initial: { rangeAdvanced: true } });
    expect(must("calibrate.lf_align").getAttribute("aria-checked")).toBe("true");
    const hint = must("calibrate.lf_align.partial");
    expect(hint.textContent).toBe("저지연 모드는 지연이 짧아 저음 도착을 일부만 맞춥니다.");
    expect(hint.closest(".ui-field__hint")).not.toBeNull();
    expect(hint.closest(".calibrate-hint--warning")).toBeNull();
    cleanupAll();
    // Off in 저지연 mode: nothing to say.
    setup({ ...fx.lfViews.mixed, settings: { ...fx.lfViews.mixed.settings, lf_align: false } }, { initial: { rangeAdvanced: true } });
    expect(ui("calibrate.lf_align.partial")).toBeNull();
    cleanupAll();
    setup(fx.lfViews.mixed, { locale: "en", initial: { rangeAdvanced: true } });
    expect(must("calibrate.lf_align.partial").textContent).toBe("Low latency mode has a short delay, so the bass arrival is aligned only part of the way.");
  });

  it("names the switches by their effect in English, and lists each main's lines in the notes", () => {
    setup(fx.lfViews.on, { locale: "en", initial: { rangeAdvanced: true } });
    expect(must("calibrate.lf_align").textContent).toBe("Align bass arrival");
    expect(must("calibrate.mode_decay").textContent).toBe("Shorten room ringing");
    expect(must("calibrate.hf_phase").textContent).toBe("Align treble phase");
    cleanupAll();
    setup(fx.lfViews.on, { initial: { notesOpen: true } });
    const lines = [...must("calibrate.verdict.notes").querySelectorAll("li")].map((li) => li.textContent ?? "");
    expect(lines.filter((line) => line.startsWith("저음 도착 맞추기"))).toHaveLength(11);
    expect(lines).toContain("저음 도착 맞추기(L): 위상 보정 강도 100 %, 고음과의 도착 시간 차이 −0.4 ms (+는 저음이 늦게 도착)");
    expect(lines).toContain("방 울림 줄이기(L): 42 Hz 룸 모드의 측정 T60 0.82초, 목표 0.31초, 8.4 dB 컷");
    expect(lines).toContain("방 울림 줄이기(Ltf): 목표 T60 0.31초, 컷을 적용할 룸 모드 없음");
    expect(lines.filter((line) => line.startsWith("고역 위상 맞추기"))).toHaveLength(11);
    expect(lines).toContain("고역 위상 맞추기(L): 상한 위의 위상 회전 −170°를 되돌림");
    cleanupAll();
    // 저지연 mode notes the limit on every main; 최소 지연 mode has no alignment line.
    setup(fx.lfViews.mixed, { initial: { notesOpen: true } });
    expect(must("calibrate.verdict.notes").textContent).toContain("저음 도착 맞추기(L): 위상 보정 강도 50 %, 고음과의 도착 시간 차이 +2.4 ms (+는 저음이 늦게 도착), 지연·앞울림 한도로 도착을 완전히 맞추지 못함");
    cleanupAll();
    setup(fx.lfViews.zero, { initial: { notesOpen: true } });
    expect(must("calibrate.verdict.notes").textContent).not.toContain("저음 도착 맞추기");
    expect(must("calibrate.verdict.notes").textContent).not.toContain("고역 위상 맞추기");
  });
});

/* ── Extra correction bands (ADR 0024) ──────────────────────────────────── */

/**
 * The screen with its settings held in state, as the service answers them: an rc_bands list stored sorted,
 * and the service's recorded refusal of an edit it was recorded refusing kept in the view.
 */
function BandsHarness({ initial, actions }: { initial: CalibrateView; actions: MockActions }) {
  const [view, setView] = useState(initial);
  const changeSetting: CalibrateActions["changeSetting"] = async (change, accepted) => {
    const edit = settingEdit(change, view.settings);
    if (!edit) return false;
    await actions.changeSetting(edit);
    const refusal = recordedRefusal(edit);
    if (refusal) {
      setView((v) => ({ ...v, rangeRejection: rangeRejection(edit, refusal) }));
      return false;
    }
    if (edit.kind === "rc_bands") {
      const bands = [...edit.bands].sort((a, b) => a.lo_hz - b.lo_hz);
      setView((v) => ({ ...v, rangeRejection: null, settings: { ...v.settings, rc_bands: bands } }));
    }
    accepted?.(edit);
    return true;
  };
  return <CalibrateScreen view={view} actions={{ ...actions, changeSetting }} initial={{ rangeAdvanced: true }} />;
}

const band = (lo_hz: number, hi_hz: number): RcBand => ({ lo_hz, hi_hz });
const errorOf = (id: string) => document.getElementById(`${id}-error`)?.textContent ?? null;

describe("extra correction bands (ADR 0024)", () => {
  it("shows only 보정 구간 추가 without extra bands, and adding sends one rc_bands edit that starts clear of the RC band", () => {
    const actions = setup(fx.extraBandViews.none, { initial: { rangeAdvanced: true } });
    expect(ui("calibrate.range.extra.1")).toBeNull();
    const add = must("calibrate.range.extra.add");
    expect(add.textContent).toBe("보정 구간 추가");
    // Under the primary edges, with its help beside it.
    expect(must("calibrate.range.low_limit").compareDocumentPosition(add) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(ui("calibrate.range.extra.help")).not.toBeNull();
    fireEvent.click(add);
    expect(actions.changeSetting).toHaveBeenCalledTimes(1);
    expect(actions.changeSetting).toHaveBeenCalledWith({ kind: "rc_bands", bands: [band(15000, 20000)] });
    cleanupAll();
    // 15–20 kHz taken: the next span with a gap to every band (2–4 kHz, 15–20 kHz).
    const two = setup(fx.extraBandViews.two, { initial: { rangeAdvanced: true } });
    fireEvent.click(must("calibrate.range.extra.add"));
    expect(two.changeSetting).toHaveBeenCalledTimes(1);
    expect(two.changeSetting).toHaveBeenCalledWith({ kind: "rc_bands", bands: [band(2000, 4000), band(15000, 20000), band(5000, 10000)] });
  });

  it("draws a row per band with its edges and 빼기; removing or editing an edge sends the whole list", () => {
    const actions = setup(fx.extraBandViews.two, { initial: { rangeAdvanced: true } });
    const row = must("calibrate.range.extra.2");
    expect(row.getAttribute("role")).toBe("group");
    expect(screen.getByRole("group", { name: "추가 구간 2" })).toBe(row);
    expect((must("calibrate.range.extra.2.lower") as HTMLInputElement).value).toBe("15000");
    expect((must("calibrate.range.extra.2.upper") as HTMLInputElement).value).toBe("20000");
    expect(must("calibrate.range.extra.2.lower").getAttribute("aria-valuemin")).toBe("20");
    expect(must("calibrate.range.extra.2.upper").getAttribute("aria-valuemax")).toBe("20000");
    expect(must("calibrate.range.extra.1.remove").getAttribute("aria-label")).toBe("추가 구간 1 빼기");
    fireEvent.click(must("calibrate.range.extra.1.remove"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_bands", bands: [band(15000, 20000)] });
    commitNumber("calibrate.range.extra.2.lower", "12000");
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_bands", bands: [band(2000, 4000), band(12000, 20000)] });
    // Arrow keys: 50 Hz from 1 kHz up, 5 Hz below it.
    fireEvent.keyDown(must("calibrate.range.extra.1.upper"), { key: "ArrowUp" });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_bands", bands: [band(2000, 4050), band(15000, 20000)] });
    cleanupAll();
    const low = setup({ ...fx.extraBandViews.two, settings: { ...fx.extraBandViews.two.settings, rc_bands: [band(250, 800)] } }, { initial: { rangeAdvanced: true } });
    fireEvent.keyDown(must("calibrate.range.extra.1.lower"), { key: "ArrowUp" });
    expect(low.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_bands", bands: [band(255, 800)] });
  });

  it("hides the add action at four bands", () => {
    setup(fx.extraBandViews.four, { initial: { rangeAdvanced: true } });
    for (const n of [1, 2, 3, 4]) expect(ui(`calibrate.range.extra.${n}`)).not.toBeNull();
    expect(ui("calibrate.range.extra.5")).toBeNull();
    expect(ui("calibrate.range.extra.add")).toBeNull();
  });

  it("moves focus to a band just added, and to the add action after a removal", async () => {
    const actions = mockActions();
    renderWith(<BandsHarness initial={fx.extraBandViews.none} actions={actions} />, { locale: "ko" });
    await act(async () => {
      fireEvent.click(must("calibrate.range.extra.add"));
    });
    expect(document.activeElement).toBe(must("calibrate.range.extra.1.lower"));
    await act(async () => {
      fireEvent.click(must("calibrate.range.extra.add"));
    });
    // 5–10 kHz sorts before 15–20 kHz: the new band is the first row.
    expect((must("calibrate.range.extra.1.lower") as HTMLInputElement).value).toBe("5000");
    expect(document.activeElement).toBe(must("calibrate.range.extra.1.lower"));
    await act(async () => {
      fireEvent.click(must("calibrate.range.extra.2.remove"));
    });
    expect(ui("calibrate.range.extra.2")).toBeNull();
    expect(document.activeElement).toBe(must("calibrate.range.extra.add"));
  });

  it("shows a refused band edge's reason at that input, keeps the stored value there, and drops the reason on the next draft", async () => {
    // The band the service was recorded refusing: 2 kHz up to 1 kHz.
    const one = { ...fx.extraBandViews.one, settings: { ...fx.extraBandViews.one.settings, rc_bands: [band(2000, 4000)] } };
    const actions = mockActions();
    renderWith(<BandsHarness initial={one} actions={actions} />, { locale: "ko" });
    await act(async () => {
      commitNumber("calibrate.range.extra.1.upper", "1000");
    });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "rc_bands", bands: [band(2000, 1000)] });
    const input = must("calibrate.range.extra.1.upper") as HTMLInputElement;
    expect(errorOf("calibrate.range.extra.1.upper")).toBe("하한 2,000 Hz보다 높은 값을 넣으십시오.");
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(input.value).toBe("4000");
    expect(input.getAttribute("aria-valuenow")).toBe("4000");
    expect(errorOf("calibrate.range.extra.1.lower")).toBeNull();
    fireEvent.change(input, { target: { value: "3000" } });
    expect(errorOf("calibrate.range.extra.1.upper")).toBeNull();
    cleanupAll();
    // A lower edge raised past its upper edge: auto-opens Range 고급 so the reason is visible at that input.
    setup({ ...fx.extraBandViews.two, rangeRejection: {
      edit: { kind: "rc_bands", bands: [band(4500, 4000), band(15000, 20000)] },
      error: ipcError("invalid_request", "", { field: "rc_bands", reason: "rc_band_range", index: "1", lo_hz: "4500", hi_hz: "4000" }),
    } });
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("true");
    expect(errorOf("calibrate.range.extra.1.lower")).toBe("상한 4,000 Hz보다 낮은 값을 넣으십시오.");
    expect(errorOf("calibrate.range.extra.2.upper")).toBeNull();
    expect((must("calibrate.range.extra.1.lower") as HTMLInputElement).value).toBe("2000");
    // Clicking 고급 after an extra-band refusal folds cleanly without bouncing back open.
    fireEvent.click(must("calibrate.range.advanced"));
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("false");
  });

  it("shows each refusal of the primary edges at its input, the stored value kept", () => {
    const refused = (view: CalibrateView, edit: RangeRejection["edit"], params: Record<string, string>): CalibrateView => ({
      ...view,
      rangeRejection: { edit, error: ipcError("invalid_request", "", { field: edit.kind, ...params }) },
    });
    const manual = fx.rangeViews.manual;
    const manualWithLow: CalibrateView = { ...manual, settings: { ...manual.settings, low_limit: { kind: "manual", hz: 35 } } };
    setup(refused(manualWithLow, { kind: "low_limit", value: { kind: "manual", hz: 500 } }, { reason: "low_limit_above_hi", hi_hz: "500" }));
    expect(errorOf("calibrate.range.lower")).toBe("상한 500 Hz보다 낮은 값을 넣으십시오.");
    expect((must("calibrate.range.lower") as HTMLInputElement).value).toBe("35");
    expect(errorOf("calibrate.range.upper")).toBeNull();
    cleanupAll();
    setup(refused(manualWithLow, { kind: "low_limit", value: { kind: "manual", hz: 10 } }, { reason: "low_limit_range", min: "20", max: "200" }));
    expect(errorOf("calibrate.range.lower")).toBe("20–200 Hz 사이의 값을 넣으십시오.");
    expect((must("calibrate.range.lower") as HTMLInputElement).value).toBe("35");
    cleanupAll();
    // Low-limit refusal while non-manual falls back to the segmented hint so no refusal is silently dropped.
    setup(refused(manual, { kind: "low_limit", value: { kind: "manual", hz: 10 } }, { reason: "low_limit_range", min: "20", max: "200" }));
    expect(ui("calibrate.range.lower")).toBeNull();
    expect(must("calibrate.range.low_limit.rejected").textContent).toBe("20–200 Hz 사이의 값을 넣으십시오.");
    cleanupAll();
    setup(refused(manual, { kind: "rc_hi", hz: 20 }, { reason: "rc_hi_below_lo", lo_hz: "20" }));
    expect(errorOf("calibrate.range.upper")).toBe("하한 20 Hz보다 높은 값을 넣으십시오.");
    expect((must("calibrate.range.upper") as HTMLInputElement).value).toBe("500");
    cleanupAll();
    setup(refused(manual, { kind: "rc_hi", hz: 30000 }, { reason: "rc_hi_range", min: "100", max: "20000" }));
    expect(errorOf("calibrate.range.upper")).toBe("100–20000 Hz 사이의 값을 넣으십시오.");
    cleanupAll();
    // 직접 입력 refused while the limit is automatic: the reason under the upper-mode choice.
    setup(refused(fx.splView, { kind: "rc_hi", hz: 150 }, { reason: "rc_hi_below_lo", lo_hz: "200" }));
    expect(must("calibrate.range.basis.rejected").textContent).toBe("하한 200 Hz보다 높은 값을 넣으십시오.");
    cleanupAll();
    // Too many bands: auto-opens Range 고급 and shows the reason under the add action.
    setup(refused(fx.extraBandViews.two, { kind: "rc_bands", bands: [] }, { reason: "rc_band_count", max: "4" }));
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("true");
    expect(must("calibrate.range.extra.rejected").textContent).toBe("추가 구간은 4개까지 둘 수 있습니다.");
  });

  it("refuses a primary lower edge below 20 Hz with its reason and sends nothing", () => {
    const actions = setup(fx.lowProtectViews.manual);
    expect(must("calibrate.range.lower").getAttribute("aria-valuemin")).toBe("20");
    commitNumber("calibrate.range.lower", "15");
    expect(actions.changeSetting).not.toHaveBeenCalled();
    expect(errorOf("calibrate.range.lower")).toBe("20–200 Hz 사이의 값을 넣으십시오.");
  });

  it("hands the graph the extra bands and labels each one where it fits, and leaves the band as before without them", () => {
    // The RC band is the recorded calculation's, 20–500 Hz.
    setup(fx.extraBandViews.one);
    expect(JSON.parse(must("calibrate.plot").getAttribute("data-band")!)).toEqual({ lo: 20, hi: 500, extra: [[15000, 20000]] });
    expect(must("calibrate.plot.band.lower").textContent).toBe("RC 하한 20 Hz");
    expect(must("calibrate.plot.band.upper").textContent).toBe("RC 상한 500 Hz");
    const extra = must("calibrate.plot.band.extra.1");
    expect(extra.textContent).toBe("추가 구간 15k~20k Hz");
    // Near the right side a label sits left of its edge, so it stays inside the plot; the RC band's stay as before.
    expect(extra.style.right).not.toBe("");
    expect(extra.className).not.toContain("--upper");
    expect(parseFloat(must("calibrate.plot.band.lower").style.left)).toBeCloseTo(Math.log10(20) * 100 + 4, 2);
    expect(parseFloat(must("calibrate.plot.band.upper").style.left)).toBeCloseTo(Math.log10(500) * 100 + 4, 2);
    cleanupAll();
    // Two bands on a 500 px plot: 2–4 kHz fits beside the lower label; 15–20 kHz covers a label on either row, so it is left out.
    setup(fx.extraBandViews.two);
    expect(JSON.parse(must("calibrate.plot").getAttribute("data-band")!)).toEqual({ lo: 20, hi: 500, extra: [[2000, 4000], [15000, 20000]] });
    expect(must("calibrate.plot.band.extra.1").textContent).toBe("추가 구간 2k~4k Hz");
    expect(ui("calibrate.plot.band.extra.2")).toBeNull();
    cleanupAll();
    setup(fx.splView);
    expect(JSON.parse(must("calibrate.plot").getAttribute("data-band")!)).toEqual({ lo: 20, hi: 500, extra: [] });
    expect(ui("calibrate.plot.band.extra.1")).toBeNull();
    expect(must("calibrate.plot.band.upper").textContent).toBe("RC 상한 500 Hz");
    cleanupAll();
    // XO shows no RC band.
    setup({ ...fx.extraBandViews.two, tab: "xo", curves: fx.xoView.curves });
    expect(JSON.parse(must("calibrate.plot").getAttribute("data-band")!)).toBeNull();
  });

  it("lists the merged band set in the calculation notes, in Korean and English", () => {
    // The recorded calculation with 1–2 kHz and 15–20 kHz.
    setup(fx.extraBandViews.calculated, { initial: { notesOpen: true } });
    const lines = () => [...must("calibrate.verdict.notes").querySelectorAll("li")].map((li) => li.textContent ?? "");
    expect(lines()).toContain("RC 보정 구간 20~500 Hz, 1,000~2,000 Hz, 15,000~20,000 Hz");
    cleanupAll();
    setup(fx.extraBandViews.calculated, { locale: "en", initial: { notesOpen: true, rangeAdvanced: true } });
    expect(lines()).toContain("RC correction bands 20–500 Hz, 1,000–2,000 Hz, 15,000–20,000 Hz");
    expect(must("calibrate.range.extra.add").textContent).toBe("Add correction band");
    cleanupAll();
    // Without extra bands there is no such note.
    setup(fx.splView, { initial: { notesOpen: true } });
    expect(lines().some((line) => line.startsWith("RC 보정 구간"))).toBe(false);
  });
});

describe("reach table", () => {
  it("draws every id the P31b reach rows cite in at least one state", () => {
    const seen = new Set<string>();
    const add = (ids: Set<string>) => ids.forEach((id) => seen.add(id));
    const screenOf = (view: CalibrateView, editSub?: string) => <CalibrateScreen view={view} actions={mockActions()} initial={{ editSub }} />;
    for (const view of Object.values(STATES)) add(idsOf(screenOf(view)));
    // States that show the rest: a manual upper limit and lower MIMO limit, an infra sub, a group, a fixed sub.
    add(idsOf(screenOf({ ...fx.mimoView, settings: { ...fx.mimoView.settings, rc_hi: 400, mimo_low: 30 } })));
    const highPassed = { ...fx.baView.settings.subs_manual.SW2!, mode: "auto", hp_hz: 25, lp_hz: 0 };
    add(idsOf(screenOf({ ...fx.splView, settings: { ...fx.splView.settings, subs_manual: { SW1: { ...fx.baView.settings.subs_manual.SW2!, mode: "auto", hp_hz: 0, lp_hz: 25 }, SW2: highPassed, SW3: highPassed } } })));
    add(idsOf(screenOf(fx.subsOnlyView, "SW2")));
    add(idsOf(screenOf(fx.baView, "SW2")));
    add(idsOf(screenOf({ ...fx.emptyView, settings: { ...fx.emptyView.settings, mimo_on: true } })));
    // Extra correction bands (ADR 0024): their rows and the graph's labels.
    add(idsOf(screenOf(fx.extraBandViews.two)));
    // The mains without alignment delay (ADR 0061): the mode card's 고급 opens with it.
    add(idsOf(screenOf(fx.mainDelayOffViews.on)));
    add(idsOf(screenOf(fx.targetViews.custom)));
    // 1-sub BA editor (single_notice), 2-sub BA, and active header badges.
    add(idsOf(screenOf(fx.planViews.oneSub)));
    add(idsOf(screenOf(fx.baTwoSubsView)));
    add(idsOf(screenOf(fx.rangeActiveBadgeView)));
    add(idsOf(screenOf(fx.mimoActiveBadgeView)));
    // Folded Mode 고급 inline summary, blocked explicit GPU verdict reason, stale RC upper limit, and app-wide GPU fallback toast.
    add(idsOf(<CalibrateScreen view={fx.mainDelayOffViews.on} actions={mockActions()} initial={{ modeAdvanced: false }} />));
    add(idsOf(screenOf(fx.rangeViews.agreement)));
    add(idsOf(screenOf(fx.requestedGpuUnavailableView)));
    add(idsOf(screenOf({ ...fx.rangeViews.strictWithVolume, lines: { ...fx.rangeViews.strictWithVolume.lines, stale: true } })));
    add(idsOf(screenOf(fx.gpuFallbackView), [{ id: "calibrate.compute.fallback_toast", tone: "warning", message: t("compute.fallback.toast"), duration: 0 }]));
    // The header's pills, and the job tray's cancels and history (U8).
    for (const view of [fx.splView, fx.staleView, fx.runningMimoView]) add(idsOf(<>{calibrateHeader(view, t).status}</>));
    const jobs = (["calibrate", "recommend_xo", "mimo"] as const).map((kind, i) => ({ type: "event" as const, at: T0 + i, event: { event: "started" as const, job: i + 1, kind } }));
    add(idsOf(<JobTray api={staticApi(replay(jobs), T0 + 5000)} defaultOpen />));
    const missing = REACH_IDS.filter((id) => !seen.has(id));
    expect(missing).toEqual([]);
    // Every fixture and the extra states: past the 5 s default on a loaded runner.
  }, 30_000);
});

describe("single-sub BA editor (ADR 0062)", () => {
  it("exposes fixed protection filters and MIMO support for 1-sub setups while keeping 0-sub as calibrate.ba.none", () => {
    const oneSubWithWarning: CalibrateView = {
      ...fx.planViews.oneSub,
      subWarnings: [{ code: "sub_narrow_band", params: { role: "SW1", hp_hz: "40", lp_hz: "60" } }],
    };
    const actions = setup(oneSubWithWarning);
    expect(ui("calibrate.ba.none")).toBeNull();
    expect(must("calibrate.ba.single_notice").textContent).toContain("서브가 1대이므로");
    expect(must("calibrate.ba.settings_warnings").textContent).toContain("SW1");
    expect(ui("calibrate.ba.fixed")).not.toBeNull();
    expect(ui("calibrate.ba.mimo_support")).not.toBeNull();
    for (const id of [
      "calibrate.ba.subs",
      "calibrate.ba.compute_subs",
      "calibrate.ba.take_values",
      "calibrate.ba.edit",
      "calibrate.ba.values",
      "calibrate.ba.values_auto",
      "calibrate.ba.main_delay",
      "calibrate.ba.advanced",
    ]) {
      expect(ui(id), id).toBeNull();
    }
    fireEvent.change(must("calibrate.ba.hp_type"), { target: { value: "BW24" } });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub_band_type", role: "SW1", band: "hp", type: "BW24" });
    fireEvent.click(must("calibrate.ba.mimo_support"));
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub", role: "SW1", patch: { mimo_support: false } });
    cleanupAll();

    setup(fx.noSubsView);
    expect(must("calibrate.ba.none").textContent).toContain("0대");
    expect(ui("calibrate.ba.single_notice")).toBeNull();
    expect(ui("calibrate.ba.fixed")).toBeNull();
  });
});

describe("advanced inline summaries, dynamic counts and Hide != Reset", () => {
  it.each([["mode", "modeAdvanced"], ["range", "rangeAdvanced"], ["mimo", "mimoAdvanced"]] as const)("names every changed row of the %s card's 고급 in its folded summary", (card, advanced) => {
    // Every row has a meaning here: a phase budget, a room volume, MIMO on with enough positions.
    const view: CalibrateView = { ...fx.mimoView, settings: { ...fx.mimoView.settings, mode: "linear", room_volume_m3: 60, mimo_on: true } };
    const rowsDrawn = (open: boolean, settings = view.settings) => {
      cleanupAll();
      setup({ ...view, settings }, { initial: { [advanced]: open } });
      return SETTING_ROWS.filter((row) => ui(row.id) !== null);
    };
    const folded = rowsDrawn(false);
    expect(ui(`calibrate.${card}.advanced.summary`)).toBeNull();
    const rows = rowsDrawn(true).filter((row) => !folded.includes(row));
    expect(rows.length).toBeGreaterThan(0);
    for (const row of rows) {
      const now = view.settings[row.field];
      const changed = "nullable" in row ? row.nullable.start
        : row.control === "toggle" ? !now
          : row.control === "number" ? CALIBRATION_LIMITS[row.limits][0]
            : row.choices.find((choice) => choice.value !== now)!.value;
      expect(changed, row.id).not.toEqual(now);
      rowsDrawn(false, { ...view.settings, [row.field]: changed });
      expect(must(`calibrate.${card}.advanced.summary`).querySelector(".ui-advanced__changed")?.textContent, row.id).toBe("바뀐 설정 1개");
    }
    // The whole screen once per row: past the 5 s default on a loaded runner.
  }, 30_000);

  it("shows an inline summary on Mode 고급 only when folded with main_delay_off active and toggles without resetting", async () => {
    const actions = setup(fx.mainDelayOffViews.on);
    const adv = must("calibrate.mode.advanced");
    // Open by default when main_delay_off is active (ADR 0061): summary stays hidden while open.
    expect(adv.getAttribute("aria-expanded")).toBe("true");
    expect(ui("calibrate.mode.advanced.summary")).toBeNull();
    // Clicking the toggle folds 고급 without sending any edit (Hide != Reset) and reveals the inline summary.
    fireEvent.click(adv);
    expect(adv.getAttribute("aria-expanded")).toBe("false");
    expect(adv.querySelector(".ui-advanced__count")?.textContent).toBe("1개");
    const summary = must("calibrate.mode.advanced.summary");
    expect(summary.querySelector(".ui-advanced__changed")?.textContent).toBe("바뀐 설정 1개");
    expect(summary.querySelector(".ui-advanced__items")?.textContent).toBe("메인 딜레이 넣지 않기");
    expect(actions.changeSetting).not.toHaveBeenCalled();
    // Clicking again expands it back and hides the summary.
    fireEvent.click(adv);
    expect(adv.getAttribute("aria-expanded")).toBe("true");
    expect(ui("calibrate.mode.advanced.summary")).toBeNull();
    expect(actions.changeSetting).not.toHaveBeenCalled();
    cleanupAll();
    // With main_delay_off off, no summary is shown and 고급 stays folded.
    setup(fx.mainDelayOffViews.off);
    expect(ui("calibrate.mode.advanced.summary")).toBeNull();
    expect(must("calibrate.mode.advanced").getAttribute("aria-expanded")).toBe("false");
    cleanupAll();
    // Gallery specimen can force modeAdvanced: false while main_delay_off is true.
    setup(fx.mainDelayOffViews.on, { initial: { modeAdvanced: false } });
    expect(must("calibrate.mode.advanced").getAttribute("aria-expanded")).toBe("false");
    expect(must("calibrate.mode.advanced.summary").querySelector(".ui-advanced__items")?.textContent).toBe("메인 딜레이 넣지 않기");
  });

  it("shows full comma-separated Range 고급 inline summary without +N truncation, excludes body choices/room facts/zero-mode phase switches, and keeps Hide != Reset", () => {
    // Physical room facts (room_volume_m3, room_dims_m) NEVER appear in the 고급 summary.
    setup({ ...fx.splView, settings: { ...fx.splView.settings, room_volume_m3: 62.6, room_dims_m: [5.2, 4.3, 2.8] } });
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("false");
    cleanupAll();

    // 3 non-default advanced items: folded on load, lists ALL items comma-separated (NO +1 truncation), hides while open, Hide != Reset.
    const actions = setup(fx.rangeActiveBadgeView);
    const advBtn = must("calibrate.range.advanced");
    expect(advBtn.getAttribute("aria-expanded")).toBe("false");
    const summary = must("calibrate.range.advanced.summary");
    expect(summary.querySelector(".ui-advanced__changed")?.textContent).toBe("바뀐 설정 3개");
    expect(summary.querySelector(".ui-advanced__items")?.textContent).toBe("부스트 상한 6.0 dB, 저음 도착 맞추기, 방 울림 줄이기");
    expect(summary.textContent).not.toContain("+1");
    expect(advBtn.getAttribute("aria-controls")).toBeNull();
    fireEvent.click(advBtn);
    expect(advBtn.getAttribute("aria-expanded")).toBe("true");
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    const panelId = advBtn.getAttribute("aria-controls");
    expect(panelId).toBeTruthy();
    expect(document.getElementById(panelId!)).not.toBeNull();
    expect(actions.changeSetting).not.toHaveBeenCalled();
    fireEvent.click(advBtn);
    expect(advBtn.getAttribute("aria-expanded")).toBe("false");
    expect(must("calibrate.range.advanced.summary").querySelector(".ui-advanced__items")?.textContent).toBe("부스트 상한 6.0 dB, 저음 도착 맞추기, 방 울림 줄이기");
    expect(actions.changeSetting).not.toHaveBeenCalled();
    cleanupAll();

    // Low-limit auto and manual are in the card body -> NEVER appear in Range 고급 summary.
    setup(fx.lowProtectViews.on);
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    cleanupAll();
    setup(fx.lowProtectViews.manual);
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    cleanupAll();

    // Upper-limit bases (lenient, agreement) are back in the card body -> NEVER appear in Range 고급 summary.
    setup(fx.rangeViews.lenient);
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    cleanupAll();
    setup(fx.rangeViews.agreement);
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    cleanupAll();
    setup(fx.rangeViews.agreementShort);
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    cleanupAll();

    // Transition factor != 1 without positive room volume is not applied -> excluded; with room volume > 0 -> included.
    setup(fx.rangeViews.strictTimes2);
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    cleanupAll();
    setup({ ...fx.rangeViews.strictTimes2, settings: { ...fx.rangeViews.strictTimes2.settings, room_volume_m3: 50 } });
    expect(must("calibrate.range.advanced.summary").querySelector(".ui-advanced__items")?.textContent).toBe("전이 구간 ×2");
    cleanupAll();

    // Analytic derivatives: only included for the parts that actually apply (tested with rangeAdvanced: false so summary is visible).
    setup({ ...fx.splView, settings: { ...fx.splView.settings, mimo_on: false, mimo_fir: false, peq_analytic_derivatives: false, mimo_iir_analytic_derivatives: true } }, { initial: { rangeAdvanced: false } });
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    cleanupAll();
    setup({ ...fx.splView, settings: { ...fx.splView.settings, mimo_on: true, mimo_fir: true, peq_analytic_derivatives: false, mimo_iir_analytic_derivatives: true } }, { initial: { rangeAdvanced: false } });
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    cleanupAll();
    setup({ ...fx.splView, positions: [1, 2], settings: { ...fx.splView.settings, mimo_on: true, mimo_fir: false, peq_analytic_derivatives: false, mimo_iir_analytic_derivatives: true } }, { initial: { rangeAdvanced: false } });
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
    cleanupAll();
    setup({ ...fx.splView, settings: { ...fx.splView.settings, mimo_on: true, mimo_fir: false, peq_analytic_derivatives: false, mimo_iir_analytic_derivatives: true } }, { initial: { rangeAdvanced: false } });
    expect(must("calibrate.range.advanced.summary").querySelector(".ui-advanced__items")?.textContent).toBe("해석적 미분 (MIMO IIR)");
    cleanupAll();
    setup({ ...fx.splView, settings: { ...fx.splView.settings, mimo_on: false, mimo_fir: false, peq_analytic_derivatives: true, mimo_iir_analytic_derivatives: true } }, { initial: { rangeAdvanced: false } });
    expect(must("calibrate.range.advanced.summary").querySelector(".ui-advanced__items")?.textContent).toBe("해석적 미분 (PEQ)");
    cleanupAll();
    setup({ ...fx.splView, settings: { ...fx.splView.settings, mimo_on: true, mimo_fir: false, peq_analytic_derivatives: true, mimo_iir_analytic_derivatives: true } }, { initial: { rangeAdvanced: false } });
    expect(must("calibrate.range.advanced.summary").querySelector(".ui-advanced__items")?.textContent).toBe("해석적 미분 (둘 다)");
    cleanupAll();
    setup({ ...fx.splView, settings: { ...fx.splView.settings, mimo_on: true, mimo_fir: false, peq_analytic_derivatives: true, mimo_iir_analytic_derivatives: true } }, { locale: "en", initial: { rangeAdvanced: false } });
    expect(must("calibrate.range.advanced.summary").querySelector(".ui-advanced__changed")?.textContent).toBe("1 changed");
    expect(must("calibrate.range.advanced.summary").querySelector(".ui-advanced__items")?.textContent).toBe("Analytic (both)");
    cleanupAll();

    // In Zero mode, lf_align and hf_phase are disabled so they are excluded from the summary, while mode_decay stays.
    setup(fx.lfViews.zero);
    const zeroSummary = must("calibrate.range.advanced.summary");
    expect(zeroSummary.querySelector(".ui-advanced__changed")?.textContent).toBe("바뀐 설정 1개");
    expect(zeroSummary.querySelector(".ui-advanced__items")?.textContent).toBe("방 울림 줄이기");
    expect(zeroSummary.textContent).not.toContain("저음 도착 맞추기");
    expect(zeroSummary.textContent).not.toContain("고역 위상 맞추기");
    cleanupAll();

    // Zero mode with only lf_align and hf_phase stored on -> no summary at all.
    setup({ ...fx.lfViews.zero, settings: { ...fx.lfViews.zero.settings, mode_decay: false } });
    expect(ui("calibrate.range.advanced.summary")).toBeNull();
  });

  it("shows MIMO 고급 inline summary without truncation when enabled with 3+ positions, moves seat_guard first, and computes dynamic counts across cards", () => {
    // MIMO off: no MIMO 고급 section or summary.
    setup(fx.splView);
    expect(ui("calibrate.mimo.advanced.summary")).toBeNull();
    // XO count is 3 when xo_peq_on is true, 1 when false.
    expect(must("calibrate.xo.advanced").querySelector(".ui-advanced__count")?.textContent).toBe("3개");
    cleanupAll();

    setup({ ...fx.splView, settings: { ...fx.splView.settings, xo_peq_on: false } });
    expect(must("calibrate.xo.advanced").querySelector(".ui-advanced__count")?.textContent).toBe("1개");
    cleanupAll();

    // xoAdvanced opens the crossover 고급 panel initially.
    setup(fx.splView, { initial: { xoAdvanced: true } });
    expect(must("calibrate.xo.advanced").getAttribute("aria-expanded")).toBe("true");
    expect(ui("calibrate.xo.peq")).not.toBeNull();
    cleanupAll();

    // MIMO on with fewer than 3 positions: MIMO controls and summary hidden.
    setup({ ...fx.mimoActiveBadgeView, positions: [1, 2] });
    expect(ui("calibrate.mimo.advanced.summary")).toBeNull();
    cleanupAll();

    // MIMO on with 3+ positions and 2 non-default advanced options (FIR is in body, excluded from 고급 and summary):
    // count=4 when mimo_low=null, compute control hidden while IIR.
    const actions = setup(fx.mimoActiveBadgeView);
    const firSwitch = must("calibrate.mimo.fir");
    expect(firSwitch.closest(".ui-advanced")).toBeNull();
    expect(document.querySelector(".calibrate-compute")).toBeNull();
    expect(ui("calibrate.compute.preference")).toBeNull();
    expect(document.querySelector(".calibrate-mimo-compute")).toBeNull();
    expect(must("calibrate.mimo.on").compareDocumentPosition(firSwitch) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(firSwitch.compareDocumentPosition(must("calibrate.mimo.fsiso")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const adv = must("calibrate.mimo.advanced");
    expect(adv.getAttribute("aria-expanded")).toBe("false");
    expect(adv.querySelector(".ui-advanced__count")?.textContent).toBe("4개");
    const summary = must("calibrate.mimo.advanced.summary");
    expect(summary.querySelector(".ui-advanced__changed")?.textContent).toBe("바뀐 설정 2개");
    expect(summary.querySelector(".ui-advanced__items")?.textContent).toBe("위치별 가드, 서포트 무제한");
    expect(summary.textContent).not.toContain("+1");
    expect(summary.textContent).not.toContain("IIR");
    fireEvent.click(adv);
    expect(adv.getAttribute("aria-expanded")).toBe("true");
    expect(ui("calibrate.mimo.advanced.summary")).toBeNull();
    expect(actions.changeSetting).not.toHaveBeenCalled();
    const mimoPanel = adv.closest(".ui-advanced")!.querySelector(".ui-advanced__panel")!;
    expect(mimoPanel.querySelector('[data-ui]')?.getAttribute("data-ui")).toBe("calibrate.mimo.seat_guard");
    expect(mimoPanel.querySelector('[data-ui="calibrate.mimo.fir"]')).toBeNull();
    expect(must("calibrate.mimo.low_auto").textContent).toBe("자동 하한");
    cleanupAll();

    // When mimo_fir is enabled and mimo_low is set, ComputeControl renders indented under FIR before fsiso,
    // MIMO 고급 count dynamically becomes 5, and summary lists lower limit and early window only.
    setup({ ...fx.mimoView, settings: { ...fx.mimoView.settings, mimo_fir: true, mimo_low: 30, mimo_early_ms: 25 } });
    const computeBox = document.querySelector<HTMLElement>(".calibrate-compute")!;
    expect(computeBox).not.toBeNull();
    expect(computeBox.closest(".calibrate-mimo-compute")).not.toBeNull();
    expect(must("calibrate.mimo.on").compareDocumentPosition(must("calibrate.mimo.fir")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(must("calibrate.mimo.fir").compareDocumentPosition(computeBox) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(computeBox.compareDocumentPosition(must("calibrate.mimo.fsiso")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(must("calibrate.mimo.advanced").querySelector(".ui-advanced__count")?.textContent).toBe("5개");
    expect(must("calibrate.mimo.advanced.summary").querySelector(".ui-advanced__changed")?.textContent).toBe("바뀐 설정 2개");
    expect(must("calibrate.mimo.advanced.summary").querySelector(".ui-advanced__items")?.textContent).toBe("하한 30 Hz, 초기 구간 25 ms");
  });

  it("explains blocked explicit GPU on both compute buttons, allows null status, keeps GPU unlocked for historical results, and never renders a local fallback toast on remount", () => {
    // 1) CalibrateScreen does not own a local fallback toast, even across unmount + remount.
    const actions = mockActions();
    const wrap = (view: CalibrateView) => (
      <PrefsScope initial={{ locale: "ko", theme: "light", accent: "default" }}>
        <CalibrateScreen view={view} actions={actions} />
      </PrefsScope>
    );
    const first = render(wrap(fx.gpuFallbackView));
    expect(ui("calibrate.compute.fallback_toast")).toBeNull();
    first.unmount();
    const second = render(wrap(fx.gpuFallbackView));
    expect(ui("calibrate.compute.fallback_toast")).toBeNull();
    second.unmount();
    cleanupAll();

    // 2) Historical saved project with fallbacks: 1 while computeStatus still reports available GPU -> GPU NOT disabled.
    setup({
      ...fx.gpuView,
      results: fx.gpuFallbackView.results,
    });
    expect(ui("calibrate.compute.fallback_toast")).toBeNull();
    expect((must("calibrate.compute.preference").querySelector('option[value="gpu"]') as HTMLOptionElement).disabled).toBe(false);
    cleanupAll();

    // 3) Explicit GPU preference with failed/unavailable GPU disables BOTH MIMO만 계산 AND MIMO-included 보정 계산 with accessible reasons,
    //    while non-MIMO 보정 계산 stays enabled and status === null does not preemptively block.
    for (const locale of ["ko", "en"] as const) {
      setup(fx.requestedGpuUnavailableView, { locale });
      const computeBtn = must("calibrate.compute") as HTMLButtonElement;
      const mimoBtn = must("calibrate.mimo.compute") as HTMLButtonElement;
      expect(computeBtn.disabled).toBe(true);
      expect(computeBtn.getAttribute("aria-describedby")).toBe("calibrate.compute.gpu_blocked");
      const gpuBlocked = must("calibrate.compute.gpu_blocked");
      expect(gpuBlocked.id).toBe("calibrate.compute.gpu_blocked");
      expect(gpuBlocked.textContent).toContain(translate(locale, "error.compute_unavailable"));
      expect(gpuBlocked.textContent).toContain(translate(locale, "error.compute_unavailable.next"));
      expect(mimoBtn.disabled).toBe(true);
      expect(mimoBtn.getAttribute("aria-describedby")).toBe("calibrate.compute.unavailable_reason");
      expect(document.getElementById("calibrate.compute.unavailable_reason")).not.toBeNull();
      cleanupAll();
    }

    setup({ ...fx.gpuFallbackView, compute: { ...fx.gpuFallbackView.compute, preference: "gpu" } });
    expect((must("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(true);
    expect(must("calibrate.mimo.compute").getAttribute("aria-describedby")).toBe("calibrate.compute.unavailable_reason");
    expect((must("calibrate.compute") as HTMLButtonElement).disabled).toBe(true);
    expect(must("calibrate.compute").getAttribute("aria-describedby")).toBe("calibrate.compute.gpu_blocked");
    expect(ui("calibrate.compute.gpu_blocked")).not.toBeNull();
    cleanupAll();

    // Even when a probe error is present alongside device_failure or gpu_available: false,
    // calibrate.mimo.compute's aria-describedby target stays non-empty with the unavailable reason + recovery text.
    for (const view of [
      { ...fx.gpuFallbackView, compute: { ...fx.gpuFallbackView.compute, preference: "gpu" as const, status: { ...fx.gpuFallbackView.compute.status!, preference: "gpu" as const }, error: fx.computeErrorView.compute.error } },
      { ...fx.requestedGpuUnavailableView, compute: { ...fx.requestedGpuUnavailableView.compute, error: fx.computeErrorView.compute.error } },
    ]) {
      setup(view);
      const mimoBtn = must("calibrate.mimo.compute") as HTMLButtonElement;
      expect(mimoBtn.disabled).toBe(true);
      const describedId = mimoBtn.getAttribute("aria-describedby");
      expect(describedId).toBe("calibrate.compute.unavailable_reason");
      const reasonEl = document.getElementById(describedId!);
      expect(reasonEl?.textContent).toContain(translate("ko", "compute.selected.unavailable"));
      expect(reasonEl?.textContent).toContain(translate("ko", "compute.selected.unavailable.next"));
      cleanupAll();
    }

    setup({
      ...fx.requestedGpuUnavailableView,
      settings: { ...fx.requestedGpuUnavailableView.settings, mimo_on: false },
    });
    expect((must("calibrate.compute") as HTMLButtonElement).disabled).toBe(false);
    expect(ui("calibrate.compute.gpu_blocked")).toBeNull();
    cleanupAll();

    // status === null (not yet loaded or probe failed) does NOT block calibrate or MIMO compute.
    setup({
      ...fx.requestedGpuUnavailableView,
      compute: { ...fx.requestedGpuUnavailableView.compute, status: null, loading: false },
    });
    expect((must("calibrate.compute") as HTMLButtonElement).disabled).toBe(false);
    expect(must("calibrate.compute").getAttribute("aria-describedby")).toBeNull();
    expect(ui("calibrate.compute.gpu_blocked")).toBeNull();
    expect((must("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(false);
    expect(must("calibrate.mimo.compute").getAttribute("aria-describedby")).toBeNull();
    cleanupAll();

    // 3b) IIR (mimo_fir: false) with saved explicit GPU preference and unavailable/failed GPU:
    //     ComputeControl is hidden and neither calibrate.mimo.compute nor calibrate.compute is blocked.
    //     Re-enabling mimo_fir restores the saved "gpu" preference and re-blocks both buttons.
    const iirUnavailableView: CalibrateView = {
      ...fx.requestedGpuUnavailableView,
      settings: { ...fx.requestedGpuUnavailableView.settings, mimo_fir: false },
    };
    setup(iirUnavailableView);
    expect(document.querySelector(".calibrate-compute")).toBeNull();
    expect(ui("calibrate.compute.preference")).toBeNull();
    expect((must("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(false);
    expect(must("calibrate.mimo.compute").getAttribute("aria-describedby")).toBeNull();
    expect((must("calibrate.compute") as HTMLButtonElement).disabled).toBe(false);
    expect(must("calibrate.compute").getAttribute("aria-describedby")).toBeNull();
    expect(ui("calibrate.compute.gpu_blocked")).toBeNull();
    cleanupAll();

    setup({ ...iirUnavailableView, settings: { ...iirUnavailableView.settings, mimo_fir: true } });
    expect((must("calibrate.compute.preference") as HTMLSelectElement).value).toBe("gpu");
    expect((must("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(true);
    expect(must("calibrate.mimo.compute").getAttribute("aria-describedby")).toBe("calibrate.compute.unavailable_reason");
    expect((must("calibrate.compute") as HTMLButtonElement).disabled).toBe(true);
    expect(must("calibrate.compute").getAttribute("aria-describedby")).toBe("calibrate.compute.gpu_blocked");
    expect(ui("calibrate.compute.gpu_blocked")).not.toBeNull();
    cleanupAll();

    // 4) small_problem and iir_reference never render any fallback toast.
    setup(fx.gpuIirReferenceView);
    expect(ui("calibrate.compute.fallback_toast")).toBeNull();
    cleanupAll();
    setup({
      ...fx.gpuView,
      results: {
        ...fx.gpuView.results,
        mimo: { ...fx.gpuView.results.mimo!, compute: { ...fx.gpuView.results.mimo!.compute, backend: "cpu", reason: "small_problem", fallbacks: 0 } },
      },
    });
    expect(ui("calibrate.compute.fallback_toast")).toBeNull();
  });

  it("resyncs controlled 고급 open state when project identity changes", async () => {
    const mock = createMockService({ tickMs: 0 });
    const session = createSession(mock);
    const actions = mockActions();
    try {
      await session.start();
      await session.settled();
      renderWith(<CalibrateScreen view={fx.splView} actions={actions} />, { session });
      fireEvent.click(must("calibrate.mode.advanced"));
      fireEvent.click(must("calibrate.range.advanced"));
      expect(must("calibrate.mode.advanced").getAttribute("aria-expanded")).toBe("true");
      expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("true");
      await act(async () => {
        await session.call({ method: "project_open", params: { path: "/other.secs" } });
        await session.settled();
      });
      expect(must("calibrate.mode.advanced").getAttribute("aria-expanded")).toBe("false");
      expect(must("calibrate.range.advanced").getAttribute("aria-expanded")).toBe("false");
    } finally {
      cleanup();
      session.dispose();
      await session.settled();
      mock.dispose();
    }
  });
});

describe("settings whose effect the card has to show (audit uiplot)", () => {
  const withSettings = (view: CalibrateView, settings: Partial<CalibrateView["settings"]>): CalibrateView => ({ ...view, settings: { ...view.settings, ...settings } });

  it("shows a lone sub's manual alignment, which still acts, and the way back to automatic", () => {
    const sub = (mode: "auto" | "fixed" | "bundle") =>
      withSettings(fx.planViews.oneSub, { subs_manual: { SW1: normalizeSub({ mode, gain_db: -20, delay_ms: 35, polarity: -1 }) }, sub_main_delay_ms: 12 });
    const actions = setup(sub("fixed"));
    expect((must("calibrate.ba.gain") as HTMLInputElement).value).toBe("−20.00");
    expect((must("calibrate.ba.delay") as HTMLInputElement).value).toBe("35.00");
    expect((must("calibrate.ba.main_delay") as HTMLInputElement).value).toBe("12.00");
    expect(must("calibrate.ba.single_notice").textContent).toContain("직접 정한 정렬 값");
    fireEvent.change(must("calibrate.ba.mode.SW1"), { target: { value: "auto" } });
    expect(actions.changeSetting).toHaveBeenLastCalledWith({ kind: "sub_mode", role: "SW1", mode: "auto" });
    cleanupAll();

    // The main delay acts only while a sub is fixed, as in the card for more subs.
    setup(sub("bundle"));
    expect(ui("calibrate.ba.mode.SW1")).not.toBeNull();
    expect(ui("calibrate.ba.values")).not.toBeNull();
    expect(ui("calibrate.ba.main_delay")).toBeNull();
    cleanupAll();

    // Values taken from a calculation stay automatic and do not act (서브 1대의 기존 카드).
    setup(sub("auto"));
    expect(must("calibrate.ba.single_notice").textContent).toContain("서브가 1대이므로");
    for (const id of ["calibrate.ba.mode.SW1", "calibrate.ba.values", "calibrate.ba.main_delay"]) expect(ui(id), id).toBeNull();
  });

  it("leaves out a band label whose edge is outside the shown axis", () => {
    setup({ ...fx.splView, curves: { ...fx.splView.curves!, rc_bands_hz: [[3, 4]] } });
    expect(ui("calibrate.plot.band.lower")).not.toBeNull();
    // The plot starts at 5 Hz.
    expect(ui("calibrate.plot.band.extra.1")).toBeNull();
  });

  it("says which groups the crossover PEQ skips because its limits cross, also with 고급 folded", () => {
    const xo = { ...fx.splView.settings.xo, 프론트: 80, 센터: 120 };
    setup(withSettings(fx.splView, { xo_peq_on: true, xo_peq_lo: 400, xo_peq_hi: 0, xo }));
    expect(must("calibrate.xo.advanced").getAttribute("aria-expanded")).toBe("false");
    const text = must("calibrate.xo.peq_empty").textContent;
    expect(text).toContain("프론트");
    // 120 Hz ends its band at 480 Hz, above the 400 Hz lower limit.
    expect(text).not.toContain("센터");
    expect(text).toContain("크로스오버 PEQ를 적용하지 않습니다");
    cleanupAll();
    setup(withSettings(fx.splView, { xo_peq_on: true, xo_peq_lo: 0, xo_peq_hi: 0, xo }));
    expect(ui("calibrate.xo.peq_empty")).toBeNull();
    cleanupAll();
    setup(withSettings(fx.splView, { xo_peq_on: false, xo_peq_lo: 400, xo_peq_hi: 0, xo }));
    expect(ui("calibrate.xo.peq_empty")).toBeNull();
  });

  it("keeps the Q and gain typed into an empty filter row until its frequency sends them", async () => {
    const actions = mockActions();
    renderWith(<SettingsHarness initial={fx.planViews.oneSub} actions={actions} />);
    const shown = (id: string) => (must(id) as HTMLInputElement).value;
    commitNumber("calibrate.ba.peq.1.gain", "-6");
    commitNumber("calibrate.ba.peq.1.q", "4");
    expect([shown("calibrate.ba.peq.1.gain"), shown("calibrate.ba.peq.1.q")]).toEqual(["−6.0", "4.00"]);
    // A row without a frequency is no filter: nothing to store yet.
    expect(actions.changeSetting).not.toHaveBeenCalled();
    await act(async () => commitNumber("calibrate.ba.peq.1.hz", "45"));
    expect(actions.changeSetting.mock.calls.map(([edit]) => edit)).toEqual([{ kind: "sub_filter", role: "SW1", filter: "peq", field: "hz", value: 45, row: { draft: expect.any(Object), q: 4, gain: -6 } }]);
    cleanupAll();

    const two = mockActions();
    renderWith(<SettingsHarness initial={withSettings(fx.planViews.threeSubs, { subs_manual: { SW1: normalizeSub({ mode: "fixed" }), SW2: normalizeSub({ mode: "fixed" }) } })} actions={two} />);
    commitNumber("calibrate.ba.allpass.1.q", "2");
    // Another sub has rows of its own.
    fireEvent.click(must("calibrate.ba.edit.SW2"));
    expect(shown("calibrate.ba.allpass.1.q")).not.toBe("2.00");
    commitNumber("calibrate.ba.allpass.1.q", "3");
    await act(async () => commitNumber("calibrate.ba.allpass.1.hz", "60"));
    expect(two.changeSetting.mock.calls.map(([edit]) => edit)).toEqual([{ kind: "sub_filter", role: "SW2", filter: "allpass", field: "hz", value: 60, row: { draft: expect.any(Object), q: 3, gain: 0 } }]);
  });
});
