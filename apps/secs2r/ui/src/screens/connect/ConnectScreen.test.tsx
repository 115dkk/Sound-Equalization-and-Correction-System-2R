// @vitest-environment happy-dom
import { cleanup as cleanupScreen, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { StepState } from "../../app/model";
import { PrefsScope } from "../../app/prefs";
import { StepHeader } from "../../app/StepHeader";
import { translate } from "../../i18n";
import { renderWith } from "../../test/render";
import { configOf } from "../system/fixtures";
import { ConnectScreen, connectHeader } from "./ConnectScreen";
import {
  emptyView,
  levelDoneView,
  levelPassedView,
  levelHalfView,
  levelMonitorFailedView,
  mdatView,
  micCalAttachView,
  micCalErrorView,
  micCalView,
  mockView,
  nativeErrorView,
  nativeView,
  rewJavaView,
  rewNoApiView,
  rewNotProView,
  rewOffView,
  rewSwitchingView,
  rewExecutableView,
  rewForeignExecutableView,
  rewExecutableRefusedView,
  rewUntestedView,
  umikFile,
} from "./fixtures";
import { MicMeterPanel } from "./MicMeterPanel";
import { connectStepState } from "./state";
import type { ConnectActions, ConnectView, MeterReading } from "./types";

/**
 * Every id docs/M5-reach.md cites for 연결·점검 (sections 1 and 3), with a role
 * filled in. The sweep length row there names `measure.options.sweep`, which
 * 측정·가져오기 draws (MeasureScreen.test.tsx).
 */
export const REACH_IDS = [
  "connect.method",
  "connect.method.native",
  "connect.method.rew",
  "connect.method.mock",
  "connect.method.mdat",
  "connect.mdat",
  "connect.rew",
  "connect.rew.status",
  "connect.rew.executable",
  "connect.rew.version",
  "connect.rew.pro",
  "connect.rew.blocking",
  "connect.rew.launch",
  "connect.rew.read_settings",
  "connect.rew.settings",
  "connect.rew.hint",
  "connect.devices",
  "connect.devices.retry",
  "connect.rew_driver",
  "connect.input_device",
  "connect.input_channel",
  "connect.mic_cal",
  "connect.output_device",
  "connect.sample_rate",
  "connect.share_mode",
  "connect.level",
  "connect.level.row.L",
  "connect.level.play.L",
  "connect.level.meter.L",
  "connect.level.master",
  "connect.level.playing",
  "connect.level.stop",
  "connect.level.play_all",
  "connect.level.skip",
  "connect.mic",
  "connect.mic.input",
  "connect.mic.meter",
  "connect.mic.peak",
  "connect.mic.state",
  "connect.mic.clear_peak",
  "connect.status",
  "connect.next",
  "frame.mic",
] as const;

function actionsMock() {
  return {
    choosePath: vi.fn(),
    refreshMethods: vi.fn(),
    launchRew: vi.fn(),
    readRewSettings: vi.fn(),
    setRewDriver: vi.fn(),
    setRewExecutable: vi.fn(),
    setInputDevice: vi.fn(),
    setInputChannel: vi.fn(),
    setOutputDevice: vi.fn(),
    setShareMode: vi.fn(),
    pickMicCalibration: vi.fn(),
    clearMicCalibration: vi.fn(),
    attachMicCalibration: vi.fn(),
    playLevel: vi.fn(),
    stopLevel: vi.fn(),
    playAllLevels: vi.fn(),
    setMasterLevel: vi.fn(),
    skipLevels: vi.fn(),
    next: vi.fn(),
  } satisfies ConnectActions;
}

const ui = (id: string) => document.querySelector<HTMLElement>(`[data-ui="${id}"]`);
const must = (id: string) => {
  const node = ui(id);
  if (!node) throw new Error(`missing [data-ui="${id}"]`);
  return node;
};
const ko = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]) => translate("ko", key, params);

function setup(view: ConnectView, { locale = "ko" }: { locale?: "ko" | "en" } = {}) {
  const actions = actionsMock();
  renderWith(<ConnectScreen view={view} actions={actions} />, { locale });
  return actions;
}

/** A cable reference stored by an REW setup: the native path neither shows nor uses it. */
const loopbackView: ConnectView = {
  ...nativeView,
  settings: { ...nativeView.settings!, timing: "loopback", loopback_input_channel: 3 },
};

const ALL: [string, ConnectView][] = [
  ["nothing chosen", emptyView],
  ["REW off", rewOffView],
  ["REW without API", rewNoApiView],
  ["REW not Pro", rewNotProView],
  ["native", nativeView],
  ["native error", nativeErrorView],
  ["mic calibration file", micCalView],
  ["mic calibration to attach", micCalAttachView],
  ["mic calibration error", micCalErrorView],
  ["level half done", levelHalfView],
  ["levels done", levelDoneView],
  ["level monitor failed", levelMonitorFailedView],
  ["mock", mockView],
  ["mdat only", mdatView],
];

