// @vitest-environment happy-dom
import { act, fireEvent, screen } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderWith } from "../test/render";
import { NumberField, checkNumber, stepNumber } from "./NumberField";

describe("number field", () => {
  it("checks the range and reads minus signs and decimal commas", () => {
    expect(checkNumber("20", 10, 200)).toEqual({ ok: true, value: 20 });
    expect(checkNumber("5", 10, 200)).toEqual({ ok: false, reason: "below" });
    expect(checkNumber("250", 10, 200)).toEqual({ ok: false, reason: "above" });
    expect(checkNumber("−12,5", -30, 30)).toEqual({ ok: true, value: -12.5 });
    expect(checkNumber("12dB", 0, 100)).toEqual({ ok: false, reason: "nan" });
    expect(checkNumber(" ", 0, 100)).toEqual({ ok: false, reason: "empty" });
  });

  it("reads commas between groups of three as grouping in a whole-number field only (ui_flow-06)", () => {
    expect(checkNumber("65,536", 0, 4194304, 0)).toEqual({ ok: true, value: 65536 });
    expect(checkNumber("1,048,576", 0, 4194304, 0)).toEqual({ ok: true, value: 1048576 });
    expect(checkNumber("−1,000", -5000, 0, 0)).toEqual({ ok: true, value: -1000 });
    expect(checkNumber("12,5", 0, 100, 0)).toEqual({ ok: true, value: 12.5 });
    expect(checkNumber("−12,5", -30, 30, 1)).toEqual({ ok: true, value: -12.5 });
    expect(checkNumber("1,234", 0, 10, 3)).toEqual({ ok: true, value: 1.234 });
    const onChange = vi.fn();
    renderWith(<NumberField id="fir_budget" label="FIR 탭 예산" value={0} onChange={onChange} min={0} max={4194304} step={1024} />);
    const input = screen.getByRole("spinbutton", { name: "FIR 탭 예산" });
    fireEvent.change(input, { target: { value: "65,536" } });
    fireEvent.blur(input);
    expect(onChange.mock.calls).toEqual([[65536]]);
  });

  it("steps inside the range and rounds to the shown decimals", () => {
    expect(stepNumber(195, 10, 10, 200, 0)).toBe(200);
    expect(stepNumber(10, -5, 10, 200, 0)).toBe(10);
    expect(stepNumber(0.1, 0.2, 0, 1, 1)).toBe(0.3);
  });

  function setup(value = 20) {
    const onChange = vi.fn();
    renderWith(<NumberField id="rc_lo" label="RC 하한" value={value} onChange={onChange} min={10} max={200} step={5} unit="Hz" />);
    const input = screen.getByRole("spinbutton", { name: "RC 하한" }) as HTMLInputElement;
    return { onChange, input };
  }

  it("tells a form whether the typed draft can be committed, each time that changes", () => {
    const onDraftValidity = vi.fn();
    renderWith(<NumberField id="rc_lo" label="RC 하한" value={20} onChange={() => {}} min={10} max={200} step={5} unit="Hz" onDraftValidity={onDraftValidity} />);
    const input = screen.getByRole("spinbutton", { name: "RC 하한" }) as HTMLInputElement;
    expect(onDraftValidity.mock.calls).toEqual([[true]]);
    fireEvent.change(input, { target: { value: "abc" } });
    fireEvent.change(input, { target: { value: "250" } });
    expect(onDraftValidity.mock.calls).toEqual([[true], [false]]);
    // Escape restores the committed value, which is valid again.
    fireEvent.keyDown(input, { key: "Escape" });
    expect(onDraftValidity.mock.calls).toEqual([[true], [false], [true]]);
  });

  it("marks an out-of-range value invalid with the range in words and does not commit it", () => {
    const { onChange, input } = setup();
    fireEvent.change(input, { target: { value: "250" } });
    fireEvent.blur(input);
    expect(input.getAttribute("aria-invalid")).toBe("true");
    const error = document.getElementById("rc_lo-error");
    expect(error?.textContent).toBe("10–200 Hz 사이의 값을 넣으십시오.");
    expect(input.getAttribute("aria-describedby")).toContain("rc_lo-error");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("commits a valid value on Enter and restores the last value on Escape", () => {
    const { onChange, input } = setup();
    fireEvent.change(input, { target: { value: "150" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onChange).toHaveBeenCalledWith(150);
    fireEvent.change(input, { target: { value: "abc" } });
    fireEvent.keyDown(input, { key: "Escape" });
    expect(input.value).toBe("20");
    expect(input.getAttribute("aria-invalid")).toBeNull();
  });

  it("steps with the arrow keys and stops at the limits", () => {
    const { onChange, input } = setup(200);
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(onChange).toHaveBeenLastCalledWith(195);
    fireEvent.keyDown(input, { key: "ArrowDown", shiftKey: true });
    expect(onChange).toHaveBeenLastCalledWith(145);
    expect(input.getAttribute("aria-valuemin")).toBe("10");
    expect(input.getAttribute("aria-valuemax")).toBe("200");
  });

  it("does not emit onChange on untouched blur or Enter even when value rounds differently", () => {
    const onChange = vi.fn();
    renderWith(<NumberField id="rc_lo" label="RC 하한" value={19.6} onChange={onChange} min={20} max={200} step={5} unit="Hz" />);
    const input = screen.getByRole("spinbutton", { name: "RC 하한" }) as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.blur(input);
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onChange).not.toHaveBeenCalled();
  });

  it("never raises a below-min legacy value on ArrowDown and never lowers an above-max value on ArrowUp", () => {
    expect(stepNumber(15, -5, 20, 200, 0)).toBe(15);
    expect(stepNumber(19, -5, 20, 200, 0)).toBe(19);
    expect(stepNumber(10, -5, 20, 200, 0)).toBe(10);
    expect(stepNumber(250, 5, 20, 200, 0)).toBe(250);
    expect(stepNumber(15, 5, 20, 200, 0)).toBe(20);

    const onChange = vi.fn();
    renderWith(<NumberField id="rc_lo" label="RC 하한" value={15} onChange={onChange} min={20} max={200} step={5} unit="Hz" />);
    const input = screen.getByRole("spinbutton", { name: "RC 하한" }) as HTMLInputElement;
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(onChange).not.toHaveBeenCalled();
    expect(input.value).toBe("15");
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(onChange).toHaveBeenCalledWith(20);
  });

  it("snaps an arrow-stepped draft back to the stored value on rejection and does not resend on blur", () => {
    const onChange = vi.fn();
    let setProps!: (next: { rejected?: string; rejectionToken?: unknown }) => void;
    function Harness() {
      const [extra, setExtra] = useState<{ rejected?: string; rejectionToken?: unknown }>({});
      setProps = setExtra;
      return <NumberField id="rc_lo" label="RC 하한" value={95} onChange={onChange} min={20} max={200} step={5} unit="Hz" {...extra} />;
    }
    renderWith(<Harness />);
    const input = screen.getByRole("spinbutton", { name: "RC 하한" }) as HTMLInputElement;
    // First ArrowUp -> 100, rejected by service with a new rejection token.
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenLastCalledWith(100);
    act(() => setProps({ rejected: "상한 100 Hz보다 낮은 값을 넣으십시오.", rejectionToken: { id: 1 } }));
    expect(input.value).toBe("95");
    // Second identical ArrowUp -> 100, rejected again with the same message text but new token.
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(onChange).toHaveBeenCalledTimes(2);
    act(() => setProps({ rejected: "상한 100 Hz보다 낮은 값을 넣으십시오.", rejectionToken: { id: 2 } }));
    expect(input.value).toBe("95");
    // Blurring must not resend the rejected value.
    fireEvent.blur(input);
    expect(onChange).toHaveBeenCalledTimes(2);
    // Clearing rejection after upper limit is raised keeps the stored value 95.
    act(() => setProps({ rejectionToken: null }));
    expect(input.value).toBe("95");
  });
});

describe("number field while the stored value lags behind the keys", () => {
  afterEach(() => vi.useRealTimers());

  /** A field whose host stores each value `lag` ms after the previous one, as `store` keeps it. */
  function setup(lag: number, store: (value: number) => number = (value) => value) {
    vi.useFakeTimers();
    const sent: number[] = [];
    let external!: (value: number) => void;
    function Host() {
      const [value, setValue] = useState(80);
      external = setValue;
      const queue = useRef(Promise.resolve());
      const onChange = (next: number) => {
        sent.push(next);
        queue.current = queue.current.then(() => new Promise<void>((done) => setTimeout(() => {
          setValue(store(next));
          done();
        }, lag)));
      };
      return <NumberField id="xo" label="XO" value={value} onChange={onChange} min={40} max={200} step={5} unit="Hz" />;
    }
    renderWith(<Host />);
    const input = screen.getByRole("spinbutton") as HTMLInputElement;
    const wait = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
    return { sent, input, wait, external: (value: number) => act(() => external(value)) };
  }

  it("takes ten steps for ten held keys", async () => {
    const { sent, input, wait } = setup(80);
    for (let i = 0; i < 10; i++) {
      fireEvent.keyDown(input, { key: "ArrowUp" });
      await wait(33);
    }
    await wait(2000);
    expect(sent).toEqual([85, 90, 95, 100, 105, 110, 115, 120, 125, 130]);
    expect(input.value).toBe("130");
  });

  it.each(["Enter", "blur"])("keeps the outstanding step across an untouched %s", async (event) => {
    const { sent, input, wait } = setup(80);
    fireEvent.focus(input);
    fireEvent.keyDown(input, { key: "ArrowUp" });
    if (event === "Enter") fireEvent.keyDown(input, { key: "Enter" });
    else {
      fireEvent.blur(input);
      fireEvent.focus(input);
    }
    expect(input.value).toBe("85");
    expect(sent).toEqual([85]);

    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(sent).toEqual([85, 90]);
    await wait(80);
    expect(input.getAttribute("aria-valuenow")).toBe("85");
    expect(input.value).toBe("90");
    await wait(80);
    expect(input.getAttribute("aria-valuenow")).toBe("90");
  });

  it("does not repeat a step to the upper limit before its reply", async () => {
    const { sent, input, wait } = setup(80);
    fireEvent.keyDown(input, { key: "ArrowUp", shiftKey: true });
    fireEvent.keyDown(input, { key: "ArrowUp", shiftKey: true });
    fireEvent.keyDown(input, { key: "ArrowUp", shiftKey: true });
    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(sent).toEqual([130, 180, 200]);
    expect(input.value).toBe("200");
    await wait(240);
    expect(input.getAttribute("aria-valuenow")).toBe("200");
  });

  it("goes back a step before the first one is stored, by key or by typing", async () => {
    const { sent, input, wait } = setup(50);
    fireEvent.keyDown(input, { key: "ArrowUp" });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    await wait(500);
    expect(sent).toEqual([85, 80]);
    expect(input.value).toBe("80");
    fireEvent.keyDown(input, { key: "ArrowUp" });
    fireEvent.change(input, { target: { value: "80" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await wait(500);
    expect(sent).toEqual([85, 80, 85, 80]);
    expect(input.value).toBe("80");
  });

  it("still shows a clamped value and an outside change", async () => {
    const { input, wait, external } = setup(50, (value) => Math.min(value, 88));
    fireEvent.keyDown(input, { key: "ArrowUp" });
    fireEvent.keyDown(input, { key: "ArrowUp" });
    await wait(500);
    expect(input.value).toBe("88");
    external(60);
    expect(input.value).toBe("60");
  });
});
