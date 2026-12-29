import { HelpTip } from "../../ui/HelpTip";
import { useProjectIdentity } from "../../state/react";
// The settings that change the correction, in six sections grouped by what
// they change: 타겟 곡선, 모드, 보정 범위, 크로스오버, 서브 정렬 (BA), MIMO.
// The target comes first: the others say how the correction reaches it
// (ADR 0065). Every other change goes through `changeSetting`
// (calibration_settings_edit); all of them only mark the result stale.
// Experiments, resource budgets and secondary options sit under 고급
// (ADR 0038), with an inline summary on the folded 고급 row naming any
// non-default option; every correction mode stays in the mode selector. MIMO
// is chosen beside 보정 계산 too (MIMO 함께 계산, P142); its card keeps the
// details and MIMO만 계산. So is XO 추천 포함 (ADR 0028); the crossover card
// has its switch as well. The simple controls are rows of settingRows.ts,
// drawn by `SettingRow` (ADR 0055); the cards say which rows they show and
// where.
import { ComputeControl, requestedGpuBlocked } from "./ComputeControl";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { errorText } from "../../app/jobs/jobText";
import { useNumber, useT } from "../../i18n/react";
import type { BandType } from "../../ipc/bindings/BandType";
import type { CalibrationSettings } from "../../ipc/bindings/CalibrationSettings";
import type { RcBand } from "../../ipc/bindings/RcBand";
import { Advanced, Button, Card, ErrorNotice, IconButton, NumberField, Segmented, Select, Toggle, type Option } from "../../ui";
import { Icon } from "../../ui/Icon";
import { roleCode } from "../../ui/maps/geometry";
import { colorTokens } from "../../ui/plot/series";
import {
  AGREEMENT_MIN_POSITIONS,
  BAND_TYPES,
  BOOST_DEFAULT_DB,
  INFRA_DEFAULT_HZ,
  LIMITS,
  LOW_LIMIT_KINDS,
  LOW_LIMIT_MANUAL_START_HZ,
  MAX_EXTRA_BANDS,
  NEW_PROJECT_MIMO_MAX_SUPPORTS,
  RC_HI_FALLBACK_HZ,
  SUB_LIMITS,
  MIMO_EARLY_DEFAULT_MS,
  MIMO_MIN_POSITIONS,
  ALLPASS_Q_DEFAULT,
  UPPER_CHOICES,
  infraState,
  layoutOf,
  mimoIncluded,
  rejectionPlace,
  roomVolume,
  subModeChoice,
  subOf,
  subValuesApply,
  upperChoice,
  upperEdits,
  usesSchroeder,
  xoCurrent,
  xoPeqBand,
  xoRecInclude,
  xoRecOffByEdit,
  type LowLimitKind,
  type RejectionPlace,
  type UpperChoice,
} from "./settingsView";
import { FAILED_TEXT, MODE_EFFECT, MODE_NAME, bandTypeText, filterSpec, groupName, modeSpecText, noteLines, noticeText, rangeRejectionText, subRoles, targetEffect, targetLevels, targetName, targetPresets, xoGroups } from "./text";
import { DESIGN_RATE, rateText, rateTaps, overTapBudget } from "../system/outputRate";
import { SUB_FILTER_ROWS, type BandTypeChoice, type CalibrateActions, type CalibrateJob, type CalibrateView, type SettingEdit, type SubFilterField, type SubLayout, type SubModeChoice } from "./types";
import { SettingRow, TargetShape, scrollToTop } from "./controls";
import { XoRecommendation } from "./XoRecommendation";
import { rowShown, settingRow, type SettingRowId } from "./settingRows";

type Props = { view: CalibrateView; actions: CalibrateActions };
type FailureProps = Props & { onSampleRateSettings: () => void };

function useProjectOpen(defaultOpen: boolean): [boolean, (open: boolean) => void] {
  const project = useProjectIdentity();
  const [open, setOpen] = useState(defaultOpen);
  const owner = useRef(project);
  useLayoutEffect(() => {
    if (owner.current !== project) {
      owner.current = project;
      setOpen(defaultOpen);
    }
  }, [project, defaultOpen]);
  return [open, setOpen];
}

function SettingsCard({ id, title, help, actions, children }: { id: string; title: string; help: ReactNode; actions?: ReactNode; children: ReactNode }) {
  return (
    <Card title={title} help={help} actions={actions} className="calibrate-settings__card" data-ui={`calibrate.settings.${id}`} id={`calibrate.settings.${id}`}>
      {children}
    </Card>
  );
}

/** The last failure of a section's job: cause, next step and 자세히. A running job shows on its busy button and in the header. */
function JobFailure({ view, actions, onSampleRateSettings, job, id }: FailureProps & { job: CalibrateJob; id: string }) {
  const t = useT();
  if (view.failure?.job === job) {
    const text = errorText(t, view.failure.error);
    const sampleRate = view.failure.error.params.reason === "measurement_sample_rate";
    return <ErrorNotice id={`${id}.failed`}
      cause={text.generic ? t(FAILED_TEXT[job]) : `${t(FAILED_TEXT[job])} ${text.cause}`}
      next={text.next} detail={view.failure.error.detail} code={view.failure.error.code}
      action={view.failure.error.code === "engine_input" && !text.generic ? (
        <Button variant="secondary" data-ui={`${id}.failed.${sampleRate ? "sample_rate" : "measurements"}`} onClick={sampleRate ? onSampleRateSettings : actions.goToMeasurements}>
          {t(sampleRate ? "calibrate.failed.sample_rate_settings" : "calibrate.failed.inspect_measurements")}
        </Button>
      ) : undefined} />;
  }
  return null;
}

/** This input policy applies to every calculation, independently of the filter mode. */
function SampleRateSettings({ view, actions, request }: Props & { request: number }) {
  const t = useT();
  const root = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (request === 0) return;
    const choice = root.current?.querySelector<HTMLButtonElement>('[role="radio"][aria-checked="true"]');
    choice?.focus({ preventScroll: true });
    if (root.current) scrollToTop(root.current);
  }, [request]);
  return (
    <div ref={root} data-ui="calibrate.settings.input">
      <Advanced key={request} id="calibrate.input.details" label={t("calibrate.sample_rate.title")} defaultOpen={request > 0 || view.settings.sample_rate_policy === "resample"}>
        <SettingRow id="calibrate.sample_rate_policy" view={view} change={actions.changeSetting} />
      </Advanced>
    </div>
  );
}

/* ── 타겟 곡선 ──────────────────────────────────────────────────────────── */

/** The choice shown while the target is none of the presets. No service name: `preset` is null then. */
const CUSTOM_TARGET = "custom";

/** The target card (exported for the gallery's card specimens). `onShowGraph` brings the SPL graph, where the points are dragged, into view. */
export function TargetSection({ view, actions, onShowGraph }: Props & { onShowGraph: () => void }) {
  const t = useT();
  const number = useNumber();
  const { target } = view;
  const current = target.preset ?? CUSTOM_TARGET;
  const options: Option<string>[] = targetPresets(t, target).map(({ name, label }) => ({ value: name, label }));
  // A state, not a command: the target becomes 사용자 지정 by editing or loading it, so it is listed only then.
  if (target.preset === null) options.push({ value: CUSTOM_TARGET, label: targetName(t, null) });
  return (
    <SettingsCard id="target" title={t("calibrate.target.title")} help={t("calibrate.target.description")}>
      <Segmented
        id="calibrate.target.choice"
        label={t("calibrate.target.choice")}
        value={current}
        options={options}
        hint={
          <span className="calibrate-target">
            <TargetShape points={target.points} />
            <span className="calibrate-target__text">
              <span data-ui="calibrate.target.effect">{targetEffect(t, target.preset)}</span>
              <span className="calibrate-target__levels tabular" data-ui="calibrate.target.levels">{targetLevels(t, number, target)}</span>
            </span>
          </span>
        }
        onChange={(name) => {
          if (name !== current) actions.applyTargetPreset(name);
        }}
      />
      <div className="calibrate-actions">
        <p className="calibrate-line" data-ui="calibrate.target.adjust">{t("calibrate.target.adjust")}</p>
        <Button data-ui="calibrate.target.adjust.open" onClick={onShowGraph}>
          {t("calibrate.target.adjust.open")}
        </Button>
      </div>
      <div className="calibrate-actions calibrate-target-files">
        <Button variant="quiet" icon="save" data-ui="calibrate.settings.target.save" onClick={actions.saveTarget}>
          {t("calibrate.target.save")}
        </Button>
        <Button variant="quiet" icon="folder" data-ui="calibrate.settings.target.load" onClick={actions.loadTarget}>
          {t("calibrate.target.load")}
        </Button>
      </div>
    </SettingsCard>
  );
}

/* ── 모드 ───────────────────────────────────────────────────────────────── */

/** The mode card (exported for the gallery's card specimens). */
export function ModeSection({ view, actions, advancedOpen }: Props & { advancedOpen?: boolean | undefined }) {
  const t = useT();
  const number = useNumber();
  const s = view.settings;
  const [open, setOpen] = useProjectOpen(advancedOpen ?? s.main_delay_off);
  const activeItems = s.main_delay_off ? [t("calibrate.mode.main_delay_off")] : [];
  const modeRows: ReactNode[] = [
    <SettingRow id="calibrate.mode.main_delay_off" key="main_delay_off" view={view} change={actions.changeSetting} />,
  ];
  return (
    <SettingsCard
      id="mode"
      title={t("calibrate.mode.title")}
      help={<>{t("calibrate.mode.description")}<p>{t(MODE_EFFECT[s.mode])}</p></>}
    >
      <SettingRow id="calibrate.mode" view={view} change={actions.changeSetting} />
      <div className="calibrate-mode-text">
        <p className="calibrate-line tabular" data-ui="calibrate.mode.latency">
          {view.modeSpec.max_latency_ms === 0
            ? t("calibrate.mode.latency.zero")
            : t("calibrate.mode.latency.max", { ms: number(view.modeSpec.max_latency_ms) })}
        </p>
        <span className="ui-heading-help" data-ui="calibrate.mode.spec">
          <span id="calibrate.mode.spec.label">{t("calibrate.mode.spec.title")}</span>
          <HelpTip id="calibrate.mode.spec.help" labelledBy="calibrate.mode.spec.label" content={modeSpecText(t, number, view.modeSpec)} />
        </span>
      </div>
      {rowShown("calibrate.mode.ultra_ms", view) && (
        <div className="calibrate-fields">
          <SettingRow id="calibrate.mode.ultra_ms" view={view} change={actions.changeSetting} />
        </div>
      )}
      <ChannelFirOver view={view} />
      <FirTapEstimate view={view} />
      {/* Left on, it stays in view: the section opens with it (ADR 0061). */}
      <Advanced id="calibrate.mode.advanced" count={modeRows.length} summary={activeItems} open={open} onOpenChange={setOpen}>
        {modeRows}
      </Advanced>
    </SettingsCard>
  );
}

