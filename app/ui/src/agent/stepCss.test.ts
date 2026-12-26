// A job's step is one row (what on the left,
// when on the right), and a waiting approval is a yellow card with the step's words as its headline.
// The row's styles were once deleted by an edit and every test stayed green.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (p: string) => readFileSync(new URL(p, import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const css = read("./agent.css");
const jobs = read("./Jobs.tsx");
const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => ({
  selectors: m[1].split(",").map((s) => s.trim()),
  body: m[2],
}));
const body = (selector: string) => rules.filter((r) => r.selectors.includes(selector)).map((r) => r.body).join("\n");

describe("a step's row", () => {
  it("every part the row draws has a style", () => {
    const parts = new Set(jobs.match(/aj-step__(?:head|body|title|meta|at|icon|n)\b/g));
    expect(parts.size).toBeGreaterThan(3);
    for (const part of parts) expect(body(`.${part}`), part).not.toBe("");
  });

  it("is one row: what it did, then the time at the end in mono", () => {
    expect(body(".aj-step__head")).toMatch(/display:\s*flex/);
    expect(body(".aj-step__at")).toContain("var(--w-font-mono)");
    expect(body(".aj-step__at")).toMatch(/margin-inline-start:\s*auto/);
  });

  it("has no number: the line gives the order", () => {
    expect(jobs).not.toContain("aj-step__n");
  });

  it("shows the model and durations only on hover, focus or when opened", () => {
    expect(body(".aj-step__meta")).toMatch(/opacity:\s*0/);
    for (const s of [".aj-step:hover .aj-step__meta", ".aj-step:focus-within .aj-step__meta", '.aj-step:has([aria-expanded="true"]) .aj-step__meta'])
      expect(body(s), s).toMatch(/opacity:\s*1/);
  });
});

describe("a waiting approval", () => {
  it("is the step itself as a yellow card with ink words, not a box inside it", () => {
    const card = body(".aj-step:has(> .aj-step__ask)");
    expect(card).toContain("background: var(--w-area-fill)");
    expect(card).toContain("color: var(--w-on-area)");
    // Deny and Allow stay ink on yellow in the dark theme, where the action colour is yellow.
    expect(card).toContain("--w-action: var(--w-on-area)");
    expect(body(".aj-step:has(> .aj-step__ask) .aj-step__title")).toContain("var(--w-text-title-s)");
    expect(body(".aj-step__ask .agent-request")).toMatch(/border:\s*0/);
    expect(body(".aj-step__ask")).not.toMatch(/border|radius|warning/);
  });
});

describe("the status line", () => {
  // A span is inline: without a box of its own the line breaks away and stretches over the words.
  it("is a short stroke beside the words", () => {
    expect(body(".agent-status__line")).toMatch(/display:\s*inline-block/);
    expect(body(".agent-status__line")).toContain("width: 28px");
    expect(body(".agent-status__text")).toContain("text-indent: -36px");
  });
});

// Seen on the captures.
describe("on screen", () => {
  it("a hidden duration leaves no gap before the tick", () => {
    expect(body(".aj-step__meta")).toMatch(/order:\s*1/);
  });
  it("an empty list reads from the left, not as a centred grey paragraph", () => {
    expect(body(".agent-panel .w-empty")).toMatch(/justify-items:\s*start/);
    expect(body(".agent-panel .w-empty")).toMatch(/text-align:\s*start/);
  });
  it("Stop all is the head's action, at its end", () => {
    expect(body(".agent-panel__head > .agent-stop")).toContain("grid-column: 2");
  });
});

describe("the agent's line in the quick select", () => {
  it("wraps to three lines rather than being cut to one", () => {
    expect(body(".agent-quick__step")).not.toContain("nowrap");
    expect(body(".agent-quick__words")).toContain("-webkit-line-clamp: 3");
  });
});

describe("the agent's latest line at the top of a job and in a chat", () => {
  it("keeps the lines of a plan, and is cut after six", () => {
    expect(body(".aj-now")).toContain("white-space: pre-line");
    expect(body(".aj-now")).toContain("-webkit-line-clamp: 6");
  });
});
