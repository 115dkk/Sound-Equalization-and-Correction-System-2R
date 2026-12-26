// @vitest-environment happy-dom
import { act, cleanup, fireEvent, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import type { CalibrationSettings } from "../../ipc/bindings/CalibrationSettings";
import type { Note } from "../../ipc/bindings/Note";
import { NEW_PROJECT_DIP_LIMIT } from "../../ipc/bindings/rules";
import { gpuComputeStatus, newProjectSettings, resultsSummary } from "../../ipc/fixtures";
import { createMockService } from "../../ipc/mock";
import { recordedEngineKey, recordedCalibration } from "../../ipc/recorded";
import { SessionProvider } from "../../state/react";
import { calibrationGpuBlocked, sessionGpuBlocked } from "../../state/calibration";
import { createSession } from "../../state/session";
import { installFakeCanvas } from "../../test/canvas";
import { renderWith } from "../../test/render";
import { CalibrateScreen } from "./CalibrateScreen";
import * as fx from "./fixtures";
import { useCalibrateScreen } from "./useCalibrateScreen";
import type { SettingEdit } from "./types";
import { xoGroups } from "./text";

let mock: ReturnType<typeof createMockService>;
let session: ReturnType<typeof createSession>;
const wrapper = ({ children }: { children: ReactNode }) => <SessionProvider value={session}>{children}</SessionProvider>;
async function perform(work: () => unknown) {
  await act(async () => { await work(); await session.settled(); });
}
beforeEach(async () => {
  mock = createMockService({ tickMs: 0 }); session = createSession(mock); await session.start();
  mock.calls.length = 0;
});
afterEach(async () => { cleanup(); await session.monitor(false); session.dispose(); mock.dispose(); vi.restoreAllMocks(); });

/**
 * The stored result with these engine notes after the recorded ones, as a
 * result that carries them would be: no recorded calculation has them yet.
 */
async function storeWithNotes(...notes: Note[]) {
  const results = await mock.request({ method: "results" });
  mock.setResults({ ...results, calibration: { ...results.calibration!, notes: [...results.calibration!.notes, ...notes] } });
  await perform(async () => { await session.stores.results.load(); await session.stores.lines.load(); });
}

/** The sample room the service's calculations were recorded in: a new project, nine positions. */
async function recordedRoom() {
  await perform(() => session.call({ method: "project_new", params: { path: "/sample.secs", preset: "2.0", sub_count: 0, sample: true, tutorial: false } }));
  await perform(() => session.call({ method: "sample_load", params: { positions: 9 } }));
  await perform(mock.drain);
}

describe("useCalibrateScreen", () => {
  it.each(["ko", "en"] as const)("shows pair phase in calculation notes and updates the hint with saved bass arrival alignment (%s)", async (locale) => {
    installFakeCanvas();
    await session.call({ method: "calibrate", params: { settings: null, subs_only: false } });
    await perform(mock.drain);
    await storeWithNotes({ code: "pair_phase", a: "L", b: "Ls", bands: [{ lo_hz: 89, hi_hz: 112, phase_deg: 170, loss_db: -20.3 }, { lo_hz: 112, hi_hz: 141, phase_deg: 174, loss_db: -24.1 }] });
    function Live() {
      const { view, actions } = useCalibrateScreen();
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session, locale });
    const pair = locale === "ko"
      ? "채널 사이 위상(L·Ls): 89~141 Hz에서 위상차 174°, 함께 울리면 −24 dB"
      : "Phase between channels (L·Ls): 89–141 Hz: 174° phase difference, −24 dB when playing together";
    const hint = locale === "ko"
      ? "RC 주파수 범위의 고급에서 '저음 도착 맞추기'를 켜면 메인끼리의 저역 위상이 가까워집니다."
      : "Turning on 'Align bass arrival' under RC frequency range → Advanced reduces low-frequency phase differences between the main speakers.";
    const notes = () => [...document.querySelectorAll('[data-ui="calibrate.verdict.notes"] li')].map((li) => li.textContent);
    expect(notes()).toContain(pair);
    expect(notes().at(-1)).toBe(hint);
    expect(notes().filter((line) => line === hint)).toHaveLength(1);
    mock.calls.length = 0;
    for (const on of [true, false]) {
      await perform(() => session.call({ method: "calibration_settings_edit", params: { edit: { kind: "lf_align", on } } }));
      expect(notes()).toContain(pair);
      expect(notes().filter((line) => line === hint)).toHaveLength(on ? 0 : 1);
      if (!on) expect(notes().at(-1)).toBe(hint);
    }
    expect(mock.calls.some((call) => call.method === "calibrate")).toBe(false);
  });

  it("shows the reversed polarity warning and flips its speaker through IPC, leaving a stale result", async () => {
    installFakeCanvas();
    const config = await session.call({ method: "config_get" });
    const index = config.speakers.findIndex((speaker) => speaker.role === "Rs");
    await session.call({ method: "calibrate", params: { settings: null, subs_only: false } });
    await perform(mock.drain);
    await storeWithNotes({ code: "polarity_reversed", role: "Rs", confidence: 0.94, compared: 3, opposite: 3 });
    function Live() {
      const { view, actions } = useCalibrateScreen();
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session });
    const at = (id: string) => document.querySelector<HTMLElement>(`[data-ui="${id}"]`);
    expect(at("calibrate.verdict.polarity_reversed")?.textContent).toContain("Rs의 직접음이 비교한 스피커 3개 가운데 3개와 반대 부호입니다(상관 0.94)");
    expect(at("calibrate.verdict.notes")?.textContent ?? "").not.toContain("극성 반전");
    mock.calls.length = 0;
    await perform(() => fireEvent.click(at("calibrate.polarity.flip.Rs")!));
    expect(mock.calls).toContainEqual({ method: "config_get" });
    expect(mock.calls).toContainEqual({ method: "config_set_speaker", params: { index, role: null, size: null, band_index: null, out: null, pol: "-" } });
    expect(at("calibrate.verdict.stale")?.textContent).toContain("스피커");
    expect(session.stores.results.getSnapshot()?.calibration).toMatchObject({ stale: true, stale_reason: "config" });
    expect(mock.calls.some((call) => call.method === "calibrate")).toBe(false);
    // The second click reads the saved value rather than the original render's polarity.
    await perform(() => fireEvent.click(at("calibrate.polarity.flip.Rs")!));
    expect(mock.calls.filter((call) => call.method === "config_set_speaker").at(-1)?.params.pol).toBe("+");
  });

  it("applies the XO recommendation: one xo edit per differing group in configuration order, stopping at a refused one", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    await perform(() => session.call({ method: "recommend_xo" }));
    await perform(mock.drain);
    const groups = xoGroups(session.stores.config.getSnapshot()!);
    const rec = session.stores.settings.getSnapshot()!.xo_rec;
    expect(groups.length).toBeGreaterThan(2);
    const [first, second, third] = groups as [string, string, string];
    const edits = () => mock.calls.flatMap((call) => (call.method === "calibration_settings_edit" ? [call.params.edit] : []));
    // Two groups moved off their recommendation, the later one first.
    await perform(() => result.current.actions.changeSetting({ kind: "xo", group: third, hz: 120 }));
    await perform(() => result.current.actions.changeSetting({ kind: "xo", group: first, hz: 60 }));
    expect(session.stores.settings.getSnapshot()?.xo_rec_include).toBe(false);
    mock.calls.length = 0;
    await perform(() => result.current.actions.applyXoRecommendation());
    expect(edits()).toEqual([
      { kind: "xo", group: first, hz: rec[first] },
      { kind: "xo", group: third, hz: rec[third] },
    ]);
    expect(session.stores.settings.getSnapshot()?.xo).toMatchObject(rec);
    // Nothing differs: nothing is sent.
    mock.calls.length = 0;
    await perform(() => result.current.actions.applyXoRecommendation());
    expect(edits()).toEqual([]);
    // The first edit refused: the second is never sent.
    await perform(() => result.current.actions.changeSetting({ kind: "xo", group: first, hz: 60 }));
    await perform(() => result.current.actions.changeSetting({ kind: "xo", group: second, hz: 120 }));
    mock.calls.length = 0;
    mock.failNext("calibration_settings_edit", "project_io");
    await perform(() => result.current.actions.applyXoRecommendation());
    expect(edits()).toEqual([{ kind: "xo", group: first, hz: rec[first] }]);
    expect(session.stores.settings.getSnapshot()?.xo[second]).toBe(120);
  });

  it("ignores an absent polarity role and reports read or write failures without recalculating", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    await perform(() => result.current.actions.flipPolarity("missing"));
    expect(mock.calls.some((call) => call.method === "config_set_speaker")).toBe(false);
    mock.failNext("config_get", "project_io");
    await perform(() => result.current.actions.flipPolarity("L"));
    expect(session.errors.getSnapshot()?.error.code).toBe("project_io");
    expect(mock.calls.some((call) => call.method === "config_set_speaker")).toBe(false);
    mock.failNext("config_set_speaker", "project_io");
    await perform(() => result.current.actions.flipPolarity("L"));
    expect(session.errors.getSnapshot()?.error.code).toBe("project_io");
    expect(session.stores.config.getSnapshot()?.speakers[0]?.bands[0]?.pol).toBe("+");
    expect(mock.calls.some((call) => call.method === "calibrate")).toBe(false);
  });

  it("does not apply a delayed polarity read to a replacement project", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const request = mock.request;
    let release!: () => void;
    let reached!: () => void;
    const entered = new Promise<void>((resolve) => { reached = resolve; });
    const delay = new Promise<void>((resolve) => { release = resolve; });
    let delayed = false;
    vi.spyOn(mock, "request").mockImplementation(async (message) => {
      const response = await request(message);
      if (message.method === "config_get" && !delayed) { delayed = true; reached(); await delay; }
      return response;
    });
    try {
      await act(async () => { result.current.actions.flipPolarity("L"); await entered; });
      await act(async () => { await session.call({ method: "project_open", params: { path: "/replacement.secs" } }); });
      await perform(release);
      expect(mock.calls.some((call) => call.method === "config_set_speaker")).toBe(false);
    } finally { release(); await session.settled(); }
  });

  it("opens polarity settings for the first role of a split warning without flipping either group", async () => {
    installFakeCanvas();
    session.stores.results.set({ ...resultsSummary, calibration: { ...resultsSummary.calibration!, notes: [{ code: "polarity_split", groups: { a: ["Ls", "Rs"], b: ["L", "R"] }, confidence: 0.9 }] } });
    const openPolarity = vi.fn();
    function Live() {
      const { view, actions } = useCalibrateScreen(undefined, openPolarity);
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session });
    expect(document.querySelector('[data-ui="calibrate.verdict.polarity_split"]')?.textContent).toContain("Ls·Rs와 L·R");
    await perform(() => fireEvent.click(document.querySelector('[data-ui="calibrate.polarity.open"]')!));
    expect(openPolarity).toHaveBeenCalledExactlyOnceWith("Ls");
    expect(mock.calls.some((call) => call.method === "config_set_speaker")).toBe(false);
  });

  it.each(["upper edge", "add", "remove", "two removals", "sorted row", "add then remove"] as const)("keeps queued extra-band edits against the latest array: %s", async (next) => {
    installFakeCanvas();
    await session.call({ method: "calibration_settings_edit", params: { edit: { kind: "rc_hi", hz: 500 } } });
    await session.call({ method: "calibration_settings_edit", params: { edit: { kind: "rc_bands", bands: [{ lo_hz: 2000, hi_hz: 4000 }, { lo_hz: 15000, hi_hz: 20000 }] } } });
    let release!: () => void;
    let entered!: () => void;
    const delay = new Promise<void>((resolve) => { release = resolve; });
    const reached = new Promise<void>((resolve) => { entered = resolve; });
    const original = mock.request;
    let writes = 0;
    vi.spyOn(mock, "request").mockImplementation(async (request) => {
      const response = await original(request);
      if (request.method === "calibration_settings_edit" && request.params.edit.kind === "rc_bands" && ++writes === 1) { entered(); await delay; }
      return response;
    });
    function Live() {
      const { view, actions } = useCalibrateScreen();
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    const rendered = renderWith(<Live />, { session });
    fireEvent.click(document.querySelector('[data-ui="calibrate.range.advanced"]')!);
    const input = (id: string) => document.querySelector<HTMLInputElement>(`[data-ui="${id}"]`)!;
    const commit = (id: string, value: string) => { fireEvent.change(input(id), { target: { value } }); fireEvent.keyDown(input(id), { key: "Enter" }); };
    try {
      await act(async () => {
        if (next === "two removals") fireEvent.click(input("calibrate.range.extra.1.remove"));
        else if (next === "sorted row") commit("calibrate.range.extra.2.lower", "1000");
        else if (next === "add then remove") fireEvent.click(input("calibrate.range.extra.add"));
        else commit("calibrate.range.extra.1.lower", "2500");
        await reached;
      });
      act(() => {
        if (next === "upper edge") commit("calibrate.range.extra.1.upper", "4500");
        else if (next === "sorted row") commit("calibrate.range.extra.2.upper", "19000");
        else fireEvent.click(input(next === "add" ? "calibrate.range.extra.add" : "calibrate.range.extra.2.remove"));
      });
      await act(async () => { release(); await session.settled(); });
      const expected = next === "two removals" ? [] : next === "remove" ? [{ lo_hz: 2500, hi_hz: 4000 }]
        : next === "sorted row" ? [{ lo_hz: 1000, hi_hz: 19000 }, { lo_hz: 2000, hi_hz: 4000 }]
        : next === "add then remove" ? [{ lo_hz: 2000, hi_hz: 4000 }, { lo_hz: 5000, hi_hz: 10000 }]
        : next === "add" ? [{ lo_hz: 2500, hi_hz: 4000 }, { lo_hz: 5000, hi_hz: 10000 }, { lo_hz: 15000, hi_hz: 20000 }]
        : [{ lo_hz: 2500, hi_hz: 4500 }, { lo_hz: 15000, hi_hz: 20000 }];
      expect((await mock.request({ method: "calibration_settings_get" })).rc_bands).toEqual(expected);
    } finally { release(); await session.settled(); rendered.unmount(); }
  });
  it.each(["peq", "allpass", "remove duplicate", "add drafts", "refused add", "external refresh", "shared peq"] as const)(
    "merges delayed sub filter edits through the screen: %s",
    async (scenario) => {
      installFakeCanvas();
      const role = "SW1";
      const filter = scenario === "allpass" || scenario === "remove duplicate" ? "allpass" : "peq";
      const peq: [number, number, number][] = scenario === "add drafts" || scenario === "refused add" ? [] : [[35, 1, -1], [70, 2, -3]];
      const allpass: [number, number][] = scenario === "remove duplicate" ? [[45, 1], [45, 1]] : [[40, 1], [65, 2]];
      const apply = (edit: SettingEdit) => perform(() => session.call({ method: "calibration_settings_edit", params: { edit } }));
      if (scenario === "shared peq") {
        await apply({ kind: "sub_mode", role, mode: "bundle:A" });
        await apply({ kind: "sub_mode", role: "SW2", mode: "bundle:A" });
        await apply({ kind: "sub_layout", bundle: "A", layout: "dba" });
      } else {
        await apply({ kind: "sub_mode", role, mode: "fixed" });
      }
      await apply({ kind: "sub", role, patch: { peq, allpass } });
      function Live() {
        const { view, actions } = useCalibrateScreen();
        return view ? <CalibrateScreen view={view} actions={actions} /> : null;
      }
      const rendered = renderWith(<Live />, { session });
      const input = (row: number, field: string) => rendered.container.querySelector<HTMLInputElement>(`[data-ui="calibrate.ba.${filter}.${row}.${field}"]`)!;
      const commit = (row: number, field: string, value: string) => {
        const control = input(row, field);
        fireEvent.change(control, { target: { value } });
        fireEvent.keyDown(control, { key: "Enter" });
      };
      if (scenario === "add drafts" || scenario === "refused add") {
        commit(3, "gain", "-6");
        commit(3, "q", "2");
      }
      const wait = () => {
        let resolve!: () => void;
        const promise = new Promise<void>((done) => { resolve = done; });
        return { promise, resolve };
      };
      const firstWrite = wait();
      const release = wait();
      const followup = wait();
      const finish = wait();
      const original = mock.request;
      let writes = 0;
      let delayedRead = false;
      mock.calls.length = 0;
      if (scenario === "refused add") mock.failNext("calibration_settings_edit", "project_io");
      vi.spyOn(mock, "request").mockImplementation(async (request) => {
        if (request.method === "calibration_settings_edit" && request.params.edit.kind === "sub" && ++writes === 1) {
          if (scenario === "refused add") {
            firstWrite.resolve();
            await release.promise;
            return original(request);
          }
          const response = await original(request);
          firstWrite.resolve();
          await release.promise;
          return response;
        }
        if (scenario === "remove duplicate" && writes === 1 && request.method === "results" && !delayedRead) {
          delayedRead = true;
          followup.resolve();
          await finish.promise;
        }
        return original(request);
      });
      try {
        await act(async () => {
          if (scenario === "remove duplicate") commit(1, "hz", "0");
          else if (scenario === "add drafts" || scenario === "refused add") commit(3, "hz", "45");
          else if (filter === "peq") commit(1, "hz", "43");
          else commit(1, "q", "1.5");
          await firstWrite.promise;
        });
        if (scenario === "shared peq") {
          const otherSub = rendered.container.querySelector('[data-ui="calibrate.ba.edit.SW2"]')!;
          fireEvent.click(otherSub);
          expect(otherSub.getAttribute("aria-checked")).toBe("true");
        }
        act(() => {
          if (scenario === "remove duplicate") {
            // Both visible rows still have the original frequency and identical values.
            commit(1, "q", "8");
            commit(2, "q", "3");
          } else if (scenario === "add drafts") {
            commit(3, "q", "4");
            commit(2, "hz", "82");
            commit(2, "gain", "1.5");
          } else if (scenario === "refused add") {
            commit(3, "q", "4");
          } else if (scenario === "peq") {
            commit(1, "q", "4");
            commit(1, "gain", "-5");
            commit(2, "q", "3");
          } else if (scenario === "shared peq") {
            commit(1, "q", "4");
          } else if (scenario === "allpass") {
            commit(1, "hz", "53");
            commit(2, "q", "4");
          }
        });
        expect(writes).toBe(1);
        if (scenario === "remove duplicate") {
          await act(async () => { release.resolve(); await followup.promise; });
          // A new edit during the follow-up reads sees the already compacted row.
          expect(input(2, "hz").getAttribute("aria-valuenow")).toBe("0");
          commit(1, "hz", "54");
        }
        if (scenario === "external refresh") {
          await act(async () => {
            await session.call({ method: "calibration_settings_edit", params: { edit: { kind: "room_volume", m3: 88 } } });
          });
          expect(input(1, "hz").getAttribute("aria-valuenow")).toBe("43");
          commit(1, "q", "4");
          const seenVolumes: (number | null | undefined)[] = [];
          const unsubscribe = session.stores.settings.subscribe(() => seenVolumes.push(session.stores.settings.getSnapshot()?.room_volume_m3));
          try {
            await perform(release.resolve);
            expect(seenVolumes.length).toBeGreaterThan(0);
            expect(seenVolumes.every((volume) => volume === 88)).toBe(true);
          } finally { unsubscribe(); }
        }
        await perform(() => { release.resolve(); finish.resolve(); });
        if (scenario === "refused add") {
          expect((await mock.request({ method: "calibration_settings_get" })).subs_manual[role]?.peq).toEqual([]);
          expect(input(3, "q").getAttribute("aria-valuenow")).toBe("4");
          expect(writes).toBe(1);
          await perform(() => commit(3, "hz", "48"));
        }
        const expected = {
          peq: [[43, 4, -5], [70, 3, -3]],
          allpass: [[53, 1.5], [65, 4]],
          "remove duplicate": [[54, 3]],
          "add drafts": [[45, 4, -6], [82, 1, 1.5]],
          "refused add": [[48, 4, -6]],
          "external refresh": [[43, 4, -1], [70, 2, -3]],
          "shared peq": [[43, 4, -1], [70, 2, -3]],
        }[scenario];
        expect(session.stores.settings.getSnapshot()?.subs_manual[role]?.[filter]).toEqual(expected);
        const stored = await mock.request({ method: "calibration_settings_get" });
        expect(stored.subs_manual[role]?.[filter]).toEqual(expected);
        if (scenario === "shared peq") {
          expect(stored.subs_manual.SW2?.peq).toEqual(expected);
          expect(mock.calls).toContainEqual({ method: "calibration_settings_edit", params: { edit: { kind: "sub", role: "SW2", patch: { peq: expected } } } });
        }
      } finally {
        release.resolve();
        finish.resolve();
        await session.settled();
        rendered.unmount();
      }
    },
  );
  it("reads the DSP's taps, budget and output rate, counting 자동 as 48 kHz", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    expect(result.current.view).toMatchObject({ firTaps: 65536, firBudget: 2097152, outputRate: 48000 });
    await perform(() => session.writers.dsp.edit({ preset: "minidsp" }));
    expect(result.current.view).toMatchObject({ firTaps: 2048, firBudget: 4096, outputRate: 96000 });
    await perform(() => session.writers.dsp.edit({ preset: "camilla" }));
    await perform(() => session.writers.dsp.edit({ output_rate: "auto" }));
    expect(result.current.view?.outputRate).toBe(48000);
  });

  it("edits the center crossover after selecting C on SPL and opening XO", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    await perform(() => result.current.actions.selectChannel("C", null));
    await perform(() => result.current.actions.selectTab("xo"));
    expect(session.host.getSnapshot().xoGroup).toBe("센터");
    expect(result.current.view?.xoGroup).toBe("센터");
    expect(mock.calls).toContainEqual({ method: "result_curves", params: { tab: "xo", channel: "C", group: "센터", xo_hz: null, corrected: null } });
    const group = result.current.view!.xoGroup!;
    await perform(() => result.current.actions.previewXo(group, 95));
    await perform(() => result.current.actions.changeSetting({ kind: "xo", group, hz: 95 }));
    expect(mock.calls).toContainEqual({ method: "calibration_settings_edit", params: { edit: { kind: "xo", group: "센터", hz: 95 } } });
    expect(result.current.view?.settings.xo["센터"]).toBe(95);
    expect(result.current.view?.xoRecTurnedOffByEdit).toBe(true);
    await perform(() => result.current.actions.changeSetting({ kind: "xo_rec_include", on: true }));
    expect(result.current.view?.xoRecTurnedOffByEdit).toBe(false);
    await perform(() => result.current.actions.selectChannel("L", null));
    expect(result.current.view?.xoGroup).toBe("프론트");
    await perform(() => result.current.actions.selectTab("spl"));
    await perform(() => result.current.actions.selectChannel("C", null));
    await perform(() => result.current.actions.selectTab("xo"));
    expect(result.current.view?.xoGroup).toBe("센터");
  });
  it("removes the automatic-off hint after undo and an explicit off choice", async () => {
    installFakeCanvas();
    function Live() {
      const { view, actions } = useCalibrateScreen();
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session });
    let token = "";
    await perform(async () => { token = (await session.call({ method: "position_clear", params: { position: 9 } })).token; });
    await perform(() => session.call({ method: "calibration_settings_edit", params: { edit: { kind: "xo", group: "프론트", hz: 95 } } }));
    expect(document.getElementById("calibrate.xo_rec_include-hint")?.textContent).toBe("XO를 직접 바꿔 꺼짐");
    await perform(() => session.call({ method: "undo", params: { token } }));
    expect(document.getElementById("calibrate.xo_rec_include-hint")).toBeNull();
    await perform(() => session.call({ method: "calibration_settings_edit", params: { edit: { kind: "xo_rec_include", on: false } } }));
    expect(document.querySelector('[data-ui="calibrate.xo_rec_include"]')?.getAttribute("aria-checked")).toBe("false");
    expect(document.getElementById("calibrate.xo_rec_include-hint")).toBeNull();
  });

  it("resolves the default preview channel on XO entry and leaves an empty preview without a group", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    await perform(() => result.current.actions.selectTab("xo"));
    expect(result.current.view?.xoGroup).toBe("프론트");
    await perform(() => result.current.actions.selectXoGroup("센터"));
    expect(result.current.view?.xoGroup).toBe("센터");
    await perform(() => session.call({ method: "project_new", params: { path: "C:/rooms/new.secs", preset: "2.1", sub_count: 1, sample: false, tutorial: false } }));
    await perform(() => result.current.actions.selectTab("xo"));
    expect(result.current.view?.xoGroup).toBeNull();
  });

  it("returns failed target and XO edits and exposes saving, failure and retry state", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const points: [number, number][] = [[20, 4], [20000, -2]];
    mock.failNext("target_set_points", "project_io");
    let accepted: unknown;
    await act(async () => { accepted = await result.current.actions.setTargetPoints(points); });
    expect(accepted).toBe(false);
    expect(result.current.view).toMatchObject({ targetEdit: "failed", xoEdit: "idle" });
    const states: string[] = [];
    const off = session.host.subscribe(() => states.push(session.host.getSnapshot().targetEdit));
    await act(async () => { accepted = await result.current.actions.setTargetPoints(points); });
    off();
    expect(accepted).toBe(true);
    expect(states).toContain("saving");
    expect(result.current.view).toMatchObject({ targetEdit: "idle", target: { points } });
    mock.failNext("calibration_settings_edit", "project_io");
    await act(async () => { accepted = await result.current.actions.changeSetting({ kind: "xo", group: "프론트", hz: 90 }); });
    expect(accepted).toBe(false);
    expect(result.current.view?.xoEdit).toBe("failed");
    await act(async () => { accepted = await result.current.actions.changeSetting({ kind: "xo", group: "프론트", hz: 90 }); });
    expect(accepted).toBe(true);
    expect(result.current.view?.xoEdit).toBe("idle");
  });
  it("loads automatic GPU choice, persists manual CPU and refreshes stale provenance", async () => {
    session.dispose(); mock.dispose();
    mock = createMockService({ tickMs: 0, computeStatus: gpuComputeStatus, results: resultsSummary });
    session = createSession(mock); await session.start();
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    expect(result.current.view?.compute).toMatchObject({ preference: "auto", status: { selected: "cuda" }, loading: false });
    const prior = session.stores.appSettings.getSnapshot()!;
    await perform(() => result.current.actions.changeCompute("cpu"));
    expect(mock.calls).toContainEqual({ method: "app_settings_set", params: { settings: { ...prior, compute: "cpu" } } });
    expect(result.current.view?.compute).toMatchObject({ preference: "cpu", status: { selected: "cpu", reason: "user_cpu" }, saving: false });
    expect(result.current.view?.results.mimo?.stale).toBe(true);
    await perform(result.current.actions.refreshCompute);
    expect(result.current.view?.compute.preference).toBe("cpu");
    await perform(result.current.actions.openGpuHelp);
    expect(mock.calls).toContainEqual({ method: "open_gpu_help" });
  });

  it("retains a preference after save failure and blocks changes during jobs", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    mock.failNext("app_settings_set", "project_io");
    await perform(() => result.current.actions.changeCompute("cpu"));
    expect(result.current.view?.compute).toMatchObject({ preference: "auto", saving: false });
    expect(session.errors.getSnapshot()?.error.code).toBe("project_io");
    await perform(() => result.current.actions.changeSetting({ kind: "mimo_on", on: true }));
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    await perform(result.current.actions.computeMimo);
    mock.calls.length = 0;
    await perform(() => result.current.actions.changeCompute("cpu"));
    expect(mock.calls.some((request) => request.method === "app_settings_set")).toBe(false);
  });

  it("exposes a failed device probe and recovers on retry", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    mock.failNext("compute_status", "internal", "probe unavailable");
    await perform(result.current.actions.refreshCompute);
    expect(result.current.view?.compute).toMatchObject({ loading: false, error: { code: "internal" } });
    await perform(result.current.actions.refreshCompute);
    expect(result.current.view?.compute).toMatchObject({ loading: false, error: null, status: { selected: "cpu" } });
  });

  it("keeps the preview channel list empty without position-one measurements", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    await perform(() => session.call({ method: "project_new", params: { path: "C:/rooms/new.secs", preset: "2.1", sub_count: 1, sample: false, tutorial: false } }));
    expect(result.current.view).toMatchObject({ positions: [], measuredRoles: [], channel: null });
    await perform(() => session.configure({ method: "mock" }));
    await perform(() => session.call({ method: "measure_position", params: { position: 2 } }));
    await perform(mock.drain);
    expect(result.current.view?.measuredRoles).toEqual([]);
    await perform(() => session.call({ method: "measure_position", params: { position: 1 } }));
    await perform(mock.drain);
    expect(result.current.view?.measuredRoles).toEqual(session.stores.config.getSnapshot()!.speakers.map((speaker) => speaker.role));
  });

  it("uses service settings, warnings and result metadata without manufacturing them", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    expect(result.current.view?.settings).toBe(session.stores.settings.getSnapshot());
    expect(result.current.view?.subWarnings).toEqual(session.stores.subWarnings.getSnapshot());
    await perform(() => session.stores.settings.set(null));
    expect(result.current.view).toBeNull();
  });

  it("wires all compute actions and shows failure and running state", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const a = result.current.actions;
    await perform(a.calibrateSubs);
    expect(mock.calls).toContainEqual({ method: "calibrate", params: { settings: null, subs_only: true } });
    expect(result.current.view?.running).toBe("calibrate_subs");
    await perform(mock.drain);
    await perform(a.calibrate);
    expect(mock.calls).toContainEqual({ method: "recommend_xo" });
    expect(result.current.view?.running).toBe("recommend_xo");
    await perform(mock.drain);
    expect(mock.calls).toContainEqual({ method: "calibrate", params: { settings: null, subs_only: false, mimo: false } });
    expect(result.current.view?.running).toBe("calibrate");
    expect(result.current.view?.runningMimo).toBe(false);
    await perform(mock.drain);
    expect(result.current.view?.running).toBeNull();
    expect(result.current.view?.resultMode).toEqual({ mode: session.stores.results.getSnapshot()!.calibration!.mode, ultra_ms: session.stores.results.getSnapshot()!.calibration!.ultra_ms });
    await perform(a.recommendXo);
    expect(mock.calls).toContainEqual({ method: "recommend_xo" });
    expect(result.current.view?.running).toBe("recommend_xo");
    await perform(mock.drain);
    await perform(mock.drain);
    await perform(() => a.changeSetting({ kind: "mimo_on", on: true }));
    mock.failJobs("mimo", "internal");
    await perform(a.computeMimo);
    expect(mock.calls).toContainEqual({ method: "mimo", params: { settings: null } });
    await perform(mock.drain);
    expect(result.current.view?.failure).toMatchObject({ job: "mimo", error: { code: "internal" } });
  });

  it("computes MIMO with 보정 계산 only when it is on with three positions, and puts a MIMO failure in the MIMO card (P142)", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const a = result.current.actions;
    const calibrateCall = (mimo: boolean) => ({ method: "calibrate", params: { settings: null, subs_only: false, mimo } });
    // Isolate the MIMO choice from the optional recommendation job.
    await perform(() => a.changeSetting({ kind: "xo_rec_include", on: false }));
    // On with three positions: one job computes both.
    await perform(() => a.changeSetting({ kind: "mimo_on", on: true }));
    await perform(a.calibrate);
    expect(mock.calls).toContainEqual(calibrateCall(true));
    expect(result.current.view).toMatchObject({ running: "calibrate", runningMimo: true });
    await perform(mock.drain);
    expect(result.current.view?.running).toBeNull();
    expect(result.current.view?.results.calibration?.stale).toBe(false);
    expect(result.current.view?.results.mimo?.stale).toBe(false);
    // MIMO fails after the correction: the correction is the new one, and the failure is MIMO's, without the stage.
    mock.failJobs("mimo", "engine_input", "MIMO support design produced nonfinite filters");
    await perform(() => a.changeSetting({ kind: "boost_max", db: 6 }));
    expect(result.current.view?.results.calibration?.stale).toBe(true);
    await perform(a.calibrate);
    await perform(mock.drain);
    expect(result.current.view?.failure).toEqual({ job: "mimo", error: expect.objectContaining({ code: "engine_input", params: {} }) });
    expect(session.host.getSnapshot().failure?.error.params.stage).toBe("mimo");
    expect(result.current.view?.results.calibration?.stale).toBe(false);
    // Off, and below three positions with MIMO on: the correction alone.
    mock.calls.length = 0;
    await perform(() => a.changeSetting({ kind: "mimo_on", on: false }));
    await perform(a.calibrate);
    expect(mock.calls).toContainEqual(calibrateCall(false));
    expect(result.current.view?.runningMimo).toBe(false);
    await perform(mock.drain);
    await perform(() => a.changeSetting({ kind: "mimo_on", on: true }));
    await perform(() => session.call({ method: "position_clear", params: { position: 3 } }));
    mock.calls.length = 0;
    await perform(a.calibrate);
    expect(mock.calls).toContainEqual(calibrateCall(false));
    expect(result.current.view?.runningMimo).toBe(false);
    await perform(mock.drain);
    expect(result.current.view?.failure).toBeNull();
  });

  it("stores the RC upper limit's basis and factor, and reads the recorded evidence after a run (ADR 0021)", async () => {
    await recordedRoom();
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const a = result.current.actions;
    const recordedRc = (patch: Partial<CalibrationSettings>) => recordedCalibration(recordedEngineKey({ ...newProjectSettings, ...patch })).lines.rc_limit;
    await perform(() => a.changeSetting({ kind: "xo_rec_include", on: false }));
    await perform(() => a.changeSetting({ kind: "rc_hi_transition", factor: 2 }));
    expect(result.current.view?.settings).toMatchObject({ rc_hi: null, rc_hi_basis: "strict", rc_hi_transition: 2 });
    await perform(a.calibrate);
    await perform(mock.drain);
    expect(result.current.view?.lines.rc_limit).toEqual(recordedRc({ rc_hi_transition: 2 }));
    // Agreement at nine measured positions: its evidence, and no room volume line.
    await perform(() => a.changeSetting({ kind: "rc_hi_transition", factor: 1 }));
    await perform(() => a.changeSetting({ kind: "rc_hi_basis", basis: "agreement" }));
    await perform(a.calibrate);
    await perform(mock.drain);
    expect(result.current.view?.lines.rc_limit).toEqual(recordedRc({ rc_hi_basis: "agreement" }));
    expect(result.current.view?.lines.rc).toHaveLength(0);
    // With two, the run fails the way the service fails it.
    for (const position of [3, 4, 5, 6, 7, 8, 9]) await perform(() => session.call({ method: "position_clear", params: { position } }));
    expect(result.current.view?.positions).toEqual([1, 2]);
    await perform(a.calibrate);
    await perform(mock.drain);
    expect(result.current.view?.failure).toMatchObject({ job: "calibrate", error: { code: "engine_input", params: { reason: "rc_agreement_positions", measured: "2", required: "3" } } });
  });

  it.each(["ko", "en"] as const)("sends mimo_early edits from the input and stales only MIMO (%s)", async (locale) => {
    installFakeCanvas();
    await session.call({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_on", on: true } } });
    await session.call({ method: "calibrate", params: { settings: null, subs_only: false, mimo: true } });
    await perform(mock.drain);
    function Live() {
      const { view, actions } = useCalibrateScreen();
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session, locale });
    await perform(() => fireEvent.click(document.querySelector('[data-ui="calibrate.mimo.advanced"]')!));
    const input = () => document.querySelector<HTMLInputElement>('[data-ui="calibrate.mimo.early"]')!;
    expect(input().labels?.[0]?.textContent).toContain(locale === "ko" ? "초기 구간" : "Early interval");
    expect(input().value).toBe("60");
    const calibration = session.stores.results.getSnapshot()?.calibration;
    expect(calibration?.stale).toBe(false);
    expect(session.stores.results.getSnapshot()?.mimo?.stale).toBe(false);
    mock.calls.length = 0;
    await perform(() => {
      fireEvent.change(input(), { target: { value: "20" } });
      fireEvent.keyDown(input(), { key: "Enter" });
    });
    expect(mock.calls).toContainEqual({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_early", ms: 20 } } });
    expect(input().value).toBe("20");
    expect(session.stores.settings.getSnapshot()?.mimo_early_ms).toBe(20);
    expect(session.stores.results.getSnapshot()?.calibration).toEqual(calibration);
    expect(session.stores.results.getSnapshot()?.mimo?.stale).toBe(true);
    expect(mock.calls.some((call) => call.method === "calibrate" || call.method === "mimo")).toBe(false);
    await perform(() => fireEvent.click(document.querySelector('[data-ui="calibrate.mimo.compute"]')!));
    await perform(mock.drain);
    expect(mock.calls).toContainEqual({ method: "mimo", params: { settings: null } });
    expect(session.stores.results.getSnapshot()?.mimo?.stale).toBe(false);
    expect(session.stores.results.getSnapshot()?.calibration).toEqual(calibration);
    expect(mock.calls.some((call) => call.method === "calibrate")).toBe(false);

    // Invalid drafts stay in the field and never reach the service.
    const results = session.stores.results.getSnapshot();
    mock.calls.length = 0;
    for (const value of ["4", "61"]) {
      await perform(() => {
        fireEvent.change(input(), { target: { value } });
        fireEvent.keyDown(input(), { key: "Enter" });
        fireEvent.blur(input());
      });
      expect(input().getAttribute("aria-invalid")).toBe("true");
      expect(session.stores.settings.getSnapshot()?.mimo_early_ms).toBe(20);
      expect(session.stores.results.getSnapshot()).toEqual(results);
      expect(mock.calls.some((call) => call.method === "calibration_settings_edit")).toBe(false);
    }
  });

  it.each(["ko", "en"] as const)("sends mimo_seat_guard edits from the switch and stales only MIMO (%s)", async (locale) => {
    installFakeCanvas();
    await session.call({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_on", on: true } } });
    await session.call({ method: "calibrate", params: { settings: null, subs_only: false, mimo: true } });
    await perform(mock.drain);
    function Live() {
      const { view, actions } = useCalibrateScreen();
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session, locale });
    await perform(() => fireEvent.click(document.querySelector('[data-ui="calibrate.mimo.advanced"]')!));
    const toggle = () => document.querySelector<HTMLElement>('[data-ui="calibrate.mimo.seat_guard"]')!;
    expect(toggle().textContent).toBe(locale === "ko" ? "위치별 가드" : "Per-position guard");
    expect(toggle().getAttribute("aria-checked")).toBe("false");
    expect(toggle().closest(".ui-advanced")).not.toBeNull();
    const calibration = session.stores.results.getSnapshot()?.calibration;
    expect(calibration?.stale).toBe(false);
    expect(session.stores.results.getSnapshot()?.mimo?.stale).toBe(false);
    mock.calls.length = 0;
    for (const on of [true, false]) {
      await perform(() => fireEvent.click(toggle()));
      expect(mock.calls).toContainEqual({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_seat_guard", on } } });
      expect(toggle().getAttribute("aria-checked")).toBe(String(on));
      expect(session.stores.settings.getSnapshot()?.mimo_seat_guard).toBe(on);
      expect(session.stores.results.getSnapshot()?.calibration).toEqual(calibration);
      expect(session.stores.results.getSnapshot()?.mimo?.stale).toBe(true);
      expect(mock.calls.some((call) => call.method === "calibrate" || call.method === "mimo")).toBe(false);
      await perform(() => fireEvent.click(document.querySelector<HTMLElement>('[data-ui="calibrate.mimo.compute"]')!));
      await perform(mock.drain);
      expect(mock.calls).toContainEqual({ method: "mimo", params: { settings: null } });
      expect(session.stores.results.getSnapshot()?.mimo?.stale).toBe(false);
      expect(session.stores.results.getSnapshot()?.calibration).toEqual(calibration);
      expect(mock.calls.some((call) => call.method === "calibrate")).toBe(false);
      mock.calls.length = 0;
    }
  });

  it.each(["ko", "en"] as const)("sends dip_limit edits from the range switch and updates saved state without recalculating (%s)", async (locale) => {
    installFakeCanvas();
    await session.call({ method: "calibrate", params: { settings: null, subs_only: false } });
    await perform(mock.drain);
    function Live() {
      const { view, actions } = useCalibrateScreen();
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session, locale });
    const toggle = () => document.querySelector<HTMLElement>('[data-ui="calibrate.range.dip_limit"]')!;
    expect(toggle().textContent).toBe(locale === "ko" ? "딥 보정 제한" : "Limit dip correction");
    expect(toggle().getAttribute("aria-checked")).toBe(String(NEW_PROJECT_DIP_LIMIT));
    expect(toggle().closest(".ui-advanced")).toBeNull();
    // The boost limit sits under Range 고급 while 딥 보정 제한 stays in the body.
    expect(document.querySelector('[data-ui="calibrate.range.boost"]')).toBeNull();
    mock.calls.length = 0;
    for (const on of [!NEW_PROJECT_DIP_LIMIT, NEW_PROJECT_DIP_LIMIT]) {
      await perform(() => fireEvent.click(toggle()));
      expect(mock.calls).toContainEqual({ method: "calibration_settings_edit", params: { edit: { kind: "dip_limit", on } } });
      expect(toggle().getAttribute("aria-checked")).toBe(String(on));
      expect(session.stores.settings.getSnapshot()?.dip_limit).toBe(on);
      expect(session.stores.results.getSnapshot()?.calibration).toMatchObject({ stale: true, stale_reason: "settings" });
    }
    expect(mock.calls.some((call) => call.method === "calibrate")).toBe(false);
  });

  it("switches unified low limit between manual and automatic lower limit in the range body, runs with it, and shows a stored unheld sub bus as a warning (ADR 0022, ADR 0064)", async () => {
    installFakeCanvas();
    await recordedRoom();
    await session.call({ method: "calibration_settings_edit", params: { edit: { kind: "xo_rec_include", on: false } } });
    function Live() {
      const { view, actions } = useCalibrateScreen();
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session });
    const at = (id: string) => document.querySelector<HTMLElement>(`[data-ui="${id}"]`);
    expect(at("calibrate.range.low_limit.off")!.getAttribute("aria-checked")).toBe("true");
    expect(at("calibrate.range.lower")).toBeNull();
    await perform(() => fireEvent.click(at("calibrate.range.low_limit.manual")!));
    expect(mock.calls).toContainEqual({ method: "calibration_settings_edit", params: { edit: { kind: "low_limit", value: { kind: "manual", hz: 25 } } } });
    expect((at("calibrate.range.lower") as HTMLInputElement).value).toBe("25");
    await perform(() => fireEvent.click(at("calibrate.range.low_limit.auto")!));
    expect(mock.calls).toContainEqual({ method: "calibration_settings_edit", params: { edit: { kind: "low_limit", value: { kind: "auto" } } } });
    expect(at("calibrate.range.low_limit.auto")!.getAttribute("aria-checked")).toBe("true");
    expect(at("calibrate.range.lower")).toBeNull();
    await perform(() => fireEvent.click(at("calibrate.compute")!));
    await perform(mock.drain);
    // The recorded calculation with it on notes no channel of the sample room.
    const lines = () => [...at("calibrate.verdict.notes")!.querySelectorAll("li")].map((li) => li.textContent ?? "");
    expect(lines().some((line) => line.startsWith("저역 하한"))).toBe(false);
    expect(at("calibrate.verdict.low_protect")).toBeNull();
    // A stored result with an unheld sub-bus bound is a warning, not a note.
    await storeWithNotes({ code: "low_protect", role: "SW1 + SW2", rolloff_hz: 22, hp_hz: null, limited: false, reduced: 0, cuts: 0 });
    expect(at("calibrate.verdict.low_protect")!.textContent).toContain("저역 하한: SW1 + SW2 채널의 22 Hz 아래 일부 주파수가 부스트 한도를 넘습니다.");
    expect(lines().some((line) => line.includes("SW1 + SW2"))).toBe(false);
  });

  it("keeps a refused edge or band in the view instead of a global notice, and drops it with the next range edit (ADR 0024)", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const a = result.current.actions;
    expect(result.current.view?.rangeRejection).toBeNull();
    let accepted: boolean | undefined;
    // The band list the service was recorded refusing.
    await perform(async () => { accepted = await a.changeSetting({ kind: "rc_bands", bands: [{ lo_hz: 2000, hi_hz: 1000 }] }); });
    expect(accepted).toBe(false);
    expect(result.current.view?.rangeRejection).toMatchObject({
      edit: { kind: "rc_bands" },
      error: { code: "invalid_request", params: { field: "rc_bands", reason: "rc_band_range", index: "1", lo_hz: "2000", hi_hz: "1000" } },
    });
    expect(session.errors.getSnapshot()).toBeNull();
    expect(result.current.view?.settings.rc_bands).toEqual([]);
    // A valid list is stored sorted and clears the refusal.
    await perform(async () => { accepted = await a.changeSetting({ kind: "rc_bands", bands: [{ lo_hz: 15000, hi_hz: 20000 }, { lo_hz: 2000, hi_hz: 4000 }] }); });
    expect(accepted).toBe(true);
    expect(result.current.view?.rangeRejection).toBeNull();
    expect(result.current.view?.settings.rc_bands).toEqual([{ lo_hz: 2000, hi_hz: 4000 }, { lo_hz: 15000, hi_hz: 20000 }]);
    // The primary lower edge below 20 Hz: its reason with the limits.
    await perform(() => a.changeSetting({ kind: "low_limit", value: { kind: "manual", hz: 15 } }));
    expect(result.current.view?.rangeRejection?.error.params).toEqual({ field: "low_limit", reason: "low_limit_range", min: "20", max: "200" });
    expect(result.current.view?.settings.low_limit).toEqual({ kind: "off" });
    expect(session.errors.getSnapshot()).toBeNull();
    // Another edit's refusal is still a global notice and leaves the card's refusal alone.
    await perform(() => a.changeSetting({ kind: "rc_hi_transition", factor: 3 }));
    expect(session.errors.getSnapshot()).not.toBeNull();
    expect(result.current.view?.rangeRejection?.error.params.reason).toBe("low_limit_range");
    // Choosing another basis replaces it.
    await perform(() => a.changeSetting({ kind: "rc_hi_basis", basis: "lenient" }));
    expect(result.current.view?.rangeRejection).toBeNull();
  });

  it("asks for a tab's curves once however often the tab is chosen, and again after a read that failed or a preview", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const a = result.current.actions;
    const requests = () => mock.calls.filter((call) => call.method === "result_curves").length;
    await perform(() => a.selectTab("gd"));
    const first = requests();
    // The tutorial's cards choose their tab every 3.6 seconds (quests.ts onTab).
    await perform(() => { a.selectTab("gd"); a.selectTab("gd"); });
    await perform(() => a.selectTab("gd"));
    expect(requests()).toBe(first);
    // Two presses before the answer are one request too.
    await perform(() => { a.selectTab("xo"); a.selectTab("xo"); });
    expect(requests()).toBe(first + 1);
    const group = result.current.view!.xoGroup!;
    await perform(() => a.previewXo(group, 95));
    await perform(() => a.selectTab("xo"));
    expect(requests()).toBe(first + 3);
    expect(session.host.getSnapshot().previewHz).toBeNull();
    mock.failNext("result_curves", "internal", "no curves");
    await perform(() => a.selectTab("spl"));
    expect(result.current.view?.curves).toBeNull();
    await perform(() => a.selectTab("spl"));
    expect(requests()).toBe(first + 5);
    expect(result.current.view?.curves).not.toBeNull();
  });

  it("asks for a channel the result has after a run that followed a sub's preview (numbers-02)", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const a = result.current.actions;
    await perform(() => a.selectChannel("SW1", null));
    expect(result.current.view).toMatchObject({ channel: "SW1", results: { calibration: null } });
    mock.calls.length = 0;
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    const asked = mock.calls.flatMap((call) => (call.method === "result_curves" ? [call.params.channel] : []));
    expect(asked).toEqual([null]);
    expect(result.current.view?.channel).toBeNull();
    expect(result.current.view?.curves?.curves.map((curve) => curve.kind)).toEqual(["before", "after", "target"]);
  });

  it("asks for the SPL tab while the project has no BA tab (numbers-04)", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    await perform(() => result.current.actions.selectTab("ba"));
    expect(result.current.view).toMatchObject({ tab: "ba", curves: { tab: "ba" } });
    await perform(() => session.call({ method: "project_new", params: { path: "/stereo.secs", preset: "2.0", sub_count: 0, sample: false, tutorial: false } }));
    expect(result.current.view).toMatchObject({ tab: "spl", curves: { tab: "spl" }, curvesLoading: false });
    // The window keeps the tab for the next project that has it.
    await perform(() => session.call({ method: "project_open", params: { path: "/subs.secs" } }));
    expect(result.current.view).toMatchObject({ tab: "ba", curves: { tab: "ba" } });
  });

  it("shows a reopened result's scorecard, and says what brings its graphs and MIMO back (ui_calibrate-01, mimo-03)", async () => {
    installFakeCanvas();
    let actions!: ReturnType<typeof useCalibrateScreen>["actions"];
    function Live() {
      const screen = useCalibrateScreen();
      actions = screen.actions;
      return screen.view ? <CalibrateScreen view={screen.view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session });
    const at = (id: string) => document.querySelector<HTMLElement>(`[data-ui="${id}"]`);
    await perform(() => session.call({ method: "calibration_settings_edit", params: { edit: { kind: "mimo_on", on: true } } }));
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    const rows = at("calibrate.scorecard")!.querySelectorAll("tbody tr").length;
    expect(at("calibrate.plot.preview")).toBeNull();
    expect((at("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(false);
    await perform(() => session.call({ method: "project_save", params: { path: "/projects/reopened.secs" } }));
    await perform(() => session.call({ method: "project_open", params: { path: "/projects/reopened.secs" } }));
    expect(session.stores.results.getSnapshot()?.calibration).toMatchObject({ cached: true, stale: false });
    expect(at("calibrate.scorecard")!.querySelectorAll("tbody tr")).toHaveLength(rows);
    const hint = "저장된 결과에는 보정 후 그래프가 들어 있지 않습니다. '다시 보정하기'를 누르면 다시 나옵니다.";
    for (const tab of ["spl", "gd", "xo", "ba"] as const) {
      await perform(() => actions.selectTab(tab));
      expect(at("calibrate.plot.preview")?.textContent, tab).toBe(hint);
    }
    expect((at("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(true);
    expect(at("calibrate.mimo.state")?.textContent).toContain("'다시 보정하기'를 누르면 MIMO도 함께 계산합니다.");
    // A new run brings all of it back.
    await perform(() => session.call({ method: "calibrate", params: { settings: null, subs_only: false } }));
    await perform(mock.drain);
    expect(at("calibrate.plot.preview")).toBeNull();
    expect((at("calibrate.mimo.compute") as HTMLButtonElement).disabled).toBe(false);
  });

  it("refreshes exact curve selections and keeps preview out of persisted settings", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const a = result.current.actions;
    await perform(() => a.selectTab("gd"));
    expect(mock.calls).toContainEqual({ method: "result_curves", params: { tab: "gd", channel: null, group: null, xo_hz: null, corrected: null } });
    await perform(() => a.selectChannel("L", "front"));
    expect(session.host.getSnapshot().xoGroup).toBeNull();
    await perform(() => a.selectTab("xo"));
    await perform(() => a.selectChannel("R", "front"));
    expect(result.current.view).toMatchObject({ tab: "xo", channel: "R", xoGroup: "프론트" });
    await perform(() => a.selectXoGroup("surround"));
    expect(mock.calls).toContainEqual({ method: "result_curves", params: { tab: "xo", channel: "R", group: "surround", xo_hz: null, corrected: null } });
    await perform(() => a.previewXo("front", 90));
    expect(mock.calls).toContainEqual({ method: "result_curves", params: { tab: "xo", channel: "R", group: "front", xo_hz: 90, corrected: null } });
    expect(mock.calls.some((call) => call.method === "calibration_settings_edit")).toBe(false);
    await perform(() => a.changeSetting({ kind: "rc_hi", hz: 300 }));
    expect(session.host.getSnapshot().previewHz).toBeNull();
    expect(mock.calls).toContainEqual({ method: "calibration_settings_edit", params: { edit: { kind: "rc_hi", hz: 300 } } });
    expect(mock.calls.some((call) => call.method === "calibration_settings_set")).toBe(false);
    expect(mock.calls).toContainEqual({ method: "sub_warnings" });
    await perform(a.takeSubValues);
    expect(mock.calls).toContainEqual({ method: "sub_take_values" });
  });

  it("keeps previous curves while loading, ignores late reads, and clears a failed selection", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const original = mock.request;
    const replies: { resolve: () => void; reject: () => void }[] = [];
    vi.spyOn(mock, "request").mockImplementation(async (request) => {
      const value = await original(request);
      if (request.method === "result_curves") await new Promise<void>((resolve, reject) => {
        replies.push({ resolve, reject: () => reject(new Error("curve transport failed")) });
      });
      return value;
    });
    const previous = result.current.view!.curves;
    await act(async () => { result.current.actions.selectChannel("L", "front"); });
    expect(result.current.view).toMatchObject({ curvesLoading: true, curves: previous });
    await act(async () => { result.current.actions.selectChannel("R", "front"); });
    await act(async () => { replies[1]!.resolve(); });
    expect(result.current.view?.curvesLoading).toBe(false);
    expect(session.stores.resultCurves.getSnapshot()?.params.channel).toBe("R");
    const latest = result.current.view!.curves;
    await act(async () => { replies[0]!.resolve(); });
    expect(result.current.view?.curves).toBe(latest);
    expect(session.stores.resultCurves.getSnapshot()?.params.channel).toBe("R");
    await act(async () => { result.current.actions.selectChannel("C", "center"); });
    expect(result.current.view?.curvesLoading).toBe(true);
    await act(async () => { replies[2]!.reject(); });
    expect(result.current.view).toMatchObject({ curves: null, curvesLoading: false });
    expect(session.errors.getSnapshot()?.error.detail).toContain("curve transport failed");
    await perform(() => {});
  });

  it("shows a new project's target as 기본, applies 하만 from the card, and lists 사용자 지정 once the points are edited", async () => {
    installFakeCanvas();
    await perform(() => session.call({ method: "project_new", params: { path: "/new.secs", preset: "2.0", sub_count: 0, sample: true, tutorial: false } }));
    let edit!: (points: [number, number][]) => Promise<boolean>;
    function Live() {
      const { view, actions } = useCalibrateScreen();
      edit = actions.setTargetPoints;
      return view ? <CalibrateScreen view={view} actions={actions} /> : null;
    }
    renderWith(<Live />, { session });
    await perform(() => {});
    const chosen = () => [...document.querySelectorAll('[data-ui="calibrate.target.choice"] [role="radio"]')].filter((choice) => choice.getAttribute("aria-checked") === "true").map((choice) => choice.textContent);
    expect(chosen()).toEqual(["기본"]);
    await perform(() => fireEvent.click(document.querySelector('[data-ui="calibrate.target.choice.harman"]')!));
    expect(mock.calls).toContainEqual({ method: "target_apply_preset", params: { preset: "harman" } });
    expect(chosen()).toEqual(["하만"]);
    expect(document.querySelector('[data-ui="calibrate.target.choice.custom"]')).toBeNull();
    await perform(() => edit([[25, 7.5], [16000, -3]]));
    expect(chosen()).toEqual(["사용자 지정"]);
  });

  it("edits target points and preset, and honors both file dialog cancellations", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    const a = result.current.actions;
    const points: [number, number][] = [[20, 3], [20000, -2]];
    await perform(() => a.setTargetPoints(points));
    await perform(() => a.applyTargetPreset("flat"));
    expect(mock.calls).toContainEqual({ method: "target_set_points", params: { points } });
    expect(mock.calls).toContainEqual({ method: "target_apply_preset", params: { preset: "flat" } });
    mock.queueDialog("dialog_save_file", null); mock.queueDialog("dialog_open_file", null);
    await perform(a.saveTarget); await perform(a.loadTarget);
    expect(mock.calls.some((call) => call.method === "target_save" || call.method === "target_load")).toBe(false);
    expect(mock.calls).toContainEqual({ method: "dialog_save_file", params: { kind: "target", suggested: "target.json" } });
    expect(mock.calls).toContainEqual({ method: "dialog_open_file", params: { kind: "target" } });
    mock.queueDialog("dialog_save_file", "/target.json"); mock.queueDialog("dialog_open_file", "/target.json");
    await perform(a.saveTarget); await perform(a.loadTarget);
    expect(mock.calls).toContainEqual({ method: "target_save", params: { path: "/target.json" } });
    expect(mock.calls).toContainEqual({ method: "target_load", params: { path: "/target.json" } });
  });

  it("tracks GPU fallback via computeStatus (non-latching insufficient_memory vs latching device_failure across projects) and deduplicates fallback toast events", async () => {
    const gpuMock = createMockService({ tickMs: 0, computeStatus: gpuComputeStatus });
    const gpuSession = createSession(gpuMock);
    const gpuWrapper = ({ children }: { children: ReactNode }) => <SessionProvider value={gpuSession}>{children}</SessionProvider>;
    const performGpu = async (work: () => unknown) => {
      await act(async () => { await work(); await gpuSession.settled(); });
    };
    try {
      await gpuSession.start();
      const { result } = renderHook(useCalibrateScreen, { wrapper: gpuWrapper });
      expect(result.current.view?.compute.status).toEqual(gpuComputeStatus);
      expect(gpuSession.host.getSnapshot().gpuFallbackEventId).toBeNull();

      // 1) Loading historical saved project results with fallbacks: 1 NEVER latches computeStatus or triggers a toast.
      const baseResults = gpuSession.stores.results.getSnapshot()!;
      await act(async () => {
        gpuSession.stores.results.set({
          ...baseResults,
          mimo: { ...fx.gpuFallbackView.results.mimo! },
        });
      });
      expect(result.current.view?.compute.status).toEqual(gpuComputeStatus);
      expect(gpuSession.host.getSnapshot().gpuFallbackEventId).toBeNull();

      // 2) A live IIR MIMO job (fallbacks: 0) never latches computeStatus or gpuFallbackEventId.
      await performGpu(() => result.current.actions.changeSetting({ kind: "xo_rec_include", on: false }));
      await performGpu(() => result.current.actions.changeSetting({ kind: "mimo_on", on: true }));
      await performGpu(() => gpuSession.call({ method: "calibrate", params: { settings: null, subs_only: false, mimo: false } }));
      await performGpu(gpuMock.drain);

      await performGpu(result.current.actions.computeMimo);
      await performGpu(gpuMock.drain);
      expect(gpuSession.stores.results.getSnapshot()?.mimo?.compute).toMatchObject({ fallbacks: 0, reason: "iir_reference" });
      expect(result.current.view?.compute.status).toEqual(gpuComputeStatus);
      expect(gpuSession.host.getSnapshot().gpuFallbackEventId).toBeNull();

      await performGpu(() => result.current.actions.changeSetting({ kind: "mimo_fir", on: true }));

      // 3) Live FIR MIMO fallback with insufficient_memory raises gpuFallbackEventId without latching GPU off.
      gpuMock.failNextGpuFallback("insufficient_memory");
      gpuMock.calls.length = 0;
      await performGpu(result.current.actions.computeMimo);
      await performGpu(gpuMock.drain);
      expect(gpuMock.calls.some((call) => call.method === "compute_status")).toBe(true);
      expect(result.current.view?.compute.status).toEqual(gpuComputeStatus);
      const firstEventId = gpuSession.host.getSnapshot().gpuFallbackEventId;
      expect(typeof firstEventId).toBe("number");

      // 4) Live FIR MIMO fallback with device_failure bumps gpuFallbackEventId and reloads compute_status to device_failure.
      gpuMock.failNextGpuFallback("device_failure");
      gpuMock.calls.length = 0;
      await performGpu(result.current.actions.computeMimo);
      await performGpu(gpuMock.drain);
      expect(gpuMock.calls.some((call) => call.method === "compute_status")).toBe(true);
      const latchedStatus = { ...gpuComputeStatus, selected: "cpu" as const, reason: "device_failure" as const, gpu_available: false };
      expect(result.current.view?.compute.status).toEqual(latchedStatus);
      const secondEventId = gpuSession.host.getSnapshot().gpuFallbackEventId;
      expect(typeof secondEventId).toBe("number");
      expect(secondEventId!).toBeGreaterThan(firstEventId!);

      // 5) Saving project, editing settings, or running a subsequent CPU MIMO (fallbacks: 0) does not re-bump gpuFallbackEventId.
      await performGpu(() => gpuSession.call({ method: "project_save", params: { path: "/saved.secs" } }));
      expect(gpuSession.host.getSnapshot().gpuFallbackEventId).toBe(secondEventId);
      await performGpu(() => result.current.actions.changeSetting({ kind: "boost_max", db: 8 }));
      expect(gpuSession.host.getSnapshot().gpuFallbackEventId).toBe(secondEventId);
      await performGpu(() => gpuSession.call({ method: "calibrate", params: { settings: null, subs_only: false, mimo: true } }));
      await performGpu(gpuMock.drain);
      expect(gpuSession.host.getSnapshot().gpuFallbackEventId).toBe(secondEventId);

      // 6) Opening another project resets gpuFallbackEventId to null while keeping backend computeStatus latched for the session.
      await performGpu(() => gpuSession.call({ method: "project_open", params: { path: "/other.secs" } }));
      expect(gpuSession.host.getSnapshot().gpuFallbackEventId).toBeNull();
      expect(result.current.view?.compute.status).toEqual(latchedStatus);
    } finally {
      await gpuSession.monitor(false);
      gpuSession.dispose();
      await gpuSession.settled();
      gpuMock.dispose();
    }
  });

  it("reports compute_unavailable for blocked explicit GPU on FIR MIMO, runs IIR on CPU without blocking, does not preemptively block null status, and allows non-MIMO calibration", async () => {
    const { result } = renderHook(useCalibrateScreen, { wrapper });
    await perform(() => result.current.actions.changeSetting({ kind: "xo_rec_include", on: false }));
    await perform(() => result.current.actions.changeSetting({ kind: "mimo_on", on: true }));
    await perform(() => result.current.actions.changeCompute("gpu"));
    expect(result.current.view?.compute.preference).toBe("gpu");
    expect(result.current.view?.compute.status?.gpu_available).toBe(false);

    // While IIR (mimo_fir: false), explicit GPU is never blocked by client or service; both calibrate and computeMimo complete on CPU.
    expect(result.current.view?.settings.mimo_fir).toBe(false);
    expect(sessionGpuBlocked(session.stores)).toBe(false);
    expect(calibrationGpuBlocked(session.stores)).toBe(false);
    mock.calls.length = 0;
    await perform(result.current.actions.calibrate);
    expect(mock.calls).toContainEqual({ method: "calibrate", params: { settings: null, subs_only: false, mimo: true } });
    await perform(mock.drain);
    expect(session.errors.getSnapshot()).toBeNull();
    expect(result.current.view?.results.mimo).toMatchObject({
      kind: "iir",
      stale: false,
      compute: { requested: "gpu", backend: "cpu", reason: "iir_reference" },
    });

    mock.calls.length = 0;
    await perform(result.current.actions.computeMimo);
    expect(mock.calls).toContainEqual({ method: "mimo", params: { settings: null } });
    await perform(mock.drain);
    expect(session.errors.getSnapshot()).toBeNull();
    expect(result.current.view?.results.mimo).toMatchObject({
      kind: "iir",
      stale: false,
      compute: { requested: "gpu", backend: "cpu", reason: "iir_reference" },
    });

    // Enabling FIR restores client-side GPU blocking for the saved "gpu" preference.
    await perform(() => result.current.actions.changeSetting({ kind: "mimo_fir", on: true }));
    expect(result.current.view?.compute.preference).toBe("gpu");
    expect(sessionGpuBlocked(session.stores)).toBe(true);
    expect(calibrationGpuBlocked(session.stores)).toBe(true);

    mock.calls.length = 0;
    await perform(result.current.actions.calibrate);
    expect(session.errors.getSnapshot()?.error).toMatchObject({ code: "compute_unavailable", params: { reason: "no_device" } });
    session.errors.set(null);
    await perform(result.current.actions.computeMimo);
    expect(session.errors.getSnapshot()?.error).toMatchObject({ code: "compute_unavailable", params: { reason: "no_device" } });
    expect(mock.calls.some((call) => call.method === "calibrate" || call.method === "mimo" || call.method === "recommend_xo")).toBe(false);

    // Backend computeStatus with reason: device_failure blocks explicit GPU FIR MIMO runs and reports device_failure.
    await act(async () => {
      session.stores.computeStatus.set({ ...gpuComputeStatus, preference: "gpu", selected: "cpu", reason: "device_failure", gpu_available: false });
      session.errors.set(null);
    });
    mock.calls.length = 0;
    await perform(result.current.actions.calibrate);
    expect(session.errors.getSnapshot()?.error).toMatchObject({ code: "compute_unavailable", params: { reason: "device_failure" } });
    session.errors.set(null);
    await perform(result.current.actions.computeMimo);
    expect(session.errors.getSnapshot()?.error).toMatchObject({ code: "compute_unavailable", params: { reason: "device_failure" } });
    expect(mock.calls.some((call) => call.method === "calibrate" || call.method === "mimo" || call.method === "recommend_xo")).toBe(false);

    // Turning FIR off while device_failure is latched clears client-side GPU blocking.
    await perform(() => result.current.actions.changeSetting({ kind: "mimo_fir", on: false }));
    expect(sessionGpuBlocked(session.stores)).toBe(false);
    expect(calibrationGpuBlocked(session.stores)).toBe(false);
    await perform(() => result.current.actions.changeSetting({ kind: "mimo_fir", on: true }));
    expect(sessionGpuBlocked(session.stores)).toBe(true);

    // Unknown status (null) is NOT preemptively blocked on the client side.
    await act(async () => {
      session.stores.computeStatus.set(null);
      session.errors.set(null);
    });
    mock.calls.length = 0;
    await perform(result.current.actions.calibrate);
    expect(mock.calls).toContainEqual({ method: "calibrate", params: { settings: null, subs_only: false, mimo: true } });
    await perform(mock.drain);

    // Turning MIMO off allows non-MIMO calibration to run even with explicit GPU preference and device_failure status.
    await act(async () => {
      session.stores.computeStatus.set({ ...gpuComputeStatus, preference: "gpu", selected: "cpu", reason: "device_failure", gpu_available: false });
      session.errors.set(null);
    });
    await perform(() => result.current.actions.changeSetting({ kind: "mimo_on", on: false }));
    mock.calls.length = 0;
    await perform(result.current.actions.calibrate);
    expect(mock.calls).toContainEqual({ method: "calibrate", params: { settings: null, subs_only: false, mimo: false } });
    await perform(mock.drain);
  });

  it("coalesces rapid previewXo drags across inline callback rerenders, recovers after failure, and isolates project switches", async () => {
    // Inline callbacks recreate actions on every host.set rerender; coalescing must survive in a ref.
    const { result } = renderHook(() => useCalibrateScreen(() => {}, () => {}), { wrapper });
    const group = xoGroups(session.stores.config.getSnapshot()!)[0]!;
    const original = mock.request;
    const requestedHz: (number | null)[] = [];
    let releaseFirst!: () => void;
    let firstEntered!: () => void;
    const firstReached = new Promise<void>((resolve) => { firstEntered = resolve; });
    const blockFirst = new Promise<void>((resolve) => { releaseFirst = resolve; });
    let count = 0;
    vi.spyOn(mock, "request").mockImplementation(async (request) => {
      if (request.method === "result_curves") {
        requestedHz.push(request.params.xo_hz);
        if (++count === 1) { firstEntered(); await blockFirst; throw new Error("transient preview error"); }
      }
      return original(request);
    });
    let releaseSecond: (() => void) | undefined;
    let releaseThird: (() => void) | undefined;
    try {
      await act(async () => {
        result.current.actions.previewXo(group, 85);
        await firstReached;
        // Rapid intermediate drags while 85 Hz is still in flight (and will fail).
        result.current.actions.previewXo(group, 90);
        result.current.actions.previewXo(group, 95);
        result.current.actions.previewXo(group, 100);
      });
      expect(requestedHz).toEqual([85]);
      await act(async () => { releaseFirst(); await session.settled(); });
      expect(requestedHz).toEqual([85, 100]);
      expect(session.stores.resultCurves.getSnapshot()?.params.xo_hz).toBe(100);

      // If the user leaves the XO tab while a drag preview is in flight, the queued drag is dropped.
      requestedHz.length = 0;
      count = 0;
      let secondEntered!: () => void;
      const secondReached = new Promise<void>((resolve) => { secondEntered = resolve; });
      const blockSecond = new Promise<void>((resolve) => { releaseSecond = resolve; });
      vi.spyOn(mock, "request").mockImplementation(async (request) => {
        if (request.method === "result_curves") {
          requestedHz.push(request.params.xo_hz);
          if (++count === 1) { secondEntered(); await blockSecond; }
        }
        return original(request);
      });
      await act(async () => {
        result.current.actions.previewXo(group, 105);
        await secondReached;
        result.current.actions.previewXo(group, 110);
        result.current.actions.selectTab("spl");
      });
      await act(async () => { releaseSecond?.(); await session.settled(); });
      expect(requestedHz).toEqual([105, null]);
      expect(session.stores.resultCurves.getSnapshot()?.params.tab).toBe("spl");

      // Switching projects does not make the new project's previewXo wait on the old project's stalled preview.
      requestedHz.length = 0;
      count = 0;
      let thirdEntered!: () => void;
      const thirdReached = new Promise<void>((resolve) => { thirdEntered = resolve; });
      const blockThird = new Promise<void>((resolve) => { releaseThird = resolve; });
      vi.spyOn(mock, "request").mockImplementation(async (request) => {
        if (request.method === "result_curves") {
          requestedHz.push(request.params.xo_hz);
          if (++count === 1) { thirdEntered(); await blockThird; }
        }
        return original(request);
      });
      await act(async () => {
        result.current.actions.previewXo(group, 115);
        await thirdReached;
        await session.call({ method: "project_open", params: { path: "/replacement.secs" } });
        result.current.actions.previewXo(group, 120);
      });
      // 120 Hz from the new project fired immediately without waiting for releaseThird.
      expect(requestedHz).toContain(120);
      await act(async () => { releaseThird?.(); await session.settled(); });
      expect(session.stores.resultCurves.getSnapshot()?.params.xo_hz).toBe(120);
    } finally {
      releaseFirst?.();
      releaseSecond?.();
      releaseThird?.();
      await session.settled();
    }
  });
});
