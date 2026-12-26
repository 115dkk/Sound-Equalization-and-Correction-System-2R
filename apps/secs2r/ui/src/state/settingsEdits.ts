import type { CalibrationSettings } from "../ipc/bindings/CalibrationSettings";
import type { RcBand } from "../ipc/bindings/RcBand";
import type { SubPatch } from "../ipc/bindings/SubPatch";
import { SUB_FILTER_ROWS, type SettingChange, type SettingEdit, type SubFilterChange } from "../screens/calibrate/types";
import { ALLPASS_Q_DEFAULT, nextBand, subOf, withBandEdge } from "../screens/calibrate/settingsView";

const sameBand = (a: RcBand, b: RcBand) => a.lo_hz === b.lo_hz && a.hi_hz === b.hi_hz;

export function settingEdit(change: SettingChange, latest: CalibrationSettings, index?: number): SettingEdit | null {
  if (change.kind === "sub_filter") return null;
  if (change.kind === "rc_band_add") return { kind: "rc_bands", bands: [...latest.rc_bands, nextBand(latest, change.primaryHi)] };
  if (change.kind !== "rc_band_edge" && change.kind !== "rc_band_remove") return change;
  const at = index ?? latest.rc_bands.findIndex((band) => sameBand(band, change.band));
  if (at < 0) return null;
  return { kind: "rc_bands", bands: change.kind === "rc_band_remove"
    ? latest.rc_bands.filter((_, i) => i !== at)
    : withBandEdge(latest.rc_bands, at, change.edge, change.hz) };
}

/** Queued edits keep their band even when an accepted edit sorts or removes rows. */
export function createBandTargets() {
  type Target = { value: RcBand | null };
  const targets = new WeakMap<RcBand, Target>();
  const get = (band: RcBand): Target => {
    let target = targets.get(band);
    if (!target) { target = { value: band }; targets.set(band, target); }
    return target;
  };
  return {
    get,
    index(bands: RcBand[], target: Target) {
      if (!target.value) return -1;
      const direct = bands.indexOf(target.value);
      return direct >= 0 ? direct : bands.findIndex((band) => sameBand(band, target.value!));
    },
    commit(before: RcBand[], edit: SettingEdit, change: SettingChange, index: number, accepted: RcBand[]) {
      const rows = before.map((band) => ({ band, target: get(band) }));
      let removed: Target | undefined;
      if (edit.kind === "rc_bands") {
        if (change.kind === "rc_band_remove") removed = rows.splice(index, 1)[0]?.target;
        else if (change.kind === "rc_band_edge") rows[index]!.band = edit.bands[index]!;
        else if (change.kind === "rc_band_add") rows.push({ band: edit.bands.at(-1)!, target: { value: null } });
      }
      const remaining = [...accepted];
      for (const row of rows) {
        const at = remaining.findIndex((band) => sameBand(band, row.band));
        const value = at < 0 ? null : remaining.splice(at, 1)[0]!;
        row.target.value = value;
        if (value) targets.set(value, row.target);
      }
      if (removed) removed.value = null;
    },
  };
}

type Filter = SubFilterChange["filter"];
type FilterRow = readonly number[];
type FilterSnapshot = { rows: FilterRow[]; targets: object[] };
const sameRow = (a: FilterRow, b: FilterRow) => a.length === b.length && a.every((value, i) => value === b[i]);
const sameRows = (a: FilterRow[], b: FilterRow[]) => a.length === b.length && a.every((row, i) => sameRow(row, b[i]!));

