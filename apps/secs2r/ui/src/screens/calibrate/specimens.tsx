// Gallery specimens of the 보정 screen: every state in a 1280×800 frame,
// the densest one again at 1024×700. Settings states scroll the frame's
// content to their section so the screenshot shows it.
import { useLayoutEffect, useRef, type ReactNode } from "react";
import { initialLedger, type LedgerAction, type LedgerState } from "../../state/jobLedger";
import type { CalibrationState, FrameModel } from "../../app/model";
import { PrefsScope, usePrefs } from "../../app/prefs";
import { FrameBox, T0, replay } from "../../gallery/frameSpecimens";
import type { SpecimenDef } from "../../gallery/Specimen";
import { useNumber, useT } from "../../i18n/react";
import { Card, type ToastInput } from "../../ui";
import { CalibrateScreen, calibrateHeader, type CalibrateScreenProps } from "./CalibrateScreen";
import * as fx from "./fixtures";
import { noticeText } from "./text";
import { BaSection, MimoSection, ModeSection, RangeSection, TargetSection, XoSection } from "./Settings";
import { calibrateStepState, type CalibrateActions, type CalibrateView } from "./types";

const noop = () => {};
export const noActions: CalibrateActions = {
  goToMeasurements: noop,
  goToExport: noop,
  flipPolarity: noop,
  openPolarity: noop,
  calibrate: noop,
  calibrateSubs: noop,
  recommendXo: noop,
  applyXoRecommendation: async () => {},
  computeMimo: noop,
  changeCompute: noop,
  refreshCompute: noop,
  openGpuHelp: noop,
  selectTab: noop,
  selectChannel: noop,
  selectXoGroup: noop,
  previewXo: noop,
  changeSetting: async () => true,
  takeSubValues: noop,
  setTargetPoints: async () => true,
  applyTargetPreset: noop,
  saveTarget: noop,
  loadTarget: noop,
};

function calibrationState(view: CalibrateView): CalibrationState {
  if (view.running === "calibrate") return "computing";
  if (view.failure?.job === "calibrate") return "failed";
  const result = view.results.calibration;
  if (!result) return "none";
  return result.stale ? "stale" : "done";
}

function frameOf(view: CalibrateView, fileName = "거실 7.1.4.secs"): FrameModel {
  const result = view.results.calibration;
  return {
    current: "calibrate",
    project: {
      preset: view.config.preset,
      subCount: view.config.summary.sub_count,
      outputs: view.config.summary.outputs.length,
      positionsDone: view.positions.length,
      positionsTotal: 9,
      calibration: calibrationState(view),
      path: { kind: "rew", state: "ok" },
      fileName,
      dirty: true,
    },
    steps: {
      system: { status: "done" },
      connect: { status: "done" },
      measure: { status: "ready" },
      calibrate: calibrateStepState(view),
      export: result ? { status: "ready" } : view.running === "calibrate" ? { status: "blocked", reason: "computing" } : { status: "blocked", reason: "no_result" },
    },
  };
}

const runningJobs = (kind: "calibrate" | "mimo", stage: string, total: number): LedgerState =>
  replay([
    { type: "event", at: T0, event: { event: "started", job: 7, kind } },
    { type: "event", at: T0 + 3000, event: { event: "progress", job: 7, stage, done: 2, total } },
    { type: "event", at: T0 + 12000, event: { event: "progress", job: 7, stage, done: 5, total } },
  ]);

const failedJobs = replay([
  { type: "event", at: T0, event: { event: "started", job: 7, kind: "calibrate" } },
  {
    type: "event",
    at: T0 + 9000,
    event: { event: "finished", job: 7, status: "failed", result: null, error: fx.failedView.failure!.error },
  },
] satisfies LedgerAction[]);

/** 보정 계산 with MIMO that failed in its MIMO part (`stage: "mimo"`): the tray's entry says the correction finished. */
const mimoFailedJobs = replay([
  { type: "event", at: T0, event: { event: "started", job: 7, kind: "calibrate" } },
  { type: "event", at: T0 + 24000, event: { event: "finished", job: 7, status: "failed", result: null, error: fx.mimoStageError } },
] satisfies LedgerAction[]);

/** Scrolls the frame's content so `target` sits at the top (settings specimens). */
function ScrollTo({ target }: { target: string }) {
  const marker = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const content = marker.current?.closest<HTMLElement>(".app-content");
    const go = () => {
      const element = content?.querySelector<HTMLElement>(`[data-ui="${target}"]`);
      if (!content || !element) return;
      content.scrollTop += element.getBoundingClientRect().top - content.getBoundingClientRect().top - 16;
    };
    go();
    const frame = requestAnimationFrame(go);
    void document.fonts?.ready.then(go);
    return () => cancelAnimationFrame(frame);
  }, [target]);
  return <span ref={marker} hidden />;
}

