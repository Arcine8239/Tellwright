// C3: a job that ends without success leaves its last page open, so the user can see where it stopped.
import { afterEach, describe, expect, it } from "vitest";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse, type Step } from "./stub-anthropic.ts";

const B = (t: string) => `mcp__browseros__${t}`;
const W = (t: string) => `mcp__whisper__${t}`;
const WIKI = "https://en.wikipedia.org/wiki/Main_Page";
const T = 180_000;
const job = { type: "job", id: "j1", text: "Open the Wikipedia main page", shortcuts: [] };

let w: World | undefined;
let sc: Sidecar | undefined;
afterEach(async () => {
  sc?.end();
  await sc?.done.catch(() => {});
  await w?.close();
  w = sc = undefined;
}, 30_000);

// The job opens tab 1 and then tab 2, and goes back to work on tab `last`.
const twoTabs = (last: number): Step[] => [
  toolUse(B("tabs"), { action: "new", url: WIKI, session: "S1" }),
  () => {
    w!.fb.page.openedText = "Opened page 2";
    return toolUse(B("tabs"), { action: "new", url: WIKI, session: "S1" });
  },
  // Going back to the first tab; the second is already the last one used.
  ...(last === 1 ? [toolUse(B("snapshot"), { page: 1, session: "S1" })] : []),
];
const closes = () => w!.fb.calls.filter((c) => c.tool === "tabs" && c.input.action === "close").map((c) => c.input.page);
const steps = () => sc!.lines.filter((m: Msg) => m.type === "step").map((m: Msg) => m.step as Record<string, any>);
const left = (page: number) => `Left tab ${page} open, so you can see where the job stopped`;
const settled = async (until: () => boolean) => {
  for (let i = 0; i < 100 && !until(); i++) await new Promise((r) => setTimeout(r, 50));
  await new Promise((r) => setTimeout(r, 200));
};
const run = async (script: Step[], core?: Parameters<typeof start>[0]["core"], more: Msg = {}) => {
  w = await world(script);
  w.fb.page.live = true;
  w.fb.page.openedText = "Opened page 1";
  sc = start({ env: w.env, dataDir: w.dataDir, core });
  sc.send({ ...job, ...more });
};

describe("the last page of a job that did not succeed", () => {
  it("success closes every tab the job opened", async () => {
    await run([...twoTabs(1), text("Done.")]);
    await sc!.waitFor(isType("done"));
    await settled(() => closes().length === 2);
    expect(closes()).toEqual([1, 2]);
  }, T);

  it.each([
    [1, 2],
    [2, 1],
  ])("a job that needs the user leaves the page it was on (%i) and closes the other (%i)", async (last, other) => {
    await run([...twoTabs(last), toolUse(W("end_job"), { ending: "needs_user", goal: "the page", needs: "choice", ask: "Which one?" }), text("Which one?")]);
    await sc!.waitFor(isType("done"));
    await settled(() => closes().length === 1);
    expect(closes()).toEqual([other]);
    expect(steps().map((s) => s.title)).toContain(left(last));
    expect(sc!.lines.filter((m) => m.type === "approval_request"), "end_job never asks").toEqual([]);
    // "info": it is no work done after a no, or the core would call a declined job done.
    expect(steps().find((s) => s.title === "Needs you")).toMatchObject({ kind: "tool", status: "info" });
  }, T);

  it("Stop leaves it", async () => {
    await run([...twoTabs(1), toolUse(W("cancel_schedule"), { id: 1 })]);
    await sc!.waitFor(isType("approval_request"));
    sc!.send({ type: "cancel", id: "j1" });
    await sc!.waitFor(isType("done"));
    await settled(() => closes().length === 1);
    expect(closes()).toEqual([2]);
    expect(steps().map((s) => s.title)).toContain(left(1));
  }, T);

  it("the user's no with nothing done after it leaves it, whatever the agent says", async () => {
    await run([...twoTabs(1), toolUse(W("cancel_schedule"), { id: 1 }), text("I left it.")], { approve: () => false });
    await sc!.waitFor(isType("done"));
    await settled(() => closes().length === 1);
    expect(closes()).toEqual([2]);
  }, T);

  it("work that succeeds after the no closes them all again", async () => {
    await run([...twoTabs(1), toolUse(W("cancel_schedule"), { id: 1 }), toolUse(W("now")), text("Done another way.")], { approve: () => false });
    await sc!.waitFor(isType("done"));
    await settled(() => closes().length === 2);
    expect(closes()).toEqual([1, 2]);
  }, T);

  it("an error leaves it", async () => {
    // A turn that costs more than the job has left: the run stops at the spending limit.
    await run([...twoTabs(1), { ...toolUse(W("now")), usage: { input_tokens: 5_000_000 } }, text("unreached")], undefined, { budget_usd: 1 });
    await sc!.waitFor(isType("error"));
    await settled(() => closes().length === 1);
    expect(closes()).toEqual([2]);
  }, T);

  it("the prompt says when to call it", async () => {
    const { systemPrompt } = await import("../src/prompt.ts");
    expect(systemPrompt([])).toContain('A last message without `end_job` means the job is done. If it isn\'t, for any reason, "I can\'t do that" included, call `end_job` just before your last message');
  });
});
