// vc-hunt-L22: in Windows High Contrast the fills go, so the current step's dot and the practice
// take's "now" mark take a system colour; and a first-run pill that runs out of room ends its words
// with an ellipsis instead of cutting them off.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "vitest";

const read = (name: string) => readFileSync(resolve(__dirname, name), "utf8").replace(/\r\n/g, "\n");
const css = read("firstrun.css").replace(/\/\*[\s\S]*?\*\//g, "");

/** The forced-colors blocks' rules. */
const forced = [...css.matchAll(/@media \(forced-colors: active\) \{((?:[^{}]*\{[^{}]*\})*)\s*\}/g)]
  .map((m) => m[1])
  .join("\n");
const rule = (text: string, selector: string) =>
  [...text.matchAll(/([^{}]+)\{([^{}]*)\}/g)].find((m) => m[1].trim() === selector)?.[2] ?? "";

test("High Contrast keeps the current step's dot and the take's now mark", () => {
  expect(rule(forced, '.fr-step[aria-current="step"] .fr-knot::after')).toMatch(/background:\s*Highlight/);
  const mark = rule(forced, '.fr-take li[data-state="now"] .fr-take-mark');
  expect(mark).toMatch(/background:\s*Highlight/);
  expect(mark).toMatch(/color:\s*HighlightText/);
});

test("a pill's words end with an ellipsis when there's no room", () => {
  const body = rule(css, ".fr-pill-text");
  expect(body).toMatch(/min-width:\s*0/);
  expect(body).toMatch(/overflow:\s*hidden/);
  expect(body).toMatch(/text-overflow:\s*ellipsis/);
  // Every pill's words carry it; the wake words stay whole.
  const screens = read("screens.tsx");
  const pills = [...screens.matchAll(/<div className="fr-pill">([\s\S]*?)<\/div>/g)].map((m) => m[1]);
  expect(pills).toHaveLength(4);
  for (const pill of pills) {
    const words = [...pill.matchAll(/<span([^>]*)>\{t\(/g)].map((m) => m[1]);
    expect(words.length).toBeGreaterThan(0);
    for (const attrs of words) expect(attrs).toMatch(/fr-pill-text|fr-ai-word/);
  }
});
