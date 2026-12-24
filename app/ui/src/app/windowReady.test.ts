// A-a: the UI tells the core once that the main window's page is built, so the core shows it only then.
import { describe, expect, test, vi } from "vitest";
import { makeReadySignal } from "./windowReady";

describe("makeReadySignal", () => {
  test("says it's ready at once, when called after the first render has committed, and only once", () => {
    const call = vi.fn(() => Promise.resolve());
    const signal = makeReadySignal(call);
    expect(call).not.toHaveBeenCalled();
    signal();
    expect(call).toHaveBeenCalledTimes(1);
    // React's StrictMode runs the effect twice in dev; the core still hears it once.
    signal();
    expect(call).toHaveBeenCalledTimes(1);
  });

  test("a failed call is swallowed: the core's own fallback shows the window", async () => {
    const call = vi.fn(() => Promise.reject(new Error("no such command")));
    expect(() => makeReadySignal(call)()).not.toThrow();
    await Promise.resolve();
    expect(call).toHaveBeenCalledTimes(1);
  });
});
