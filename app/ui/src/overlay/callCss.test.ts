// d264 zoom-5 (CL 1.7): the call card's CSS keeps its promises: logical properties only (right-to-left), a rule for
// forced colours, and no motion under reduced motion. The pixel capture (light and dark) is the main lane's.
import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";

const css = readFileSync(new URL("./Overlay.css", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const start = css.indexOf("d264 zoom-5, the call card");
const block = css.slice(start);

describe("the call card's CSS", () => {
  test("is there", () => {
    expect(start).toBeGreaterThan(0);
  });

  test("uses logical properties only: nothing is pinned to the left or the right", () => {
    const physical = block.match(/(^|[\s;{])(left|right|margin-left|margin-right|padding-left|padding-right|border-left|border-right)\s*:/gm) ?? [];
    // The one allowed use resets the stack's centring (left: auto) before the logical inset takes over.
    expect(physical.map((p) => p.trim())).toEqual(["left:"]);
    expect(block).toMatch(/left:\s*auto;/);
    expect(block).not.toMatch(/text-align:\s*(left|right)/);
  });

  test("sits bottom-right (the end) 24 px in, 360 px wide, never top or bottom centre", () => {
    expect(block).toMatch(/inset-inline-end:\s*24px/);
    expect(block).toMatch(/bottom:\s*24px/);
    expect(block).toMatch(/min\(360px/);
  });

  test("has a forced-colours rule: a CanvasText border, a Highlight primary, a ButtonText hairline", () => {
    const forced = block.slice(block.indexOf("@media (forced-colors: active)"));
    expect(forced).toContain("CanvasText");
    expect(forced).toContain("Highlight");
    expect(forced).toContain("ButtonText");
  });

  test("moves nothing under reduced motion: the hairline stops and drops to half, the dot stops pulsing", () => {
    const reduced = block.slice(block.indexOf("@media (prefers-reduced-motion: reduce)"), block.indexOf("@media (forced-colors"));
    expect(reduced).toMatch(/\.wo-call-hairline\s*{\s*animation:\s*none/);
    expect(reduced).toMatch(/\[data-half\]\s*{\s*transform:\s*scaleX\(0\.5\)/);
    expect(reduced).toMatch(/\.wo-call-dot\s*{\s*animation:\s*none/);
  });

  test("keeps every button a 44 px target", () => {
    expect(block).toMatch(/min-block-size:\s*44px/);
  });
});
