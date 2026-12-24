import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// Comments out first, so a word in one can't satisfy or break a check.
const css = readFileSync(new URL("./Overlay.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** Every rule as [selectors, body], top level and inside @media blocks alike. */
function rules(text: string): [string[], string][] {
  const out: [string[], string][] = [];
  for (const m of text.matchAll(/([^{}]+)\{([^{}]*)\}/g))
    out.push([m[1].split(",").map((s) => s.trim().replace(/\s+/g, " ")), m[2]]);
  return out;
}

const ALL = rules(css);
const FOCUS = ALL.filter(([sels]) => sels.some((s) => /:focus(-visible)?(?![-\w])/.test(s)));
/** The body of the rule whose selector list holds `selector`, in any order among the others. */
const bodyOf = (selector: string) => ALL.find(([sels]) => sels.includes(selector))?.[1] ?? "";
const INK_RING = /(^|;|\s)outline\s*:\s*2px\s+solid\s+var\(--w-ink\)\s*(;|$)/m;

// Component Library design pass P2, O1: Windows High Contrast (forced colors) drops box-shadows and
// backgrounds, so a focus mark made only of those vanishes there. An outline stays: forced colours
// paint it in the system colour (as in primitives.css, T9-01, and vf-65).
// d140: in normal mode the overlay's focus ring is a 2px outline in ink (5-DAYLIGHT section 0), not the
// faint 1px inset line the draft fix had (below AAA).
describe("the overlay's focus ring (d140, P2 O1)", () => {
  it("the draft being fixed shows the 2px ink ring when focused, whatever the selector order", () => {
    for (const s of [".wo-draft--edit:focus-visible", ".wo-draft--edit:focus"]) {
      expect(bodyOf(s), s).toMatch(INK_RING);
      // Focus is an outline, never a box-shadow (primitives.css): a shadow is gone in High Contrast.
      expect(bodyOf(s), s).not.toMatch(/box-shadow/);
    }
  });

  it("every focus rule in the overlay draws the 2px ink ring", () => {
    expect(FOCUS.length).toBeGreaterThan(0);
    for (const [sels, body] of FOCUS) expect(body, sels.join(", ")).toMatch(INK_RING);
  });

  it("no overlay rule removes the outline outright", () => {
    const removes = (body: string) =>
      /(^|;|\s)outline\s*:\s*(none|0(px)?)\s*(;|$)/m.test(body) ||
      /(^|;|\s)outline-style\s*:\s*none\s*(;|$)/m.test(body) ||
      /(^|;|\s)outline-width\s*:\s*0(px)?\s*(;|$)/m.test(body);
    // The checks themselves catch each form, so a pass here means something.
    for (const bad of ["outline: none;", "outline:0;", "outline: 0px", "outline-style: none;", "outline-width: 0;"])
      expect(removes(bad), bad).toBe(true);
    expect(ALL.filter(([, b]) => removes(b)).map(([s]) => s.join(", "))).toEqual([]);
  });
});