describe("ConnectScreen", () => {
  it.each(ALL)("renders the %s state in both languages", (_name, view) => {
    for (const locale of ["ko", "en"] as const) {
      const { unmount } = renderWith(<ConnectScreen view={view} actions={actionsMock()} />, { locale });
      expect(ui("connect.method")).not.toBeNull();
      unmount();
    }
  });

  it("chooses a method; choosing the current one again does nothing", () => {
    const actions = setup(nativeView);
    fireEvent.click(must("connect.method.rew"));
    fireEvent.click(must("connect.method.mdat"));
    fireEvent.click(must("connect.method.native"));
    expect(actions.choosePath.mock.calls).toEqual([["rew"], ["mdat"]]);
    // Once chosen, the choices are compact: what each needs moves to a tooltip.
    expect(must("connect.method.rew").textContent).not.toContain(ko("connect.method.rew.needs"));
  });

  it("says what each method needs while nothing is chosen, and whether it is available", () => {
    setup(emptyView);
    fireEvent.click(must("connect.method.card.help"));
    expect(screen.getByRole("tooltip").textContent).toContain(ko("connect.method.native.needs"));
    expect(must("connect.method.native").textContent).toContain(ko("connect.method.native.ready", { count: 4 }));
    expect(must("connect.method.rew").textContent).toContain(ko("connect.method.rew.off"));
    expect(ui("connect.level")).toBeNull();
  });

  it("shows the REW states with a hint for each", () => {
    const off = setup(rewOffView);
    expect(must("connect.rew.status").textContent).toBe(ko("connect.rew.off"));
    expect(must("connect.rew.hint").textContent).toContain(ko("connect.rew.hint.off"));
    expect(must("connect.rew.launch").textContent).toBe(ko("connect.rew.launch"));
    expect((must("connect.rew.read_settings") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(must("connect.rew.launch"));
    expect(off.launchRew).toHaveBeenCalled();
    expect(ui("connect.level")).toBeNull();
  });

  it("tells REW without the API apart from REW without Pro", () => {
    const { unmount } = renderWith(<ConnectScreen view={rewNoApiView} actions={actionsMock()} />);
    expect(must("connect.rew.hint").textContent).toContain(ko("connect.rew.hint.no_api"));
    expect(must("connect.rew.launch").textContent).toBe(ko("connect.rew.recheck"));
    // An open REW can turn its API on without closing (rew-09).
    expect(must("connect.rew.hint").textContent).toContain("Preferences > API");
    unmount();
    const actions = setup(rewNotProView);
    expect(must("connect.rew.status").textContent).toBe(ko("connect.rew.connected"));
    expect(must("connect.rew.pro").textContent).toBe(ko("connect.rew.pro.no"));
    expect(must("connect.rew.hint").textContent).toContain(ko("connect.rew.hint.not_pro"));
    expect(must("connect.rew.version").textContent).toBe("5.40 beta 92");
    expect(must("connect.mic_cal").textContent).toContain("7103946_90deg.txt");
    expect(must("connect.rew.settings").textContent).toContain("256k");
    fireEvent.click(must("connect.rew.read_settings"));
    expect(actions.readRewSettings).toHaveBeenCalled();
  });

  it.each(["ko", "en"] as const)("never says that only -api starts REW's API (%s, rew-09)", (locale) => {
    for (const key of ["connect.rew.hint.no_api.next", "connect.rew.problem.manual", "connect.rew.problem.timed_out.next",
      "help.connect.checks.1", "help.connect.trouble.1.fix", "help.connect.real.1"] as const) expect(translate(locale, key), key).toContain("Preferences > API");
    expect(translate(locale, "tutorial.glossary.api")).not.toContain("-api");
  });

  it("keeps the licence unknown until REW answers a sweep, and still offers REW (R6)", () => {
    setup(rewUntestedView);
    expect(must("connect.rew.pro").textContent).toBe(ko("connect.rew.pro.untested"));
    expect(ui("connect.rew.hint")).toBeNull();
    expect(must("connect.method.rew").textContent).toContain(ko("connect.method.rew.ready"));
  });

  it("lists REW's own devices and shows the one REW opens, never the native ids (R7)", () => {
    setup(rewUntestedView);
    expect(must("connect.devices.rew_owned").textContent).toBe(ko("connect.device.rew_owned"));
    // The project still holds native WASAPI ids; REW does not list them, so the screen shows what REW has open.
    expect((must("connect.input_device") as HTMLSelectElement).value).toBe("ASIO: MOTU Pro Audio");
    expect((must("connect.output_device") as HTMLSelectElement).value).toBe("ASIO: MOTU Pro Audio");
    expect(must("connect.devices").textContent).not.toContain("wasapi:");
    // The input channel stays REW's own choice.
    expect(must("connect.input_channel").querySelector("select")).toBeNull();
    expect(must("connect.input_channel").textContent).toContain("Mic/Line 1");
  });

  it("shows the one device ASIO opens when a project stored two: the output's, else the input's (rew-04)", () => {
    const device = (name: string) => ({ id: name, name, input_channels: 8, output_channels: 8 });
    const asio = (stored: { input_device: string; output_device: string }): ConnectView => ({
      ...rewUntestedView,
      settings: { ...rewUntestedView.settings!, ...stored },
      rew: { ...rewUntestedView.rew, details: { ...rewUntestedView.rew.details, inputs: [device("A"), device("B")], outputs: [device("A"), device("B")], current: { inputDevice: "A", outputDevice: "A", input: "1" } } },
    });
    const shown = () => ["connect.input_device", "connect.output_device"].map((id) => (must(id) as HTMLSelectElement).value);
    setup(asio({ input_device: "A", output_device: "B" }));
    expect(shown()).toEqual(["B", "B"]);
    cleanupScreen();
    setup(asio({ input_device: "B", output_device: "gone" }));
    expect(shown()).toEqual(["B", "B"]);
    cleanupScreen();
    setup(asio({ input_device: "B", output_device: "" }));
    expect(shown()).toEqual(["B", "B"]);
    expect(must("connect.mic.input").textContent).toBe(translate("ko", "connect.mic.input", { channel: "1", device: "B" }));
    cleanupScreen();
    // Java opens one device for each direction.
    const java = asio({ input_device: "A", output_device: "B" });
    setup({ ...java, rew: { ...java.rew, details: { ...java.rew.details, driver: "Java" } } });
    expect(shown()).toEqual(["A", "B"]);
  });

  it("opens a chosen REW device by name and names Java devices REW has not opened without a channel count", () => {
    const actions = setup(rewJavaView);
    const output = must("connect.output_device") as HTMLSelectElement;
    expect(output.value).toBe("AVR (HDMI)");
    expect([...output.options].map((o) => o.textContent)).toEqual([
      translate("ko", "connect.device.option", { name: "AVR (HDMI)", count: 8 }),
      "Speakers (Realtek)",
    ]);
    fireEvent.change(output, { target: { value: "Speakers (Realtek)" } });
    expect(actions.setOutputDevice).toHaveBeenCalledWith("Speakers (Realtek)");
    fireEvent.change(must("connect.input_device"), { target: { value: "Line In (Realtek)" } });
    expect(actions.setInputDevice).toHaveBeenCalledWith("Line In (Realtek)");
  });

  it("shows REW 실행 파일 below the REW device fields, stores a changed path on Enter or leaving it, and shows the service's refusal there (TD-221)", () => {
    const actions = setup(rewExecutableView);
    const input = must("connect.rew_executable") as HTMLInputElement;
    expect(input.value).toBe("D:/Tools/REW/roomeqwizard.exe");
    expect(document.querySelector('label[for="connect.rew_executable"]')?.textContent).toBe(ko("connect.rew_executable"));
    expect(must("connect.output_device").compareDocumentPosition(input) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // Leaving it unchanged sends nothing; a new path goes on Enter, an emptied one on leaving.
    fireEvent.blur(input);
    expect(actions.setRewExecutable).not.toHaveBeenCalled();
    fireEvent.change(input, { target: { value: " E:/REW/roomeqwizard.exe " } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(actions.setRewExecutable).toHaveBeenLastCalledWith("E:/REW/roomeqwizard.exe");
    fireEvent.change(input, { target: { value: "" } });
    fireEvent.blur(input);
    expect(actions.setRewExecutable).toHaveBeenLastCalledWith("");
    // Escape puts the stored path back.
    fireEvent.change(input, { target: { value: "C:/x.exe" } });
    fireEvent.keyDown(input, { key: "Escape" });
    expect(input.value).toBe("D:/Tools/REW/roomeqwizard.exe");
    cleanupScreen();
    // Empty: the installed REW, said in the box.
    setup(rewJavaView);
    expect((must("connect.rew_executable") as HTMLInputElement).placeholder).toBe(ko("connect.rew_executable.placeholder"));
    cleanupScreen();
    // The refusal under the field, tied to the box, gone while the path is edited.
    setup(rewExecutableRefusedView);
    const refused = must("connect.rew_executable") as HTMLInputElement;
    expect(document.getElementById("connect.rew_executable-error")?.textContent).toBe(ko("connect.rew_executable.error.relative"));
    expect(refused.getAttribute("aria-invalid")).toBe("true");
    expect(refused.getAttribute("aria-describedby")).toContain("connect.rew_executable-error");
    fireEvent.change(refused, { target: { value: "C:/REW/roomeqwizard.exe" } });
    expect(document.getElementById("connect.rew_executable-error")).toBeNull();
    cleanupScreen();
    // Native measurement has no REW to start.
    setup(nativeView);
    expect(ui("connect.rew_executable")).toBeNull();
  });

  it("shows a REW path that only the project names without filling it in (sec_local-01)", () => {
    setup(rewForeignExecutableView);
    const input = must("connect.rew_executable") as HTMLInputElement;
    expect(input.value).toBe("");
    expect(document.getElementById("connect.rew_executable-hint")?.textContent).toBe(ko("connect.rew_executable.in_project", { path: "//nas/share/rew.exe" }));
    expect(input.getAttribute("aria-describedby")).toContain("connect.rew_executable-hint");
    cleanupScreen();
    // The path chosen on this computer needs no word.
    setup(rewExecutableView);
    expect(document.getElementById("connect.rew_executable-hint")).toBeNull();
  });

  it("switches REW's driver and keeps a driver name REW reports beyond ASIO and Java", () => {
    const actions = setup(rewJavaView);
    const driver = must("connect.rew_driver") as HTMLSelectElement;
    expect(driver.value).toBe("Java");
    expect([...driver.options].map((o) => o.value)).toEqual(["ASIO", "Java"]);
    expect(driver.disabled).toBe(false);
    fireEvent.change(driver, { target: { value: "ASIO" } });
    expect(actions.setRewDriver).toHaveBeenCalledWith("ASIO");
    cleanupScreen();
    setup({ ...rewJavaView, rew: { ...rewJavaView.rew, details: { ...rewJavaView.rew.details, driver: "CoreAudio" } } });
    expect([...(must("connect.rew_driver") as HTMLSelectElement).options].map((o) => o.value)).toEqual(["ASIO", "Java", "CoreAudio"]);
    cleanupScreen();
    // Only the drivers this system has (rew-11).
    setup({ ...rewJavaView, rew: { ...rewJavaView.rew, details: { ...rewJavaView.rew.details, drivers: ["Java"] } } });
    expect([...(must("connect.rew_driver") as HTMLSelectElement).options].map((o) => o.value)).toEqual(["Java"]);
  });

  it("holds the driver and device fields while REW switches its driver, and before REW answers", () => {
    setup(rewSwitchingView);
    expect(must("connect.rew_driver.switching").textContent).toBe(ko("connect.rew_driver.switching"));
    for (const id of ["connect.rew_driver", "connect.input_device", "connect.output_device"]) {
      expect((must(id) as HTMLSelectElement).disabled).toBe(true);
    }
    cleanupScreen();
    setup(rewOffView);
    const driver = must("connect.rew_driver") as HTMLSelectElement;
    expect(driver.disabled).toBe(true);
    expect(driver.textContent).toBe(ko("connect.device.after_rew"));
    expect(ui("connect.rew_driver.switching")).toBeNull();
  });

  it("says when REW's own devices could not be read", () => {
    const unread = { ...rewUntestedView, rew: { ...rewUntestedView.rew, details: { ...rewUntestedView.rew.details, current: { inputDevice: null, outputDevice: null, input: null } } } };
    setup(unread);
    const input = must("connect.input_device") as HTMLSelectElement;
    expect(input.value).toBe("");
    expect(input.selectedOptions[0]?.textContent).toBe(ko("connect.rew.unknown"));
    expect(must("connect.input_channel").textContent).toBe(ko("connect.input_channel") + ko("connect.rew.unknown"));
  });

  it("explains a failed launch and while REW starts", () => {
    const { unmount } = renderWith(
      <ConnectScreen view={{ ...rewOffView, rew: { ...rewOffView.rew, problem: "exe_not_found", details: { executable: null } } }} actions={actionsMock()} />,
    );
    expect(must("connect.rew.hint").textContent).toContain(ko("connect.rew.problem.exe_not_found"));
    expect(must("connect.rew.hint").textContent).toContain(ko("connect.rew.problem.manual"));
    expect(must("connect.rew.executable").textContent).toBe(ko("connect.rew.not_found"));
    unmount();
    renderWith(<ConnectScreen view={{ ...rewOffView, rew: { ...rewOffView.rew, launch: "launching" } }} actions={actionsMock()} />);
    expect(must("connect.rew.hint").textContent).toBe(ko("connect.rew.hint.launching"));
    expect(must("connect.rew.launch").getAttribute("aria-busy")).toBe("true");
  });

  it("sets the devices and the channel; the sweep length is left to 측정·가져오기", () => {
    const actions = setup(loopbackView);
    fireEvent.change(must("connect.input_device"), { target: { value: "wasapi:{0.0.1.00000000}.{51f2}" } });
    expect(actions.setInputDevice).toHaveBeenCalledWith("wasapi:{0.0.1.00000000}.{51f2}");
    fireEvent.change(must("connect.input_channel"), { target: { value: "2" } });
    expect(actions.setInputChannel).toHaveBeenCalledWith(2);
    fireEvent.change(must("connect.output_device"), { target: { value: "" } });
    expect(actions.setOutputDevice).toHaveBeenCalledWith("");
    expect(ui("connect.sweep_length")).toBeNull();
    expect(ui("connect.loopback_channel")).toBeNull();
    fireEvent.click(must("connect.devices.details"));
    fireEvent.click(must("connect.share_mode.exclusive"));
    expect(actions.setShareMode).toHaveBeenCalledWith("exclusive");
    expect(must("connect.sample_rate").textContent).toContain("48,000 Hz");
  });

  it("says that a chosen device is not connected instead of showing its Windows id, and keeps the choice (journeys-05)", () => {
    const settings = { ...nativeView.settings!, input_device: "{0.0.1.00000000}.{abc}", output_device: "{0.0.0.00000000}.{def}" };
    setup({ ...nativeView, settings });
    expect(document.body.textContent).not.toContain("{0.0.");
    for (const [id, stored] of [["connect.input_device", settings.input_device], ["connect.output_device", settings.output_device]] as const) {
      const select = must(id) as HTMLSelectElement;
      expect(select.value).toBe(stored);
      expect(select.selectedOptions[0]?.textContent).toBe(ko("connect.device.missing"));
    }
    // The mic panel does not call a missing device the default one.
    expect(must("connect.mic.input").textContent).toContain(ko("connect.device.missing"));
    cleanupScreen();
    // On macOS and Linux the id is the device's name, which says which one to connect.
    setup({ ...nativeView, settings: { ...settings, input_device: "UMIK-2" } });
    expect((must("connect.input_device") as HTMLSelectElement).selectedOptions[0]?.textContent).toBe(ko("connect.device.missing.named", { name: "UMIK-2" }));
    cleanupScreen();
    setup({ ...nativeView, settings: { ...settings, input_device: "" } });
    expect(must("connect.mic.input").textContent).toContain(ko("connect.device.default"));
  });

  it("offers every channel the system's default input could have, which the list does not mark (ui_flow-09)", () => {
    const input = (id: string, input_channels: number) => ({ id, name: id, input_channels, output_channels: 0 });
    const view = (native_devices: ReturnType<typeof input>[], input_device = ""): ConnectView => ({
      ...nativeView, methods: { ...nativeView.methods!, native_devices }, settings: { ...nativeView.settings!, input_device },
    });
    const offered = () => (must("connect.input_channel") as HTMLSelectElement).options.length;
    setup(view([input("Webcam", 1), input("Interface", 16)]));
    expect(offered()).toBe(16);
    cleanupScreen();
    setup(view([input("Webcam", 1), input("Interface", 16)], "Webcam"));
    expect(offered()).toBe(1);
    cleanupScreen();
    setup(view([input("Webcam", 1)]));
    expect(offered()).toBe(1);
  });

  it("keeps automatic device sharing folded until requested", () => {
    setup(nativeView);
    expect(ui("connect.share_mode")).toBeNull();
    fireEvent.click(must("connect.devices.details"));
    expect(ui("connect.share_mode")).not.toBeNull();
    expect(ui("connect.loopback_channel")).toBeNull();
  });

  it.each(["exclusive", "shared"] as const)("shows saved %s sharing without changing the setting", (share_mode) => {
    const actions = setup({ ...nativeView, settings: { ...nativeView.settings!, share_mode } });
    expect(must("connect.devices.details").getAttribute("aria-expanded")).toBe("true");
    expect(must(`connect.share_mode.${share_mode}`).getAttribute("aria-checked")).toBe("true");
    expect(actions.setShareMode).not.toHaveBeenCalled();
  });

  it("leaves out device sharing where no backend uses it, unless the project stores a choice to undo (text_ui-06)", () => {
    const other = { ...nativeView, shareModes: false };
    setup(other);
    expect(ui("connect.devices.details")).toBeNull();
    for (const locale of ["ko", "en"] as const) {
      cleanupScreen();
      const actions = setup({ ...other, settings: { ...other.settings!, share_mode: "exclusive" } }, { locale });
      expect(must("connect.share_mode.exclusive").getAttribute("aria-checked")).toBe("true");
      expect(document.body.textContent).toContain(translate(locale, "connect.share_mode.hint.unused"));
      expect(document.body.textContent).not.toContain(translate(locale, "connect.share_mode.hint"));
      fireEvent.click(must("connect.share_mode.auto"));
      expect(actions.setShareMode).toHaveBeenCalledWith("auto");
    }
  });

  it("offers the mic calibration file on the native path, with nothing chosen yet", () => {
    const actions = setup(nativeView);
    expect(must("connect.mic_cal.none").textContent).toBe(ko("connect.mic_cal.none"));
    expect(must("connect.mic_cal.pick").textContent).toBe(ko("connect.mic_cal.pick"));
    expect(ui("connect.mic_cal.clear")).toBeNull();
    expect(ui("connect.mic_cal.attachable")).toBeNull();
    fireEvent.click(must("connect.mic_cal.pick"));
    expect(actions.pickMicCalibration).toHaveBeenCalledTimes(1);
  });

  it("describes a chosen file and lets it be replaced or cleared", () => {
    const actions = setup(micCalView);
    const file = must("connect.mic_cal.file");
    expect(file.textContent).toContain("7000001_90deg.txt");
    expect(file.textContent).toContain(ko("connect.mic_cal.summary", { serial: "7000001", low: "10.1", high: "20k", points: 615 }));
    expect(file.textContent).toContain("Auto-generated 90-degree calibration file");
    expect(file.querySelector("[title]")?.getAttribute("title")).toBe(umikFile.path);
    expect(must("connect.mic_cal.attached").textContent).toBe(ko("connect.mic_cal.attached", { count: 26 }));
    expect(ui("connect.mic_cal.attachable")).toBeNull();
    expect(must("connect.mic_cal.pick").textContent).toBe(ko("connect.mic_cal.replace"));
    fireEvent.click(must("connect.mic_cal.pick"));
    fireEvent.click(must("connect.mic_cal.clear"));
    expect(actions.pickMicCalibration).toHaveBeenCalledTimes(1);
    expect(actions.clearMicCalibration).toHaveBeenCalledTimes(1);
  });

  it("offers the file to sweeps measured before it was chosen", () => {
    const actions = setup(micCalAttachView);
    expect(must("connect.mic_cal.attachable").textContent).toContain(ko("connect.mic_cal.attachable", { count: 26 }));
    expect(ui("connect.mic_cal.attached")).toBeNull();
    fireEvent.click(must("connect.mic_cal.attach"));
    expect(actions.attachMicCalibration).toHaveBeenCalledTimes(1);
  });

  it("keeps the other mic calibration buttons still while one runs", () => {
    setup({ ...micCalAttachView, micCalibration: { ...micCalAttachView.micCalibration, busy: "attach" } });
    expect(must("connect.mic_cal").getAttribute("aria-busy")).toBe("true");
    expect((must("connect.mic_cal.pick") as HTMLButtonElement).disabled).toBe(true);
    expect((must("connect.mic_cal.clear") as HTMLButtonElement).disabled).toBe(true);
  });

  it("names the broken line of a file that is not a calibration, and what to do", () => {
    setup(micCalErrorView);
    const error = must("connect.mic_cal.error");
    expect(error.textContent).toContain(ko("connect.mic_cal.error.row", { file: "readme.txt", line: "3" }));
    expect(error.textContent).toContain(ko("connect.mic_cal.error.file.next"));
    expect(must("connect.mic_cal.none")).not.toBeNull();
  });

  it("keeps REW's file read-only on the REW path", () => {
    setup(rewNotProView);
    expect(must("connect.mic_cal").textContent).toContain("7103946_90deg.txt");
    expect(ui("connect.mic_cal.pick")).toBeNull();
    expect(ui("connect.mic_cal.help")).not.toBeNull();
  });

  it("keeps native sharing controls out of REW device settings", () => {
    setup(rewUntestedView);
    expect(ui("connect.devices.details")).toBeNull();
    expect(ui("connect.share_mode")).toBeNull();
  });

  it("shows a device enumeration error with its cause and a way to read again", () => {
    const actions = setup(nativeErrorView);
    expect(document.body.textContent).toContain(ko("error.device_unavailable"));
    expect(document.body.textContent).toContain("E_ACCESSDENIED");
    fireEvent.click(must("connect.devices.retry"));
    expect(actions.refreshMethods).toHaveBeenCalled();
    expect(must("connect.method.native").textContent).toContain(ko("connect.method.native.error"));
    expect(ui("connect.level")).toBeNull();
  });

  it("plays one channel at a time and stops it", () => {
    const actions = setup(levelHalfView);
    const rows = [...document.querySelectorAll("[data-ui^='connect.level.row.']")].map((row) => row.getAttribute("data-ui"));
    expect(rows.slice(0, 6)).toEqual(["L", "R", "C", "SW1", "SW2", "Ls"].map((role) => `connect.level.row.${role}`));
    expect((must("connect.level.play.L") as HTMLButtonElement).disabled).toBe(true);
    expect(must("connect.level.play.Rs").getAttribute("aria-label")).toBe(ko("connect.level.stop.aria", { code: "Rs" }));
    fireEvent.click(must("connect.level.play.Rs"));
    fireEvent.click(must("connect.level.stop"));
    expect(actions.stopLevel).toHaveBeenCalledTimes(2);
    expect(must("connect.level.playing").textContent).toBe(ko("connect.level.playing", { code: "Rs" }));
    // Stored levels pre-fill the rows; the playing row follows the meter.
    expect(must("connect.level.meter.L").textContent).toContain("−22.4");
    expect(must("connect.level.meter.Rs").textContent).toContain("−24.6");
    expect(must("connect.level.meter.SW1").textContent).toContain(ko("connect.level.sub_tone"));
  });

  it("plays a channel, sets the master output and fills missing levels", () => {
    const actions = setup(nativeView);
    fireEvent.click(must("connect.level.play.C"));
    expect(actions.playLevel).toHaveBeenCalledWith("C");
    const master = must("connect.level.master") as HTMLInputElement;
    fireEvent.change(master, { target: { value: "-15.5" } });
    fireEvent.keyDown(master, { key: "Enter" });
    expect(actions.setMasterLevel).toHaveBeenCalledWith(-15.5);
    fireEvent.click(must("connect.level.skip"));
    expect(actions.skipLevels).toHaveBeenCalled();
  });

  it("takes no check output that the native noise cannot reach without clipping (native_measure-07)", () => {
    const actions = setup(nativeView);
    const master = must("connect.level.master") as HTMLInputElement;
    expect(master.getAttribute("aria-valuemax")).toBe("-13");
    fireEvent.change(master, { target: { value: "-12.5" } });
    fireEvent.keyDown(master, { key: "Enter" });
    expect(actions.setMasterLevel).not.toHaveBeenCalled();
    cleanupScreen();
    setup(mockView);
    expect(must("connect.level.master").getAttribute("aria-valuemax")).toBe("-13");
    cleanupScreen();
    setup(rewJavaView);
    expect(must("connect.level.master").getAttribute("aria-valuemax")).toBe("0");
  });

  it("holds the mic peak until it is cleared and names clipping", () => {
    const reading = (rms: number, peak: number): MeterReading => ({ rms_dbfs: rms, peak_dbfs: peak, spl_db: null, clipping: false });
    const view = (r: MeterReading) => ({ input: "입력 1 · UMIK-1", monitor: "receiving" as const, reading: r });
    const { rerender } = renderWith(<MicMeterPanel view={view(reading(-30, -12))} />);
    expect(must("connect.mic.peak").textContent).toBe(ko("connect.mic.peak", { value: "−12.0" }));
    rerender(
      <PrefsScope initial={{ locale: "ko", theme: "light", accent: "default" }}>
        <MicMeterPanel view={view(reading(-28, -0.5))} />
      </PrefsScope>,
    );
    expect(must("connect.mic.peak").textContent).toBe(ko("connect.mic.peak.clip", { value: "−0.5" }));
    fireEvent.click(must("connect.mic.clear_peak"));
    expect(must("connect.mic.peak").textContent).toBe(ko("connect.mic.peak.none"));
    expect(must("connect.mic.state").textContent).toBe(ko("connect.mic.receiving"));
  });

  it("says why the native monitor stopped in place of the offline hint, with the raw text folded under 자세히", () => {
    const actions = setup(levelMonitorFailedView);
    expect(must("connect.mic.state").textContent).toBe(ko("connect.mic.failed"));
    const notice = must("connect.mic.error");
    expect(notice.getAttribute("role")).toBe("alert");
    expect(notice.querySelector(".ui-error__cause")?.textContent).toBe(ko("error.measurement_input"));
    expect(notice.querySelector(".ui-error__next")?.textContent).toBe(ko("error.measurement_input.next"));
    const details = notice.querySelector("details")!;
    expect(details.open).toBe(false);
    expect(details.textContent).toContain("[measurement_input] format not supported: native Output 48000 Hz / 16 channels unavailable");
    // Native has no REW to start, and the failure replaces the generic hint.
    expect(ui("connect.mic.hint")).toBeNull();
    expect(must("connect.mic").textContent).not.toContain("REW");
    // Nothing is playing, and a play button is there to try again.
    expect(must("connect.level.playing").textContent).toBe(ko("connect.level.idle"));
    expect(ui("connect.level.stop")).toBeNull();
    const play = must("connect.level.play.L") as HTMLButtonElement;
    expect(play.getAttribute("aria-label")).toBe(ko("connect.level.play.aria", { code: "L" }));
    expect(play.disabled).toBe(false);
    fireEvent.click(play);
    expect(actions.playLevel).toHaveBeenCalledWith("L");
    cleanupScreen();
    setup(levelMonitorFailedView, { locale: "en" });
    expect(must("connect.mic.error").textContent).toContain(translate("en", "error.measurement_input"));
  });

  it.each(["ko", "en"] as const)("says which channel's check sound did not play and why (%s, ui_flow-03)", (locale) => {
    const playFailure = { role: "SW1", outcome: "failed", error_code: "device_unavailable", detail: "WASAPI: AUDCLNT_E_DEVICE_IN_USE" };
    setup({ ...nativeView, level: { ...nativeView.level, playFailure } }, { locale });
    const notice = must("connect.level.error");
    expect(notice.querySelector(".ui-error__cause")?.textContent)
      .toBe(translate(locale, "jobs.log.level_play_end.failed", { code: "SW1", cause: translate(locale, "error.device_unavailable") }));
    expect(notice.querySelector(".ui-error__next")?.textContent).toBe(translate(locale, "error.device_unavailable.next"));
    expect(notice.querySelector("details")?.textContent).toContain("AUDCLNT_E_DEVICE_IN_USE");
    cleanupScreen();
    setup(nativeView, { locale });
    expect(ui("connect.level.error")).toBeNull();
  });

  it("names an unknown monitor failure as the monitor stopping, and keeps the offline hints to their method", () => {
    const unknown = { ...levelMonitorFailedView.level, error: { code: "audio_gone", params: {}, retryable: true, detail: "new failure" } } as unknown as ConnectView["level"];
    setup({ ...levelMonitorFailedView, level: unknown });
    expect(must("connect.mic.error").querySelector(".ui-error__cause")?.textContent).toBe(ko("connect.mic.failed.cause"));
    expect(must("connect.mic.error").textContent).toContain("[audio_gone] new failure");
    cleanupScreen();
    // Offline without a failed job (the start was refused and reported): the native hint, without REW.
    setup({ ...nativeView, level: { ...nativeView.level, monitor: "offline", reading: null } });
    expect(must("connect.mic.state").textContent).toBe(ko("connect.mic.offline"));
    expect(must("connect.mic.hint").textContent).toBe(ko("connect.mic.offline.next.native"));
    expect(ui("connect.mic.error")).toBeNull();
    cleanupScreen();
    setup({ ...rewJavaView, level: { ...rewJavaView.level, monitor: "offline" } });
    expect(must("connect.mic.hint").textContent).toBe(ko("connect.mic.offline.next"));
    cleanupScreen();
    // A meter that does not know the path (the floating copy) keeps the hint that names both.
    renderWith(<MicMeterPanel view={{ input: null, monitor: "offline", reading: null }} />);
    expect(must("connect.mic.hint").textContent).toBe(ko("connect.mic.offline.next"));
  });

  it("decides the step state from the path and the levels", () => {
    // Choosing and readying a method is this step's own work: ready, not blocked.
    expect(connectStepState(emptyView)).toEqual({ status: "ready", reason: "no_path" });
    expect(connectStepState(rewOffView)).toEqual({ status: "ready", reason: "path_not_ready" });
    expect(connectStepState(rewNotProView)).toEqual({ status: "ready", reason: "path_not_ready" });
    expect(connectStepState(nativeErrorView)).toEqual({ status: "ready", reason: "path_not_ready" });
    expect(connectStepState(nativeView)).toEqual({ status: "ready", reason: "no_levels", count: 13 });
    expect(connectStepState(mockView)).toEqual({ status: "ready", reason: "no_levels", count: 10 });
    expect(connectStepState(levelDoneView)).toEqual({ status: "done" });
    expect(connectStepState(mdatView)).toEqual({ status: "skipped" });
    expect(connectStepState({ ...emptyView, config: configOf("custom", [], "") })).toEqual({ status: "blocked", reason: "no_speakers" });
  });

  it("plays every channel from the header, or goes on to 측정·가져오기 on the mdat path", () => {
    const t = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]) => translate("ko", key, params);
    const actions = actionsMock();
    const half = connectHeader(levelHalfView, actions, t);
    expect(half.primary).toMatchObject({ id: "connect.level.play_all", label: t("frame.step.connect.primary"), busy: true });
    half.primary?.onClick();
    expect(actions.playAllLevels).toHaveBeenCalled();
    const mdat = connectHeader(mdatView, actions, t);
    expect(mdat.primary?.id).toBe("connect.next");
    mdat.primary?.onClick();
    expect(actions.next).toHaveBeenCalled();
    expect(connectHeader(emptyView, actions, t).status).toBeUndefined();
  });

  it("goes on to measuring from the header once every level is in range, and checks all again from the level card", () => {
    const t = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]) => translate("ko", key, params);
    const actions = actionsMock();
    const done = connectHeader(levelPassedView, actions, t);
    expect(done.primary).toMatchObject({ id: "connect.next", label: "측정하기" });
    done.primary?.onClick();
    expect(actions.next).toHaveBeenCalledOnce();
    // A level out of range (one high, one low) is a problem the check found: playing every channel stays the way on.
    expect(connectHeader(levelDoneView, actions, t).primary?.id).toBe("connect.level.play_all");
    // The card offers the whole check again, beside the idle line.
    const card = setup(levelPassedView);
    const again = must("connect.level.play_all") as HTMLButtonElement;
    expect(again.textContent).toBe("모두 다시 점검");
    fireEvent.click(again);
    expect(card.playAllLevels).toHaveBeenCalledOnce();
  });

  it("draws every reach id in at least one state", () => {
    const seen = new Set<string>();
    const collect = () => document.querySelectorAll("[data-ui]").forEach((node) => seen.add(node.getAttribute("data-ui") ?? ""));
    const t = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]) => translate("ko", key, params);
    const views: ConnectView[] = [rewNotProView, rewOffView, nativeErrorView, loopbackView, levelHalfView, levelDoneView, mdatView, emptyView];
    for (const view of views) {
      const header = connectHeader(view, actionsMock(), t);
      const state: StepState = connectStepState(view);
      const { unmount } = render(
        <PrefsScope initial={{ locale: "ko", theme: "light", accent: "default" }}>
          <StepHeader step="connect" state={state} primary={header.primary} status={header.status} />
          <ConnectScreen view={view} actions={actionsMock()} />
          <MicMeterPanel id="frame.mic" floating view={{ input: null, monitor: "off", reading: null }} onClose={() => {}} />
        </PrefsScope>,
      );
      collect();
      if (ui("connect.devices.details")) fireEvent.click(must("connect.devices.details"));
      collect();
      unmount();
    }
    expect(REACH_IDS.filter((id) => !seen.has(id))).toEqual([]);
  });
});
