import { describe, expect, it } from "vitest";
import type { ApplyLevel } from "../../ipc/bindings/ApplyLevel";
import type { MimoExportDecision } from "../../ipc/bindings/MimoExportDecision";
import { MOCK_DESIGN_ID } from "../../ipc/fixtures";
import {
  DESIGN_NAME_SAMPLES,
  manageCamillaInstalling,
  manageCamillaNoExe,
  manageCamillaNotInstalled,
  manageCamillaRunning,
  manageCamillaStopped,
  manageEqapoRepaired,
  EXPORT_DEVICES,
  applyCamillaApplied,
  applyCamillaBadAddress,
  applyCamillaOther,
  applyCamillaRolledBack,
  applyCamillaPlaceholders,
  applyCamillaThis,
  applyEqapoAbsent,
  applyEqapoMissing,
  applyEqapoNotWindows,
  applyEqapoOfficialUnknown,
  applyEqapoOther,
  applyEqapoPresent,
  exportDevicesAsioUnnamed,
  exportNoResult,
  exportRcOnly,
  exportReady,
  exportStaleCache,
} from "./fixtures";
import {
  APPLY_LEVELS,
  runsAfterStatus,
  EXPORT_KINDS,
  FILTER_KINDS,
  MDAT_SCOPES,
  addressProblem,
  applyLevel,
  applyProblem,
  applyWanted,
  canApply,
  canExport,
  currentDesignId,
  exeText,
  hostProblem,
  withExePath,
  eqapoDesign,
  exportGroupBusy,
  exportStepState,
  isLoopback,
  designNameFor,
  designNameProblem,
  deviceProblem,
  devicesFor,
  exportBlock,
  filterModeName,
  inputProblem,
  isFilterKind,
  exportAvailability,
  mdatScopeFor,
  mimoInclusion,
  type AddressProblem,
  type DesignNameProblem,
  type ExportView,
  type MimoInclusion,
} from "./types";

describe("MIMO decision presentation", () => {
  const expected = {
    included: { included: true, kind: "iir", supports: 22, channels: 11 },
    off: { included: false, reason: "off" },
    none: { included: false, reason: "none" },
    stale: { included: false, reason: "stale" },
    too_few_positions: { included: false, reason: "positions" },
    no_supports: { included: true, kind: "iir", supports: 0, channels: 11 },
  } satisfies Record<MimoExportDecision, MimoInclusion>;

  it.each(Object.entries(expected) as [MimoExportDecision, MimoInclusion][])("maps %s to the existing screen shape", (decision, inclusion) => {
    const mimo = decision === "none" ? null : { ...exportReady.results.mimo!, support_count: decision === "no_supports" ? 0 : 22 };
    // Deliberately conflicting local inputs: only the service decision selects the presentation.
    expect(mimoInclusion({
      ...exportReady,
      settings: { ...exportReady.settings, mimo_on: false },
      positions: 0,
      results: { ...exportReady.results, mimo, mimo_export: decision, mimo_shown: decision === "included" || decision === "no_supports" },
    })).toEqual(inclusion);
  });
});

