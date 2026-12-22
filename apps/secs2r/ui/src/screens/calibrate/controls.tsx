// Small compositions of kit parts the 보정 screen needs: a stat of the
// verdict (label, value, unit), the shape of a target curve, one row of the
// settings table, and the scroll to a part of the screen.
import type { ReactNode } from "react";
import { useNumber, useT } from "../../i18n/react";
import { CALIBRATION_LIMITS } from "../../ipc/bindings/rules";
import { NumberField, Segmented, Toggle } from "../../ui";
import { targetAt } from "../../ui/plot/targetEdit";
import { rowEdit, rowValue, settingRow, type SettingRowId } from "./settingRows";
import type { CalibrateActions, CalibrateView } from "./types";

/**
 * One figure of the verdict: the label line, the band line when the figure
 * has a band (the detail), then the value with its unit. Every stat has this
 * form, so the values of a row of stats share one baseline (calibrate.css).
 */
export function Stat({ id, label, detail, children, lead }: { id: string; label: ReactNode; detail?: ReactNode; children: ReactNode; lead?: boolean }) {
  return (
    <div className={["calibrate-stat", lead && "calibrate-stat--lead"].filter(Boolean).join(" ")} data-ui={id}>
      <dt className="calibrate-stat__label">
        <span className="calibrate-stat__name">{label}</span>
        {detail && <span className="calibrate-stat__detail">{detail}</span>}
      </dt>
      <dd className="calibrate-stat__value tabular">{children}</dd>
    </div>
  );
}

/** Scrolls the frame's content so `element` sits near its top. Not scrollIntoView: that also moves the frame's overflow-hidden boxes (App.tsx). */
export function scrollToTop(element: HTMLElement) {
  const content = element.closest<HTMLElement>(".app-content");
  if (content) content.scrollTop = Math.max(0, element.getBoundingClientRect().top - content.getBoundingClientRect().top + content.scrollTop - 16);
}

const SHAPE = { width: 160, height: 56, inset: 6, hz: [20, 20000], db: 8 } as const;

/**
 * The target's shape beside its words: the graph's dashed line, small, with
 * the 0 dB line. Every preset is drawn on ±8 dB so they compare; a curve that
 * goes further widens the scale. The words beside it give the levels.
 */
export function TargetShape({ points }: { points: readonly (readonly [number, number])[] }) {
  const { width, height, inset } = SHAPE;
  const [lo, hi] = SHAPE.hz;
  const sorted = points.map(([hz, db]) => ({ hz, db })).sort((a, b) => a.hz - b.hz);
  const range = Math.max(SHAPE.db, ...sorted.map((point) => Math.abs(point.db)));
  const y = (db: number) => (height / 2 - (db / range) * (height / 2 - inset)).toFixed(1);
  const steps = 48;
  const path = Array.from({ length: steps + 1 }, (_, i) => {
    const at = i / steps;
    return `${i === 0 ? "M" : "L"}${(inset + at * (width - 2 * inset)).toFixed(1)},${y(targetAt(sorted, lo * (hi / lo) ** at))}`;
  }).join("");
  return (
    <svg className="calibrate-target__shape" width={width} height={height} viewBox={`0 0 ${width} ${height}`} aria-hidden="true">
      <path className="calibrate-target__zero" d={`M${inset},${y(0)}H${width - inset}`} />
      <path className="calibrate-target__curve" d={path} />
    </svg>
  );
}

/**
 * One row of the settings table (settingRows.ts), drawn with the kit control
 * its `control` names; nothing while the row has no meaning. A change sends
 * the row's kind through `change` (calibration_settings_edit). The range card
 * passes the refusal of an edge (`rejected`) and, for a number that is unset,
 * the value to show instead (`unset`, 0 when not given).
 */
export function SettingRow({ id, view, change, rejected, rejectionToken, unset = 0, warning }: {
  id: SettingRowId;
  view: CalibrateView;
  change: CalibrateActions["changeSetting"];
  rejected?: ReactNode;
  rejectionToken?: unknown;
  unset?: number;
  warning?: boolean | undefined;
}) {
  const t = useT();
  const number = useNumber();
  const row = settingRow(id);
  const s = view.settings;
  if (row.shownWhen && !row.shownWhen(s, view)) return null;
  const value = rowValue(row, s);
  const send = (next: unknown) => void change(rowEdit(row, next));
  const label = t(row.label);
  const help = row.help && (typeof row.help === "function" ? row.help(t, number) : t(row.help));
  const shown = row.hint?.(s, view, t) ?? null;
  const hint = shown === null ? undefined : typeof shown === "string" ? shown : <span data-ui={shown.ui}>{shown.text}</span>;
  const disabled = row.disabledWhen?.(s, view) ?? false;
  switch (row.control) {
    case "toggle": {
      const nullable = row.nullable;
      const nullOn = nullable?.null === "on";
      const on = nullable ? (value === null) === nullOn : value === true;
      return (
        <Toggle
          id={row.id}
          label={label}
          help={help}
          hint={hint}
          checked={!disabled && on}
          disabled={disabled}
          onChange={(next) => send(nullable ? (next === nullOn ? null : nullable.start) : next)}
        />
      );
    }
    case "number": {
      const [min, max] = CALIBRATION_LIMITS[row.limits];
      return (
        <NumberField
          id={row.id}
          label={label}
          value={typeof value === "number" ? value : unset}
          min={min}
          max={max}
          step={row.step}
          {...(row.digits !== undefined ? { digits: row.digits } : {})}
          {...(row.unit !== undefined ? { unit: row.unit } : {})}
          {...(row.size !== undefined ? { size: row.size } : {})}
          {...(row.showRange ? { showRange: true } : {})}
          help={help}
          hint={hint}
          rejected={rejected}
          rejectionToken={rejectionToken}
          warning={warning}
          onChange={send}
        />
      );
    }
    case "segmented":
      return (
        <Segmented
          id={row.id}
          label={label}
          {...(row.hideLabel ? { hideLabel: true } : {})}
          help={help}
          hint={hint}
          value={String(value)}
          options={row.choices.map((choice) => ({
            value: String(choice.value),
            label: typeof choice.label === "function" ? choice.label(number) : t(choice.label),
            disabled,
          }))}
          onChange={(next) => send(row.choices.find((choice) => String(choice.value) === next)?.value ?? next)}
        />
      );
  }
}