/**
 * The mode's channel FIR against the DSP's taps per channel, both at the
 * DSP's output rate (ADR 0017): one warning line when it does not fit, with
 * the rate named when it is not 48 kHz.
 */
function ChannelFirOver({ view }: { view: CalibrateView }) {
  const t = useT();
  const number = useNumber();
  const taps = rateTaps(view.modeSpec.fir_taps_by_rate, view.outputRate);
  if (!overTapBudget(taps, view.firTaps)) return null;
  const params = { taps: number(taps), limit: number(view.firTaps), rate: rateText(number, view.outputRate), mode: t(MODE_NAME.zero) };
  return (
    <p className="calibrate-hint calibrate-hint--warning calibrate-fir-over" data-ui="calibrate.mode.fir_over">
      <Icon name="warning" size={16} className="calibrate-fir-over__icon" />
      <span>{view.outputRate === DESIGN_RATE ? t("calibrate.mode.fir_over", params) : t("calibrate.mode.fir_over.rate", params)}</span>
    </p>
  );
}

/* ── 보정 범위 ──────────────────────────────────────────────────────────── */

function RoomDims({ settings, change }: { settings: CalibrationSettings; change: (edit: SettingEdit) => void }) {
  const t = useT();
  // Partial dimensions are an edit in progress: only all three set the volume.
  const [dims, setDims] = useState<[number, number, number]>(() => settings.room_dims_m ?? [0, 0, 0]);
  const project = useProjectIdentity();
  const owner = useRef(project);
  useLayoutEffect(() => {
    if (owner.current !== project) setDims(settings.room_dims_m ?? [0, 0, 0]);
    else if (settings.room_dims_m) setDims(settings.room_dims_m);
    else setDims((d) => (d.every((v) => v > 0) ? [0, 0, 0] : d));
    owner.current = project;
  }, [project, settings.room_dims_m]);
  const set = (index: number, value: number) => {
    const next: [number, number, number] = [...dims];
    next[index] = value;
    setDims(next);
    if (roomVolume(next) !== null || settings.room_dims_m !== null) change({ kind: "room_dims", dims: next });
  };
  const names = ["w", "d", "h"] as const;
  return (
    <fieldset className="calibrate-group" data-ui="calibrate.range.dims">
      <legend className="ui-field__label ui-heading-help"><span id="calibrate.range.dims.label">{t("calibrate.range.dims")}</span><HelpTip id="calibrate.range.dims.help" labelledBy="calibrate.range.dims.label" content={t("calibrate.range.dims.hint")} /></legend>
      <div className="calibrate-fields calibrate-fields--tight">
        {names.map((name, index) => (
          <NumberField
            key={name}
            id={`calibrate.range.dims.${name}`}
            label={t(`calibrate.range.dims.${name}`)}
            value={dims[index]!}
            min={LIMITS.dim[0]}
            max={LIMITS.dim[1]}
            step={0.1}
            digits={1}
            unit="m"
            size={4}
            onChange={(value) => set(index, value)}
          />
        ))}
      </div>
    </fieldset>
  );
}

/** Where the experimental closed-form derivatives apply (D43, D44); two settings, one choice. */
type AnalyticScope = "off" | "peq" | "mimo" | "both";
const ANALYTIC_SCOPES: readonly AnalyticScope[] = ["off", "peq", "mimo", "both"];

function analyticScope(s: CalibrationSettings): AnalyticScope {
  if (s.peq_analytic_derivatives) return s.mimo_iir_analytic_derivatives ? "both" : "peq";
  return s.mimo_iir_analytic_derivatives ? "mimo" : "off";
}

/**
 * The one cause, when the chosen scope includes MIMO IIR, that keeps it from
 * applying now: MIMO is off, or its supports are calculated as FIR. When the
 * MIMO IIR part applies there is nothing to say (the rule is in the help).
 */
function analyticMimoHint(t: ReturnType<typeof useT>, scope: AnalyticScope, mimoOn: boolean, mimoFir: boolean): string | undefined {
  if (scope !== "mimo" && scope !== "both") return undefined;
  if (!mimoOn) return t("calibrate.analytic.mimo_off");
  if (mimoFir) return t("calibrate.analytic.mimo_fir");
  return undefined;
}

const LOW_LIMIT_NAME = {
  off: "calibrate.range.low_limit.off",
  auto: "calibrate.range.low_limit.auto",
  manual: "calibrate.range.low_limit.manual",
} as const satisfies Record<LowLimitKind, string>;

const LOW_LIMIT_EFFECT = {
  off: "calibrate.range.low_limit.off.effect",
  auto: "calibrate.range.low_limit.auto.effect",
  manual: "calibrate.range.low_limit.manual.effect",
} as const satisfies Record<LowLimitKind, string>;

/** Each low-limit choice in one sentence by its effect (ADR 0064). */
function LowLimitHelp() {
  const t = useT();
  return (
    <ul>
      {LOW_LIMIT_KINDS.map((kind) => (
        <li key={kind}>
          <strong>{t(LOW_LIMIT_NAME[kind])}</strong>: {t(LOW_LIMIT_EFFECT[kind])}
        </li>
      ))}
    </ul>
  );
}

/** Decimal places needed to show a legacy fractional low limit without rounding < 20 Hz up to 20 Hz. */
function lowLimitDigits(hz: number): number {
  if (Number.isInteger(hz)) return 0;
  for (const d of [1, 2, 3]) {
    const rounded = Number(hz.toFixed(d));
    if (Math.abs(rounded - hz) < 1e-9 && !(hz < LIMITS.low_limit[0] && rounded >= LIMITS.low_limit[0])) return d;
  }
  return 3;
}

/**
 * Unified low-limit control in the range card body (ADR 0064): Off, Automatic
 * lower limit (measured roll-off boost protection + sub high-pass), or Manual
 * frequency (20–200 Hz, stopping main RC and sub-bus/bundle PEQ without a sub
 * high-pass).
 */
function LowLimitControl({ view, actions, lowRefused }: Props & { lowRefused?: string | undefined }) {
  const t = useT();
  const s = view.settings;
  const kind = s.low_limit.kind;
  const choose = (next: LowLimitKind) => {
    if (next === kind) return;
    if (next === "off") void actions.changeSetting({ kind: "low_limit", value: { kind: "off" } });
    else if (next === "auto") void actions.changeSetting({ kind: "low_limit", value: { kind: "auto" } });
    else void actions.changeSetting({ kind: "low_limit", value: { kind: "manual", hz: LOW_LIMIT_MANUAL_START_HZ } });
  };
  return (
    <div className="calibrate-range-low">
      <Segmented<LowLimitKind>
        id="calibrate.range.low_limit"
        label={t("calibrate.range.low_limit")}
        help={<LowLimitHelp />}
        hint={
          lowRefused && kind !== "manual" ? (
            <span className="ui-field__error" data-ui="calibrate.range.low_limit.rejected">
              <Icon name="error" size={16} />
              <span>{lowRefused}</span>
            </span>
          ) : undefined
        }
        value={kind}
        options={LOW_LIMIT_KINDS.map((value) => ({ value, label: t(LOW_LIMIT_NAME[value]) }))}
        onChange={choose}
      />
      {kind === "off" && (
        <p className="calibrate-hint" data-ui="calibrate.range.low_limit.off_notice">
          {t("calibrate.range.low_limit.off_notice")}
        </p>
      )}
      {kind === "auto" && (
        <p className="calibrate-hint" data-ui="calibrate.range.low_limit.auto_hint">
          {t("calibrate.range.low_limit.auto_hint")}
        </p>
      )}
      {s.low_limit.kind === "manual" && (
        <div className="calibrate-fields">
          <NumberField
            id="calibrate.range.lower"
            label={t("calibrate.range.lower")}
            value={s.low_limit.hz}
            min={LIMITS.low_limit[0]}
            max={LIMITS.low_limit[1]}
            step={5}
            digits={lowLimitDigits(s.low_limit.hz)}
            unit="Hz"
            showRange
            rejected={lowRefused}
            rejectionToken={view.rangeRejection}
            onChange={(hz) => void actions.changeSetting({ kind: "low_limit", value: { kind: "manual", hz } })}
          />
        </div>
      )}
    </div>
  );
}

const BASIS_NAME = {
  strict: "calibrate.range.basis.strict",
  lenient: "calibrate.range.basis.lenient",
  agreement: "calibrate.range.basis.agreement",
  manual: "calibrate.range.basis.manual",
} as const satisfies Record<UpperChoice, string>;

const BASIS_EFFECT = {
  strict: "calibrate.range.basis.strict.effect",
  lenient: "calibrate.range.basis.lenient.effect",
  agreement: "calibrate.range.basis.agreement.effect",
  manual: "calibrate.range.basis.manual.effect",
} as const satisfies Record<UpperChoice, string>;

/** Each upper-limit choice in one sentence by its effect, then what a higher limit costs (ADR 0021). */
function BasisHelp() {
  const t = useT();
  return (
    <>
      <ul>
        {UPPER_CHOICES.map((basis) => (
          <li key={basis}>
            <strong>{t(BASIS_NAME[basis])}</strong>: {t(BASIS_EFFECT[basis], { min: AGREEMENT_MIN_POSITIONS })}
          </li>
        ))}
      </ul>
      <p>{t("calibrate.range.basis.raise")}</p>
    </>
  );
}

