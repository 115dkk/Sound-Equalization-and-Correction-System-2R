// Map geometry fixtures, copied from upstream SECS 2 (GPL-3.0, the same
// licence as SECS 2R) at the commit in UPSTREAM.toml (Beta 1.2.0,
// 60ac53ad3a3d9304da115e5dda3183a475d2d7dd):
//   - src/secs/wizard/layout_map.py: the 1.55 / 1.9 px-per-cm scale, the
//     chair and sofa outlines;
//   - src/secs/model.py: ROLE_POSITIONS, ROLE_CODES, CHINFO kinds, ROLES order, PRESETS.
// The numbers the service has too come generated from secs-types' rules.

import { ARRANGEMENT_POINTS, PRESETS, ROLES, ROLE_TABLE } from "../../ipc/bindings/rules";

/** A microphone position in cm around the listening head: x right +, y toward the screen +, h = ±20 cm. */
export type MicPoint = { x: number; y: number; h: -1 | 0 | 1 };

/** Arrangements by position count (upstream ARRANGEMENTS), as the service has them. */
export { ARRANGEMENT_COUNTS } from "../../ipc/bindings/rules";

/** The points of an arrangement of `count`, as `layout_get` answers them (upstream arr_points): position 1 is the listening position at ear height. */
export function arrangementPoints(count: number): MicPoint[] {
  return ARRANGEMENT_POINTS.slice(0, count).map(([x, y, h]) => ({ x, y, h }));
}

export type RoleKind = (typeof ROLE_TABLE)[number]["kind"];

/** Upstream ROLES order (screen lists and measuring order). */
export { ROLES };

/** Relative room position (0–1, screen at the top) per role (upstream ROLE_POSITIONS). */
export const ROOM_POSITIONS: Readonly<Record<string, readonly [number, number]>> = Object.fromEntries(
  ROLE_TABLE.map(({ id, position }) => [id, position]),
);

const ROLE_LOOKUP = new Map<string, (typeof ROLE_TABLE)[number]>(ROLE_TABLE.map((row) => [row.id, row]));

export const roleCode = (role: string): string => ROLE_LOOKUP.get(role)?.code ?? role;

export function roleKind(role: string): RoleKind {
  return ROLE_LOOKUP.get(role)?.kind ?? "main";
}

export const isSubRole = (role: string): boolean => roleKind(role) === "sub";

/** Sorts roles into ROLES order; unknown (custom) roles keep their order at the end. */
export function orderRoles(roles: readonly string[]): string[] {
  const index = (role: string) => {
    const i = (ROLES as readonly string[]).indexOf(role);
    return i < 0 ? ROLES.length : i;
  };
  return roles.map((role, i) => ({ role, i })).sort((a, b) => index(a.role) - index(b.role) || a.i - b.i).map((x) => x.role);
}

/** Speaker presets used by fixtures (upstream model.PRESETS, plus SECS 2R's 4.0, 4.1, 4.2 and 7.1; U13). */
export const PRESET_ROLES: Readonly<Record<string, readonly string[]>> = Object.fromEntries(PRESETS);
