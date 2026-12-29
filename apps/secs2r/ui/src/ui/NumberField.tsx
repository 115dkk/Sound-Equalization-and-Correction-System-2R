// A number with a unit, a range and a step. Typing never fights the user:
// the draft stays as typed, an out-of-range or non-numeric draft is marked
// invalid with the range in words, and only a valid value is committed (on
// Enter or leaving the field). ↑/↓ step by `step` (Shift ×10) inside the
// range; Escape restores the last committed value. A form that submits
// several fields at once hears each draft's validity (`onDraftValidity`).
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { plainNumber, useNumber, useT } from "../i18n/react";
import { Field, describedBy } from "./Field";

type NumberCheck = { ok: true; value: number } | { ok: false; reason: "empty" | "nan" | "below" | "above" };

/**
 * Reads a typed number (accepts "−", "-", "," as a decimal mark) and checks the range.
 * A field without decimals (`digits` 0) reads "65,536" as the app writes it: commas between groups of three.
 */
export function checkNumber(text: string, min: number, max: number, digits?: number): NumberCheck {
  const typed = text.trim().replace(/−/g, "-");
  const cleaned = digits === 0 && /^[-+]?\d{1,3}(,\d{3})+$/.test(typed) ? typed.replaceAll(",", "") : typed.replace(",", ".");
  if (cleaned === "") return { ok: false, reason: "empty" };
  if (!/^[-+]?(\d+\.?\d*|\.\d+)$/.test(cleaned)) return { ok: false, reason: "nan" };
  const value = Number(cleaned);
  if (!Number.isFinite(value)) return { ok: false, reason: "nan" };
  if (value < min) return { ok: false, reason: "below" };
  if (value > max) return { ok: false, reason: "above" };
  return { ok: true, value };
}

/** One arrow-key step from `value`, kept inside [min, max] and rounded to `digits`. */
export function stepNumber(value: number, delta: number, min: number, max: number, digits: number): number {
  if (delta < 0 && value <= min) return value;
  if (delta > 0 && value >= max) return value;
  const next = Math.min(max, Math.max(min, value + delta));
  const factor = 10 ** digits;
  return Math.round(next * factor) / factor;
}

type NumberFieldProps = {
  id: string;
  label: ReactNode;
  value: number;
  onChange: (value: number) => void;
  min: number;
  max: number;
  step: number;
  unit?: string;
  /** Decimals shown and kept. */
  digits?: number;
  hint?: ReactNode;
  help?: ReactNode;
  /** Show "range min–max unit" under the field even while valid. */
  showRange?: boolean;
  disabled?: boolean;
  /** Width of the input box in characters (numbers, not labels). */
  size?: number;
  /**
   * Told whether the draft can be committed, whenever that changes (and once
   * on mount): false while a typed draft is not a number or is out of range.
   */
  onDraftValidity?: (valid: boolean) => void;
  /**
   * Why the last committed value was refused elsewhere (the service): shown
   * as the field's error, beside the stored value, until a new draft is typed.
   */
  rejected?: ReactNode;
  /**
   * Identity token for each rejection event (e.g. the rejection object): when
   * it changes, an unedited draft snaps back to the stored `value` even if the
   * refusal message text is unchanged.
   */
  rejectionToken?: unknown;
  /**
   * What the value belongs to, where one mounted field is reused for another
   * (the chosen crossover group): when it changes, the draft and the steps not
   * stored yet are dropped, also when both values are equal.
   */
  subject?: string | number | null | undefined;
  /** Highlights the input box with the warning accent when not invalid (e.g. missing room volume). */
  warning?: boolean | undefined;
};

