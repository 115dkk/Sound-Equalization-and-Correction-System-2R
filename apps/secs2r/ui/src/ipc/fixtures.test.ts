import { describe, expect, it } from "vitest";
import type { ConfigSpeaker } from "./bindings/ConfigSpeaker";
import { CONFIG_GROUPS, ROLE_TABLE } from "./bindings/rules";
import { configOf, groupOf, speaker } from "./fixtures";
import { planViews, splView } from "../screens/calibrate/fixtures";
import { exportReady } from "../screens/export/fixtures";
import { configOf as systemConfigOf, invalidView, newProjectView, sampleView } from "../screens/system/fixtures";

// Synthetic configs exercise band order, duplicate outputs and roles absent from the recorded presets.
describe("configOf", () => {
  it("keeps every band output in speaker order and sorts only the unique duplicates", () => {
    const speakers: ConfigSpeaker[] = [
      { role: "R", size: "large", bands: [{ band: "LF", out: 2, pol: "-" }, { band: "HF", out: 2, pol: "+" }] },
      { role: "L", size: "small", bands: [{ band: "LF", out: 1, pol: "+" }, { band: "HF", out: 1, pol: "-" }] },
    ];
    const before = structuredClone(speakers);
    const config = configOf("custom", speakers, "MOTU M4");
    expect(config).toEqual({
      preset: "custom", speakers: before, device: "MOTU M4",
      groups: [{ id: "front", key: "프론트", speaker_indices: [0, 1] }],
      summary: { speaker_count: 2, outputs: [2, 2, 1, 1], max_channel: 2, sub_count: 0, duplicate_outputs: [1, 2] },
    });
    expect(speakers).toEqual(before);
  });

  it.each([{ speakers: [] }, { speakers: [{ role: "L", size: "large", bands: [] }] }] satisfies { speakers: ConfigSpeaker[] }[])("uses zero as the maximum with no band outputs ($speakers)", ({ speakers }) => {
    const config = configOf("custom", speakers);
    expect(config.summary).toEqual({ speaker_count: speakers.length, outputs: [], max_channel: 0, sub_count: 0, duplicate_outputs: [] });
    expect(config.device).toBe("");
  });

  it("uses the generated role groups and group order, not the input role order", () => {
    const roles = [...ROLE_TABLE].reverse();
    const config = configOf("custom", roles.map((row, i) => speaker(row.id, i + 1)));
    expect(config.groups).toEqual(CONFIG_GROUPS.flatMap(([key, id]) => {
      const speaker_indices = roles.flatMap((row, i) => row.group === key ? [i] : []);
      return speaker_indices.length ? [{ id, key, speaker_indices }] : [];
    }));
    expect(config.summary.sub_count).toBe(8);
    for (const row of ROLE_TABLE) expect(groupOf(row.id)).toBe(CONFIG_GROUPS.find(([key]) => key === row.group)![1]);
  });

  it("keeps unknown roles in other without treating SW, T or H prefixes as known roles", () => {
    const roles = ["SW9", "Tcustom", "Hcustom", "L:LF", "SW8", "R", "Ext", "SW1"];
    const config = configOf("custom", roles.map((role, i) => speaker(role, i + 1)));
    expect(config.groups).toEqual([
      { id: "front", key: "프론트", speaker_indices: [5] },
      { id: "sub", key: "서브", speaker_indices: [4, 7] },
      { id: "other", key: "기타", speaker_indices: [0, 1, 2, 3, 6] },
    ]);
    expect(config.summary.sub_count).toBe(2);
    for (const role of ["SW9", "Tcustom", "Hcustom", "L:LF", "Ext"]) expect(groupOf(role)).toBe("other");
  });
});

describe("screen configuration fixtures", () => {
  it("uses the shared system builder without changing rooms, bands or devices", () => {
    expect(systemConfigOf).toBe(configOf);
    expect(newProjectView.config.speakers.map((s) => [s.role, s.size, s.bands])).toEqual([
      ["L", "small", [{ band: "FULL", out: 1, pol: "+" }]],
      ["R", "small", [{ band: "FULL", out: 2, pol: "+" }]],
    ]);
    expect(newProjectView.config.device).toBe("");
    expect(sampleView.config.device).toBe("MOTU 16A");
    expect(sampleView.config.speakers.map((s) => s.role)).toEqual(["L", "R", "C", "SW1", "SW2", "Ls", "Rs", "Lb", "Rb", "Tfl", "Tfr", "Tbl", "Tbr"]);
    expect(sampleView.config.summary.outputs).toEqual(Array.from({ length: 13 }, (_, i) => i + 1));
    expect(invalidView.config.device).toBe("Focusrite 18i20");
    expect(invalidView.config.summary.outputs).toEqual([1, 2, 3, 4, 5, 6, 6, 7, 8, 9, 10, 11, 12, 14, 13, 15]);
    expect(invalidView.config.summary.duplicate_outputs).toEqual([6]);
  });

  it("keeps calibrate's room-specific sizes and bands, with English group ids", () => {
    for (const [view, roles, preset] of [
      [splView, ["L", "R", "C", "SW1", "SW2", "SW3", "Ls", "Rs", "Lb", "Rb", "Tfl", "Tfr", "Tbl", "Tbr"], "7.1.4"],
      [planViews.oneSub, ["L", "R", "SW1"], "2.1"],
      [planViews.threeSubs, ["L", "R", "SW1", "SW2", "SW3"], "2.3"],
      [planViews.noSubs, ["L", "R"], "2.0"],
    ] as const) {
      const hasSubs = roles.some((role) => role.startsWith("SW"));
      const speakers = roles.map((role, i) => ({
        role, size: role.startsWith("SW") ? "sub" : hasSubs ? "small" : "large",
        bands: [{ band: role.startsWith("SW") ? "SUB" : "FULL", out: i + 1, pol: "+" }],
      }));
      expect(view.config).toEqual(configOf(preset, speakers, "MOTU M4"));
      expect(view.config.groups[0]).toEqual({ id: "front", key: "프론트", speaker_indices: [0, 1] });
    }
  });

  it("puts a typed RC ceiling before the export room-volume notice", () => {
    expect(exportReady.rc[0]).toMatchObject({ kind: "note", note: { code: "rc_limit" } });
    expect(exportReady.rc.some((line) => "code" in line && line.code === "rc_limit")).toBe(false);
  });
});