type ResolvedRcUpper = {
  hz: number | null;
  isDefault: boolean;
  missingVolume: boolean;
  previousNoVolume: boolean;
  stale: boolean;
  validCeiling: CalibrateView["lines"]["rc_limit"];
};

/**
 * Resolves the RC upper limit for display, tooltip details, and manual handoff
 * against the active settings and the latest matching result ceiling (keeping
 * the last calculated limit marked stale when settings changed).
 */
function resolveRcUpper(view: CalibrateView): ResolvedRcUpper {
  const s = view.settings;
  const choice = upperChoice(s);
  const missingVolume = usesSchroeder(choice) && (s.room_volume_m3 ?? 0) <= 0;
  const hadNoVolumeNotice = view.lines.rc.some((n) => n.code === "rc_no_room_volume");
  const isStale = view.lines.stale || view.results.calibration?.stale === true;
  const candidate = (): CalibrateView["lines"]["rc_limit"] => {
    if (view.lines.rc_limit) return view.lines.rc_limit;
    const cached = view.results.calibration?.notes.find((n) => n.code === "rc_limit");
    return cached ? { kind: "note", note: cached } : null;
  };

  if (choice === "manual") {
    const ceiling = candidate();
    const validCeiling =
      !isStale &&
      ceiling &&
      ((ceiling.kind === "note" && ceiling.note.code === "rc_limit" && !ceiling.note.auto) ||
        (ceiling.kind === "legacy" && !ceiling.auto))
        ? ceiling
        : null;
    return { hz: Math.round(s.rc_hi!), isDefault: false, missingVolume: false, previousNoVolume: false, stale: false, validCeiling };
  }

  if (missingVolume) {
    return { hz: RC_HI_FALLBACK_HZ, isDefault: true, missingVolume: true, previousNoVolume: false, stale: false, validCeiling: null };
  }

  const ceiling = candidate();
  if (!ceiling) return { hz: null, isDefault: false, missingVolume: false, previousNoVolume: false, stale: false, validCeiling: null };

  if (choice === "agreement") {
    if (ceiling.kind === "note" && ceiling.note.code === "rc_limit" && ceiling.note.auto && ceiling.note.basis === "agreement") {
      return { hz: Math.round(ceiling.note.hz), isDefault: false, missingVolume: false, previousNoVolume: false, stale: isStale, validCeiling: ceiling };
    }
    return { hz: null, isDefault: false, missingVolume: false, previousNoVolume: false, stale: false, validCeiling: null };
  }

  if (
    ceiling.kind === "note" &&
    ceiling.note.code === "rc_limit" &&
    ceiling.note.auto &&
    ceiling.note.basis === choice &&
    ceiling.note.factor === s.rc_hi_transition
  ) {
    const hasEvidence = ceiling.note.schroeder_hz !== null || (choice === "lenient" && ceiling.note.band_hz !== null);
    return {
      hz: Math.round(ceiling.note.hz),
      isDefault: !hasEvidence,
      missingVolume: false,
      previousNoVolume: !hasEvidence && hadNoVolumeNotice,
      stale: isStale,
      validCeiling: ceiling,
    };
  }
  if (ceiling.kind === "legacy" && ceiling.auto && choice === "strict" && s.rc_hi_transition === 1) {
    const isDefault = ceiling.schroeder_hz === null;
    return {
      hz: Math.round(ceiling.hz),
      isDefault,
      missingVolume: false,
      previousNoVolume: isDefault && hadNoVolumeNotice,
      stale: isStale,
      validCeiling: ceiling,
    };
  }
  return { hz: null, isDefault: false, missingVolume: false, previousNoVolume: false, stale: false, validCeiling: null };
}

function rcUpperTooltip(
  t: ReturnType<typeof useT>,
  number: ReturnType<typeof useNumber>,
  choice: UpperChoice,
  resolved: ResolvedRcUpper,
  rcNotices: CalibrateView["lines"]["rc"],
): ReactNode {
  const fallback = { hz: number(RC_HI_FALLBACK_HZ) };
  if (resolved.missingVolume) return t("calibrate.range.upper_display.help.no_volume", fallback);
  const primary = t(
    resolved.isDefault
      ? resolved.previousNoVolume
        ? "calibrate.range.upper_display.help.no_volume_prev"
        : "calibrate.range.upper_display.help.fallback_default"
      : choice === "strict"
        ? "calibrate.range.upper_display.help.strict"
        : choice === "lenient"
          ? "calibrate.range.upper_display.help.lenient"
          : choice === "agreement"
            ? "calibrate.range.upper_display.help.agreement"
            : "calibrate.range.upper_display.help.manual",
    fallback,
  );
  const details: string[] = [];
  if (resolved.stale) details.push(t("calibrate.range.upper_display.help.stale"));
  if (resolved.validCeiling !== null) {
    if (resolved.validCeiling.kind === "note" && resolved.validCeiling.note.code === "rc_limit") {
      const note = resolved.validCeiling.note;
      const hasDetail =
        (choice === "strict" && note.factor > 1 && note.schroeder_hz !== null) ||
        (choice === "lenient" && (note.factor > 1 || note.band_hz !== null)) ||
        (choice === "agreement" && note.positions !== null);
      if (hasDetail) {
        const line = noticeText(t, number, resolved.validCeiling);
        if (line) details.push(line);
      }
    }
    if (usesSchroeder(choice)) {
      const cap = rcNotices.find((n) => n.code === "rc_auto_cap");
      if (cap) {
        const line = noticeText(t, number, cap);
        if (line) details.push(line);
      }
    }
  }
  if (details.length === 0) return primary;
  return (
    <>
      <p>{primary}</p>
      {details.map((line) => (
        <p key={line}>{line}</p>
      ))}
    </>
  );
}

/**
 * Dedicated RC upper-limit readout: a result box beside the inputs on wide
 * layouts, and an accent/warning summary strip underneath on narrow layouts.
 */
function RcUpperDisplay({
  choice,
  resolved,
  rcNotices,
}: {
  choice: UpperChoice;
  resolved: ResolvedRcUpper;
  rcNotices: CalibrateView["lines"]["rc"];
}) {
  const t = useT();
  const number = useNumber();
  const { hz, isDefault, missingVolume, stale } = resolved;
  // The limit fell back although the room volume is known: no decay time could be read.
  const fallback = isDefault && !missingVolume && !stale && hz !== null;
  const tooltip = rcUpperTooltip(t, number, choice, resolved, rcNotices);
  return (
    <div className="calibrate-rc-upper-slot">
      <div
        className={["calibrate-rc-upper", missingVolume && "calibrate-rc-upper--warning"].filter(Boolean).join(" ")}
        data-ui="calibrate.range.upper_display"
      >
        <div className="calibrate-rc-upper__row">
          {missingVolume && <Icon name="warning" size={16} className="calibrate-rc-upper__strip-icon" />}
          <span id="calibrate.range.upper_display.label" className="calibrate-rc-upper__label">
            {t("calibrate.range.upper_display.label")}
          </span>
          <span className="calibrate-rc-upper__help">
            <HelpTip id="calibrate.range.upper_display.help" labelledBy="calibrate.range.upper_display.label" content={tooltip} />
          </span>
          <span className="calibrate-rc-upper__value-line">
            <strong className="calibrate-rc-upper__value tabular" data-ui="calibrate.range.upper_display.value">
              <span className="calibrate-rc-upper__number">{hz !== null ? number(hz) : "—"}</span>
              {hz !== null && <span className="calibrate-rc-upper__unit">{" Hz"}</span>}
            </strong>
            {stale && hz !== null && !missingVolume && (
              <span className="calibrate-rc-upper__stale" data-ui="calibrate.range.upper_display.stale">
                {t("calibrate.range.upper_display.stale")}
              </span>
            )}
            {fallback && (
              <span className="calibrate-rc-upper__stale" data-ui="calibrate.range.upper_display.fallback">
                {t("calibrate.range.upper_display.fallback")}
              </span>
            )}
          </span>
        </div>
        {missingVolume && (
          <p className="calibrate-rc-upper__strip-warn">{t("calibrate.range.upper_display.missing_volume")}</p>
        )}
      </div>
    </div>
  );
}

/** One basis's controls, rendered only while that basis is active. */
function UpperPanel({ shown, id, children }: { shown: boolean; id: string; children: ReactNode }) {
  if (!shown) return null;
  return (
    <div className="calibrate-upper__panel" data-ui={id}>
      {children}
    </div>
  );
}

/**
 * For each index of a list whose rows have no ids, how often a removal put another row (or none) there. The removed
 * index is read from the rows: those before it are equal from the start, those after it from the end. Where equal
 * neighbours leave it open, the first of them counts, so an edit never stays with the wrong row.
 */
function useRowMoves(rows: readonly (readonly number[])[]): readonly number[] {
  const [seen, setSeen] = useState({ rows, moves: rows.map(() => 0) });
  const same = (a: readonly number[], b: readonly number[]) => a.length === b.length && a.every((value, i) => Object.is(value, b[i]));
  if (rows.length !== seen.rows.length || !rows.every((row, i) => same(row, seen.rows[i]!))) {
    const removed = seen.rows.length - rows.length;
    let first = Infinity;
    if (removed > 0) {
      let head = 0;
      while (head < rows.length && same(rows[head]!, seen.rows[head]!)) head++;
      let tail = rows.length;
      while (tail > 0 && same(rows[tail - 1]!, seen.rows[tail - 1 + removed]!)) tail--;
      first = Math.min(head, tail);
    }
    const moves = Array.from({ length: Math.max(rows.length, seen.moves.length) }, (_, i) => (seen.moves[i] ?? 0) + (i >= first ? 1 : 0));
    setSeen({ rows, moves });
  }
  return seen.moves;
}

