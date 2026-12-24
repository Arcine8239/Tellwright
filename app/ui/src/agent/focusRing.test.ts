// t8-vf-65: in Windows High Contrast the system forces every border and box-shadow colour, so a focus shown
// only by a border colour or a shadow disappears. A focus rule that removes the outline must keep a
// transparent one instead: forced colours paint it as a visible ring. The banned pattern came back twice in
// later agent UI, so every outline removal in agent.css is checked here.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const css = readFileSync(resolve(__dirname, "agent.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** Every rule as [selector, body], top level and inside @media blocks alike. */
function rules(text: string): [string, string][] {
  const out: [string, string][] = [];
  for (const m of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) out.push([m[1].trim().replace(/\s+/g, " "), m[2]]);
  return out;
}

const ALL = rules(css);
const removesOutline = (body: string) => /(^|;|\s)outline\s*:\s*(none|0)\s*(;|$)/m.test(body);
const ringInForcedColors = (body: string) => /outline\s*:\s*\d+px\s+solid\s+transparent/.test(body);

/**
 * Outline removals that are fine. Focus moved there by code (a heading on open) needs no ring; a mouse
 * focus that isn't :focus-visible shows none by design; an input inside a box whose :focus-within rule
 * carries the ring for it.
 */
const ALLOWED = new Map([
  [".aj-detail__title:focus", "focus moved by code on open"],
  [".agent-request:focus:not(:focus-visible)", "mouse focus only"],
  [".aj-search input", "the ring is on .aj-search:focus-within"],
]);

const body = (selector: string) => ALL.find(([s]) => s === selector)?.[1] ?? "";

describe("agent focus rings survive Windows High Contrast (t8-vf-65)", () => {
  it("never removes an outline outside the allowed cases", () => {
    const removed = ALL.filter(([s, b]) => removesOutline(b) && !ALLOWED.has(s)).map(([s]) => s);
    expect(removed).toEqual([]);
  });

  it("the spend-cap input keeps a forced-colours ring", () => {
    expect(ringInForcedColors(body(".agent-spend__input:focus-visible"))).toBe(true);
  });

  it("the jobs search box carries the ring for its input", () => {
    expect(ringInForcedColors(body(".aj-search:focus-within"))).toBe(true);
  });

  it("every allowed case still exists, so the list can't go stale", () => {
    for (const s of ALLOWED.keys()) expect(ALL.some(([sel]) => sel === s), s).toBe(true);
  });
});
