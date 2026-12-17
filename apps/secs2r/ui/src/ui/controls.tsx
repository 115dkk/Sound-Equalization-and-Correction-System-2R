// Choice controls: select, stepper, toggle and segmented control. Options
// have names, never numbers; a toggle's label describes its ON state.
import { useId, useRef, type KeyboardEvent, type ReactNode } from "react";
import { useT } from "../i18n/react";
import { Field, describedBy } from "./Field";
import { HelpTip } from "./HelpTip";
import { Icon } from "./Icon";

/* ── Select ─────────────────────────────────────────────────────────────── */

export type Option<V extends string> = { value: V; label: string; disabled?: boolean };
/** A segment may show a small picture before its label (the logo choice in Settings). */
type SegmentedOption<V extends string> = Option<V> & { media?: ReactNode };

export function Select<V extends string>({
  id,
  label,
  value,
  options,
  onChange,
  hint,
  help,
  error,
  disabled,
  inline,
}: {
  id: string;
  label: ReactNode;
  value: V;
  options: readonly Option<V>[];
  onChange: (value: V) => void;
  hint?: ReactNode;
  help?: ReactNode;
  error?: ReactNode;
  disabled?: boolean;
  /** The label on the left of a narrower box, for tool bars and dense rows (a graph's channel). */
  inline?: boolean;
}) {
  const box = ["ui-select", error && "ui-select--invalid", disabled && "ui-select--disabled"].filter(Boolean).join(" ");
  return (
    <Field id={id} label={label} hint={hint} help={help} error={error} {...(inline ? { inline: true, className: "ui-select-field--inline" } : {})}>
      <div className={box}>
        <select
          id={id}
          data-ui={id}
          className="ui-select__native"
          value={value}
          disabled={disabled}
          aria-invalid={error ? true : undefined}
          aria-describedby={describedBy(id, hint, error, help)}
          onChange={(event) => onChange(event.target.value as V)}
        >
          {options.map((option) => (
            <option key={option.value} value={option.value} disabled={option.disabled}>
              {option.label}
            </option>
          ))}
        </select>
        <Icon name="chevronDown" size={16} className="ui-select__chevron" />
      </div>
    </Field>
  );
}

/* ── Stepper ────────────────────────────────────────────────────────────── */

/** Whole numbers in a small range (sub count 0–8). ↑/↓, Home and End work on the value. */
export function Stepper({
  id,
  label,
  value,
  min,
  max,
  onChange,
  format,
  hint,
  help,
  disabled,
}: {
  id: string;
  label: ReactNode;
  value: number;
  min: number;
  max: number;
  onChange: (value: number) => void;
  format?: (value: number) => string;
  hint?: ReactNode;
  help?: ReactNode;
  disabled?: boolean;
}) {
  const t = useT();
  const labelId = useId();
  const set = (next: number) => {
    const clamped = Math.min(max, Math.max(min, next));
    if (clamped !== value) onChange(clamped);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const keys: Record<string, number> = { ArrowUp: value + 1, ArrowRight: value + 1, ArrowDown: value - 1, ArrowLeft: value - 1, Home: min, End: max };
    const next = keys[event.key];
    if (next !== undefined) {
      event.preventDefault();
      set(next);
    }
  };
  const text = format ? format(value) : String(value);
  return (
    <div className="ui-field">
      <span className="ui-field__label" id={labelId}>
        {label}
      </span>
      <div className="ui-control-help-row">
      <div className={["ui-stepper", disabled && "ui-stepper--disabled"].filter(Boolean).join(" ")}>
        <button
          type="button"
          className="ui-stepper__button"
          tabIndex={-1}
          aria-label={t("ui.stepper.decrease")}
          disabled={disabled || value <= min}
          onClick={() => set(value - 1)}
        >
          <Icon name="minus" size={16} />
        </button>
        <div
          id={id}
          data-ui={id}
          className="ui-stepper__value tabular"
          role="spinbutton"
          tabIndex={disabled ? -1 : 0}
          aria-labelledby={labelId}
          aria-describedby={describedBy(id, hint, null, help)}
          aria-valuemin={min}
          aria-valuemax={max}
          aria-valuenow={value}
          aria-valuetext={text}
          aria-disabled={disabled || undefined}
          onKeyDown={disabled ? undefined : onKeyDown}
        >
          {text}
        </div>
        <button
          type="button"
          className="ui-stepper__button"
          tabIndex={-1}
          aria-label={t("ui.stepper.increase")}
          disabled={disabled || value >= max}
          onClick={() => set(value + 1)}
        >
          <Icon name="plus" size={16} />
        </button>
      </div>
      {help && <HelpTip id={`${id}.help`} labelledBy={labelId} content={help} />}
      </div>
      {hint && <p className="ui-field__hint" id={`${id}-hint`}>{hint}</p>}
    </div>
  );
}