/** An edge's arrow-key step: 5 Hz below 1 kHz, 50 Hz from there up. */
const bandStep = (hz: number) => (hz < 1000 ? 5 : 50);

/** A refusal of a range edit and the input it concerns, as the card shows it. */
type ShownRejection = { place: RejectionPlace; text: string };

/**
 * The extra correction bands (ADR 0024) under the primary edges and their RC
 * lines: a row per band with its two edges and 빼기, then 보정 구간 추가
 * while there are fewer than four. Each change sends the whole list; the
 * service answers it sorted. Focus follows a band just added to its lower
 * edge, and goes to the add action after a removal.
 */
function ExtraBands({ settings, primaryHi, rejection, rejectionToken, change }: { settings: CalibrationSettings; primaryHi: number; rejection: ShownRejection | null; rejectionToken?: unknown; change: CalibrateActions["changeSetting"] }) {
  const t = useT();
  const bands = settings.rc_bands;
  const moves = useRowMoves(bands.map((band) => [band.lo_hz, band.hi_hz]));
  const root = useRef<HTMLDivElement>(null);
  const [focus, setFocus] = useState<RcBand | "add" | null>(null);
  useEffect(() => {
    if (focus === null) return;
    const index = focus === "add" ? -1 : bands.findIndex((band) => band.lo_hz === focus.lo_hz && band.hi_hz === focus.hi_hz);
    const target = focus === "add" ? "calibrate.range.extra.add" : index >= 0 ? `calibrate.range.extra.${index + 1}.lower` : null;
    const element = target ? root.current?.querySelector<HTMLElement>(`[data-ui="${target}"]`) : null;
    if (element) {
      element.focus();
      setFocus(null);
    }
  }, [bands, focus]);
  const add = async () => {
    await change({ kind: "rc_band_add", primaryHi }, (edit) => {
      if (edit.kind === "rc_bands") setFocus(edit.bands.at(-1) ?? null);
    });
  };
  const remove = async (index: number) => {
    if (await change({ kind: "rc_band_remove", band: bands[index]! })) setFocus("add");
  };
  const refused = (index: number, edge: "lower" | "upper") =>
    rejection?.place.at === "band" && rejection.place.index === index && rejection.place.edge === edge ? rejection.text : undefined;
  return (
    <div ref={root} className="calibrate-extra" data-ui="calibrate.range.extra">
      {bands.map((band, index) => {
        const id = `calibrate.range.extra.${index + 1}`;
        return (
          <div key={index} role="group" aria-labelledby={`${id}.label`} className="calibrate-extra__band" data-ui={id}>
            <div className="calibrate-extra__head">
              <span id={`${id}.label`} className="calibrate-extra__name">
                {t("calibrate.range.extra.band", { n: index + 1 })}
              </span>
              <IconButton icon="close" size="sm" label={t("calibrate.range.extra.remove", { n: index + 1 })} data-ui={`${id}.remove`} onClick={() => void remove(index)} />
            </div>
            <div className="calibrate-fields calibrate-fields--tight">
              {(["lower", "upper"] as const).map((edge) => {
                const hz = edge === "lower" ? band.lo_hz : band.hi_hz;
                return (
                  <NumberField
                    key={edge}
                    id={`${id}.${edge}`}
                    label={t(edge === "lower" ? "calibrate.range.lower" : "calibrate.range.upper")}
                    value={hz}
                    subject={moves[index] ?? 0}
                    min={LIMITS.rc_band[0]}
                    max={LIMITS.rc_band[1]}
                    step={bandStep(hz)}
                    unit="Hz"
                    rejected={refused(index, edge)}
                    rejectionToken={rejectionToken}
                    onChange={(value) => void change({ kind: "rc_band_edge", band, edge, hz: value })}
                  />
                );
              })}
            </div>
          </div>
        );
      })}
      {bands.length < MAX_EXTRA_BANDS && (
        <div className="calibrate-actions">
          <span className="ui-heading-help">
            <Button icon="plus" id="calibrate.range.extra.add" data-ui="calibrate.range.extra.add" onClick={() => void add()}>
              {t("calibrate.range.extra.add")}
            </Button>
            <HelpTip id="calibrate.range.extra.help" labelledBy="calibrate.range.extra.add" content={t("calibrate.range.extra.help")} />
          </span>
        </div>
      )}
      {rejection?.place.at === "add" && (
        <p className="ui-field__error" data-ui="calibrate.range.extra.rejected">
          <Icon name="error" size={16} />
          <span>{rejection.text}</span>
        </p>
      )}
    </div>
  );
}

/** The range card (exported for the gallery's card specimens). `advancedOpen`: gallery and tests start with 고급 open or folded. */
export function RangeSection({ view, actions, advancedOpen }: Props & { advancedOpen?: boolean | undefined }) {
  const t = useT();
  const number = useNumber();
  const s = view.settings;
  const analytic = analyticScope(s);
  const choice = upperChoice(s);
  const resolved = resolveRcUpper(view);
  const shownHi = resolved.hz !== null ? Math.round(Math.min(LIMITS.rc_hi[1], Math.max(LIMITS.rc_hi[0], resolved.hz))) : RC_HI_FALLBACK_HZ;
  // The measured positions the project reports (project_info.positions), as MIMO counts them.
  const count = view.positions.length;
  const short = count < AGREEMENT_MIN_POSITIONS;
  const shortText = { count, min: AGREEMENT_MIN_POSITIONS };
  // A refused edge or band (ADR 0024): its reason at the input it concerns; the input keeps the stored value.
  const rejection: ShownRejection | null = view.rangeRejection
    ? (() => {
        const place = rejectionPlace(view.rangeRejection, s);
        return { place, text: rangeRejectionText(t, number, view.rangeRejection, place) };
      })()
    : null;
  const refusedAt = (at: "lower" | "upper" | "basis") => (rejection?.place.at === at ? rejection.text : undefined);
  const basisRefused = refusedAt("basis");
  const defaultOpen = advancedOpen ?? (analytic !== "off" || rejection?.place.at === "band" || rejection?.place.at === "add");
  const [open, setOpen] = useProjectOpen(defaultOpen);
  useEffect(() => {
    if (view.rangeRejection?.edit.kind === "rc_bands") setOpen(true);
  }, [view.rangeRejection, setOpen]);
  const choose = async (next: UpperChoice) => {
    for (const edit of upperEdits(s, next, shownHi)) if (!(await actions.changeSetting(edit))) return;
  };
  const activeItems: string[] = [];
  if (usesSchroeder(choice) && (s.room_volume_m3 ?? 0) > 0 && s.rc_hi_transition !== 1) activeItems.push(t("calibrate.range.badge.transition", { factor: number(s.rc_hi_transition) }));
  if (s.rc_bands.length > 0) activeItems.push(t("calibrate.range.badge.extra", { count: s.rc_bands.length }));
  if (s.boost_max_db !== BOOST_DEFAULT_DB) activeItems.push(t("calibrate.range.badge.boost", { db: number(s.boost_max_db, 1) }));
  if (s.mode !== "zero" && s.lf_align) activeItems.push(t("calibrate.lf_align"));
  if (s.mode !== "zero" && s.hf_phase) activeItems.push(t("calibrate.hf_phase"));
  if (s.mode_decay) activeItems.push(t("calibrate.mode_decay"));
  const peqApplies = s.peq_analytic_derivatives;
  const mimoIirApplies = s.mimo_iir_analytic_derivatives && mimoIncluded(s, count) && !s.mimo_fir;
  if (peqApplies && mimoIirApplies) activeItems.push(t("calibrate.range.badge.analytic.both"));
  else if (peqApplies) activeItems.push(t("calibrate.range.badge.analytic.peq"));
  else if (mimoIirApplies) activeItems.push(t("calibrate.range.badge.analytic.mimo"));
  const rangeGroups: ReactNode[] = [
    <div key="transition" className="calibrate-advanced-group" data-ui="calibrate.range.transition_group">
      <SettingRow id="calibrate.range.transition" view={view} change={actions.changeSetting} />
    </div>,
    <div key="extra" className="calibrate-advanced-group">
      <span className="calibrate-advanced-group__title">{t("calibrate.range.advanced.extra")}</span>
      <ExtraBands settings={s} primaryHi={shownHi} rejection={rejection} rejectionToken={view.rangeRejection} change={actions.changeSetting} />
    </div>,
    <div key="boost" className="calibrate-advanced-group">
      <div className="calibrate-fields">
        <SettingRow id="calibrate.range.boost" view={view} change={actions.changeSetting} />
      </div>
    </div>,
    <div key="lf" className="calibrate-advanced-group" role="group" aria-labelledby="calibrate.range.lf.label" data-ui="calibrate.range.lf">
      <div className="ui-heading-help">
        <span id="calibrate.range.lf.label" className="calibrate-advanced-group__title">{t("calibrate.lf.title")}</span>
        <HelpTip id="calibrate.range.lf.help" labelledBy="calibrate.range.lf.label" content={t("calibrate.lf.description")} />
      </div>
      <SettingRow id="calibrate.lf_align" view={view} change={actions.changeSetting} />
      <SettingRow id="calibrate.hf_phase" view={view} change={actions.changeSetting} />
      <SettingRow id="calibrate.mode_decay" view={view} change={actions.changeSetting} />
    </div>,
    <div key="analytic" className="calibrate-advanced-group">
      <Segmented<AnalyticScope>
        id="calibrate.analytic"
        label={t("calibrate.analytic.title")}
        help={t("calibrate.analytic.help")}
        hint={analyticMimoHint(t, analytic, s.mimo_on, s.mimo_fir)}
        value={analytic}
        options={ANALYTIC_SCOPES.map((scope) => ({ value: scope, label: t(`calibrate.analytic.${scope}`) }))}
        onChange={(scope) =>
          actions.changeSetting({ kind: "analytic_derivatives", peq: scope === "peq" || scope === "both", mimo_iir: scope === "mimo" || scope === "both" })
        }
      />
    </div>,
  ];
  return (
    <SettingsCard
      id="range"
      title={t("calibrate.range.title")}
      help={t("calibrate.range.description")}
    >
      <LowLimitControl view={view} actions={actions} lowRefused={refusedAt("lower")} />
      <Segmented<UpperChoice>
        id="calibrate.range.basis"
        label={t("calibrate.range.basis")}
        help={<BasisHelp />}
        hint={
          basisRefused ? (
            <span className="ui-field__error" data-ui="calibrate.range.basis.rejected">
              <Icon name="error" size={16} />
              <span>{basisRefused}</span>
            </span>
          ) : !short ? undefined : choice === "agreement" ? (
            <span className="calibrate-hint--warning calibrate-fir-over">
              <Icon name="warning" size={16} className="calibrate-fir-over__icon" />
              <span>{t("calibrate.range.basis.agreement_short", shortText)}</span>
            </span>
          ) : (
            t("calibrate.range.basis.agreement_unavailable", shortText)
          )
        }
        value={choice}
        options={UPPER_CHOICES.map((value) => ({
          value,
          label: t(BASIS_NAME[value]),
          disabled: value === "agreement" && short,
        }))}
        onChange={(next) => void choose(next)}
      />
      <div className="calibrate-range-upper">
        <div className="calibrate-range-upper__layout">
          <div className="calibrate-upper">
            <UpperPanel id="calibrate.range.schroeder" shown={usesSchroeder(choice)}>
              <div className="calibrate-range-schroeder">
                <div className="calibrate-fields">
                  <SettingRow id="calibrate.range.volume" view={view} change={actions.changeSetting} warning={resolved.missingVolume} />
                  <RoomDims settings={s} change={actions.changeSetting} />
                </div>
                {resolved.missingVolume && (
                  <p
                    className="calibrate-rc-upper__wide-warn calibrate-hint calibrate-hint--warning calibrate-fir-over"
                    data-ui="calibrate.range.volume_warning"
                  >
                    <Icon name="warning" size={16} className="calibrate-fir-over__icon" />
                    <span>{t("calibrate.range.upper_display.missing_volume")}</span>
                  </p>
                )}
              </div>
            </UpperPanel>
            <UpperPanel id="calibrate.range.agreement" shown={choice === "agreement"}>
              <div className="calibrate-range-agreement">
                <p className="calibrate-range-agreement__positions tabular" data-ui="calibrate.range.agreement.positions">
                  {t("calibrate.range.agreement.positions", { count: number(count) })}
                </p>
                <p className="calibrate-hint">{t("calibrate.range.agreement.note")}</p>
              </div>
            </UpperPanel>
            <UpperPanel id="calibrate.range.manual" shown={choice === "manual"}>
              <div className="calibrate-fields">
                <SettingRow id="calibrate.range.upper" view={view} change={actions.changeSetting} unset={shownHi} rejected={refusedAt("upper")} rejectionToken={view.rangeRejection} />
              </div>
            </UpperPanel>
          </div>
          <RcUpperDisplay
            choice={choice}
            resolved={resolved}
            rcNotices={view.lines.rc}
          />
        </div>
      </div>
      <SettingRow id="calibrate.range.dip_limit" view={view} change={actions.changeSetting} />
      <Advanced id="calibrate.range.advanced" count={rangeGroups.length} summary={activeItems} open={open} onOpenChange={setOpen}>
        {rangeGroups}
      </Advanced>
    </SettingsCard>
  );
}

