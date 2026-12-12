// Map geometry fixtures, copied from upstream SECS 2 (GPL-3.0, the same
// licence as SECS 2R) at the commit in UPSTREAM.toml (Beta 1.2.0,
// 60ac53ad3a3d9304da115e5dda3183a475d2d7dd):
//   - src/secs/wizard/layout_map.py: arr_points(), ARRANGEMENTS, the 1.55 /
//     1.9 px-per-cm scale, the chair and sofa outlines;
//   - src/secs/model.py: ROLE_POSITIONS, ROLE_CODES, CHINFO kinds, ROLES order, PRESETS.
// The service will send positions and geometry later (P26 `layout_get`); the
// maps take everything as props, so these stay as fixtures and test data.

import { PRESETS, ROLES, ROLE_TABLE } from "../../ipc/bindings/rules";

/** A microphone position in cm around the listening head: x right +, y toward the screen +, h = ±20 cm. */
export type MicPoint = { x: number; y: number; h: -1 | 0 | 1 };

/** Arrangements by position count (upstream ARRANGEMENTS), as the service has them. */
export { ARRANGEMENT_COUNTS } from "../../ipc/bindings/rules";

const RING1: readonly MicPoint[] = [
  { x: 35, y: 0, h: 0 },
  { x: -35, y: 0, h: 0 },
  { x: 0, y: 35, h: 0 },
  { x: 0, y: -30, h: 0 },
  { x: 25, y: 25, h: 1 },
  { x: -25, y: 25, h: 1 },
  { x: 25, y: -20, h: -1 },
  { x: -25, y: -20, h: -1 },
];
const RING2: readonly MicPoint[] = [
  { x: 70, y: 0, h: 0 },
  { x: -70, y: 0, h: 0 },
  { x: 0, y: 70, h: 1 },
  { x: 0, y: -55, h: 0 },
];
const RING3: readonly MicPoint[] = [
  { x: 55, y: 50, h: 0 },
  { x: -55, y: 50, h: 0 },
  { x: 55, y: -50, h: -1 },
  { x: -55, y: -50, h: -1 },
];

/** Upstream arr_points(n): position 1 is the listening position at ear height. */
export function arrangementPoints(count: number): MicPoint[] {
  const points: MicPoint[] = [{ x: 0, y: 0, h: 0 }, ...RING1];
  if (count >= 13) points.push(...RING2);
  if (count >= 17) points.push(...RING3);
  return points.slice(0, count);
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
