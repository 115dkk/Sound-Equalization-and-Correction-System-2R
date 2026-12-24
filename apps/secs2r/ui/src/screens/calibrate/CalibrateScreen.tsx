// The 보정 step (upstream wizard/step_calibration.py). Results first: the
// verdict with the run beside it, the per-channel scorecard and one graph;
// then the settings that change them, in six sections grouped by what they
// change. The screen draws the view and reports what the user did;
// useCalibrateScreen.ts builds the one and wires the other.
import { useRef, useState, type ReactNode } from "react";
import type { PrimaryAction } from "../../app/StepHeader";
import type { Translate } from "../../i18n/react";
import { StatusPill } from "../../ui";
import { scrollToTop } from "./controls";
import { ResultGraph } from "./ResultGraph";
import { Scorecard, Verdict } from "./Results";
import { Settings } from "./Settings";
import { RUNNING_TEXT } from "./text";
import { calibrateStepState, type CalibrateActions, type CalibrateView } from "./types";
import "./calibrate.css";

export type CalibrateScreenProps = {
  view: CalibrateView;
  actions: CalibrateActions;
  /**
   * Gallery and tests: start with the target menu open, the BA 고급 part open
   * on this sub, 위치별 늦은 저음 open, a settings card's 고급 open or folded,
   * or the result card's calculation notes open.
   */
  initial?:
    | {
        targetMenu?: boolean | undefined;
        editSub?: string | undefined;
        latePositions?: boolean | undefined;
        modeAdvanced?: boolean | undefined;
        rangeAdvanced?: boolean | undefined;
        xoAdvanced?: boolean | undefined;
        /** Draw the BA card's 고급 open: the tutorial's infra quest points inside it. */
        baAdvanced?: boolean | undefined;
        mimoAdvanced?: boolean | undefined;
        notesOpen?: boolean | undefined;
      }
    | undefined;
  /** The step is blocked (the header says why); the screen's own rule when omitted. */
  blocked?: boolean | undefined;
};

export function CalibrateScreen({ view, actions, initial, blocked }: CalibrateScreenProps) {
  const computed = view.results.calibration !== null;
  const [sampleRateRequest, setSampleRateRequest] = useState(0);
  const openSampleRateSettings = () => setSampleRateRequest((request) => request + 1);
  const root = useRef<HTMLDivElement>(null);
  /** 타겟 곡선's 'SPL 그래프로 이동': the SPL tab open and focused, the graph in view. */
  const showSplGraph = () => {
    if (view.tab !== "spl") actions.selectTab("spl");
    root.current?.querySelector<HTMLElement>('[data-ui="calibrate.tab.spl"]')?.focus({ preventScroll: true });
    const graph = root.current?.querySelector<HTMLElement>('[data-ui="calibrate.graph"]');
    if (graph) scrollToTop(graph);
  };
  return (
    <div className="calibrate" data-ui="calibrate" ref={root}>
      <Verdict
        view={view}
        actions={actions}
        blocked={blocked ?? calibrateStepState(view).status === "blocked"}
        onSampleRateSettings={openSampleRateSettings}
        notesOpen={initial?.notesOpen}
      />
      <div className={["calibrate-results", !computed && "calibrate-results--preview"].filter(Boolean).join(" ")}>
        {computed && (
          <div className="calibrate-scorecard-slot">
            <Scorecard view={view} actions={actions} positionsOpen={initial?.latePositions} />
          </div>
        )}
        <ResultGraph view={view} actions={actions} menuOpen={initial?.targetMenu} />
      </div>
      <Settings
        view={view}
        actions={actions}
        editSub={initial?.editSub}
        modeAdvanced={initial?.modeAdvanced}
        rangeAdvanced={initial?.rangeAdvanced}
        xoAdvanced={initial?.xoAdvanced}
        baAdvanced={initial?.baAdvanced}
        mimoAdvanced={initial?.mimoAdvanced}
        sampleRateRequest={sampleRateRequest}
        onSampleRateSettings={openSampleRateSettings}
        onShowGraph={showSplGraph}
      />
    </div>
  );
}

/**
 * The step header: beside the title, the job of this screen that runs or
 * the stale result. 보정 계산 is not here but in the result card, beside
 * what it computes from (DESIGN.md §1); it is off while another of this
 * screen's jobs runs (XO 추천, 서브만, MIMO), and this pill names that job,
 * and names MIMO too while 보정 계산 computes it.
 */
export function calibrateHeader(view: CalibrateView, t: Translate): { primary?: PrimaryAction; status?: ReactNode } {
  const running = view.running;
  const status = running ? (
    <StatusPill tone="busy" data-ui="calibrate.running">
      {t(running === "calibrate" && view.runningMimo ? "calibrate.running.calibrate_mimo" : RUNNING_TEXT[running])}
    </StatusPill>
  ) : view.results.calibration?.stale ? (
    <StatusPill tone="warning" data-ui="calibrate.stale">
      {t("frame.status.calibration.stale")}
    </StatusPill>
  ) : undefined;
  return { status };
}