/** A compact filter list has no IDs on the wire. Keep targets across accepted changes. */
export function createSubFilterTargets() {
  const groups = new Map<string, {
    role: string; filter: Filter;
    snapshots: WeakMap<CalibrationSettings, FilterSnapshot>;
    current: FilterSnapshot;
  }>();
  const storedDrafts = new WeakSet<object>();
  const aliases = new WeakMap<object, object>();
  function canonical(target: object): object {
    let next = aliases.get(target);
    while (next) {
      target = next;
      next = aliases.get(target);
    }
    return target;
  }

  function groupFor(role: string, filter: Filter) {
    const key = `${filter}:${role}`;
    let group = groups.get(key);
    if (!group) {
      group = { role, filter, snapshots: new WeakMap(), current: { rows: [], targets: [] } };
      groups.set(key, group);
    }
    return group;
  }
  type Group = ReturnType<typeof groupFor>;
  function remember(group: Group, settings: CalibrationSettings, rows: FilterRow[], targets: object[]) {
    const snapshot = { rows, targets };
    group.current = snapshot;
    group.snapshots.set(settings, snapshot);
    return snapshot;
  }
  function snapshotOf(group: Group, settings: CalibrationSettings) {
    const known = group.snapshots.get(settings);
    if (known) return known;
    const rows = subOf(settings, group.role)[group.filter];
    const before = group.current;
    // An unrelated reload can return new objects. Only infer identity for
    // unchanged arrays or unique unchanged rows when a list differs.
    const targets = sameRows(rows, before.rows) ? before.targets : rows.map((row) => {
      const matches = before.rows.flatMap((old, i) => sameRow(row, old) ? [i] : []);
      return matches.length === 1 && rows.filter((other) => sameRow(row, other)).length === 1
        ? before.targets[matches[0]!]!
        : {};
    });
    return remember(group, settings, rows, targets);
  }

  return {
    get(change: SubFilterChange) {
      return "draft" in change.row
        ? change.row.draft
        : snapshotOf(groupFor(change.role, change.filter), change.row.settings).targets[change.row.index];
    },
    resolve(change: SubFilterChange, latest: CalibrationSettings, target: object | undefined) {
      if (!target) return null;
      const { role, filter, field, row, value } = change;
      const group = groupFor(role, filter);
      const before = snapshotOf(group, latest);
      const index = before.targets.findIndex((rowTarget) => canonical(rowTarget) === canonical(target));
      const removed = field === "hz" && value <= 0;
      const added = index < 0;
      if (added && (!("draft" in row) || storedDrafts.has(target) || field !== "hz" || removed || before.rows.length >= SUB_FILTER_ROWS[filter])) return null;

      const editRows = <T extends [number, number] | [number, number, number]>(rows: T[], next: T): T[] =>
        added ? [...rows, next] : removed ? rows.filter((_, i) => i !== index) : rows.map((old, i) => i === index ? next : old);
      const sub = subOf(latest, role);
      let patch: SubPatch;
      if (filter === "allpass") {
        const [hz, q] = sub.allpass[index] ?? [0, "draft" in row ? row.q : ALLPASS_Q_DEFAULT];
        patch = { allpass: editRows(sub.allpass, [field === "hz" ? value : hz, field === "q" ? value : q]) };
      } else {
        const [hz, q, gain] = sub.peq[index] ?? [0, "draft" in row ? row.q : 1, "draft" in row ? row.gain : 0];
        patch = { peq: editRows(sub.peq, [field === "hz" ? value : hz, field === "q" ? value : q, field === "gain" ? value : gain]) };
      }
      const edit: SettingEdit = { kind: "sub", role, patch };
      const nextTargets = (targets: object[], appended: object) => added ? [...targets, appended] : removed ? targets.filter((_, i) => i !== index) : targets;
      return {
        edit,
        accept(settings: CalibrationSettings, observed: CalibrationSettings | null) {
          const publish = (group: Group, rows: FilterRow[], targets: object[]) => {
            const seen = observed && group.snapshots.get(observed);
            // A concurrent refresh may already have exposed these accepted rows.
            if (seen && sameRows(seen.rows, rows)) seen.targets.forEach((seenTarget, i) => {
              const from = canonical(seenTarget);
              const to = canonical(targets[i]!);
              if (from !== to) aliases.set(from, to);
            });
            remember(group, settings, rows, targets.map(canonical));
          };
          const rows = subOf(settings, role)[filter];
          const targets = nextTargets(before.targets, target);
          if (rows.length !== targets.length) return;
          publish(group, rows, targets);
          if (added) storedDrafts.add(target);
          // The service may share PEQ across a bundle. When the returned
          // lists reflect the same edit, transfer those rows' identities too.
          if (filter === "peq") for (const other of groups.values()) {
            if (other === group || other.filter !== filter) continue;
            const otherBefore = snapshotOf(other, latest);
            const otherAfter = subOf(settings, other.role)[filter];
            if (sameRows(otherBefore.rows, before.rows) && sameRows(otherAfter, rows)) {
              publish(other, otherAfter, nextTargets(otherBefore.targets, {}));
            }
          }
        },
      };
    },
  };
}
