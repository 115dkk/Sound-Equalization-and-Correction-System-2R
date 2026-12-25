// @vitest-environment happy-dom
import { fireEvent, screen } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { STEPS, type StepId } from "../../app/model";
import { isMac } from "../../app/shortcuts";
import { catalogs, isMessageKey, translate } from "../../i18n";
import { renderWith } from "../../test/render";
import { HELP_TABS, MDAT_CHANNEL_ROWS } from "./content";
import { HelpPanel, countMatches, tabTexts } from "./HelpPanel";
import type { HelpActions, HelpBlock } from "./types";

/** Every id docs/M5-reach.md cites for the help panel. */
const REACH_IDS = [
  "help",
  "help.step",
  "help.close",
  "help.search",
  "help.search.next",
  "help.tabs",
  "help.tab.intro",
  "help.tab.steps",
  "help.tab.checks",
  "help.tab.trouble",
  "help.tab.real",
  "help.tab.mdat",
  "help.tab.camilla",
  "help.intro.tutorial",
] as const;

function actions() {
  return { close: vi.fn<HelpActions["close"]>(), startTutorial: vi.fn<HelpActions["startTutorial"]>() };
}

const keysOf = (block: HelpBlock): string[] => {
  switch (block.kind) {
    case "lead":
    case "heading":
      return [block.text];
    case "steps":
      return block.items.flatMap((item) => item.see ? [item.do, item.see] : [item.do]);
    case "pairs":
      return block.items.flatMap((item) => [item.term, item.text]);
    case "channels":
      return MDAT_CHANNEL_ROWS.map((row) => row.group);
    case "tutorial":
      return [];
    default:
      return [...block.items];
  }
};

const ui = (id: string) => document.querySelector<HTMLElement>(`[data-ui="${id}"]`);

