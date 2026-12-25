// @vitest-environment happy-dom
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, expect, it } from "vitest";
import { App } from "./App";
import { createMockService } from "./ipc/mock";
import { installFakeCanvas } from "./test/canvas";

beforeAll(() => installFakeCanvas());
afterEach(cleanup);
const ui = (id: string) => document.querySelector<HTMLElement>(`[data-ui="${id}"]`);

it("opens the mic meter with Ctrl+M only: not with ⌘M, which minimises the window on macOS, nor under a dialog", async () => {
  const mock = createMockService({ tickMs: 0 });
  const rendered = render(<App ipc={mock} />);
  const key = { key: "m", code: "KeyM" };
  try {
    await waitFor(() => expect(ui("frame.rail.connect")).not.toBeNull(), { timeout: 8000 });
    // fireEvent answers false once the event's default is prevented.
    expect(fireEvent.keyDown(window, { ...key, metaKey: true })).toBe(true);
    expect(ui("app.mic")).toBeNull();
    fireEvent.keyDown(window, { key: "o", code: "KeyO", ctrlKey: true });
    await waitFor(() => expect(document.querySelector('[role="dialog"][aria-modal="true"]')).not.toBeNull());
    fireEvent.keyDown(window, { ...key, ctrlKey: true });
    expect(ui("app.mic")).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await waitFor(() => expect(document.querySelector('[role="dialog"][aria-modal="true"]')).toBeNull());
    fireEvent.keyDown(window, { ...key, ctrlKey: true });
    await waitFor(() => expect(ui("app.mic")).not.toBeNull());
  } finally { rendered.unmount(); mock.dispose(); }
});