describe("export scope (the service's filter_export_block)", () => {
  it("lists the kinds in the order the screen draws them", () => {
    expect(EXPORT_KINDS).toEqual(["camilla_dsp", "filter_text", "equalizer_apo", "convolution", "before_after_mdat", "staged_mdat"]);
    // The filter exports (a design name, secs-design.json) lead in the same order; the REW mdat follow.
    expect(FILTER_KINDS).toEqual(EXPORT_KINDS.slice(0, 4));
    expect(EXPORT_KINDS.filter(isFilterKind)).toEqual(FILTER_KINDS);
  });

  it("uses the reported block and warning, not local subs, MIMO or stale state", () => {
    const view: ExportView = { ...exportReady, results: { ...exportReady.results,
      exports: [
        { kind: "camilla_dsp", block: "mimo", warning: null },
        { kind: "filter_text", block: null, warning: "mimo_without_supports" },
      ],
    } };
    expect(exportBlock(view, "camilla_dsp")).toBe("mimo");
    expect(exportAvailability(view, "filter_text")).toEqual({ kind: "filter_text", block: null, warning: "mimo_without_supports" });
    expect(exportBlock({ ...exportStaleCache, mdatScope: "measurements" }, "before_after_mdat")).toBeNull();
    expect(exportBlock(exportStaleCache, "staged_mdat")).toBe("stale_cache");
  });

  it("writes the REW mdat with the chosen contents, or the measurements alone without a result", () => {
    expect(MDAT_SCOPES).toEqual(["all", "measurements", "results"]);
    for (const scope of MDAT_SCOPES) {
      expect(mdatScopeFor(exportReady.results.calibration, scope)).toBe(scope);
      expect(mdatScopeFor(exportNoResult.results.calibration, scope)).toBe("measurements");
    }
  });

  it("checks a design name by the service's rules, in its order, one problem per rule", () => {
    // secs-service::invalid_design_names_are_rejected_before_a_folder_is_chosen, plus the field's empty text.
    const cases: [string, DesignNameProblem | null][] = [
      ["", null],
      ["Cinema", null],
      ["  Cinema  ", null],
      ["거실 영화", null],
      ["x".repeat(64), null],
      ["거".repeat(64), null],
      // Code points, not UTF-16 units: 64 astral characters fit.
      ["𝄞".repeat(64), null],
      ["CONCERT", null],
      ["COM10", null],
      ["COM0", null],
      ["LPT", null],
      ["a.CON", null],
      [" ", "length"],
      ["\t\n", "length"],
      ["x".repeat(65), "length"],
      ["𝄞".repeat(65), "length"],
      ["line\nfeed", "control"],
      ["tab\there", "control"],
      ["del\u007fete", "control"],
      ...[..."\\/:*?\"<>|"].map((ch): [string, DesignNameProblem] => [`bad${ch}name`, "character"]),
      ["trailing.", "trailing"],
      ["trailing.  ", "trailing"],
      ["CON", "reserved"],
      ["con", "reserved"],
      ["CON.txt", "reserved"],
      ["Nul.거실", "reserved"],
      ["prn", "reserved"],
      ["aux", "reserved"],
      ["COM1", "reserved"],
      ["com9", "reserved"],
      ["LPT1", "reserved"],
      ["lpt9.wav", "reserved"],
    ];
    for (const [name, problem] of cases) expect(designNameProblem(name), JSON.stringify(name)).toBe(problem);
    // The rules apply in the service's order: length before characters, characters before the ending.
    expect(designNameProblem(`${"/".repeat(65)}`)).toBe("length");
    expect(designNameProblem("a\n/b")).toBe("control");
    expect(designNameProblem("a/b.")).toBe("character");
    expect(designNameProblem("CON.")).toBe("trailing");
    // The samples the gallery and the screen tests draw, one per rule.
    for (const [problem, name] of Object.entries(DESIGN_NAME_SAMPLES)) expect(designNameProblem(name), problem).toBe(problem);
  });

  it("uses the trimmed name the service will use, and none in the tutorial or with a problem", () => {
    expect(designNameFor({ designName: "", tutorial: false })).toBeNull();
    expect(designNameFor({ designName: "  거실 영화 ", tutorial: false })).toBe("거실 영화");
    expect(designNameFor({ designName: "거실/영화", tutorial: false })).toBeNull();
    expect(designNameFor({ designName: "거실 영화", tutorial: true })).toBeNull();
  });

  it("holds the filter exports for a bad design name and CamillaDSP for an unnamed ASIO driver", () => {
    const named = { ...exportRcOnly, designName: "거실/영화" };
    for (const kind of EXPORT_KINDS) {
      expect(inputProblem(named, kind), kind).toEqual(isFilterKind(kind) ? { field: "design_name", problem: "character" } : null);
      // canExport is about the result and the jobs; the field holds the buttons separately.
      expect(canExport(named, kind), kind).toBe(true);
    }
    expect(FILTER_KINDS.map((kind) => inputProblem({ ...exportRcOnly, designName: "" }, kind))).toEqual([null, null, null, null]);
    // The tutorial has no name field and writes nothing.
    expect(inputProblem({ ...named, tutorial: true }, "filter_text")).toBeNull();
    const asio: ExportView = { ...exportRcOnly, camillaDevices: { capture: { type: "asio", device: "  " }, playback: { type: "asio", device: "" } } };
    expect(inputProblem(asio, "camilla_dsp")).toEqual({ field: "capture", problem: "asio_device" });
    expect(inputProblem({ ...asio, camillaDevices: { ...asio.camillaDevices, capture: { type: "file" } } }, "camilla_dsp")).toEqual({ field: "playback", problem: "asio_device" });
    for (const kind of EXPORT_KINDS.filter((kind) => kind !== "camilla_dsp")) expect(inputProblem(asio, kind), kind).toBeNull();
    // The name comes first.
    expect(inputProblem({ ...asio, designName: "COM1" }, "camilla_dsp")).toEqual({ field: "design_name", problem: "reserved" });
    expect(deviceProblem({ type: "asio", device: "Tesira ASIO" })).toBeNull();
    expect(deviceProblem({ type: "wasapi", device: null, format: "F32", exclusive: false })).toBeNull();
    expect(deviceProblem({ type: "file" })).toBeNull();
  });

  it("lists inputs for capture, outputs for playback and for loopback capture, one per name", () => {
    const names = (side: "capture" | "playback", loopback = false) => devicesFor(EXPORT_DEVICES, side, loopback).map((device) => device.name);
    expect(names("capture")).toEqual(["CABLE Output (VB-Audio Virtual Cable)", "Line (Tesira)", "UMIK-1"]);
    expect(names("playback")).toEqual(["Speakers (Tesira)", "CABLE Input (VB-Audio Virtual Cable)"]);
    expect(names("capture", true)).toEqual(names("playback"));
    const twice = [...EXPORT_DEVICES, { ...EXPORT_DEVICES[0]!, id: "wasapi:other" }];
    expect(devicesFor(twice, "playback").map((device) => device.name)).toEqual(names("playback"));
  });

  it("names the filter files' mode as upstream _filter_plan does", () => {
    expect(filterModeName({ mode: "mixed", ultra_ms: 200 })).toBe("mixed");
    expect(filterModeName({ mode: "zero", ultra_ms: 120 })).toBe("zero");
    expect(filterModeName({ mode: "ultra", ultra_ms: 200 })).toBe("ultra200");
    expect(filterModeName({ mode: "ultra", ultra_ms: 62.5 })).toBe("ultra62.5");
    expect(filterModeName({ mode: "ultra", ultra_ms: 30 })).toBe("ultra30");
  });
});