/**
 * The FIR taps this design takes on the DSP, at the DSP's output rate (ADR
 * 0017): one channel FIR for each measured main and the FIR supports the
 * export includes (`results.mimo_export`). The DSP's FIR budget covers both
 * (`DspProfile::auto_taps` divides it among channels and supports), so the
 * line compares their sum with it.
 */
function FirTapEstimate({ view }: { view: CalibrateView }) {
  const t = useT();
  const number = useNumber();
  const each = rateTaps(view.modeSpec.fir_taps_by_rate, view.outputRate);
  const subs = subRoles(view.config);
  const count = each > 0 ? view.measuredRoles.filter((role) => !subs.includes(role)).length : 0;
  const mimo = view.results.mimo;
  const supports = mimo && view.results.mimo_export === "included" ? rateTaps(mimo.fir_taps_by_rate, view.outputRate) : 0;
  const total = count * each + supports;
  if (total === 0) return null;
  const params = { total: number(total), count, taps: number(each), supports: number(supports) };
  const parts = [t(count === 0 ? "calibrate.mode.fir_total.supports_only" : supports > 0 ? "calibrate.mode.fir_total.supports" : "calibrate.mode.fir_total", params)];
  if (view.outputRate !== DESIGN_RATE) parts.push(t("calibrate.mode.fir_total.rate", { rate: rateText(number, view.outputRate) }));
  const over = overTapBudget(total, view.firBudget);
  if (view.firBudget > 0) parts.push(t(over ? "calibrate.mode.fir_total.budget_over" : "calibrate.mode.fir_total.budget", { budget: number(view.firBudget) }));
  return (
    <p className={over ? "calibrate-hint calibrate-hint--warning tabular" : "calibrate-line tabular"} data-ui="calibrate.mode.fir_total">
      {parts.join(" · ")}
    </p>
  );
}

/* ── 크로스오버 ─────────────────────────────────────────────────────────── */

/** The crossover card (exported for the gallery's card specimens). */
export function XoSection({ view, actions, onSampleRateSettings, advancedOpen = false }: FailureProps & { advancedOpen?: boolean | undefined }) {
  const t = useT();
  const number = useNumber();
  const s = view.settings;
  const groups = xoGroups(view.config);
  const group = view.xoGroup && groups.includes(view.xoGroup) ? view.xoGroup : (groups[0] ?? null);
  if (!group) {
    return (
      <SettingsCard id="xo" title={t("calibrate.xo.title")} help={t("calibrate.xo.description")}>
        <p className="calibrate-hint" data-ui="calibrate.xo.none">
          {t("calibrate.xo.none")}
        </p>
      </SettingsCard>
    );
  }
  const hz = xoCurrent(s, group);
  const rec = s.xo_rec[group];
  const recommended = groups.some((g) => s.xo_rec[g] !== undefined);
  const busy = view.running !== null;
  const include = xoRecInclude(s);
  const xoPeqToggle = (
    <Toggle
      id="calibrate.xo.peq"
      label={t("calibrate.xo.peq")}
      help={t("calibrate.xo.peq.hint")}
      checked={s.xo_peq_on}
      onChange={(on) => actions.changeSetting({ kind: "xo_peq", on })}
    />
  );
  const xoPeqFields: ReactNode[] = s.xo_peq_on
    ? [
        <NumberField
          key="lo"
          id="calibrate.xo.peq_lo"
          label={t("calibrate.xo.peq_lo")}
          value={s.xo_peq_lo}
          min={LIMITS.xo_peq[0]}
          max={LIMITS.xo_peq[1]}
          step={1}
          unit="Hz"
          help={t("calibrate.xo.peq_lo.hint")}
          onChange={(lo) => actions.changeSetting({ kind: "xo_peq", lo })}
        />,
        <NumberField
          key="hi"
          id="calibrate.xo.peq_hi"
          label={t("calibrate.xo.peq_hi")}
          value={s.xo_peq_hi}
          min={LIMITS.xo_peq[0]}
          max={LIMITS.xo_peq[1]}
          step={1}
          unit="Hz"
          help={t("calibrate.xo.peq_hi.hint")}
          onChange={(hi) => actions.changeSetting({ kind: "xo_peq", hi })}
        />,
      ]
    : [];
  const xoAdvancedControls = [xoPeqToggle, ...xoPeqFields];
  // The two limits hold for every group, the crossovers they are read against do not.
  const peqEmpty = s.xo_peq_on
    ? groups.filter((g) => {
        const [lo, hi] = xoPeqBand(s, g);
        return hi <= lo;
      })
    : [];
  return (
    <SettingsCard id="xo" title={t("calibrate.xo.title")} help={t("calibrate.xo.description")}>
      <div className="calibrate-fields">
        <Select
          id="calibrate.xo.group"
          label={t("calibrate.xo.group")}
          value={group}
          options={groups.map((g) => ({ value: g, label: groupName(t, g) }))}
          onChange={actions.selectXoGroup}
        />
        <NumberField
          id="calibrate.xo.hz"
          label={t("calibrate.xo.hz")}
          value={hz}
          subject={group}
          min={LIMITS.xo[0]}
          max={LIMITS.xo[1]}
          step={5}
          unit="Hz"
          hint={<span data-ui="calibrate.xo.recommended">{rec ? t("calibrate.xo.recommended", { hz: number(rec) }) : t("calibrate.xo.recommended.none")}</span>}
          onChange={(value) => actions.changeSetting({ kind: "xo", group, hz: value })}
        />
      </div>
      {/* Right under the value it would overwrite: a manual edit turns it off, and the line under it says so. */}
      <Toggle
        id="calibrate.xo_rec_include"
        label={t("calibrate.xo_rec_include")}
        help={t("calibrate.xo_rec_include.help")}
        hint={xoRecOffByEdit(s, !!view.xoRecTurnedOffByEdit) ? t("calibrate.xo_rec_include.off_manual") : undefined}
        checked={include}
        onChange={(on) => actions.changeSetting({ kind: "xo_rec_include", on })}
      />
      <div className="calibrate-actions">
        <Button
          id="calibrate.xo.recommend"
          data-ui="calibrate.xo.recommend"
          busy={view.running === "recommend_xo"}
          disabled={busy || view.positions.length === 0}
          onClick={actions.recommendXo}
        >
          {t("calibrate.xo.recommend")}
        </Button>
        <JobFailure view={view} actions={actions} onSampleRateSettings={onSampleRateSettings} job="recommend_xo" id="calibrate.xo" />
      </div>
      <XoRecommendation view={view} actions={actions} groups={groups} selected={group} />
      {/* The values stay; this says they were recommended for inputs that have changed since. */}
      {recommended && view.running !== "recommend_xo" && view.results.xo_rec_stale && (
        <p className="calibrate-hint calibrate-hint--warning" data-ui="calibrate.xo.rec_stale">
          {t("calibrate.xo.rec_stale")}
        </p>
      )}
      <Advanced id="calibrate.xo.advanced" count={xoAdvancedControls.length} defaultOpen={advancedOpen}>
        {xoPeqToggle}
        {xoPeqFields.length > 0 && <div className="calibrate-fields">{xoPeqFields}</div>}
      </Advanced>
      {/* Below 고급, not in it: the PEQ counts as on while it does nothing, also with the limits folded away. */}
      {peqEmpty.length > 0 && (
        <p className="calibrate-hint calibrate-hint--warning" data-ui="calibrate.xo.peq_empty" role="status">
          {t("calibrate.xo.peq_empty", { groups: peqEmpty.map((g) => groupName(t, g)).join(", ") })}
        </p>
      )}
    </SettingsCard>
  );
}