/* ── Toggle ─────────────────────────────────────────────────────────────── */

export function Toggle({
  id,
  label,
  checked,
  onChange,
  hint,
  help,
  helpOpen,
  disabled,
}: {
  id: string;
  /** Names the ON state ("크로스오버 PEQ"), never a negation. */
  label: ReactNode;
  checked: boolean;
  onChange: (checked: boolean) => void;
  hint?: ReactNode;
  help?: ReactNode;
  /** Gallery: the help drawn open. */
  helpOpen?: boolean | undefined;
  disabled?: boolean;
}) {
  const hid = `${id}-hint`;
  return (
    <div className="ui-toggle-row">
      <div className="ui-control-help-row">
      <button
        id={id}
        data-ui={id}
        type="button"
        role="switch"
        aria-checked={checked}
        aria-describedby={describedBy(id, hint, null, help)}
        disabled={disabled}
        className="ui-toggle"
        onClick={() => onChange(!checked)}
      >
        <span className="ui-toggle__track" aria-hidden="true">
          <span className="ui-toggle__thumb" />
        </span>
        <span className="ui-toggle__label" id={`${id}-label`}>{label}</span>
      </button>
      {help && <HelpTip id={`${id}.help`} labelledBy={`${id}-label`} content={help} open={helpOpen} />}
      </div>
      {hint && (
        <p className="ui-field__hint ui-toggle__hint" id={hid}>
          {hint}
        </p>
      )}
    </div>
  );
}

/* ── Segmented control ──────────────────────────────────────────────────── */

/** A radio group drawn as segments. Arrow keys move and select; one tab stop. */
export function Segmented<V extends string>({
  id,
  label,
  value,
  options,
  onChange,
  hint,
  help,
  hideLabel,
  size = "md",
  "data-autofocus": autofocus,
}: {
  id: string;
  label: ReactNode;
  value: V;
  options: readonly SegmentedOption<V>[];
  onChange: (value: V) => void;
  hint?: ReactNode;
  help?: ReactNode;
  /** Keep the label for screen readers only (the context already names it). */
  hideLabel?: boolean;
  size?: "md" | "sm";
  /** A dialog around this group focuses the chosen option when it opens (Dialog reads `data-autofocus`). */
  "data-autofocus"?: boolean;
}) {
  const labelId = useId();
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const enabled = options.filter((option) => !option.disabled);
  const move = (delta: number) => {
    if (enabled.length === 0) return;
    const currentIndex = options.findIndex((option) => option.value === value);
    if (currentIndex < 0) return;
    for (let step = 1; step <= options.length; step++) {
      const next = options[(currentIndex + delta * step + options.length) % options.length];
      if (next && !next.disabled) {
        onChange(next.value);
        refs.current[options.indexOf(next)]?.focus();
        return;
      }
    }
  };
  return (
    <div className="ui-segmented-field">
      <span id={labelId} className={hideLabel ? "visually-hidden" : "ui-field__label"}>
        {label}
      </span>
      <div className="ui-control-help-row">
      <div
        id={id}
        data-ui={id}
        role="radiogroup"
        aria-labelledby={labelId}
        aria-describedby={describedBy(id, hint, null, help)}
        className={["ui-segmented", size === "sm" && "ui-segmented--sm"].filter(Boolean).join(" ")}
        onKeyDown={(event) => {
          if (event.key === "ArrowRight" || event.key === "ArrowDown") {
            event.preventDefault();
            move(1);
          } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
            event.preventDefault();
            move(-1);
          }
        }}
      >
        {options.map((option, index) => {
          const selected = option.value === value;
          const softDisabled = selected && !!option.disabled && enabled.length > 0;
          return (
            <button
              key={option.value}
              ref={(node) => {
                refs.current[index] = node;
              }}
              type="button"
              role="radio"
              aria-checked={selected}
              aria-disabled={softDisabled || undefined}
              data-ui={`${id}.${option.value}`}
              tabIndex={selected ? 0 : -1}
              data-autofocus={(autofocus && selected) || undefined}
              disabled={option.disabled && !softDisabled}
              className={[
                "ui-segmented__option",
                option.media !== undefined && "ui-segmented__option--media",
                softDisabled && "ui-segmented__option--disabled",
              ].filter(Boolean).join(" ")}
              onClick={() => {
                if (!option.disabled) onChange(option.value);
              }}
            >
              {option.media}
              {option.label}
            </button>
          );
        })}
      </div>
      {help && <HelpTip id={`${id}.help`} labelledBy={labelId} content={help} />}
      </div>
      {hint && (
        <p className="ui-field__hint" id={`${id}-hint`}>
          {hint}
        </p>
      )}
    </div>
  );
}