describe("적용 (ADR 0018)", () => {
  it("checks a CamillaDSP address by the service's validate_address rules, on the trimmed text", () => {
    // crates/secs-service/src/apply.rs `addresses_require_a_nonzero_port`.
    for (const address of ["127.0.0.1:1234", "localhost:1", "[::1]:1234", "camilla.local:65535", "+host:+80", " 127.0.0.1:1234 "]) {
      expect(addressProblem(address), address).toBeNull();
    }
    const problems: [string, AddressProblem][] = [
      ["localhost", "format"], [":1234", "format"], ["host:", "format"], ["a:b:1", "format"], ["my host:1234", "format"],
      ["[::1]", "format"], ["[]:1234", "format"], ["", "format"],
      ["host:0", "port"], ["host:no", "port"], ["host:65536", "port"], ["host:-1", "port"], ["[::1]:0", "port"],
    ];
    for (const [address, problem] of problems) expect(addressProblem(address), address).toBe(problem);
  });

  it("distinguishes loopback addresses from the exact listener used by the managed host", () => {
    for (const address of ["[0::1]:9000", "[0000:0:0:0:0:0:0:0001]:9000", "127.255.255.255:9000"]) {
      expect(isLoopback(address), address).toBe(true);
    }
    for (const address of ["127.999.0.1:9000", "127.0.0.256:9000", "127.00.0.1:9000", "[0:::1]:9000", "127.1:9000"]) {
      expect(isLoopback(address), address).toBe(false);
    }
    const managed = (addressDraft: string) => applyProblem({ ...manageCamillaRunning, apply: { ...manageCamillaRunning.apply, addressDraft } }, "camilla");
    for (const address of ["127.0.0.1:1", "127.0.0.1:65535", " 127.0.0.1:+9000 "]) expect(managed(address), address).toBeNull();
    for (const address of ["127.999.0.1:9000", "127.0.0.10:9000", "127.2.3.4:9000", "[::1]:9000", "[0::1]:9000", "localhost:9000", "LOCALHOST:9000"]) {
      expect(managed(address), address).toEqual({ field: "address", problem: "remote" });
    }
  });

  it("says which addresses stay on this computer", () => {
    for (const address of ["127.0.0.1:1234", "127.10.0.3:1", "localhost:1234", "LOCALHOST:1", "[::1]:1234"]) expect(isLoopback(address), address).toBe(true);
    for (const address of ["192.168.0.40:1234", "camilla.local:1234", "0.0.0.0:1234", "[fe80::1]:1234", "128.0.0.1:1234"]) expect(isLoopback(address), address).toBe(false);
  });

  it("draws each stored level, Equalizer APO off Windows and anything in the tutorial as 파일만", () => {
    expect(APPLY_LEVELS).toEqual(["files", "apply", "manage"]);
    const at = (camilla: ApplyLevel, eqapo: ApplyLevel, windows = true, tutorial = false): ExportView => ({
      ...exportReady, tutorial, apply: { ...exportReady.apply, windows, settings: { camilla: { level: camilla, address: "127.0.0.1:1234" }, eqapo: { level: eqapo } } },
    });
    expect([applyLevel(at("manage", "manage"), "camilla"), applyLevel(at("manage", "manage"), "eqapo")]).toEqual(["manage", "manage"]);
    // A 관리 stored off Windows stays 관리 for CamillaDSP (its action off with the reason); Equalizer APO reads 파일만 there.
    expect([applyLevel(at("manage", "manage", false), "camilla"), applyLevel(at("manage", "manage", false), "eqapo")]).toEqual(["manage", "files"]);
    expect(applyWanted(at("manage", "files"))).toBe(true);
    expect([applyLevel(at("apply", "apply", false), "camilla"), applyLevel(at("apply", "apply", false), "eqapo")]).toEqual(["apply", "files"]);
    expect([applyLevel(at("apply", "apply", true, true), "camilla"), applyLevel(at("apply", "apply", true, true), "eqapo")]).toEqual(["files", "files"]);
    expect(applyWanted(at("files", "files"))).toBe(false);
    expect(applyWanted(at("files", "apply", false))).toBe(false);
    expect(applyWanted(at("files", "apply"))).toBe(true);
  });

  it("holds 적용 for the address, an unnamed ASIO driver, Windows and the install, and while the export group is busy", () => {
    expect(canApply(applyCamillaThis, "camilla")).toBe(true);
    expect(applyProblem(applyCamillaBadAddress, "camilla")).toEqual({ field: "address", problem: "format" });
    expect(canApply(applyCamillaBadAddress, "camilla")).toBe(false);
    expect(applyProblem({ ...applyCamillaThis, camillaDevices: exportDevicesAsioUnnamed.camillaDevices }, "camilla")).toEqual({ field: "capture", problem: "asio_device" });
    // File placeholders are for an exported file: CamillaDSP has nothing to open there, on either side.
    expect(applyProblem(applyCamillaPlaceholders, "camilla")).toEqual({ field: "capture", problem: "file" });
    expect(canApply(applyCamillaPlaceholders, "camilla")).toBe(false);
    expect(applyProblem({ ...applyCamillaThis, camillaDevices: { ...applyCamillaThis.camillaDevices, playback: { type: "file" } } }, "camilla")).toEqual({ field: "playback", problem: "file" });
    expect(applyProblem({ ...manageCamillaRunning, camillaDevices: applyCamillaPlaceholders.camillaDevices }, "camilla")).toEqual({ field: "capture", problem: "file" });
    expect(inputProblem(applyCamillaPlaceholders, "camilla_dsp")).toBeNull();
    // The design name is the export's business, not 적용's.
    expect(canApply({ ...applyCamillaThis, designName: "CON" }, "camilla")).toBe(true);
    expect(applyProblem(applyEqapoNotWindows, "eqapo")).toEqual({ field: "eqapo", problem: "windows" });
    expect(applyProblem({ ...applyEqapoAbsent, apply: { ...applyEqapoAbsent.apply, status: null } }, "eqapo")).toEqual({ field: "eqapo", problem: "checking" });
    expect(applyProblem(applyEqapoMissing, "eqapo")).toEqual({ field: "eqapo", problem: "not_installed" });
    expect(canApply(applyEqapoAbsent, "eqapo")).toBe(true);
    // Not set to 적용, no result, computing, or another export-group job.
    expect(canApply(exportReady, "camilla")).toBe(false);
    expect(canApply({ ...applyCamillaThis, results: exportNoResult.results }, "camilla")).toBe(false);
    expect(canApply({ ...applyCamillaThis, computing: true }, "camilla")).toBe(false);
    expect(canApply({ ...applyCamillaThis, exporting: "convolution" }, "camilla")).toBe(false);
    expect(canApply({ ...applyEqapoAbsent, apply: { ...applyEqapoAbsent.apply, applying: "camilla" } }, "eqapo")).toBe(false);
    expect(canApply({ ...applyEqapoAbsent, apply: { ...applyEqapoAbsent.apply, reverting: true } }, "eqapo")).toBe(false);
    expect(exportGroupBusy({ ...exportReady, apply: { ...exportReady.apply, applying: "eqapo" } })).toBe(true);
    // An apply job holds every export off, as another export does.
    expect(canExport({ ...exportReady, apply: { ...exportReady.apply, applying: "eqapo" } }, "convolution")).toBe(false);
  });

  it("keeps the PEQ notes when the host releases a managed Equalizer APO apply", () => {
    const notes = [{ code: "output_rate_peq", params: { role: "R", rate: "192000" } }];
    const run = { status: "applied" as const, designId: MOCK_DESIGN_ID, folder: "/eqapo", notes };
    const status = { ...applyEqapoPresent.apply.status!, host: "not_installed" as const };
    expect(runsAfterStatus({ eqapo: { ...run, managed: true } }, status)).toEqual({ eqapo: run });
  });

  it("compares Equalizer APO's design from apply_status without an apply in this session", () => {
    expect(eqapoDesign(applyEqapoAbsent)).toBe("none");
    expect(eqapoDesign(applyEqapoPresent)).toBe("this");
    expect(eqapoDesign(applyEqapoOther)).toBe("other");
    expect(eqapoDesign(applyEqapoOfficialUnknown)).toBe("unknown");
    expect(applyEqapoPresent.apply.runs).toEqual({});
    expect(applyEqapoPresent.apply.status!.camilla.reachable).toBe(false);
    expect(currentDesignId(applyCamillaThis)).toBe(MOCK_DESIGN_ID);
    expect(currentDesignId(applyCamillaOther)).toBe(MOCK_DESIGN_ID);
    const other: ExportView = { ...applyEqapoPresent, apply: { ...applyEqapoPresent.apply, status: { ...applyEqapoPresent.apply.status!, current_design_id: "another-design" } } };
    expect(eqapoDesign(other)).toBe("other");
  });

  it("prefers the service's current design over earlier session applies and CamillaDSP's design", () => {
    const view: ExportView = {
      ...applyEqapoPresent,
      apply: {
        ...applyEqapoPresent.apply,
        status: { ...applyEqapoPresent.apply.status!, camilla: applyCamillaThis.apply.status!.camilla, current_design_id: "new-design" },
        runs: { camilla: { status: "applied", notes: [], designId: MOCK_DESIGN_ID, folder: "/camilla" }, eqapo: { status: "applied", notes: [], designId: MOCK_DESIGN_ID, folder: "/eqapo" } },
      },
    };
    expect(currentDesignId(view)).toBe("new-design");
    expect(eqapoDesign(view)).toBe("other");
  });

  it("uses session applies or CamillaDSP only when apply_status has no current design id", () => {
    const view: ExportView = { ...applyEqapoPresent, apply: { ...applyEqapoPresent.apply, status: { ...applyEqapoPresent.apply.status!, current_design_id: null } } };
    expect(currentDesignId(view)).toBeNull();
    expect(eqapoDesign(view)).toBe("unknown");
    for (const target of ["camilla", "eqapo"] as const) {
      const applied: ExportView = { ...view, apply: { ...view.apply, runs: { [target]: { status: "applied", notes: [], designId: MOCK_DESIGN_ID, folder: "/applied" } } } };
      expect(currentDesignId(applied)).toBe(MOCK_DESIGN_ID);
      expect(eqapoDesign(applied)).toBe("this");
    }
    const running: ExportView = { ...view, apply: { ...view.apply, status: { ...view.apply.status!, camilla: applyCamillaThis.apply.status!.camilla } } };
    expect(currentDesignId(running)).toBe(MOCK_DESIGN_ID);
    expect(eqapoDesign(running)).toBe("this");
    expect(currentDesignId(exportReady)).toBeNull();
    expect(eqapoDesign(exportReady)).toBe("none");
  });

  it("counts an apply as finishing the step, like an export", () => {
    expect(exportStepState(applyCamillaThis)).toEqual({ status: "ready" });
    expect(exportStepState(applyCamillaApplied)).toEqual({ status: "done" });
    expect(exportStepState(applyCamillaRolledBack)).toEqual({ status: "ready" });
  });
});