/* ── 서브 정렬 (BA) ─────────────────────────────────────────────────────── */

const MODE_CHOICES: readonly SubModeChoice[] = ["auto", "fixed", "bundle:A", "bundle:B"];
const CHOICE_TEXT = {
  auto: "calibrate.ba.choice.auto",
  fixed: "calibrate.ba.choice.fixed",
  "bundle:A": "calibrate.ba.choice.bundle_a",
  "bundle:B": "calibrate.ba.choice.bundle_b",
} as const satisfies Record<SubModeChoice, string>;
const LAYOUTS: readonly SubLayout[] = ["values", "dba", "multi"];

function SubSwatch({ token }: { token: string | undefined }) {
  return <span className="calibrate-swatch calibrate-swatch--solid" style={{ borderTopColor: `var(${token ?? "--text-muted"})` }} aria-hidden="true" />;
}

function subSummary(t: ReturnType<typeof useT>, number: ReturnType<typeof useNumber>, settings: CalibrationSettings, role: string): string {
  const e = subOf(settings, role);
  const parts: string[] = [];
  if (e.mode === "bundle") {
    const layout = layoutOf(settings, e.bundle);
    if (layout === "dba") parts.push(t(e.dba_row === "rear" ? "calibrate.ba.summary.dba_rear" : "calibrate.ba.summary.dba_front"));
    if (layout === "multi") parts.push(t("calibrate.ba.summary.multi"));
  }
  const spec = filterSpec(t, number, [e.hp_hz, e.hp_type], [e.lp_hz, e.lp_type], e.peq);
  if (spec) parts.push(spec);
  if (!e.mimo_support) parts.push(t("calibrate.ba.summary.no_mimo"));
  return parts.join(" · ");
}

/** How one sub is aligned: 자동, 고정 or a bundle, with the sub's summary under it. */
function SubModeSelect({ view, actions, role, token }: Props & { role: string; token: string | undefined }) {
  const t = useT();
  const number = useNumber();
  return (
    <Select
      id={`calibrate.ba.mode.${role}`}
      label={
        <span className="calibrate-sub-name">
          <SubSwatch token={token} />
          {t("calibrate.ba.mode.label", { code: roleCode(role) })}
        </span>
      }
      value={subModeChoice(subOf(view.settings, role))}
      options={MODE_CHOICES.map((value) => ({ value, label: t(CHOICE_TEXT[value]) }))}
      hint={subSummary(t, number, view.settings, role) || undefined}
      onChange={(mode) => actions.changeSetting({ kind: "sub_mode", role, mode })}
    />
  );
}

function SubEditor({ view, actions, role, singleSub = false }: Props & { role: string; singleSub?: boolean }) {
  const t = useT();
  const s = view.settings;
  const e = subOf(s, role);
  const moves = { allpass: useRowMoves(e.allpass), peq: useRowMoves(e.peq) };
  const change = (patch: Extract<SettingEdit, { kind: "sub" }>["patch"]) => actions.changeSetting({ kind: "sub", role, patch });
  const bandOptions: Option<BandTypeChoice>[] = [{ value: "off", label: t("calibrate.ba.filter.off") }, ...BAND_TYPES.map((type) => ({ value: type, label: bandTypeText(type) }))];
  const layout = e.mode === "bundle" ? layoutOf(s, e.bundle) : "values";
  type Filter = SubFilterField["filter"];
  type Draft = { token: object; hz: number; q: number; gain: number; pending: boolean };
  const [held, setHeld] = useState<Record<Filter, Partial<Record<number, Draft>>>>({ allpass: {}, peq: {} });
  const drafts = useRef(held);
  const defaultDraft = (filter: Filter): Draft => ({ token: {}, hz: 0, q: filter === "allpass" ? ALLPASS_Q_DEFAULT : 1, gain: 0, pending: false });
  const rows = (filter: Filter) => Array.from({ length: SUB_FILTER_ROWS[filter] }, (_, index) => {
    const draft = held[filter][index] ?? defaultDraft(filter);
    return e[filter][index] ?? [draft.hz, draft.q, draft.gain] as const;
  });
  const keep = (filter: Filter, index: number, draft?: Draft) => {
    const next = { ...drafts.current[filter] };
    if (draft) next[index] = draft;
    else delete next[index];
    drafts.current = { ...drafts.current, [filter]: next };
    setHeld(drafts.current);
  };
  const changeFilter = async (index: number, edit: SubFilterField) => {
    const { filter, field, value } = edit;
    if (e[filter][index]) {
      await actions.changeSetting({ kind: "sub_filter", role, ...edit, row: { settings: s, index } });
      return;
    }
    const before = drafts.current[filter][index] ?? defaultDraft(filter);
    const pending = before.pending || (field === "hz" && value > 0);
    const draft = { ...before, [field]: value, pending };
    keep(filter, index, draft);
    // Q and gain on a blank row stay local until a frequency is supplied.
    if (!pending) return;
    const stored = await actions.changeSetting({
      kind: "sub_filter", role, ...edit, row: { draft: draft.token, q: draft.q, gain: draft.gain },
    }, () => {
      if (field === "hz" && drafts.current[filter][index]?.token === draft.token) keep(filter, index);
    });
    if (!stored && drafts.current[filter][index] === draft) keep(filter, index, { ...draft, hz: 0, pending: false });
  };
  return (
    <div className="calibrate-sub-editor" data-ui="calibrate.ba.editor">
      {!singleSub && e.mode === "bundle" && (
        <div className="calibrate-fields">
          <Select
            id="calibrate.ba.layout"
            label={t("calibrate.ba.layout", { bundle: e.bundle })}
            value={layout}
            options={LAYOUTS.map((value) => ({ value, label: t(`calibrate.ba.layout.${value}`) }))}
            onChange={(value) => actions.changeSetting({ kind: "sub_layout", bundle: e.bundle, layout: value })}
          />
          {layout === "dba" && (
            <>
              <Segmented
                id="calibrate.ba.dba_row"
                label={t("calibrate.ba.dba_row")}
                value={e.dba_row === "rear" ? "rear" : "front"}
                options={[
                  { value: "front", label: t("calibrate.ba.dba_row.front") },
                  { value: "rear", label: t("calibrate.ba.dba_row.rear") },
                ]}
                onChange={(row) => change({ dba_row: row })}
              />
              <NumberField
                id="calibrate.ba.rear_trim"
                label={t("calibrate.ba.rear_trim")}
                value={s.bundle_layouts[e.bundle]?.rear_trim_ms ?? 0}
                subject={e.bundle}
                min={LIMITS.rear_trim[0]}
                max={LIMITS.rear_trim[1]}
                step={0.1}
                digits={2}
                unit="ms"
                help={t("calibrate.ba.rear_trim.hint")}
                onChange={(ms) => actions.changeSetting({ kind: "rear_trim", bundle: e.bundle, ms })}
              />
            </>
          )}
        </div>
      )}
      {!singleSub && (subValuesApply(s, e) ? (
        <fieldset className="calibrate-group" data-ui="calibrate.ba.values">
          <legend className="ui-field__label">{t("calibrate.ba.values")}</legend>
          <div className="calibrate-fields">
            <NumberField id="calibrate.ba.gain" label={t("calibrate.ba.gain")} value={e.gain_db} min={SUB_LIMITS.gain[0]} max={SUB_LIMITS.gain[1]} step={0.5} digits={2} unit="dB" onChange={(gain_db) => change({ gain_db })} />
            <NumberField id="calibrate.ba.delay" label={t("calibrate.ba.delay")} value={e.delay_ms} min={SUB_LIMITS.delay[0]} max={SUB_LIMITS.delay[1]} step={0.1} digits={2} unit="ms" onChange={(delay_ms) => change({ delay_ms })} />
            <Segmented
              id="calibrate.ba.polarity"
              label={t("calibrate.ba.polarity")}
              value={e.polarity < 0 ? "inverted" : "normal"}
              options={[
                { value: "normal", label: t("calibrate.polarity.normal") },
                { value: "inverted", label: t("calibrate.polarity.inverted") },
              ]}
              onChange={(value) => change({ polarity: value === "inverted" ? -1 : 1 })}
            />
          </div>
          {rows("allpass").map(([hz, q], k) => (
            <div key={k} className="calibrate-fields calibrate-fields--tight">
              <NumberField
                id={`calibrate.ba.allpass.${k + 1}.hz`}
                label={t("calibrate.ba.allpass", { n: k + 1 })}
                value={hz}
                subject={moves.allpass[k] ?? 0}
                min={0}
                max={SUB_LIMITS.apHz[1]}
                step={1}
                unit="Hz"
                size={5}
                hint={k === 0 ? t("calibrate.ba.zero_none") : undefined}
                onChange={(value) => changeFilter(k, { filter: "allpass", field: "hz", value })}
              />
              <NumberField id={`calibrate.ba.allpass.${k + 1}.q`} label="Q" value={q} subject={moves.allpass[k] ?? 0} min={SUB_LIMITS.apQ[0]} max={SUB_LIMITS.apQ[1]} step={0.01} digits={2} size={5} onChange={(value) => changeFilter(k, { filter: "allpass", field: "q", value })} />
            </div>
          ))}
        </fieldset>
      ) : (
        <p className="calibrate-hint" data-ui="calibrate.ba.values_auto">
          {t(e.mode === "auto" ? "calibrate.ba.values.auto" : "calibrate.ba.values.layout")}
        </p>
      ))}
      <fieldset className="calibrate-group" data-ui="calibrate.ba.fixed">
        <legend className="ui-field__label ui-heading-help"><span id="calibrate.ba.fixed.label">{t("calibrate.ba.fixed")}</span><HelpTip id="calibrate.ba.fixed.help" labelledBy="calibrate.ba.fixed.label" content={t("calibrate.ba.fixed.hint")} /></legend>
        {(["hp", "lp"] as const).map((band) => {
          const on = (band === "hp" ? e.hp_hz : e.lp_hz) > 0;
          return (
            <div key={band} className="calibrate-fields calibrate-fields--tight">
              <Select
                id={`calibrate.ba.${band}_type`}
                label={t(`calibrate.ba.${band}`)}
                value={(on ? (band === "hp" ? e.hp_type : e.lp_type) : "off") as BandTypeChoice}
                options={bandOptions}
                onChange={(type) => actions.changeSetting({ kind: "sub_band_type", role, band, type })}
              />
              {on && (
                <NumberField
                  id={`calibrate.ba.${band}`}
                  label={t("calibrate.ba.filter.hz")}
                  value={band === "hp" ? e.hp_hz : e.lp_hz}
                  min={SUB_LIMITS.filterHz[0]}
                  max={SUB_LIMITS.filterHz[1]}
                  step={1}
                  unit="Hz"
                  size={5}
                  onChange={(hz) => change(band === "hp" ? { hp_hz: hz } : { lp_hz: hz })}
                />
              )}
            </div>
          );
        })}
        {rows("peq").map(([hz, q, gain], k) => (
          <div key={k} className="calibrate-fields calibrate-fields--tight">
            <NumberField
              id={`calibrate.ba.peq.${k + 1}.hz`}
              label={t("calibrate.ba.peq", { n: k + 1 })}
              value={hz}
              subject={moves.peq[k] ?? 0}
              min={0}
              max={SUB_LIMITS.apHz[1]}
              step={1}
              unit="Hz"
              size={5}
              hint={k === 0 ? t("calibrate.ba.zero_none") : undefined}
              onChange={(value) => changeFilter(k, { filter: "peq", field: "hz", value })}
            />
            <NumberField id={`calibrate.ba.peq.${k + 1}.q`} label="Q" value={q} subject={moves.peq[k] ?? 0} min={SUB_LIMITS.apQ[0]} max={SUB_LIMITS.apQ[1]} step={0.01} digits={2} size={5} onChange={(value) => changeFilter(k, { filter: "peq", field: "q", value })} />
            <NumberField
              id={`calibrate.ba.peq.${k + 1}.gain`}
              label={t("calibrate.ba.peq.gain")}
              value={gain ?? 0}
              subject={moves.peq[k] ?? 0}
              min={SUB_LIMITS.peqGain[0]}
              max={SUB_LIMITS.peqGain[1]}
              step={0.5}
              digits={1}
              unit="dB"
              size={5}
              onChange={(value) => changeFilter(k, { filter: "peq", field: "gain", value })}
            />
          </div>
        ))}
      </fieldset>
      <Toggle
        id="calibrate.ba.mimo_support"
        label={t("calibrate.ba.mimo_support")}
        help={t("calibrate.ba.mimo_support.hint")}
        checked={e.mimo_support}
        onChange={(on) => change({ mimo_support: on })}
      />
    </div>
  );
}

