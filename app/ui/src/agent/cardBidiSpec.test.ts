// vb-bl-cardbidi-L1 left the approval card's summary and detail at dir="ltr" (Panel.tsx), so a
// right-to-left text can't reorder what the user approves. The browser spec that guards the
// vf-62 and vf-79 behaviour still said dir="auto" (t8-vf-92/93's guards would fail at those lines).
// The spec can't run in the light lane; this reads both files and keeps them in step.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const read = (p: string) => readFileSync(resolve(__dirname, p), "utf8").replace(/\r\n/g, "\n");

describe("the approval card's direction, panel and browser spec", () => {
  const panel = read("Panel.tsx");
  const spec = read("../../e2e/agent.spec.ts");

  it("Panel.tsx keeps the summary and the detail left-to-right", () => {
    expect(panel).toMatch(/className="agent-request__summary" dir="ltr"/);
    expect(panel).toMatch(/agent-request__detail[\s\S]{0,80}dir="ltr"|dir="ltr"[\s\S]{0,120}agent-request__detail/);
  });

  it("agent.spec.ts expects what Panel.tsx renders", () => {
    const lines = spec.split("\n");
    const asked = lines
      .map((l, i) => ({ l, i: i + 1 }))
      .filter(({ l }) => /(summary|detail)\)\.toHaveAttribute\("dir"/.test(l));
    expect(asked.length).toBeGreaterThanOrEqual(2);
    expect(asked.filter(({ l }) => !l.includes('"ltr"')).map(({ l, i }) => `${i}: ${l.trim()}`)).toEqual([]);
  });
});