describe("도움말", () => {
  it.each([["ko", /앰프 볼륨/, /마이크 게인/, /스윕 레벨|레벨을 올/], ["en", /amplifier volume/, /mic gain/, /sweep level|raise the level/i]] as const)(
    "names what raises a quiet measurement, not a level the app cannot change (%s, native_measure-08)", (locale, amplifier, gain, fixed) => {
      for (const key of ["notice.measurement_low_snr.next", "jobs.log.measurement_low_snr", "help.measure.checks.3", "help.measure.trouble.1.fix"] as const) {
        const text = translate(locale, key, { code: "L", snr_db: "17", threshold_db: "20" });
        expect(text, key).toMatch(amplifier);
        expect(text, key).toMatch(gain);
        expect(text, key).not.toMatch(fixed);
      }
      // The check output does not reach the sweep, so it cannot make one clip.
      expect(translate(locale, "help.connect.trouble.7.fix")).toMatch(amplifier);
      expect(translate(locale, "connect.level.master.hint")).toMatch(/스윕|sweep/);
    });

  it("has every step's text in both catalogs, and every help key is used", () => {
    const used = new Set<string>();
    for (const step of STEPS) for (const tab of HELP_TABS[step]) for (const block of tab.blocks) for (const key of keysOf(block)) used.add(key);
    for (const key of used) expect(isMessageKey(key), key).toBe(true);
    const chrome = /^help\.(panel|title|step|close|search|keys|tabs|tab|intro\.tutorial|measure\.mdat\.table)/;
    const unused = Object.keys(catalogs.ko).filter((key) => key.startsWith("help.") && !used.has(key) && !chrome.test(key));
    expect(unused).toEqual([]);
  });

  it("gives each step its tabs: 처음이라면 on 시스템, 측정 파일 가져오기 on 측정·가져오기, CamillaDSP on 내보내기", () => {
    const tabs = (step: StepId) => HELP_TABS[step].map((tab) => tab.id);
    expect(tabs("system")).toEqual(["intro", "steps", "checks", "trouble", "real"]);
    expect(tabs("connect")).toEqual(["steps", "checks", "trouble", "real"]);
    expect(tabs("measure")).toEqual(["steps", "checks", "trouble", "real", "mdat"]);
    expect(tabs("calibrate")).toEqual(["steps", "checks", "trouble", "real"]);
    expect(tabs("export")).toEqual(["steps", "checks", "trouble", "real", "camilla"]);
  });

  it("gives the route_in moves that SECS 2R's input order needs for Windows 5.1, 7.1 and 7.1.4", () => {
    // The rows are SECS 2R's inputs at 1:1 (secs-camilla `routing_mixer`), the columns the player's channels in
    // Windows's order (secs-filters eqapo.rs), written with the same names.
    const moves = (secs: string, windows: string) => {
      const played = windows.split(" ");
      return secs.split(" ").flatMap((role, row) => (played.indexOf(role) === row ? [] : [[row, played.indexOf(role)]]));
    };
    const wide = moves("L R C Ls Rs Lb Rb LFE", "L R C LFE Lb Rb Ls Rs");
    const tops = moves("L R C Ls Rs Lb Rb Tfl Tfr Tbl Tbr LFE", "L R C LFE Lb Rb Ls Rs Tfl Tfr Tbl Tbr");
    expect(moves("L R C Ls Rs LFE", "L R C LFE Ls Rs")).toEqual([[3, 4], [4, 5], [5, 3]]);
    expect(wide).toEqual([[3, 6], [4, 7], [5, 4], [6, 5], [7, 3]]);
    expect(tops).toEqual([[3, 6], [4, 7], [5, 4], [6, 5], [7, 8], [8, 9], [9, 10], [10, 11], [11, 3]]);
    const { ko, en } = catalogs;
    expect(ko["help.export.camilla.s9.2"]).toContain("5.1에서는 3번 줄(Ls)의 칸을 4번 열로, 4번 줄(Rs)의 칸을 5번 열로, 5번 줄(LFE)의 칸을 3번 열로");
    expect(en["help.export.camilla.s9.2"]).toContain("For 5.1, move the cell of row 3 (Ls) to column 4, row 4 (Rs) to column 5 and row 5 (LFE) to column 3.");
    // The GUI draws the player's channels as columns, one row per input of SECS 2R.
    expect(ko["help.export.camilla.s9.2"]).not.toContain("가로줄");
    const columns = wide.map(([, column]) => column);
    expect(ko["help.export.camilla.s9.4"]).toContain(`3번 줄(Ls)부터 7번 줄(LFE)까지의 칸을 차례로 ${columns.join(", ")}번 열로`);
    expect(en["help.export.camilla.s9.4"]).toContain(`rows 3 (Ls) to 7 (LFE) to columns ${columns.slice(0, -1).join(", ")} and ${columns.at(-1)} in turn`);
    expect(ko["help.export.camilla.s9.4"]).toContain("7번부터 10번 줄(탑)은 8번부터 11번 열로, 11번 줄(LFE)은 3번 열로");
    expect(en["help.export.camilla.s9.4"]).toContain("rows 7 to 10 (tops) go to columns 8 to 11, and row 11 (LFE) goes to column 3");
  });

  it("does not promise that every measurement with an unrecognized name is skipped (F26)", () => {
    const { ko, en } = catalogs;
    expect(ko["help.measure.mdat.s2.4"]).toContain("짐작한 채널");
    expect(en["help.measure.mdat.s2.4"]).toContain("a channel guessed");
    expect(ko["help.measure.mdat.s5.4"]).toContain("채널을 확인하고");
    expect(en["help.measure.mdat.s5.4"]).toContain("Check the channel");
  });

  it("says which outputs the output patch numbers, and that CamillaDSP's output order can differ", () => {
    for (const locale of ["ko", "en"] as const) {
      const goal = catalogs[locale]["help.system.steps.goal"];
      expect(goal, locale).toContain("Equalizer APO");
      expect(goal, locale).toContain(`'${catalogs[locale]["help.tab.camilla"]}'`);
    }
    expect(catalogs.ko["help.system.steps.goal"]).not.toContain("내보내기 채널은 출력 패치를 따릅니다");
    expect(catalogs.en["help.system.steps.goal"]).not.toContain("the export channels follow the output patch");
  });

  it("ties the timing reference to REW, the only method that shows it (U15), and names its place", () => {
    for (const locale of ["ko", "en"] as const) {
      const text = catalogs[locale];
      for (const key of ["help.system.steps.9.do", "help.system.steps.9.see", "help.system.checks.6", "help.system.trouble.4.symptom", "help.system.trouble.5.symptom"] as const) expect(text[key], `${locale} ${key}`).toContain("REW");
      for (const label of ["ui.advanced", "system.timing.label", "system.timing.role"] as const) expect(text["help.system.steps.9.do"], `${locale} ${label}`).toContain(`'${text[label]}'`);
      expect(text["help.system.steps.9.do"], locale).toContain(text["system.layout.title"]);
      expect(text["help.system.trouble.5.fix"], locale).toContain(`'${text["system.timing.output"]}'`);
    }
  });

  it("names the folder of an unnamed and a named CamillaDSP export, and the bypass configuration beside it", () => {
    for (const locale of ["ko", "en"] as const) {
      const text = catalogs[locale];
      expect(text["help.export.steps.2.see"], locale).toContain("SECS_camilla_RC_BA(_MIMO)_");
      expect(text["help.export.steps.2.see"], locale).toContain("SECS_camilla_dsp_<");
      expect(text["help.export.steps.4.see"], locale).toContain("SECS_camilla_RC_BA(_MIMO)_");
      for (const key of ["help.export.steps.2.see", "help.export.camilla.s4.2"] as const) expect(text[key], `${locale} ${key}`).toContain("_bypass.yml");
      // The placeholders are there only when they were chosen.
      expect(text["help.export.steps.6.see"], locale).toContain(`'${text["export.devices.backend.file"]}'`);
    }
  });

  it("sends the reader of the latency to where it is, not to the Title tab", () => {
    for (const locale of ["ko", "en"] as const) {
      expect(catalogs[locale]["help.export.camilla.s12.1"], locale).not.toContain("Title");
      expect(catalogs[locale]["help.export.camilla.s12.1"], locale).toContain(`'${catalogs[locale]["export.result.title"]}'`);
    }
  });

  it("says that a device chosen here opens in REW, as the note under the devices does (R7)", () => {
    for (const [locale, words] of [["ko", "REW에서 바로 열립니다"], ["en", "open in REW right away"]] as const) {
      expect(catalogs[locale]["connect.device.rew_owned"]).toContain(words);
      expect(catalogs[locale]["help.connect.real.3"]).toContain(words);
    }
    expect(catalogs.ko["tutorial.q.connect.audio.text"]).toContain("여기서 고른 장치가 REW에서 열리고");
    expect(catalogs.en["tutorial.q.connect.audio.text"]).toContain("the devices you choose here open in REW");
  });

  it("says where a wrong output number is marked: in its cell, and a duplicate also above the table", () => {
    for (const locale of ["ko", "en"] as const) {
      const text = catalogs[locale];
      for (const label of ["system.output.duplicate", "system.output.range"] as const) expect(text["help.system.steps.4.see"], `${locale} ${label}`).toContain(`'${text[label]}'`);
      expect(text["help.system.steps.4.see"], locale).not.toMatch(/출력 패치 아래|below the output patch/);
    }
  });

  it("confirms a correction with REW or in a project of its own, since measuring again here replaces the measurement", () => {
    for (const locale of ["ko", "en"] as const) {
      const text = catalogs[locale];
      expect(text["help.calibrate.real.3"], locale).toContain("REW");
      expect(text["help.calibrate.real.3"], locale).toContain(`'${text["frame.project.save_as"]}'`);
      expect(text["help.export.real.2"], locale).toContain("REW");
    }
    expect(catalogs.ko["help.export.real.2"]).toContain("먼저 DSP의 보정을 끄십시오");
    expect(catalogs.en["help.export.real.2"]).toContain("turn off the correction in the DSP first");
  });

  it("keeps the SNR threshold at 20 dB (U6)", () => {
    const all = STEPS.flatMap((step) => HELP_TABS[step].flatMap((tab) => tabTexts((key, params) => translate("ko", key, params), tab))).join("\n");
    expect(all).toContain("20 dB보다 낮다는 경고");
    expect(all).not.toMatch(/40 dB/);
  });

  it("renders every step and tab in both languages", () => {
    for (const locale of ["ko", "en"] as const) {
      for (const step of STEPS) {
        for (const tab of HELP_TABS[step]) {
          const { unmount } = renderWith(<HelpPanel view={{ step, tutorial: false }} actions={actions()} initialTab={tab.id} />, { locale });
          expect(ui(`help.${step}.${tab.id}`), `${locale} ${step} ${tab.id}`).not.toBeNull();
          unmount();
        }
      }
    }
  });

  it("titles the panel with the step and its place, and follows the step", () => {
    function Follow() {
      const [step, setStep] = useState<StepId>("measure");
      return (
        <>
          <button type="button" onClick={() => setStep("system")}>
            go
          </button>
          <HelpPanel view={{ step, tutorial: false }} actions={actions()} initialTab="mdat" />
        </>
      );
    }
    renderWith(<Follow />);
    expect(screen.getByText("도움말 · 측정·가져오기")).toBeTruthy();
    expect(ui("help.step")?.textContent).toBe("3 / 5");
    expect(ui("help.tab.mdat")?.getAttribute("aria-selected")).toBe("true");
    fireEvent.click(screen.getByText("go"));
    expect(screen.getByText("도움말 · 시스템")).toBeTruthy();
    expect(ui("help.tab.intro")?.getAttribute("aria-selected")).toBe("true");
  });

  it("switches tabs by click and arrow keys", () => {
    renderWith(<HelpPanel view={{ step: "export", tutorial: false }} actions={actions()} />);
    fireEvent.click(ui("help.tab.camilla")!);
    expect(ui("help.export.camilla")).not.toBeNull();
    fireEvent.keyDown(ui("help.tab.camilla")!, { key: "ArrowLeft" });
    expect(ui("help.export.real")).not.toBeNull();
    fireEvent.keyDown(ui("help.tab.real")!, { key: "Home" });
    expect(ui("help.export.steps")).not.toBeNull();
  });

  it("finds words, counts them per tab, moves with Enter and jumps to a tab that has them", () => {
    expect(countMatches("극성과 극성, POLARITY polarity", "polarity")).toBe(2);
    renderWith(<HelpPanel view={{ step: "system", tutorial: false }} actions={actions()} initialTab="checks" />);
    const input = ui("help.search") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "극성" } });
    // Not on 확인할 것: the count says where it is, Enter goes there.
    expect(screen.getByText(/다른 탭에 2곳/)).toBeTruthy();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(ui("help.tab.steps")?.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByText("1 / 2")).toBeTruthy();
    expect(document.querySelectorAll("mark.help-mark")).toHaveLength(2);
    fireEvent.keyDown(input, { key: "Enter" });
    expect(screen.getByText("2 / 2")).toBeTruthy();
    expect(document.querySelector("[data-current-match]")?.textContent).toBe("극성");
  });

  it("closes on Esc and the close button, and starts the tutorial from 처음이라면", () => {
    const act = actions();
    renderWith(<HelpPanel view={{ step: "system", tutorial: false }} actions={act} />);
    fireEvent.keyDown(ui("help.search")!, { key: "Escape" });
    fireEvent.click(ui("help.close")!);
    fireEvent.click(ui("help.intro.tutorial")!);
    expect(act.close).toHaveBeenCalledTimes(2);
    expect(act.startTutorial).toHaveBeenCalledTimes(1);
  });

  it("focuses the search on Ctrl+F", () => {
    renderWith(<HelpPanel view={{ step: "connect", tutorial: false }} actions={actions()} />);
    fireEvent.keyDown(window, { key: "f", code: "KeyF", ...(isMac() ? { metaKey: true } : { ctrlKey: true }) });
    expect(document.activeElement).toBe(ui("help.search"));
  });

  it("draws every id the reach table cites", () => {
    const seen = new Set<string>();
    for (const step of STEPS) {
      for (const tab of HELP_TABS[step]) {
        const { unmount } = renderWith(<HelpPanel view={{ step, tutorial: false }} actions={actions()} initialTab={tab.id} initialQuery="a" />);
        for (const node of document.querySelectorAll("[data-ui]")) seen.add(node.getAttribute("data-ui") ?? "");
        unmount();
      }
    }
    expect(REACH_IDS.filter((id) => !seen.has(id))).toEqual([]);
  });
});

it("gives focus back to where it was when the panel closes", () => {
  function Host() {
    const [open, setOpen] = useState(false);
    return <>
      <button type="button" onClick={() => setOpen(true)}>open help</button>
      {open && <HelpPanel view={{ step: "system", tutorial: false }} actions={{ close: () => setOpen(false), startTutorial: () => {} }} />}
    </>;
  }
  renderWith(<Host />);
  const opener = screen.getByText("open help");
  opener.focus();
  fireEvent.click(opener);
  expect(document.activeElement?.getAttribute("data-ui")).toBe("help");
  fireEvent.click(document.querySelector('[data-ui="help.close"]')!);
  expect(document.activeElement).toBe(opener);
});
