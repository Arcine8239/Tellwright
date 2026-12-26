// B+2, B+3: browser_status and past_jobs are free looks. What they return is data: it starts nothing and names
// no site.
import { afterEach, describe, expect, it } from "vitest";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse, type Step } from "./stub-anthropic.ts";

const W = (t: string) => `mcp__whisper__${t}`;
const T = 180_000;
const STATUS = { installed: true, running: true, neo_open: false, can_start: true };
const PAST = { jobs: [{ at: "2026-03-01T09:00:00Z", text: "open old.sample.test", status: "failed", reason: "The page did not load." }] };

let w: World | undefined;
let sc: Sidecar | undefined;
afterEach(async () => {
  sc?.end();
  await sc?.done.catch(() => {});
  await w?.close();
  w = sc = undefined;
}, 30_000);

const run = async (script: Step[]) => {
  w = await world(script);
  const tool = (m: Msg) =>
    m.tool === "browser_status" ? { ok: true, data: STATUS } : m.tool === "past_jobs" ? { ok: true, data: PAST } : { ok: true };
  sc = start({ env: w.env, dataDir: w.dataDir, core: { tool }, net: { resolve: async () => ["93.184.215.14"], head: async () => 200 } });
  sc.send({ type: "job", id: "j1", text: "why did my last job fail?", shortcuts: [] });
  await sc.waitFor(isType("done"));
};
const results = () =>
  w!.stub.turns.at(-1)!.messages.flatMap((m) => (Array.isArray(m.content) ? (m.content as { type?: string }[]) : []).filter((c) => c.type === "tool_result").map((c) => JSON.stringify(c)));
const titles = () => sc!.lines.filter((m) => m.type === "step").map((m) => (m.step as { title: string }).title);
const asked = () => sc!.lines.filter((m) => m.type === "approval_request");

describe("browser_status", () => {
  it("runs with no card and says whether BrowserOS answers", async () => {
    await run([toolUse(W("browser_status")), text("It is running.")]);
    expect(asked()).toEqual([]);
    expect(results()[0]).toContain(JSON.stringify(JSON.stringify({ ...STATUS, answering: true })).slice(1, -1));
    expect(titles()).toContain("Checked the browser");
  }, T);

  it("says when BrowserOS does not answer", async () => {
    await run([
      async () => {
        await w!.fb.close();
        return toolUse(W("browser_status"));
      },
      text("It is closed."),
    ]);
    expect(results()[0]).toContain('\\"answering\\":false');
  }, T);
});

describe("past_jobs", () => {
  it("runs with no card, and a site it names is not one the user gave", async () => {
    await run([toolUse(W("past_jobs")), toolUse(W("check_address"), { address: "old.sample.test" }), text("It failed to load.")]);
    expect(asked()).toEqual([]);
    expect(results()[0]).toContain("The page did not load.");
    expect(results()[1]).toContain("Only an address the user gave");
    expect(titles()).toContain("Looked at your recent jobs");
  }, T);
});
