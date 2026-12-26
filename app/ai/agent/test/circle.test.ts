// Going in circles (B3): there is no step limit; only the same call failing the same way three times is not run again.
import { afterEach, describe, expect, it } from "vitest";
import { CIRCLE_REFUSAL, circles } from "../src/circle.ts";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse, type MessagesRequest, type Reply } from "./stub-anthropic.ts";

const B = (t: string) => `mcp__browseros__${t}`;
const W = (t: string) => `mcp__whisper__${t}`;
const job = { type: "job", id: "j1", text: "look around", shortcuts: [] };
const results = (req: MessagesRequest) =>
  req.messages.flatMap((m) => (Array.isArray(m.content) ? m.content : [])).filter((b: any) => b.type === "tool_result") as any[];
const said = (r: any) => (typeof r.content === "string" ? r.content : r.content.map((c: any) => c.text).join(""));
const times = (n: number, make: () => Reply) => Array.from({ length: n }, make);

describe("circles", () => {
  const call = () => ["click", { page: 1, ref: "e1" }] as const;
  const failing = (c: ReturnType<typeof circles>, n: number, how = "click failed") => {
    for (let i = 0; i < n; i++) c.note(...call(), how);
  };

  it("refuses a call after it failed the same way three times, not before", () => {
    const c = circles();
    failing(c, 2);
    expect(c.refuses(...call())).toBe(false);
    failing(c, 1);
    expect(c.refuses(...call())).toBe(true);
    expect(c.refuses("click", { ref: "e1", page: 1 }), "the same input, keys in another order").toBe(true);
    expect(c.refuses("click", { page: 1, ref: "e2" }), "another input").toBe(false);
    expect(c.refuses("fill", { page: 1, ref: "e1" }), "another tool").toBe(false);
  });

  it("counts the same way only: numbers in the message don't make it another way", () => {
    const c = circles();
    failing(c, 1, "timed out after 5012 ms");
    failing(c, 1, "Timed out after  6 ms");
    failing(c, 1, "timed out after 77 ms");
    expect(c.refuses(...call())).toBe(true);
    const d = circles();
    failing(d, 2, "click failed");
    failing(d, 2, "no such element");
    expect(d.refuses(...call())).toBe(false);
  });

  it("starts over once the call works, and when told to", () => {
    const c = circles();
    failing(c, 2);
    c.note(...call());
    failing(c, 2);
    expect(c.refuses(...call())).toBe(false);
    failing(c, 1);
    c.clear();
    expect(c.refuses(...call())).toBe(false);
  });
});

describe("a job's steps", () => {
  const T = 180_000;
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done.catch(() => {});
    await w?.close();
    w = sc = undefined;
  }, 30_000);
  const asks = () => sc!.lines.filter((m: Msg) => m.type === "approval_request");

  it("has no limit: a job of 61 steps ends on its own", async () => {
    w = await world([...times(61, () => toolUse(B("snapshot"), { page: 1 })), text("All done.")]);
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job);
    const done = await sc.waitFor((m) => isType("done")(m) || isType("error")(m), T - 10_000);
    expect(done).toMatchObject({ type: "done", result: "All done." });
    expect(w.fb.calls.filter((c) => c.tool === "snapshot").length).toBeGreaterThanOrEqual(61);
  }, T);

  it("runs the same failing call three times, then refuses the fourth and says it wasn't the user", async () => {
    const list = () => toolUse(B("tabs"), { action: "list" });
    w = await world([...times(4, list), text("I couldn't list the tabs.")]);
    w.fb.page.listPagesFails = true;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job);
    await sc.waitFor(isType("done"), T - 10_000);
    const all = results(w.stub.turns.at(-1)!);
    expect(all.map((r) => r.is_error)).toEqual([true, true, true, true]);
    for (const r of all.slice(0, 3)) expect(said(r)).toContain("tabs failed");
    expect(said(all[3])).toContain(CIRCLE_REFUSAL);
    expect(said(all[3])).not.toMatch(/^The user said no/);
    expect(w.fb.calls.filter((c) => c.tool === "tabs" && c.input.action === "list")).toHaveLength(3);
  }, T);

  it("never counts the user's no as a failure: the fourth ask is still asked", async () => {
    w = await world([...times(4, () => toolUse(W("cancel_schedule"), { id: 1 })), text("I left it as it was.")]);
    sc = start({ env: w.env, dataDir: w.dataDir, core: { approve: () => false } });
    sc.send(job);
    await sc.waitFor(isType("done"), T - 10_000);
    expect(asks()).toHaveLength(4);
  }, T);
});