/** The bass alignment card (exported for the gallery's card specimens). */
export function BaSection({ view, actions, onSampleRateSettings, editSub, advancedOpen = false }: FailureProps & { editSub?: string | undefined; advancedOpen?: boolean | undefined }) {
  const t = useT();
  const number = useNumber();
  const s = view.settings;
  const subs = subRoles(view.config);
  const [editing, setEditing] = useState<string | null>(editSub ?? null);
  // Keys the editor: what is typed for one sub does not move to another sub, or to another project's.
  const project = useProjectIdentity();
  if (subs.length === 0) {
    return (
      <SettingsCard id="ba" title={t("calibrate.ba.title")} help={<>{t("calibrate.ba.description")}<p>{t("calibrate.ba.actions.hint")}</p></>}>
        <p className="calibrate-hint" data-ui="calibrate.ba.none">
          {t("calibrate.ba.none", { count: subs.length })}
        </p>
      </SettingsCard>
    );
  }
  const tokens = colorTokens(subs, () => true);
  const mainDelay = rowShown("calibrate.ba.main_delay", view) && (
    <div className="calibrate-fields">
      <SettingRow id="calibrate.ba.main_delay" view={view} change={actions.changeSetting} />
    </div>
  );
  if (subs.length === 1) {
    const only = subs[0]!;
    // The engine uses a manual entry with one sub too, for example one left from a layout with more subs.
    const manual = subOf(s, only).mode !== "auto";
    const warnings = view.subWarnings;
    return (
      <SettingsCard id="ba" title={t("calibrate.ba.title")} help={t("calibrate.ba.description")}>
        <p className="calibrate-hint" data-ui="calibrate.ba.single_notice">
          {t(manual ? "calibrate.ba.single_notice.manual" : "calibrate.ba.single_notice")}
        </p>
        {manual && (
          <div className="calibrate-sub-modes" data-ui="calibrate.ba.subs">
            <SubModeSelect view={view} actions={actions} role={only} token={tokens.get(only)} />
          </div>
        )}
        {warnings.length > 0 && (
          <ul className="calibrate-warnings" data-ui="calibrate.ba.settings_warnings">
            {warnings.map((w) => (
              <li key={`${w.code}.${w.params.role ?? ""}`}>
                <Icon name="warning" size={16} />
                <span>{noticeText(t, number, w)}</span>
              </li>
            ))}
          </ul>
        )}
        <SubEditor key={`${project}.${only}`} view={view} actions={actions} role={only} singleSub={!manual} />
        {mainDelay}
      </SettingsCard>
    );
  }
  const role = editing && subs.includes(editing) ? editing : subs[0]!;
  const infra = infraState(s, subs);
  const warnings = view.subWarnings;
  const result = view.results.calibration;
  const canTake = !!result && result.sub_roles.length > 0;
  const busy = view.running !== null;
  const baGroups: ReactNode[] = [
    <fieldset key="infra" className="calibrate-group" data-ui="calibrate.ba.infra_group">
      <legend className="ui-field__label">{t("calibrate.ba.infra_title")}</legend>
      <div className="calibrate-fields">
        <Select
          id="calibrate.ba.infra"
          label={t("calibrate.ba.infra")}
          help={t("calibrate.ba.infra.hint")}
          value={infra.role ?? ""}
          options={[{ value: "", label: t("calibrate.ba.infra.none") }, ...subs.map((r) => ({ value: r, label: roleCode(r) }))]}
          onChange={(value) =>
            actions.changeSetting({ kind: "infra", role: value || null, hz: infra.hz || INFRA_DEFAULT_HZ, type: infra.type, subs })
          }
        />
        {infra.role && (
          <>
            <NumberField
              id="calibrate.ba.infra_hz"
              label={t("calibrate.ba.infra_hz")}
              value={infra.hz}
              subject={infra.role}
              min={LIMITS.infra_hz[0]}
              max={LIMITS.infra_hz[1]}
              step={1}
              unit="Hz"
              size={5}
              onChange={(hz) => actions.changeSetting({ kind: "infra", role: infra.role, hz, type: infra.type, subs })}
            />
            <Select
              id="calibrate.ba.infra_type"
              label={t("calibrate.ba.infra_type")}
              value={infra.type}
              options={BAND_TYPES.map((type) => ({ value: type, label: bandTypeText(type) }))}
              onChange={(type: BandType) => actions.changeSetting({ kind: "infra", role: infra.role, hz: infra.hz, type, subs })}
            />
          </>
        )}
        <SettingRow id="calibrate.ba.infra_boost" view={view} change={actions.changeSetting} />
      </div>
      {infra.role && (
        <p className="calibrate-line tabular" data-ui="calibrate.ba.infra_note">
          {t("calibrate.ba.infra.note", {
            infra: roleCode(infra.role),
            hz: number(infra.hz),
            others: subs.filter((r) => r !== infra.role).map(roleCode).join(", "),
          })}
        </p>
      )}
    </fieldset>,
  ];
  return (
    <SettingsCard id="ba" title={t("calibrate.ba.title")} help={<>{t("calibrate.ba.description")}<p>{t("calibrate.ba.actions.hint")}</p></>}>
      <div className="calibrate-sub-modes" data-ui="calibrate.ba.subs">
        {subs.map((r) => (
          <SubModeSelect key={r} view={view} actions={actions} role={r} token={tokens.get(r)} />
        ))}
      </div>
      <div className="calibrate-actions">
        <Button
          id="calibrate.ba.compute_subs"
          data-ui="calibrate.ba.compute_subs"
          busy={view.running === "calibrate_subs"}
          disabled={busy || view.positions.length === 0}
          onClick={actions.calibrateSubs}
        >
          {t("calibrate.ba.compute_subs")}
        </Button>
        <Button id="calibrate.ba.take_values" data-ui="calibrate.ba.take_values" variant="quiet" disabled={busy || !canTake} onClick={actions.takeSubValues}>
          {t("calibrate.ba.take_values")}
        </Button>
        <JobFailure view={view} actions={actions} onSampleRateSettings={onSampleRateSettings} job="calibrate_subs" id="calibrate.ba" />
      </div>
      {!canTake && <p className="ui-field__hint">{t("calibrate.ba.actions.hint_no_result")}</p>}
      {warnings.length > 0 && (
        <ul className="calibrate-warnings" data-ui="calibrate.ba.settings_warnings">
          {warnings.map((w) => (
            <li key={`${w.code}.${w.params.role ?? ""}`}>
              <Icon name="warning" size={16} />
              <span>{noticeText(t, number, w)}</span>
            </li>
          ))}
        </ul>
      )}
      {/* The sub to set, its editor and the main delay sit in the body (ADR 0038): the card itself shows only with two or more subs.
          The editor shows for every sub (fixed filters and MIMO support apply to auto subs too); its values only for a fixed sub
          or a fixed-relative group, and the main delay only while a sub is fixed. */}
      <Segmented
        id="calibrate.ba.edit"
        label={t("calibrate.ba.edit")}
        value={role}
        options={subs.map((r) => ({ value: r, label: roleCode(r) }))}
        onChange={setEditing}
      />
      <SubEditor key={`${project}.${role}`} view={view} actions={actions} role={role} />
      {mainDelay}
      {/* 고급 keeps only the infra sub, a rare setup (ADR 0038); the tutorial opens it for its infra quest (App.tsx). */}
      <Advanced id="calibrate.ba.advanced" count={baGroups.length} defaultOpen={advancedOpen}>
        {baGroups}
      </Advanced>
    </SettingsCard>
  );
}