describe("관리 (ADR 0018)", () => {
  it("holds 관리 for Windows, camilladsp.exe and the service, after what holds 적용", () => {
    const remote = { ...manageCamillaRunning.apply, addressDraft: "192.0.2.1:9000" };
    expect(applyProblem({ ...manageCamillaRunning, apply: remote }, "camilla")).toEqual({ field: "address", problem: "remote" });
    expect(applyProblem({ ...applyCamillaThis, apply: { ...applyCamillaThis.apply, addressDraft: remote.addressDraft } }, "camilla")).toBeNull();
    expect(applyProblem(manageCamillaRunning, "camilla")).toBeNull();
    expect(canApply(manageCamillaRunning, "camilla")).toBe(true);
    expect(applyProblem(manageCamillaNoExe, "camilla")).toEqual({ field: "exe_path", problem: "missing" });
    // A typed path counts before it is stored (the apply stores it first); spaces alone do not.
    expect(applyProblem({ ...manageCamillaNoExe, apply: { ...manageCamillaNoExe.apply, exeDraft: "D:/camilladsp/camilladsp.exe" } }, "camilla")).toBeNull();
    expect(applyProblem({ ...manageCamillaRunning, apply: { ...manageCamillaRunning.apply, exeDraft: "   " } }, "camilla")).toEqual({ field: "exe_path", problem: "missing" });
    expect(applyProblem(manageCamillaNotInstalled, "camilla")).toEqual({ field: "host", problem: "not_installed" });
    expect(applyProblem(manageCamillaInstalling, "camilla")).toEqual({ field: "host", problem: "not_installed" });
    expect(applyProblem(manageCamillaStopped, "camilla")).toEqual({ field: "host", problem: "stopped" });
    // Running but not answering over its pipe, or not read yet.
    const silent = { ...manageCamillaRunning, apply: { ...manageCamillaRunning.apply, host: { ...manageCamillaRunning.apply.host, status: null } } };
    expect(applyProblem(silent, "camilla")).toEqual({ field: "host", problem: "unreachable" });
    expect(hostProblem({ ...manageCamillaRunning.apply.host, service: null })).toBe("checking");
    // What holds 적용 comes first.
    expect(applyProblem({ ...manageCamillaNotInstalled, apply: { ...manageCamillaNotInstalled.apply, addressDraft: "camilla" } }, "camilla")).toEqual({ field: "address", problem: "format" });
    // Off Windows a stored 관리 says so before anything else of its own.
    expect(applyProblem({ ...manageCamillaNoExe, apply: { ...manageCamillaNoExe.apply, windows: false } }, "camilla")).toEqual({ field: "manage", problem: "windows" });
    // Equalizer APO: the install first, then the service.
    expect(applyProblem(manageEqapoRepaired, "eqapo")).toBeNull();
    expect(applyProblem({ ...manageEqapoRepaired, apply: { ...manageEqapoRepaired.apply, host: manageCamillaStopped.apply.host } }, "eqapo")).toEqual({ field: "host", problem: "stopped" });
    expect(applyProblem({ ...manageEqapoRepaired, apply: { ...manageEqapoRepaired.apply, status: { ...manageEqapoRepaired.apply.status!, eqapo: applyEqapoMissing.apply.status!.eqapo } } }, "eqapo")).toEqual({ field: "eqapo", problem: "not_installed" });
    // 적용 needs none of it.
    expect(applyProblem({ ...manageCamillaNotInstalled, apply: { ...manageCamillaNotInstalled.apply, settings: { ...manageCamillaNotInstalled.apply.settings, camilla: { level: "apply", address: "127.0.0.1:1234" } } } }, "camilla")).toBeNull();
  });

  it("reads the executable from the draft or the stored path, and stores none for an empty one", () => {
    expect(exeText(manageCamillaRunning)).toBe("C:/Program Files/CamillaDSP/camilladsp.exe");
    expect(exeText(manageCamillaNoExe)).toBe("");
    expect(exeText({ ...manageCamillaRunning, apply: { ...manageCamillaRunning.apply, exeDraft: "" } })).toBe("");
    const camilla = { level: "manage" as const, address: "127.0.0.1:1234", exe_path: "C:/old/camilladsp.exe" };
    expect(withExePath(camilla, "D:/camilladsp.exe")).toEqual({ ...camilla, exe_path: "D:/camilladsp.exe" });
    expect(withExePath(camilla, "")).toEqual({ level: "manage", address: "127.0.0.1:1234" });
    expect("exe_path" in withExePath(camilla, "")).toBe(false);
  });
});
