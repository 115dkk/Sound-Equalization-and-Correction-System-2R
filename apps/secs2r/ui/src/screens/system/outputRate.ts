// The DSP's output rate (ADR 0017). Design stays at 48 kHz; the exported
// filters are moved to the rate the DSP runs at. The screens count taps at
// that rate: the DSP card's tap choices, the 보정 budget lines and the export
// rows. 자동 is decided by the service when it exports, so the screens count
// it as 48 kHz, the rate it falls back to.
import type { RateTaps } from "../../ipc/bindings/RateTaps";
import type { OutputRateChoice } from "../../ipc/bindings/OutputRateChoice";
import { DESIGN_RATE, OUTPUT_RATES } from "../../ipc/bindings/rules";

// The rate measurement and design run at and the rates a DSP profile can run
// at, in the order the choice lists them; generated from `secs_dsp::rate`
// through `secs-types` (ADR 0052).
export { DESIGN_RATE, OUTPUT_RATES } from "../../ipc/bindings/rules";

/** The rate the screens count with: the fixed rate, or 48 kHz for 자동. */
export function countedRate(choice: OutputRateChoice): number {
  return choice === "auto" ? DESIGN_RATE : choice.fixed;
}

/** Read the service's per-rate count; absent tables carry no FIR taps. */
export function rateTaps(entries: readonly RateTaps[], rate: number): number {
  return entries.find((entry) => entry.rate === rate)?.taps ?? 0;
}

/** A zero budget means unknown, not zero available taps. */
export function overTapBudget(taps: number, budget: number): boolean {
  return budget > 0 && taps > budget;
}

/** The select's value for a choice: `auto`, or the rate in Hz. */
export function rateValue(choice: OutputRateChoice): string {
  return choice === "auto" ? "auto" : String(choice.fixed);
}

/** The choice a select value names. */
export function rateChoice(value: string): OutputRateChoice {
  return value === "auto" ? "auto" : { fixed: Number(value) };
}

export function sameRate(a: OutputRateChoice, b: OutputRateChoice): boolean {
  return rateValue(a) === rateValue(b);
}

/**
 * The convolution IR's extra rates to send: the chosen ones the DSP can run
 * at, without the rate the files are written at (counted, so 48 kHz for
 * 자동), in rate order.
 */
export function extraRatesFor(rate: number, chosen: readonly number[]): number[] {
  return OUTPUT_RATES.filter((candidate) => candidate !== rate && chosen.includes(candidate));
}

/** "96 kHz", "44.1 kHz": one decimal only where the rate has one. */
export function rateText(number: (value: number, digits?: number) => string, rate: number): string {
  return `${number(rate / 1000, rate % 1000 === 0 ? 0 : 1)} kHz`;
}