function CalibrateFrame({
  view,
  jobs = initialLedger,
  scrollTo,
  initial,
  fileName,
}: {
  view: CalibrateView;
  jobs?: LedgerState;
  scrollTo?: string | undefined;
  initial?: CalibrateScreenProps["initial"];
  fileName?: string | undefined;
}) {
  const t = useT();
  return (
    <FrameBox frame={frameOf(view, fileName)} jobs={jobs} header={calibrateHeader(view, t)}>
      <CalibrateScreen view={view} actions={noActions} initial={initial} />
      {scrollTo && <ScrollTo target={scrollTo} />}
    </FrameBox>
  );
}

/** A themed scope with changed prefs (tutorial accent or initial toasts) around a frame. */
function Scoped({ tutorial, initialToasts, children }: { tutorial?: boolean; initialToasts?: ToastInput[]; children: ReactNode }) {
  const outer = usePrefs();
  const prefs = { locale: outer.locale, theme: outer.theme, accent: tutorial ? ("tutorial" as const) : outer.accent, ...(outer.skin ? { skin: outer.skin } : {}) };
  return (
    <PrefsScope key={`${outer.locale}-${outer.theme}-${outer.skin ?? "default"}`} initial={prefs} initialToasts={initialToasts} className="gal-fill">
      {children}
    </PrefsScope>
  );
}

/** Live app-wide GPU fallback warning toast rendered through the shared ToastProvider. */
function GpuFallbackSpecimen() {
  const t = useT();
  return (
    <Scoped initialToasts={[{ id: "calibrate.compute.fallback_toast", tone: "warning", message: t("compute.fallback.toast"), duration: 0 }]}>
      <CalibrateFrame view={fx.gpuFallbackView} scrollTo="calibrate.settings.mimo" />
    </Scoped>
  );
}

const frame = (id: string, title: string, render: () => ReactNode): SpecimenDef => ({ id: `screen.calibrate.${id}`, title: `보정 · ${title}`, width: 1280, height: 800, render });

/** The range card on each upper-limit case (ADR 0021). */
const RANGE_SPECIMENS: [string, string, CalibrateView, boolean][] = [
  ["volume", "strict Schroeder with room volume (42 m³): 154 Hz RC upper display", fx.rangeViews.strictWithVolume, false],
  ["strict", "strict Schroeder ×1 (default) without a room volume: the 500 Hz fallback in the warning state", fx.rangeViews.strict, false],
  ["strict-x2", "strict Schroeder ×2 under 고급", fx.rangeViews.strictTimes2, true],
  ["strict-x4", "strict Schroeder ×4 under 고급", fx.rangeViews.strictTimes4, true],
  ["lenient", "lenient Schroeder without a room volume", fx.rangeViews.lenient, false],
  ["agreement", "position agreement at nine positions: position count and note", fx.rangeViews.agreement, false],
  ["agreement-unavailable", "two measured positions: agreement off, with the reason", fx.rangeViews.agreementUnavailable, false],
  ["agreement-short", "agreement chosen, a position cleared since: still chosen, with what to do", fx.rangeViews.agreementShort, false],
  ["manual", "직접 입력: the number field", fx.rangeViews.manual, false],
];

/** Every kind of RC line in the range card's list. */
function RcLines() {
  const t = useT();
  const number = useNumber();
  return (
    <Card title={t("calibrate.range.title")} className="calibrate-settings__card">
      <ul className="calibrate-notes-list" data-ui="calibrate.range.notes">
        {fx.rcLimitNotes.map((note, i) => (
          <li key={i}>{noticeText(t, number, note)}</li>
        ))}
      </ul>
    </Card>
  );
}

/** The merged band set line (ADR 0024) for one extra band, two bands, and a band merged with the RC band. */
function RcBandsLines() {
  const t = useT();
  const number = useNumber();
  return (
    <Card title={t("calibrate.verdict.title")} className="calibrate-settings__card">
      <ul className="calibrate-notes-list" data-ui="calibrate.verdict.rc_bands.lines">
        {fx.rcBandsNotes.map((run, i) => (
          <li key={i}>{noticeText(t, number, run[0]!, run)}</li>
        ))}
      </ul>
    </Card>
  );
}

/** The 극저역 보호 line for each case: a sub's high-pass, a sub keeping the user's, a main, and the warning. */
function LowProtectLines() {
  const t = useT();
  const number = useNumber();
  return (
    <Card title={t("calibrate.verdict.title")} className="calibrate-settings__card">
      <ul className="calibrate-notes-list" data-ui="calibrate.verdict.low_protect.lines">
        {fx.lowProtectNotes.map((note, i) => (
          <li key={i}>{noticeText(t, number, note)}</li>
        ))}
      </ul>
    </Card>
  );
}

/** The 저음 도착 맞추기 and 방 울림 줄이기 lines for each case (ADR 0025). */
function LfLines() {
  const t = useT();
  const number = useNumber();
  return (
    <Card title={t("calibrate.verdict.title")} className="calibrate-settings__card">
      <ul className="calibrate-notes-list" data-ui="calibrate.verdict.lf.lines">
        {fx.lfNoteCases.map((note, i) => (
          <li key={i}>{noticeText(t, number, note)}</li>
        ))}
      </ul>
    </Card>
  );
}

