// @vitest-environment happy-dom
// The keys of a modal dialog once the focus has fallen to the page: its text
// was clicked, or its focused button turned off (busy).
import { act, cleanup, fireEvent } from "@testing-library/react";
import { useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { renderWith } from "../test/render";
import { ConfirmDialog, Dialog } from "./Dialog";

afterEach(cleanup);
const blur = () => act(() => { (document.activeElement as HTMLElement | null)?.blur(); expect(document.activeElement).toBe(document.body); });

it("closes on Escape and keeps Tab inside", () => {
  const onClose = vi.fn();
  const behind = vi.fn();
  window.addEventListener("keydown", behind);
  try {
    renderWith(<><button type="button">behind</button><Dialog open onClose={onClose} title="Open" footer={<button type="button" data-ui="last">OK</button>} /></>);
    const buttons = [...document.querySelectorAll<HTMLElement>('[role="dialog"] button')];
    blur();
    expect(fireEvent.keyDown(document.body, { key: "Tab" })).toBe(false);
    expect(document.activeElement).toBe(buttons[0]);
    blur();
    expect(fireEvent.keyDown(document.body, { key: "Tab", shiftKey: true })).toBe(false);
    expect(document.activeElement).toBe(buttons.at(-1));
    blur();
    behind.mockClear();
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
    expect(behind).not.toHaveBeenCalled();
  } finally { window.removeEventListener("keydown", behind); }
});

it("gives the keys to the dialog drawn over the others, one at a time", () => {
  const closed: string[] = [];
  let show!: (open: string[]) => void;
  function Dialogs() {
    const [open, setOpen] = useState<string[]>([]);
    show = (next) => act(() => setOpen(next));
    return (
      <>
        <Dialog open={open.includes("notice")} above onClose={() => closed.push("notice")} title="Notice" />
        <Dialog open={open.includes("project")} onClose={() => closed.push("project")} title="Project" />
        <ConfirmDialog open={open.includes("confirm")} onClose={() => closed.push("confirm")} onConfirm={() => {}} title="Clear" body="" confirmLabel="Clear" />
      </>
    );
  }
  const escape = () => { blur(); fireEvent.keyDown(document.body, { key: "Escape" }); };
  renderWith(<Dialogs />);
  // The confirm opens first and is drawn under the project dialog, in the order they opened.
  show(["confirm"]);
  show(["confirm", "project"]);
  show(["confirm", "project", "notice"]);
  escape();
  expect(closed).toEqual(["notice"]);
  show(["confirm", "project"]);
  escape();
  expect(closed).toEqual(["notice", "project"]);
  show(["confirm"]);
  escape();
  expect(closed).toEqual(["notice", "project", "confirm"]);
  show([]);
  escape();
  expect(closed).toHaveLength(3);
});
