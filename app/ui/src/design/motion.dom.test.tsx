// @vitest-environment happy-dom
// A list rises in on its first visit and not again.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vitest";
import { useFirstVisit } from "./motion";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("useFirstVisit", () => {
  it("is true for the whole first visit and false on the next", () => {
    const seen: boolean[] = [];
    const List = () => {
      seen.push(useFirstVisit("meetings"));
      return null;
    };
    const visit = () => {
      const root = createRoot(document.createElement("div"));
      act(() => root.render(<List />));
      act(() => root.render(<List />));
      act(() => root.unmount());
    };
    visit();
    visit();
    expect(seen).toEqual([true, true, false, false]);
  });
});
