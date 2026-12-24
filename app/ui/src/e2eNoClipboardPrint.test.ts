// vb-d241-M1 (d236, d241): a flow's output goes into a run log, and what is on the clipboard, or was pasted from it,
// may be the user's (a copy made mid-run). So a flow compares such a read on the spot and asserts on true or false
// only. Text checks only: no app is started and no clipboard is read.
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, test } from "vitest";

const FLOWS = resolve(__dirname, "..", "e2e-app", "flows");

/** Comments and imports blanked, string literals kept, line breaks kept so a line number still matches the file. */
function code(text: string): string {
  const blank = (s: string) => s.replace(/[^\n]/g, " ");
  return text
    .replace(
      /("(?:\\[\s\S]|[^"\\\n])*"|'(?:\\[\s\S]|[^'\\\n])*'|`(?:\\[\s\S]|[^`\\])*`)|\/\*[\s\S]*?\*\/|\/\/[^\n]*/g,
      (match: string, literal: string | undefined) => literal ?? blank(match),
    )
    .replace(/^import\b[^;]*;/gm, blank);
}

/** A read of the clipboard, or of what testtarget holds. */
const READ = /\breadClipboard\b|\.text\(\)/g;
/** The two forms that only give true or false: compared on the spot, or handed straight to a RegExp's test. */
const ON_THE_SPOT = /\(await (?:readClipboard|[\w$]+\.text)\(\)\)\s*[!=]==|\.test\(await [\w$]+\.text\(\)\)/g;

/** The reads that stay on the spot, and the line of every other one. */
function reads(text: string): { onTheSpot: number; elsewhere: number[] } {
  let onTheSpot = 0;
  const rest = code(text).replace(ON_THE_SPOT, (match) => {
    onTheSpot += 1;
    return match.replace(/[^\n]/g, " ");
  });
  const elsewhere = [...rest.matchAll(READ)].map((m) => rest.slice(0, m.index).split("\n").length);
  return { onTheSpot, elsewhere };
}

const flow = (name: string) => reads(readFileSync(join(FLOWS, name), "utf8"));

describe("vb-d241-M1: a failed flow prints nothing it read off the clipboard or testtarget", () => {
  test.each([
    'expect(await readClipboard()).toBe("x");',
    "await expect.poll(() => readClipboard()).toBe(draft);",
    "await expect.poll(() => a.text(), { timeout: 10_000 }).toBe(draft);",
    "const held = await a.text();",
    "expect(await a.text()).not.toMatch(LINE_BREAK);",
    "expect((await a.text()) === draft, `it holds ${await a.text()}`).toBe(true);",
  ])("the rule catches %s", (line) => {
    expect(reads(line).elsewhere).toEqual([1]);
  });

  test.each(["dictation.spec.ts", "wordsLearning.spec.ts"])("%s still has reads for the rule to look at", (name) => {
    expect(flow(name).onTheSpot).toBeGreaterThan(0);
  });

  test("no flow hands such a read to anything that could print it", () => {
    const found = readdirSync(FLOWS)
      .filter((name) => name.endsWith(".spec.ts"))
      .flatMap((name) => flow(name).elsewhere.map((line) => `${name}:${line}`));
    expect(found, found.join(" ")).toEqual([]);
  });
});
