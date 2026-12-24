// Project warnings (`ProjectInfo.migration_warnings`, F5) as the status lists
// them: one sentence per code, then one line per measurement position with
// the roles it lost, one line per band whose output number was replaced, or
// the entry as the service wrote it. A code is translated by
// `project.warning.<code>`; one without a key reads as an unknown warning
// with its raw code and entry.
import { isMessageKey } from "../i18n";
import type { Translate } from "../i18n/react";
import { roleCode } from "../ui/maps/geometry";
import type { ProjectWarning } from "./model";

/** Codes the app clears by measuring the position again (the new IR lands in the project's own folder). */
const REMEASURE: ReadonlySet<string> = new Set(["measurement.ir_path.outside"]);
/** Codes the user checks in 시스템's output patch (the replaced output numbers). */
const PATCH: ReadonlySet<string> = new Set(["config.band.out.outside"]);

export type PositionRow = { position: number; roles: string[] };
type BandOutputRow = { role: string; band: string; output: number };
type WarningRow = PositionRow | BandOutputRow | { raw: string };
type WarningGroup = { code: string; text: string; known: boolean; remeasure: boolean; patch: boolean; rows: WarningRow[] };

/**
 * A warning's identity, for dismissing it. The entry of a source left out is
 * its file's path, and 다른 이름으로 저장 moves the file into the new project's
 * folder: the file name, one per position and role, is what stays.
 */
export const warningKey = ({ code, entry }: ProjectWarning): string =>
  `${code}\n${code.startsWith("measurement.source.") ? entry.replace(/^.*[\\/]/, "") : entry}`;

/** "position 3, role FL" (secs-project `measurement_entry`, pinned by its tests) as its position and role. */
function warningTarget(entry: string): { position: number; role: string } | null {
  const match = /^position (\d+), role (.+)$/.exec(entry);
  return match?.[1] && match[2] ? { position: Number(match[1]), role: match[2] } : null;
}

/** "role Lb, band FULL, output 300" (secs-project config.rs, pinned by its tests) as the role's code, the band and the output it had. */
function bandOutput(entry: string): BandOutputRow | null {
  const match = /^role (.+), band (.+), output (-?\d+)$/.exec(entry);
  return match?.[1] && match[2] && match[3] ? { role: roleCode(match[1]), band: match[2], output: Number(match[3]) } : null;
}

function warningText(t: Translate, code: string): { text: string; known: boolean } {
  const key = `project.warning.${code}`;
  if (isMessageKey(key)) return { text: t(key), known: true };
  return { text: t("project.warning.unknown"), known: false };
}

/** Groups by code in the order the service raised them; positions keep one line each. */
export function groupWarnings(t: Translate, warnings: readonly ProjectWarning[]): WarningGroup[] {
  const groups = new Map<string, WarningGroup>();
  for (const warning of warnings) {
    let group = groups.get(warning.code);
    if (!group) {
      const { text, known } = warningText(t, warning.code);
      group = { code: warning.code, text, known, remeasure: REMEASURE.has(warning.code), patch: PATCH.has(warning.code), rows: [] };
      groups.set(warning.code, group);
    }
    const band = bandOutput(warning.entry);
    if (band) {
      group.rows.push(band);
      continue;
    }
    const target = warningTarget(warning.entry);
    const row = target && group.rows.find((r): r is PositionRow => "position" in r && r.position === target.position);
    if (row && target) {
      if (!row.roles.includes(roleCode(target.role))) row.roles.push(roleCode(target.role));
    } else if (target && target.position >= 1) {
      group.rows.push({ position: target.position, roles: [roleCode(target.role)] });
    } else {
      group.rows.push({ raw: warning.entry });
    }
  }
  return [...groups.values()];
}
