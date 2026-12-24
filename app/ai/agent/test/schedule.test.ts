// t6-26: schedule_job's `every`. The forms (shared with the core through schedule-every.json), the
// phrasings the sidecar turns into a form, and the gate's check before anything reaches the user:
// "30 minutes" must not be refused after a yes and then asked again as "30m".
import { afterEach, describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { canonicalEvery, suggestEvery, EVERY_FORMS } from "../src/schedule.ts";
import { precheck } from "../src/gate.ts";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse } from "./stub-anthropic.ts";

const cases = JSON.parse(readFileSync(join(import.meta.dirname, "schedule-every.json"), "utf8")) as {
  canonical: [string, string][];
  invalid: string[];
  phrasings: [string, string][];
  unclear: string[];
};
const W = (t: string) => `mcp__whisper__${t}`;
const noBlocks = async () => undefined;

describe("the forms every takes", () => {
  it.each(cases.canonical)("%j is the form %j", (input, form) => {
    expect(canonicalEvery(input)).toBe(form);
  });
  it.each(cases.invalid)("%j is not a form", (input) => {
    expect(canonicalEvery(input)).toBeUndefined();
  });
  it("a form is its own suggestion", () => {
    for (const [input, form] of cases.canonical) expect(suggestEvery(input)).toBe(form);
  });
});

describe("phrasings turned into a form", () => {
  it.each(cases.phrasings)("%j suggests %j", (phrase, form) => {
    expect(suggestEvery(phrase)).toBe(form);
    expect(canonicalEvery(form)).toBe(form);
  });
  it.each(cases.unclear)("%j suggests nothing", (phrase) => {
    expect(suggestEvery(phrase)).toBeUndefined();
  });
});

describe("the gate checks every before asking", () => {
  it("a form goes on to be asked", async () => {
    expect(await precheck(W("schedule_job"), { text: "check mail", every: "weekdays@07:00" }, noBlocks)).toBeUndefined();
  });
  it("a phrasing is sent back with the form to use", async () => {
    const why = await precheck(W("schedule_job"), { text: "check mail", every: "every weekday at 7am" }, noBlocks);
    expect(why).toContain('every: "weekdays@07:00"');
  });
  it("anything else is sent back with the forms", async () => {
    const why = await precheck(W("schedule_job"), { text: "check mail", every: "sometimes" }, noBlocks);
    expect(why).toContain(EVERY_FORMS);
  });
  it("a job with no text is sent back too", async () => {
    expect(await precheck(W("schedule_job"), { text: " ", every: "1d" }, noBlocks)).toMatch(/text/);
  });
});

describe("one approval for one schedule", () => {
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done.catch(() => {});
    await w?.close();
    sc = undefined;
    w = undefined;
  });

  it('"30 minutes" never reaches the user; the "30m" retry is asked once', async () => {
    w = await world([
      toolUse(W("schedule_job"), { text: "stretch", every: "30 minutes" }),
      toolUse(W("schedule_job"), { text: "stretch", every: "30m" }),
      text("Scheduled."),
    ]);
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ type: "job", id: "j1", text: "remind me to stretch every 30 minutes", shortcuts: [] });
    const req = await sc.waitFor(isType("approval_request"));
    expect((req.input as Msg).every).toBe("30m");
    const firstResult = JSON.stringify(w.stub.turns.at(-1)?.messages);
    expect(firstResult).toContain("30m");
    expect(sc.lines.filter((m) => m.type === "approval_request")).toHaveLength(1);
  }, 60_000);
});
