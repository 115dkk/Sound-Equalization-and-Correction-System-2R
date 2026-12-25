// @vitest-environment happy-dom
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, expect, it } from "vitest";
import { App } from "./App";
import { translate } from "./i18n";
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

it("shows a persistent toast when REW stop or cancel fails, and shows it again on a repeat failure", async () => {
  const mock = createMockService({ tickMs: 0 });
  const rendered = render(<App ipc={mock} initialPrefs={{ locale: "ko", theme: "light", accent: "default" }} />);
  try {
    await waitFor(() => expect(ui("frame.rail.connect")).not.toBeNull(), { timeout: 8000 });
    mock.events.emit({ event: "log", job: 99, code: "level_play_end", params: { role: "L", outcome: "failed", reason: "stop", detail: "timeout" } });
    await waitFor(() => expect(ui("rew.failed.stop")).not.toBeNull());
    expect(ui("rew.failed.stop")?.textContent).toContain(translate("ko", "error.rew_failed.stop"));
    expect(ui("rew.failed.stop")?.textContent).toContain(translate("ko", "error.rew_failed.stop.next"));
    expect(ui("app.error")).toBeNull();
    // Dismissing and receiving the same failure again must re-open the toast.
    fireEvent.click(ui("rew.failed.stop")!.querySelector<HTMLButtonElement>(".ui-toast__close")!);
    await waitFor(() => expect(ui("rew.failed.stop")).toBeNull());
    mock.events.emit({ event: "log", job: 99, code: "level_play_end", params: { role: "L", outcome: "failed", reason: "stop", detail: "timeout" } });
    await waitFor(() => expect(ui("rew.failed.stop")).not.toBeNull());
    // Sweep cancel failure replaces it with the cancel copy.
    mock.events.emit({ event: "log", job: 100, code: "measurement_cancel_failed", params: { role: "L", detail: "timeout" } });
    await waitFor(() => expect(ui("rew.failed.cancel")).not.toBeNull());
    expect(ui("rew.failed.cancel")?.textContent).toContain(translate("ko", "error.rew_failed.cancel"));
    expect(ui("rew.failed.cancel")?.textContent).toContain(translate("ko", "error.rew_failed.cancel.next"));
  } finally { rendered.unmount(); mock.dispose(); }
});
