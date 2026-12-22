// @vitest-environment happy-dom
// Rows to choose (audit #266 TD-422): a column can hold the row's own button,
// which says that the row can be chosen and takes the keyboard; without one
// the row answers to the pointer alone.
import { fireEvent, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { renderWith } from "../test/render";
import { DataTable, type Column } from "./Table";

type Row = { role: string; share: number };
const rows: Row[] = [{ role: "L", share: 91 }, { role: "R", share: 88 }];
const columns = (select: boolean): Column<Row>[] => [
  { key: "role", header: "채널", cell: (row) => <strong>{row.role}</strong>, ...(select ? { select } : {}) },
  { key: "share", header: "±1 dB", numeric: true, cell: (row) => row.share },
];

function setup(select: boolean, onSelect?: (row: Row) => void) {
  renderWith(<DataTable caption="점수표" columns={columns(select)} groups={[{ id: "all", label: "", rows }]} rowKey={(row) => row.role} selectedKey="R" {...(onSelect ? { onSelect } : {})} />);
  return (role: string) => document.querySelector<HTMLElement>(`[data-row="${role}"]`)!;
}

describe("rows to choose", () => {
  it("puts one button in each row, named by its cell, that chooses the row and says which is chosen", () => {
    const onSelect = vi.fn();
    const row = setup(true, onSelect);
    for (const { role } of rows) expect(within(row(role)).getAllByRole("button")).toHaveLength(1);
    const left = screen.getByRole("button", { name: "L" });
    const right = screen.getByRole("button", { name: "R" });
    expect(left.getAttribute("aria-current")).toBeNull();
    expect(right.getAttribute("aria-current")).toBe("true");
    // Enter and Space press a native button; the browser turns both into this click.
    expect(left.tagName).toBe("BUTTON");
    left.focus();
    expect(document.activeElement).toBe(left);
    fireEvent.click(left);
    expect(onSelect).toHaveBeenCalledExactlyOnceWith(rows[0]);
    // The rest of the row stays a target for the pointer, and not a second stop for the keyboard.
    fireEvent.click(within(row("R")).getByText("88"));
    expect(onSelect).toHaveBeenLastCalledWith(rows[1]);
    expect(row("L").hasAttribute("tabindex")).toBe(false);
  });

  it("without a button column the row answers to the pointer alone and still says which is chosen", () => {
    const onSelect = vi.fn();
    const row = setup(false, onSelect);
    expect(screen.queryByRole("button")).toBeNull();
    expect(row("L").hasAttribute("tabindex")).toBe(false);
    expect(row("R").getAttribute("aria-current")).toBe("true");
    fireEvent.click(row("L"));
    expect(onSelect).toHaveBeenCalledExactlyOnceWith(rows[0]);
  });

  it("draws no button in a table whose rows cannot be chosen now", () => {
    const row = setup(true);
    expect(screen.queryByRole("button")).toBeNull();
    expect(row("R").getAttribute("aria-current")).toBeNull();
  });
});
