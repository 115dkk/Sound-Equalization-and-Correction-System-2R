// What `result_curves` is asked for: the remembered tab and channel, as far as
// the project and its result still have them.
import type { ConfigResult } from "../ipc/bindings/ConfigResult";
import type { MeasurementRecordsResult } from "../ipc/bindings/MeasurementRecordsResult";
import type { ResultLinesResult } from "../ipc/bindings/ResultLinesResult";
import type { ResultsSummary } from "../ipc/bindings/ResultsSummary";
import type { HostState } from "./projectScope";

/** The stores the selection depends on; a reload reads them before the curves. */
export const CURVE_SOURCES = ["results", "lines", "config", "records"] as const;
export type CurveSources = { results: ResultsSummary | null; lines: ResultLinesResult | null; config: ConfigResult | null; records: MeasurementRecordsResult | null };
type Selection = Pick<HostState, "tab" | "channel">;

/** The channels the graph can draw: the result's, or before a run the roles measured at position 1. */
export function curveChannels({ results, lines, config, records }: CurveSources): string[] {
  if (results?.calibration) return lines?.channels.map((line) => line.role) ?? [];
  const measured = new Set(records?.records.find((record) => record.position === 1)?.roles);
  return config?.speakers.map((speaker) => speaker.role).filter((role) => measured.has(role)) ?? [];
}

/** SPL in place of a BA tab the project does not have, and null (the first channel, for the service and the box alike) in place of a channel the graph cannot draw. */
export function curveSelection(host: Selection, sources: CurveSources): Selection {
  const { config, lines } = sources;
  const subs = lines?.ba ? lines.ba.rows.length : config?.speakers.filter((speaker) => speaker.size === "sub").length ?? 0;
  return {
    tab: host.tab === "ba" && config && subs < 2 ? "spl" : host.tab,
    channel: host.channel !== null && curveChannels(sources).includes(host.channel) ? host.channel : null,
  };
}
