// The style's name and who is listening are never a status, so they take the soft ink, as the draft's
// "Draft · Email style" does. In the dictation red they read as an error; red stays for errors and
// the recording dot. glass.test.ts measures the soft ink on the glass in both themes.
import { describe, expect, it } from "vitest";
import { source } from "../design/tokenContrast";

const css = source("overlay/Overlay.css");

describe("the style's name on the overlay", () => {
  it("is in the soft ink, with who is listening", () => {
    const rule = /\.wo-mode,\s*\.wo-who \{[^}]*\}/.exec(css)?.[0] ?? "";
    expect(rule).toMatch(/color: var\(--w-ink-soft\);/);
  });

  it("no words on the overlay are in the dictation red", () => {
    expect(css).not.toContain("--w-dictation-ink");
  });
});