export function NumberField({
  id,
  label,
  value,
  onChange,
  min,
  max,
  step,
  unit,
  digits = 0,
  hint,
  help,
  showRange,
  disabled,
  size = 7,
  onDraftValidity,
  rejected,
  rejectionToken,
  subject,
  warning,
}: NumberFieldProps) {
  const t = useT();
  const number = useNumber();
  const shown = (v: number) => plainNumber(number, v, digits);
  const [draft, setDraft] = useState(() => shown(value));
  const [touched, setTouched] = useState(false);
  // Arrow steps sent and not stored yet, oldest first: the next step starts from the last of them, and the reply to an earlier one does not move the draft back.
  const sent = useRef<number[]>([]);
  const seen = useRef({ value, rejected, rejectionToken, subject });

  // Follow outside changes while the user is not mid-edit, and snap back on service refusals.
  useEffect(() => {
    const before = seen.current;
    seen.current = { value, rejected, rejectionToken, subject };
    if (subject !== before.subject) {
      sent.current = [];
      setTouched(false);
      setDraft(shown(value));
      return;
    }
    if ((rejected && rejected !== before.rejected) || (rejectionToken && rejectionToken !== before.rejectionToken)) sent.current = [];
    // A value that was not sent (clamped, or changed elsewhere) ends the wait.
    else if (value !== before.value) sent.current = sent.current.includes(value) ? sent.current.slice(sent.current.indexOf(value) + 1) : [];
    if (!touched && sent.current.length === 0) setDraft(shown(value));
  }, [value, digits, touched, rejected, rejectionToken, subject]);

  const check = checkNumber(draft, min, max, digits);
  // Before the next key reaches the form, so Enter sees the draft just typed.
  const validity = useRef(onDraftValidity);
  validity.current = onDraftValidity;
  const valid = !touched || check.ok;
  useLayoutEffect(() => validity.current?.(valid), [valid]);
  const range = t("ui.number.range", { min: shown(min), max: shown(max), unit: unit ?? "" }).trim();
  const draftError = touched && !check.ok ? (check.reason === "nan" || check.reason === "empty" ? t("ui.number.nan", { range }) : t("ui.number.out_of_range", { range })) : null;
  const error = draftError ?? (!touched && rejected ? rejected : null);
  const inlineHint = hint ?? (showRange ? range : undefined);

  const commit = () => {
    // Arrow steps were already sent. Untouched Enter or blur must leave them pending.
    if (!touched) return;
    const waiting = sent.current.length > 0;
    sent.current = [];
    if (check.ok) {
      const factor = 10 ** digits;
      const rounded = Math.round(check.value * factor) / factor;
      setTouched(false);
      setDraft(shown(rounded));
      // A step still on its way would replace the stored value this one equals.
      if (rounded !== value || waiting) onChange(rounded);
    }
  };

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "ArrowUp" || event.key === "ArrowDown") {
      event.preventDefault();
      const last = sent.current.at(-1) ?? value;
      const base = check.ok ? check.value : last;
      const delta = (event.key === "ArrowUp" ? step : -step) * (event.shiftKey ? 10 : 1);
      const next = stepNumber(base, delta, min, max, digits);
      if (next !== last) {
        sent.current.push(next);
        setTouched(false);
        setDraft(shown(next));
        onChange(next);
      } else if (touched) {
        setTouched(false);
        setDraft(shown(last));
      }
    } else if (event.key === "Enter") {
      commit();
    } else if (event.key === "Escape" && touched) {
      event.stopPropagation();
      sent.current = [];
      setTouched(false);
      setDraft(shown(value));
    }
  };

  return (
    <Field id={id} label={label} hint={inlineHint} help={help} error={error}>
      <div className={["ui-number", error && "ui-number--invalid", !error && warning && "ui-number--warning", disabled && "ui-number--disabled"].filter(Boolean).join(" ")}>
        <input
          id={id}
          data-ui={id}
          className="ui-number__input tabular"
          type="text"
          inputMode="decimal"
          autoComplete="off"
          spellCheck={false}
          role="spinbutton"
          aria-valuemin={min}
          aria-valuemax={max}
          aria-valuenow={value}
          aria-valuetext={unit ? `${shown(value)} ${unit}` : shown(value)}
          aria-invalid={error ? true : undefined}
          aria-describedby={describedBy(id, inlineHint, error, help)}
          size={size}
          value={draft}
          disabled={disabled}
          onChange={(event) => {
            setTouched(true);
            setDraft(event.target.value);
          }}
          onBlur={commit}
          onKeyDown={onKeyDown}
        />
        {unit && (
          <span className="ui-number__unit" aria-hidden="true">
            {unit}
          </span>
        )}
      </div>
    </Field>
  );
}
