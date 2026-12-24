// @vitest-environment happy-dom
// vb-dfcard-L2: the overlay floats over other apps, so main.tsx blocks the webview's context menu
// (Reload, Save as, ...). The one exception is the words block a failed Copy shows (.wo-heard): there
// the native menu may offer Copy. Everywhere else it stays blocked.
import { afterEach, describe, expect, it } from "vitest";
import { allowContextMenu } from "./contextMenu";

afterEach(() => {
  document.body.innerHTML = "";
});

describe("allowContextMenu", () => {
  it("allows the words block itself", () => {
    const words = document.createElement("textarea");
    words.className = "wo-text wo-scroll wo-heard";
    document.body.appendChild(words);
    expect(allowContextMenu(words)).toBe(true);
  });

  it("allows a target inside the words block", () => {
    const words = document.createElement("div");
    words.className = "wo-heard";
    const inner = document.createElement("span");
    words.appendChild(inner);
    document.body.appendChild(words);
    expect(allowContextMenu(inner)).toBe(true);
  });

  it("blocks a plain overlay element, even on the error card next to the words", () => {
    const card = document.createElement("div");
    card.className = "w-glass wo-card wo-error";
    const text = document.createElement("p");
    text.className = "wo-text";
    const words = document.createElement("textarea");
    words.className = "wo-heard";
    card.append(text, words);
    document.body.appendChild(card);
    expect(allowContextMenu(card)).toBe(false);
    expect(allowContextMenu(text)).toBe(false);
    expect(allowContextMenu(document.body)).toBe(false);
  });

  it("blocks a target that is not an element, and no target", () => {
    expect(allowContextMenu(window)).toBe(false);
    expect(allowContextMenu(document)).toBe(false);
    expect(allowContextMenu(null)).toBe(false);
  });
});
