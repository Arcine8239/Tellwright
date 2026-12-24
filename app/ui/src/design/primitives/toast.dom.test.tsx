// @vitest-environment happy-dom
// chat-4: the small Toast (a deleted chat, with Undo). A polite status that stays long enough to use:
// the clock stops while the pointer is over it or focus is inside it (WCAG 2.2.1), Esc closes it, and
// it never takes focus by itself.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { Toast } from "./Toast";

let root: Root;
let el: HTMLDivElement;
beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});
beforeEach(() => {
  vi.useFakeTimers();
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
  vi.useRealTimers();
});

const toast = () => el.querySelector('[role="status"]') as HTMLElement | null;
const tick = (ms: number) => act(() => void vi.advanceTimersByTime(ms));

describe("Toast", () => {
  it("is a polite status with its message and its one action, and holds no focus", () => {
    act(() => root.render(<Toast message="Chat deleted." actionLabel="Undo" onAction={() => {}} onDismiss={() => {}} />));
    expect(toast()?.textContent).toContain("Chat deleted.");
    expect(toast()?.getAttribute("aria-live")).toBeNull();
    expect(document.activeElement).toBe(document.body);
    expect([...el.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Undo"]);
  });

  it("the action runs once and closes the toast", () => {
    const onAction = vi.fn();
    const onDismiss = vi.fn();
    act(() => root.render(<Toast message="m" actionLabel="Undo" onAction={onAction} onDismiss={onDismiss} />));
    act(() => (el.querySelector("button") as HTMLButtonElement).click());
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("closes itself after its time, and not a moment before", () => {
    const onDismiss = vi.fn();
    act(() => root.render(<Toast message="m" durationMs={30_000} onDismiss={onDismiss} />));
    tick(29_999);
    expect(onDismiss).not.toHaveBeenCalled();
    tick(2);
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("the clock stops while the pointer is over it and goes on with what was left", () => {
    const onDismiss = vi.fn();
    act(() => root.render(<Toast message="m" durationMs={1000} onDismiss={onDismiss} />));
    tick(600);
    act(() => void toast()!.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })));
    tick(5000);
    expect(onDismiss).not.toHaveBeenCalled();
    act(() => void toast()!.dispatchEvent(new MouseEvent("mouseout", { bubbles: true })));
    tick(399);
    expect(onDismiss).not.toHaveBeenCalled();
    tick(2);
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("the clock stops while focus is inside it", () => {
    const onDismiss = vi.fn();
    act(() => root.render(<Toast message="m" actionLabel="Undo" onAction={() => {}} durationMs={1000} onDismiss={onDismiss} />));
    act(() => (el.querySelector("button") as HTMLButtonElement).focus());
    tick(5000);
    expect(onDismiss).not.toHaveBeenCalled();
    act(() => (el.querySelector("button") as HTMLButtonElement).blur());
    tick(1001);
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("Esc closes it from inside", () => {
    const onDismiss = vi.fn();
    act(() => root.render(<Toast message="m" actionLabel="Undo" onAction={() => {}} onDismiss={onDismiss} />));
    const b = el.querySelector("button") as HTMLButtonElement;
    act(() => b.focus());
    act(() => void b.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("a close button appears when it is given its name", () => {
    const onDismiss = vi.fn();
    act(() => root.render(<Toast message="m" dismissLabel="Dismiss" onDismiss={onDismiss} />));
    const b = [...el.querySelectorAll("button")].find((x) => x.getAttribute("aria-label") === "Dismiss") as HTMLButtonElement;
    act(() => b.click());
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("a new message restarts the clock, so a second toast gets its whole time", () => {
    const onDismiss = vi.fn();
    act(() => root.render(<Toast key="a" message="a" durationMs={1000} onDismiss={onDismiss} />));
    tick(900);
    act(() => root.render(<Toast key="b" message="b" durationMs={1000} onDismiss={onDismiss} />));
    tick(900);
    expect(onDismiss).not.toHaveBeenCalled();
    tick(200);
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });
});