/* ── MIMO ───────────────────────────────────────────────────────────────── */

/** The rows under the MIMO card's 고급, a line each: drawn and counted from here. */
const MIMO_ADVANCED: readonly (readonly SettingRowId[])[] = [
  ["calibrate.mimo.seat_guard", "calibrate.mimo.low_auto"],
  ["calibrate.mimo.low", "calibrate.mimo.max"],
  ["calibrate.mimo.early"],
];

/** The MIMO card (exported for the gallery's card specimens). */
export function MimoSection({ view, actions, onSampleRateSettings, advancedOpen }: FailureProps & { advancedOpen?: boolean | undefined }) {
  const t = useT();
  const number = useNumber();
  const s = view.settings;
  const count = view.positions.length;
  const available = count >= MIMO_MIN_POSITIONS;
  const on = available && s.mimo_on;
  const result = view.results.calibration;
  const mimo = view.results.mimo;
  const busy = view.running !== null;
  const [open, setOpen] = useProjectOpen(advancedOpen ?? false);
  const gpuBlocked = requestedGpuBlocked(view);
  // MIMO alone needs a current correction calculated since the project was opened; the service refuses a stale or a reopened one.
  const recalculate = !!result && (result.stale || result.cached);
  const activeItems: string[] = [];
  if (on) {
    if (s.mimo_seat_guard) activeItems.push(t("calibrate.mimo.seat_guard"));
    if (s.mimo_low !== null) activeItems.push(t("calibrate.mimo.badge.low", { hz: number(s.mimo_low) }));
    if (s.mimo_max_supports !== NEW_PROJECT_MIMO_MAX_SUPPORTS) {
      activeItems.push(
        s.mimo_max_supports === 0
          ? t("calibrate.mimo.badge.max_unlimited")
          : t("calibrate.mimo.badge.max", { count: number(s.mimo_max_supports) }),
      );
    }
    if (s.mimo_early_ms !== MIMO_EARLY_DEFAULT_MS) activeItems.push(t("calibrate.mimo.badge.early", { ms: number(s.mimo_early_ms) }));
  }
  const mimoAdvancedCount = MIMO_ADVANCED.flat().filter((id) => rowShown(id, view)).length;
  const notes = mimo ? noteLines(t, number, [...mimo.notes, ...mimo.notices], true) : [];
  const state = (): ReactNode => {
    if (view.running === "mimo" || view.runningMimo || view.failure?.job === "mimo") return null;
    if (!result) return <p className="calibrate-hint" data-ui="calibrate.mimo.reason">{t("calibrate.mimo.needs_result")}</p>;
    if (!mimo && !result.cached) return <p className="calibrate-hint" id="calibrate.mimo.state" data-ui="calibrate.mimo.state">{t("calibrate.mimo.state.none")}</p>;
    if (!mimo || mimo.stale) {
      // Such a correction needs 다시 보정하기, which computes MIMO with it; otherwise only MIMO is behind.
      return (
        <p className="calibrate-hint calibrate-hint--warning" id="calibrate.mimo.state" data-ui="calibrate.mimo.state">
          {t(recalculate ? "calibrate.mimo.state.stale.calibration" : "calibrate.mimo.state.stale")}
        </p>
      );
    }
    const parts = [t("calibrate.mimo.state.done", { kind: mimo.kind.toUpperCase(), count: mimo.support_count })];
    if (s.mimo_max_supports > 0) parts.push(t("calibrate.mimo.state.cap", { cap: s.mimo_max_supports }));
    if (mimo.kind === "fir" && view.firBudget > 0) {
      // The supports are designed at 48 kHz; the DSP's budget counts taps at its output rate.
      const taps = rateTaps(mimo.fir_taps_by_rate, view.outputRate);
      const over = overTapBudget(taps, view.firBudget);
      const params = { taps: number(taps), budget: number(view.firBudget), rate: rateText(number, view.outputRate) };
      parts.push(
        view.outputRate === DESIGN_RATE
          ? t(over ? "calibrate.mimo.state.budget_over" : "calibrate.mimo.state.budget", params)
          : t(over ? "calibrate.mimo.state.budget_over.rate" : "calibrate.mimo.state.budget.rate", params),
      );
    }
    return (
      <>
        <p className="calibrate-line tabular" data-ui="calibrate.mimo.state">
          {parts.join(" · ")}
        </p>
        {result.cached && <p className="calibrate-hint" id="calibrate.mimo.reopened" data-ui="calibrate.mimo.reopened">{t("calibrate.mimo.reopened")}</p>}
      </>
    );
  };
  return (
    <SettingsCard
      id="mimo"
      title={t("calibrate.mimo.title")}
      help={<>{t("calibrate.mimo.description")}<p>{t("calibrate.mimo.compute.help")}</p></>}
    >
      <SettingRow id="calibrate.mimo.on" view={view} change={actions.changeSetting} />
      {on && (
        <>
          <div className="calibrate-mimo-fir">
            <SettingRow id="calibrate.mimo.fir" view={view} change={actions.changeSetting} />
            {s.mimo_fir && (
              <div className="calibrate-mimo-compute">
                <ComputeControl view={view} actions={actions} />
              </div>
            )}
          </div>
          <div className="calibrate-fields">
            <SettingRow id="calibrate.mimo.fsiso" view={view} change={actions.changeSetting} />
          </div>
          <div className="calibrate-actions">
            <Button
              id="calibrate.mimo.compute"
              data-ui="calibrate.mimo.compute"
              busy={view.running === "mimo"}
              disabled={busy || !result || recalculate || view.compute.saving || gpuBlocked}
              aria-describedby={gpuBlocked ? "calibrate.compute.unavailable_reason" : recalculate ? (mimo && !mimo.stale ? "calibrate.mimo.reopened" : "calibrate.mimo.state") : undefined}
              onClick={actions.computeMimo}
            >
              {t("calibrate.mimo.compute")}
            </Button>
            <JobFailure view={view} actions={actions} onSampleRateSettings={onSampleRateSettings} job="mimo" id="calibrate.mimo" />
          </div>
          {state()}
          {/* The MIMO run's own notes (guard reductions and the like), collapsed like the verdict's calculation notes. */}
          {notes.length > 0 && (
            <details className="ui-details calibrate-notes" data-ui="calibrate.mimo.notes">
              <summary>{t("calibrate.verdict.notes", { count: notes.length })}</summary>
              <ul>
                {notes.map((line, i) => (
                  <li key={i}>{line}</li>
                ))}
              </ul>
            </details>
          )}
          <Advanced id="calibrate.mimo.advanced" count={mimoAdvancedCount} summary={activeItems} open={open} onOpenChange={setOpen}>
            {MIMO_ADVANCED.map((ids) => {
              const rows = ids.map((id) => <SettingRow key={id} id={id} view={view} change={actions.changeSetting} />);
              // A line of switches stacks; number fields share a line.
              return ids.every((id) => settingRow(id).control === "toggle") ? rows : <div key={ids[0]} className="calibrate-fields">{rows}</div>;
            })}
          </Advanced>
        </>
      )}
    </SettingsCard>
  );
}

export function Settings({
  view,
  actions,
  editSub,
  modeAdvanced,
  rangeAdvanced,
  xoAdvanced,
  baAdvanced,
  mimoAdvanced,
  sampleRateRequest,
  onSampleRateSettings,
  onShowGraph,
}: FailureProps & {
  editSub?: string | undefined;
  modeAdvanced?: boolean | undefined;
  rangeAdvanced?: boolean | undefined;
  xoAdvanced?: boolean | undefined;
  baAdvanced?: boolean | undefined;
  mimoAdvanced?: boolean | undefined;
  sampleRateRequest: number;
  onShowGraph: () => void;
}) {
  const t = useT();
  return (
    <section className="calibrate-settings" aria-labelledby="calibrate.settings.title" data-ui="calibrate.settings">
      <header className="calibrate-settings__head">
        <div className="ui-heading-help">
          <h2 className="calibrate-settings__title" id="calibrate.settings.title">{t("calibrate.settings.title")}</h2>
          <HelpTip id="calibrate.settings.help" labelledBy="calibrate.settings.title" content={t("calibrate.settings.description")} />
        </div>
      </header>
      <SampleRateSettings view={view} actions={actions} request={sampleRateRequest} />
      <TargetSection view={view} actions={actions} onShowGraph={onShowGraph} />
      <ModeSection view={view} actions={actions} advancedOpen={modeAdvanced} />
      <RangeSection view={view} actions={actions} advancedOpen={rangeAdvanced} />
      <XoSection view={view} actions={actions} onSampleRateSettings={onSampleRateSettings} advancedOpen={xoAdvanced} />
      <BaSection view={view} actions={actions} onSampleRateSettings={onSampleRateSettings} editSub={editSub} advancedOpen={baAdvanced} />
      <MimoSection view={view} actions={actions} onSampleRateSettings={onSampleRateSettings} advancedOpen={mimoAdvanced} />
    </section>
  );
}
