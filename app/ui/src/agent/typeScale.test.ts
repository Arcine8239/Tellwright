// CL-DES (design pass item 9, cross-screen finding 8): the Agent page set about 60 font sizes by hand,
// off the app's type scale (12.5px x7, 13.5px x4, 11.5, 15, 15.5, 20). Every size in agent.css now
// comes from a --w-text-* token (tokens.css: 11/12/13/14/16/18/22...), so Agent reads like every
// other page and a scale change reaches it.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const css = readFileSync(resolve(__dirname, "agent.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const tokens = readFileSync(resolve(__dirname, "../design/tokens.css"), "utf8");
const TOKENS = new Set([...tokens.matchAll(/(--w-text-[a-z-]+):/g)].map((m) => m[1]));

/** Every declaration as "selector { prop: value }", top level and inside @media alike. */
function declarations(prop: RegExp): string[] {
  const out: string[] = [];
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const sel = m[1].trim().replace(/\s+/g, " ");
    for (const d of m[2].split(";")) {
      const [k, ...v] = d.split(":");
      if (prop.test(k?.trim() ?? "")) out.push(`${sel} { ${k.trim()}: ${v.join(":").trim()} }`);
    }
  }
  return out;
}

describe("Agent's type scale is the app's (CL-DES, cross-screen 8)", () => {
  // Inline code keeps the design system's mono step, 0.92em of the text around it (primitives.css .w-mono).
  const MONO = /^\.aj-md code, \.aj-row__headline code \{ font-size: 0\.92em }$/;

  it("no font-size in agent.css is a literal: each is a --w-text token", () => {
    const sizes = declarations(/^font-size$/);
    expect(sizes.length).toBeGreaterThan(30);
    const bad = sizes.filter((d) => !/font-size: var\(--w-text-[a-z-]+\) }$/.test(d) && !MONO.test(d));
    expect(bad).toEqual([]);
  });

  it("no font shorthand in agent.css carries a literal size", () => {
    const bad = declarations(/^font$/).filter((d) => !/font: inherit }$/.test(d) && !/var\(--w-text-[a-z-]+\)/.test(d));
    expect(bad).toEqual([]);
  });

  it("every token agent.css names exists in tokens.css", () => {
    const used = new Set([...css.matchAll(/var\((--w-text-[a-z-]+)\)/g)].map((m) => m[1]));
    expect(used.size).toBeGreaterThan(3);
    expect([...used].filter((t) => !TOKENS.has(t))).toEqual([]);
  });
});
