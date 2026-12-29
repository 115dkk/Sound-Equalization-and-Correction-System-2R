// @vitest-environment happy-dom
import { act, cleanup, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { renderWith } from "../test/render";
import { useToast } from "./Toast";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function ToastTrigger() {
  const toast = useToast();
  return <button type="button" onClick={() => {
    toast.show({ message: "First warning", tone: "danger", duration: 0 });
    toast.show({ message: "Old result" });
    toast.show({ message: "Saved", duration: 1000 });
    toast.show({ message: "Second warning", tone: "warning", duration: 0 });
    toast.show({ message: "Exported" });
    toast.show({ message: "Copied" });
  }}>Show toasts</button>;
}

it("keeps warnings until dismissed, alongside only the three latest timed toasts", () => {
  vi.useFakeTimers();
  renderWith(<ToastTrigger />);
  fireEvent.click(screen.getByRole("button", { name: "Show toasts" }));
  const messages = () => screen.getAllByRole("listitem").map((item) => item.querySelector("p")?.textContent);
  expect(messages()).toEqual(["First warning", "Saved", "Second warning", "Exported", "Copied"]);

  act(() => { vi.advanceTimersByTime(5000); });
  expect(messages()).toEqual(["First warning", "Second warning"]);
  fireEvent.click(within(screen.getAllByRole("listitem")[0]!).getByRole("button"));
  expect(messages()).toEqual(["Second warning"]);
});