export const calibrateSpecimens: SpecimenDef[] = [
  frame("empty", "no result yet: plan, position-1 preview and target", () => <CalibrateFrame view={fx.emptyView} />),
  ...Object.entries(fx.planViews).map(([name, view]) => frame(`plan-${name}`, `calculation plan: ${name}`, () => <CalibrateFrame view={view} />)),
  frame("computing", "first run computing (busy primary, job in the tray)", () => <CalibrateFrame view={fx.computingView} jobs={runningJobs("calibrate", "engine.design", 11)} />),
  frame("ready-mimo", "before the first run, MIMO on with three positions: XO 추천 포함 and MIMO 함께 계산 right before 보정 계산, the plan names MIMO", () => <CalibrateFrame view={fx.readyMimoView} />),
  frame("ready-mimo-two", "before the first run with two positions: MIMO 함께 계산 off, its reason on its own line under it; 보정 계산 stays on the switches' line", () => <CalibrateFrame view={fx.readyMimoTwoView} />),
  frame("ready-reasons", "before the first run with two positions after a manual XO edit: each switch's reason under it, the plan and the button on the switches' line", () => <CalibrateFrame view={fx.readyReasonsView} />),
  frame("computing-reasons", "first run computing from two positions: the busy line as tall as the controls and their reasons", () => (
    <CalibrateFrame view={{ ...fx.readyReasonsView, running: "calibrate" }} jobs={runningJobs("calibrate", "engine.design", 11)} />
  )),
  {
    id: "screen.calibrate.ready-mimo.min",
    title: "보정 · XO 추천 포함 and MIMO 함께 계산 before the first run at the smallest window (1024 × 700), MIMO's reason under it",
    width: 1024,
    height: 700,
    render: () => <CalibrateFrame view={fx.readyMimoTwoView} />,
  },
  frame("computing-mimo", "first run computing the correction and MIMO: the busy line and the pill name both, the tray at the MIMO stage", () => (
    <CalibrateFrame view={fx.computingMimoView} jobs={runningJobs("calibrate", "engine.mimo_iir", 11)} />
  )),
  frame("mimo-failed", "MIMO failed after the correction: the result stays, the MIMO figure says 계산 실패", () => <CalibrateFrame view={fx.mimoFailedView} jobs={mimoFailedJobs} />),
  frame("mimo-failed-card", "MIMO failed after the correction: the MIMO card's notice, not the result card's", () => (
    <CalibrateFrame view={fx.mimoFailedView} jobs={mimoFailedJobs} scrollTo="calibrate.settings.mimo" />
  )),
  frame("mimo-stale-correction", "MIMO behind a changed correction: 다시 보정하기 computes both, MIMO만 계산 off", () => (
    <CalibrateFrame view={fx.mimoBehindCorrectionView} scrollTo="calibrate.settings.mimo" />
  )),
  frame("mimo-stale-settings", "MIMO behind its own settings on a current correction: MIMO만 계산", () => (
    <CalibrateFrame view={fx.mimoStaleView} scrollTo="calibrate.settings.mimo" />
  )),
  frame("spl", "current result, SPL with target handles and the RC band; XO 추천 포함 and MIMO 함께 계산 before 다시 보정하기", () => <CalibrateFrame view={fx.splView} />),
  // XO 추천 포함 and the stale recommendation (ADR 0028).
  frame("xo-rec-manual", "a manual XO edit turned XO 추천 포함 off: the reason under the result card's switch", () => <CalibrateFrame view={fx.xoRecManualOffView} />),
  frame("xo-rec-manual-card", "a manual XO edit turned XO 추천 포함 off: the crossover card's switch under the value, the reason under it", () => (
    <CalibrateFrame view={fx.xoRecManualOffView} scrollTo="calibrate.settings.xo" />
  )),
  frame("xo-rec-stale", "the recommendation computed for other settings: the grid stays, quieter, a warning after it", () => (
    <CalibrateFrame view={fx.xoRecStaleView} scrollTo="calibrate.settings.xo" />
  )),
  frame("xo-rec-applied", "the XO candidate grid with every group on its recommendation: one mark per row, no 추천값 적용", () => (
    <CalibrateFrame view={fx.splView} scrollTo="calibrate.settings.xo" />
  )),
  frame("xo-rec-candidate", "the XO candidate grid with another candidate chosen for the front: its cell pressed, 추천값 적용 offered", () => (
    <CalibrateFrame view={fx.xoRecOtherCandidateView} scrollTo="calibrate.settings.xo" />
  )),
  frame("xo-rec-reopened", "a reopened project: the recommended value per group, a button where the crossover differs", () => (
    <CalibrateFrame view={fx.xoRecReopenedView} scrollTo="calibrate.settings.xo" />
  )),
  // The range card with 해석적 미분 (실험) on MIMO IIR: the line under it names the one cause that keeps that part from applying, or nothing.
  ...([
    ["applies", "MIMO on, supports as IIR: the MIMO IIR part applies, nothing under the control", { mimo_on: true, mimo_fir: false }],
    ["mimo-off", "MIMO off: the line names it", { mimo_on: false, mimo_fir: false }],
    ["mimo-fir", "supports calculated as FIR: the line names it", { mimo_on: true, mimo_fir: true }],
  ] as const).map(([id, title, mimo]): SpecimenDef => ({
    id: `screen.calibrate.analytic.${id}`,
    title: `보정 · 해석적 미분 (실험) on MIMO IIR, ${title}`,
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <RangeSection view={{ ...fx.splView, settings: { ...fx.splView.settings, ...mimo, peq_analytic_derivatives: false, mimo_iir_analytic_derivatives: true } }} actions={noActions} advancedOpen />
      </div>
    ),
  })),
  // The crossover card alone at the settings column's width at the smallest window, every recommendation state.
  ...([
    ["applied", "every group on its recommendation: one mark per row, no 추천값 적용", fx.splView],
    ["candidate", "another candidate chosen for the front: its cell pressed, 추천값 적용 offered", fx.xoRecOtherCandidateView],
    ["typed", "the front typed in at 90 Hz, between the candidates: named in the 현재 column", fx.xoRecManualOffView],
    ["reopened", "a reopened project: the recommended value per group, a button where it differs", fx.xoRecReopenedView],
    ["stale", "computed for other settings: the grid quieter, the warning under it", fx.xoRecStaleView],
    ["running", "a calculation running: the cells and 추천값 적용 wait", { ...fx.xoRecOtherCandidateView, running: "calibrate" }],
  ] as const).map(([id, title, view]): SpecimenDef => ({
    id: `screen.calibrate.xo-card.${id}`,
    title: `보정 · XO card: ${title}`,
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <XoSection view={view as CalibrateView} actions={noActions} onSampleRateSettings={() => {}} />
      </div>
    ),
  })),
  {
    id: "screen.calibrate.xo-rec-grid.min",
    title: "보정 · the XO candidate grid at the smallest window (1024 × 700), the front typed in at 90 Hz",
    width: 1024,
    height: 700,
    render: () => <CalibrateFrame view={fx.xoRecManualOffView} scrollTo="calibrate.settings.xo" />,
  },
  {
    id: "screen.calibrate.xo-rec-manual.min",
    title: "보정 · XO 추천 포함 turned off by a manual edit at the smallest window (1024 × 700): the run wraps as a unit",
    width: 1024,
    height: 700,
    render: () => <CalibrateFrame view={fx.xoRecManualOffView} />,
  },
  frame("target-menu", "target menu open (presets, 사용자 지정, save, load)", () => <CalibrateFrame view={fx.splView} initial={{ targetMenu: true }} />),
  frame("gd", "current result, GD with the RC band", () => <CalibrateFrame view={fx.gdView} />),
  frame("xo", "current result, XO with the draggable line", () => <CalibrateFrame view={fx.xoView} />),
  frame("ba", "BA with the table and warnings", () => <CalibrateFrame view={fx.baView} />),
  frame("stale", "stale after a mode change", () => <CalibrateFrame view={fx.staleView} />),
  frame("no-position-1", "before a run, position 1 not measured: the channel's place says so", () => <CalibrateFrame view={fx.noPosition1View} />),
  frame("loading", "curves loading after a channel change: the last curves dimmed, the status over them", () => <CalibrateFrame view={fx.loadingView} />),
  frame("failed", "failed run: cause, next step, 자세히", () => <CalibrateFrame view={fx.failedView} jobs={failedJobs} />),
  frame("subs-only", "subs-only result on BA (DBA group)", () => <CalibrateFrame view={fx.subsOnlyView} />),
  frame("mimo", "MIMO computed: SPL with the MIMO curve", () => <CalibrateFrame view={fx.mimoView} />),
  frame("mimo-scorecard", "scorecard after MIMO: before → after → MIMO in each figure, the key and the late bass", () => (
    <CalibrateFrame view={fx.mimoView} scrollTo="calibrate.scorecard.card" />
  )),
  frame("late-positions", "위치별 늦은 저음 open: three positions, position 1 the reference, with MIMO", () => (
    <CalibrateFrame view={fx.mimoView} initial={{ latePositions: true }} scrollTo="calibrate.scorecard.positions" />
  )),
  frame("mimo-stale-scorecard", "MIMO stale: the scorecard compares before and after only", () => (
    <CalibrateFrame view={fx.mimoStaleView} scrollTo="calibrate.scorecard.card" />
  )),
  frame("one-position", "one measured position: late bass there, no positions table", () => (
    <CalibrateFrame view={fx.onePositionView} scrollTo="calibrate.scorecard.card" />
  )),
  {
    id: "screen.calibrate.mimo-scorecard.min",
    title: "보정 · scorecard after MIMO at the smallest window (1024 × 700): over the graph, figures on one line",
    width: 1024,
    height: 700,
    render: () => <CalibrateFrame view={fx.mimoView} scrollTo="calibrate.scorecard.card" />,
  },
  frame("mimo-settings", "MIMO section after a run", () => <CalibrateFrame view={fx.mimoView} scrollTo="calibrate.settings.mimo" />),
  frame("gpu-auto", "automatic GPU selection and actual GPU result", () => <CalibrateFrame view={fx.gpuView} scrollTo="calibrate.settings.mimo" />),
  frame("gpu-selected", "manual GPU preference", () => <CalibrateFrame view={fx.gpuSelectedView} scrollTo="calibrate.settings.mimo" />),
  frame("gpu-iir", "saved GPU preference with IIR calculated on CPU", () => <CalibrateFrame view={fx.gpuIirReferenceView} scrollTo="calibrate.settings.mimo" />),
  frame("gpu-cpu", "manual CPU preference and previous GPU result", () => <CalibrateFrame view={fx.cpuSelectedView} scrollTo="calibrate.settings.mimo" />),
  frame("gpu-request-unavailable", "saved GPU choice unavailable: select Automatic or CPU to recover", () => <CalibrateFrame view={fx.requestedGpuUnavailableView} scrollTo="calibrate.settings.mimo" />),
  frame("gpu-request-unavailable-run", "saved GPU choice unavailable: disabled calibrate button with warning reason in verdict", () => <CalibrateFrame view={fx.requestedGpuUnavailableView} />),
  frame("gpu-unavailable", "missing runtime: normal CPU path and setup help", () => <CalibrateFrame view={fx.runtimeMissingView} scrollTo="calibrate.settings.mimo" />),
  frame("gpu-running", "compute device locked during a job", () => (
    <CalibrateFrame view={{ ...fx.runningMimoView, settings: { ...fx.runningMimoView.settings, mimo_fir: true } }} jobs={runningJobs("mimo", "engine.mimo", 11)} scrollTo="calibrate.settings.mimo" />
  )),
  frame("gpu-loading", "compute devices loading", () => <CalibrateFrame view={fx.computeLoadingView} scrollTo="calibrate.settings.mimo" />),
  frame("gpu-error", "compute status failed with retry", () => <CalibrateFrame view={fx.computeErrorView} scrollTo="calibrate.settings.mimo" />),
  frame("gpu-fallback", "GPU failure recovered on CPU: app-wide warning toast and disabled GPU selector", () => <GpuFallbackSpecimen />),
  { id: "screen.calibrate.gpu.min", title: "보정 · GPU at the smallest window", width: 1024, height: 700,
    render: () => <CalibrateFrame view={fx.gpuView} scrollTo="calibrate.settings.mimo" /> },
  frame("mimo-budget-96k", "MIMO FIR supports counted at the miniDSP's 96 kHz: past its FIR budget, the rate named in the line", () => (
    <CalibrateFrame view={fx.minidspView} scrollTo="calibrate.settings.mimo" />
  )),
  frame("mode-fir-over-96k", "mixed mode at the miniDSP's 96 kHz: the channel FIR past its taps per channel, one warning line", () => (
    <CalibrateFrame view={fx.minidspView} scrollTo="calibrate.settings.mode" />
  )),
  frame("mimo-running", "MIMO computing: 보정 계산 and the other jobs are off", () => (
    <CalibrateFrame view={fx.runningMimoView} jobs={runningJobs("mimo", "engine.mimo_iir", 11)} scrollTo="calibrate.settings.ba" />
  )),
  frame("settings", "settings: mode and correction range", () => <CalibrateFrame view={fx.splView} scrollTo="calibrate.settings" />),
  frame("no-subs", "no subs: the XO section says why", () => <CalibrateFrame view={fx.noSubsView} scrollTo="calibrate.settings.xo" />),
  frame("no-subs-run", "no subs: no XO 추천 포함 beside 다시 보정하기, only MIMO 함께 계산", () => <CalibrateFrame view={fx.noSubsView} />),
  frame("ba-settings", "BA settings: a fixed sub chosen in the card body", () => <CalibrateFrame view={fx.baView} scrollTo="calibrate.settings.ba" initial={{ editSub: "SW2" }} />),
  frame("ba-editor", "BA editor: values, fixed filters and MIMO support of a fixed sub", () => (
    <CalibrateFrame view={fx.baView} scrollTo="calibrate.ba.values" initial={{ editSub: "SW2" }} />
  )),
  frame("ba-single", "BA settings with one subwoofer: fixed protective filters and MIMO support", () => (
    <CalibrateFrame view={fx.planViews.oneSub} scrollTo="calibrate.settings.ba" />
  )),
  frame("ba-none", "BA settings with no subwoofer: none notice", () => (
    <CalibrateFrame view={fx.noSubsView} scrollTo="calibrate.settings.ba" />
  )),
  {
    id: "screen.calibrate.ba-two",
    title: "보정 · BA settings with two subwoofers (SW1, SW2): multi-sub modes, editor and folded 고급",
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <BaSection view={fx.baTwoSubsView} actions={noActions} onSampleRateSettings={noop} />
      </div>
    ),
  },
  // The target card, first of the settings (ADR 0065).
  frame("target", "settings of a new project: the target card first, on 기본", () => (
    <CalibrateFrame view={fx.targetViews.default} scrollTo="calibrate.settings" />
  )),
  {
    id: "screen.calibrate.target.min",
    title: "보정 · target card with an edited target at the smallest window (1024 × 700)",
    width: 1024,
    height: 700,
    render: () => <CalibrateFrame view={fx.targetViews.custom} scrollTo="calibrate.settings" />,
  },
  ...([
    ["default", "기본, a new project's curve", 720],
    ["flat", "플랫", 720],
    ["harman", "하만", 720],
    ["cinema", "시네마", 720],
    ["custom", "an edited target: 사용자 지정 listed and chosen", 720],
    ["harman", "하만 at narrow width (500 px)", 500],
    ["custom", "an edited target at narrow width (500 px)", 500],
  ] as const).map(([name, title, width]): SpecimenDef => ({
    id: `screen.calibrate.target-card.${name}${width === 500 ? ".narrow" : ""}`,
    title: `보정 · target card: ${title}`,
    width,
    render: () => (
      <div className="calibrate-settings">
        <TargetSection view={fx.targetViews[name]} actions={noActions} onShowGraph={noop} />
      </div>
    ),
  })),
  frame("mode-active-badge", "mode card folded with main delay off in the 고급 row summary", () => (
    <CalibrateFrame view={fx.mainDelayOffViews.on} initial={{ modeAdvanced: false }} scrollTo="calibrate.settings.mode" />
  )),
  {
    id: "screen.calibrate.mode-advanced-open",
    title: "보정 · mode card with 고급 open",
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <ModeSection view={fx.splView} actions={noActions} advancedOpen />
      </div>
    ),
  },
  frame("range-active-badge", "range card folded with non-default advanced options in the 고급 row summary", () => (
    <CalibrateFrame view={fx.rangeActiveBadgeView} initial={{ rangeAdvanced: false }} scrollTo="calibrate.settings.range" />
  )),
  {
    id: "screen.calibrate.range-advanced-open",
    title: "보정 · range card with 고급 open showing all five groups",
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <RangeSection view={fx.splView} actions={noActions} advancedOpen />
      </div>
    ),
  },
  {
    id: "screen.calibrate.xo-advanced-open",
    title: "보정 · crossover card with 고급 open showing crossover PEQ controls",
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <XoSection view={fx.splView} actions={noActions} onSampleRateSettings={noop} advancedOpen />
      </div>
    ),
  },
  {
    id: "screen.calibrate.ba-advanced-open",
    title: "보정 · BA card (two subwoofers) with 고급 open showing infra crossover",
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <BaSection view={fx.baTwoSubsView} actions={noActions} onSampleRateSettings={noop} advancedOpen />
      </div>
    ),
  },
  frame("mimo-active-badge", "MIMO card folded with non-default advanced options in the 고급 row summary", () => (
    <CalibrateFrame view={fx.mimoActiveBadgeView} initial={{ mimoAdvanced: false }} scrollTo="calibrate.settings.mimo" />
  )),
  {
    id: "screen.calibrate.mimo-summary.narrow",
    title: "보정 · MIMO card folded at narrow width (500 px): 고급 row summary wraps cleanly",
    width: 500,
    render: () => (
      <div className="calibrate-settings">
        <MimoSection view={fx.mimoActiveBadgeView} actions={noActions} onSampleRateSettings={noop} advancedOpen={false} />
      </div>
    ),
  },
  {
    id: "screen.calibrate.mimo-iir",
    title: "보정 · MIMO card with IIR supports (FIR off): compute device hidden",
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <MimoSection view={fx.mimoView} actions={noActions} onSampleRateSettings={noop} />
      </div>
    ),
  },
  {
    id: "screen.calibrate.mimo-fir",
    title: "보정 · MIMO card with FIR supports on: subordinate indented compute device control under FIR switch",
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <MimoSection view={fx.gpuView} actions={noActions} onSampleRateSettings={noop} />
      </div>
    ),
  },
  {
    id: "screen.calibrate.mimo-advanced-open",
    title: "보정 · MIMO card with 고급 open showing per-position guard and advanced options",
    width: 720,
    render: () => (
      <div className="calibrate-settings">
        <MimoSection view={fx.mimoView} actions={noActions} onSampleRateSettings={noop} advancedOpen />
      </div>
    ),
  },
  frame("ultra", "초고지연 mode and its delay limit", () => <CalibrateFrame view={fx.ultraView} scrollTo="calibrate.settings.mode" />),
  ...RANGE_SPECIMENS.map(([id, title, view, open]) =>
    frame(`range-${id}`, `RC upper limit: ${title}`, () => (
      <CalibrateFrame view={view} initial={open ? { rangeAdvanced: true } : undefined} scrollTo="calibrate.settings.range" />
    )),
  ),
  ...([
    ["volume", "strict Schroeder with room volume (42 m³) at wide width (1440 × 800): RC upper display beside room inputs", fx.rangeViews.strictWithVolume],
    ["stale", "strict Schroeder with room volume after a settings change at wide width (1440 × 800): the kept 154 Hz marked 다시 계산 필요", fx.rangeViews.strictWithVolumeStale],
    ["strict", "strict Schroeder without room volume at wide width (1440 × 800): RC upper warning beside room inputs", fx.rangeViews.strict],
    ["lenient", "lenient Schroeder without room volume at wide width (1440 × 800): RC upper warning beside room inputs", fx.rangeViews.lenient],
    ["agreement", "position agreement at wide width (1440 × 800): RC upper display beside agreement note", fx.rangeViews.agreement],
    ["manual", "manual upper limit at wide width (1440 × 800): RC upper display beside manual input", fx.rangeViews.manual],
  ] as const).map(([id, title, view]): SpecimenDef => ({
    id: `screen.calibrate.range-${id}.wide`,
    title: `보정 · RC upper limit: ${title}`,
    width: 1440,
    height: 800,
    render: () => <CalibrateFrame view={view} scrollTo="calibrate.settings.range" />,
  })),
  {
    id: "screen.calibrate.range-volume.narrow",
    title: "보정 · RC upper limit with room volume at narrow width (500 px): accent summary strip",
    width: 500,
    render: () => (
      <div className="calibrate-settings">
        <RangeSection view={fx.rangeViews.strictWithVolume} actions={noActions} />
      </div>
    ),
  },
  {
    id: "screen.calibrate.range-stale.narrow",
    title: "보정 · RC upper limit after a settings change at narrow width (500 px): the kept 154 Hz marked 다시 계산 필요",
    width: 500,
    render: () => (
      <div className="calibrate-settings">
        <RangeSection view={fx.rangeViews.strictWithVolumeStale} actions={noActions} />
      </div>
    ),
  },
  {
    id: "screen.calibrate.range-strict.narrow",
    title: "보정 · RC upper limit without room volume at narrow width (500 px): warning summary strip",
    width: 500,
    render: () => (
      <div className="calibrate-settings">
        <RangeSection view={fx.rangeViews.strict} actions={noActions} />
      </div>
    ),
  },
  {
    id: "screen.calibrate.range-lenient.narrow",
    title: "보정 · RC upper limit lenient Schroeder without room volume at narrow width (500 px): warning summary strip",
    width: 500,
    render: () => (
      <div className="calibrate-settings">
        <RangeSection view={fx.rangeViews.lenient} actions={noActions} />
      </div>
    ),
  },
  {
    id: "screen.calibrate.range-agreement.narrow",
    title: "보정 · RC upper limit position agreement at narrow width (500 px): accent summary strip",
    width: 500,
    render: () => (
      <div className="calibrate-settings">
        <RangeSection view={fx.rangeViews.agreement} actions={noActions} />
      </div>
    ),
  },
  {
    id: "screen.calibrate.range-manual.narrow",
    title: "보정 · RC upper limit manual at narrow width (500 px): accent summary strip",
    width: 500,
    render: () => (
      <div className="calibrate-settings">
        <RangeSection view={fx.rangeViews.manual} actions={noActions} />
      </div>
    ),
  },
  {
    id: "screen.calibrate.range.min",
    title: "보정 · RC upper limit at the smallest window (1024 × 700): strict Schroeder without room volume",
    width: 1024,
    height: 700,
    render: () => <CalibrateFrame view={fx.rangeViews.strict} scrollTo="calibrate.settings.range" />,
  },
  { id: "screen.calibrate.rc-lines", title: "보정 · the RC line for each kind of evidence, then a missing volume and a note from before the bases", width: 720, render: () => <RcLines /> },
  // Extra correction bands (ADR 0024) under Range 고급.
  frame("range-extra-none", "extra correction bands: none, only 보정 구간 추가", () => (
    <CalibrateFrame view={fx.extraBandViews.none} initial={{ rangeAdvanced: true }} scrollTo="calibrate.range.extra" />
  )),
  frame("range-extra-two", "two extra bands (2–4 kHz, 15–20 kHz): a row each with its edges and 빼기, then 보정 구간 추가", () => (
    <CalibrateFrame view={fx.extraBandViews.two} initial={{ rangeAdvanced: true }} scrollTo="calibrate.range.extra" />
  )),
  frame("range-extra-refused", "the second band's upper edge refused (12000 Hz, below its lower edge): the reason at that input, the stored 20000 Hz in it", () => (
    <CalibrateFrame view={fx.extraBandViews.refused} initial={{ rangeAdvanced: true }} scrollTo="calibrate.range.extra" />
  )),
  frame("range-extra-four", "four extra bands: the add action hidden", () => (
    <CalibrateFrame view={fx.extraBandViews.four} initial={{ rangeAdvanced: true }} scrollTo="calibrate.range.extra" />
  )),
  frame("spl-extra-band", "SPL with an extra band at 15–20 kHz: shaded outside the RC band and it, its label left of its edge", () => <CalibrateFrame view={fx.extraBandViews.one} />),
  frame("spl-extra-bands", "SPL with two extra bands: shaded outside the RC band and both; a label that finds no room is left out", () => <CalibrateFrame view={fx.extraBandViews.two} />),
  frame("rc-bands-notes", "calculation notes open: the merged band set after the recorded extra-band calculation (1–2 kHz, 15–20 kHz)", () => (
    <CalibrateFrame view={fx.extraBandViews.calculated} initial={{ notesOpen: true }} scrollTo="calibrate.verdict.notes" />
  )),
  { id: "screen.calibrate.rc-bands-lines", title: "보정 · the band set line for one extra band, two bands, and a band merged with the RC band", width: 720, render: () => <RcBandsLines /> },
  // A main against the others' polarity (ADR 0033) and the dips the limit filled only partly (ADR 0034).
  frame("polarity-reversed", "a reversed main: the warning with what to do and its flip button above the figures", () => <CalibrateFrame view={fx.polarityDipView} />),
  frame("dip-limit-notes", "calculation notes open: the dip-limit line naming each dip and how far it was filled", () => (
    <CalibrateFrame view={fx.polarityDipView} initial={{ notesOpen: true }} scrollTo="calibrate.verdict.notes" />
  )),
  // Unified low-limit control (ADR 0064) in the Range card body.
  frame("low-protect-off", "unified low limit off (the default) in the Range card body", () => (
    <CalibrateFrame view={fx.lowProtectViews.off} scrollTo="calibrate.settings.range" />
  )),
  frame("low-protect-on", "unified low limit automatic lower limit in the Range card body", () => (
    <CalibrateFrame view={fx.lowProtectViews.on} scrollTo="calibrate.settings.range" />
  )),
  frame("low-limit-manual", "unified low limit manual (25 Hz) in the Range card body", () => (
    <CalibrateFrame view={fx.lowProtectViews.manual} scrollTo="calibrate.settings.range" />
  )),
  {
    id: "screen.calibrate.low-limit-manual.narrow",
    title: "보정 · unified low limit manual (25 Hz) at narrow width (500 px)",
    width: 500,
    render: () => (
      <div className="calibrate-settings">
        <RangeSection view={fx.lowProtectViews.manual} actions={noActions} />
      </div>
    ),
  },
  frame("low-protect-result", "automatic low limit with an unheld sub bus boost warning and the notes open, a line per channel", () => (
    <CalibrateFrame view={fx.lowProtectViews.unheld} initial={{ notesOpen: true }} />
  )),
  { id: "screen.calibrate.low-protect-lines", title: "보정 · the 극저역 보호 line for a sub's high-pass, a sub keeping the user's, a main, and the bus warning", width: 720, render: () => <LowProtectLines /> },
  // 저음 도착 맞추기, 고역 위상 맞추기 and 방 울림 줄이기 (ADR 0025, 0030): integrated under Range 고급.
  frame("lf-off", "도착 시간, 위상, 울림 off (the default) under Range 고급", () => (
    <CalibrateFrame view={fx.lfViews.off} initial={{ rangeAdvanced: true }} scrollTo="calibrate.range.lf" />
  )),
  frame("lf-on", "저음 도착 맞추기, 고역 위상 맞추기 and 방 울림 줄이기 on in 표준 mode", () => (
    <CalibrateFrame view={fx.lfViews.on} initial={{ rangeAdvanced: true }} scrollTo="calibrate.range.lf" />
  )),
  frame("lf-mixed", "저음 도착 맞추기 on in 저지연 mode: it aligns only part of the way, said under the switch", () => (
    <CalibrateFrame view={fx.lfViews.mixed} initial={{ rangeAdvanced: true }} scrollTo="calibrate.range.lf" />
  )),
  frame("lf-zero", "최소 지연 mode with all stored on: 저음 도착 맞추기 and 고역 위상 맞추기 off with the reason, 방 울림 줄이기 still on", () => (
    <CalibrateFrame view={fx.lfViews.zero} initial={{ rangeAdvanced: true }} scrollTo="calibrate.range.lf" />
  )),
  frame("lf-result", "all on in 표준 mode: the notes open, a 저음 도착 line, the cut modes and the unwound 고역 위상 for each main", () => (
    <CalibrateFrame view={fx.lfViews.on} initial={{ notesOpen: true }} scrollTo="calibrate.verdict.notes" />
  )),
  { id: "screen.calibrate.lf-lines", title: "보정 · the 저음 도착 맞추기, 방 울림 줄이기 and 고역 위상 맞추기 lines: aligned, held by the limit, not measured, cut modes, nothing to cut, unwound, held by the delay limit, no span to unwind", width: 720, render: () => <LfLines /> },
  frame("tutorial", "tutorial accent", () => (
    <Scoped tutorial>
      <CalibrateFrame view={fx.splView} fileName="튜토리얼.secs" />
    </Scoped>
  )),
  {
    id: "screen.calibrate.ba.min",
    title: "보정 · BA at the smallest window (1024 × 700)",
    width: 1024,
    height: 700,
    render: () => <CalibrateFrame view={fx.baView} />,
  },
];
