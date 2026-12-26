// B4: a job starts on Haiku at medium effort. At its first browser call, or its first failed step, the sidecar
// itself moves it to Sonnet: one way, and only there. The pinned program fixes the effort for a whole turn, so
// that run stays at medium; every run started on Sonnet asks for high.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse, type Step } from "./stub-anthropic.ts";
import { assertLocked, buildEnv, lockedOptions } from "../src/main.ts";
import { HAIKU, SONNET } from "../src/gate.ts";
import { costFor } from "../src/steps.ts";

const B = (t: string) => `mcp__browseros__${t}`;
const W = (t: string) => `mcp__whisper__${t}`;
const T = 180_000;
const job = { type: "job", id: "j1", text: "see what is open", shortcuts: [] };
const LOW = [HAIKU, "medium"];
const HIGH = [SONNET, "high"];
const MOVED = [SONNET, "medium"]; // the run that moved

let w: World | undefined;
let sc: Sidecar | undefined;
afterEach(async () => {
  sc?.end();
  await sc?.done.catch(() => {});
  await w?.close();
  w = sc = undefined;
}, 30_000);

const run = async (script: Step[], core?: Parameters<typeof start>[0]["core"], more: Msg = {}, env: Record<string, string> = {}) => {
  w = await world(script);
  sc = start({ env: { ...w.env, ...env }, dataDir: w.dataDir, core });
  sc.send({ ...job, ...more });
};
// The model and effort of every request the agent's turns made.
const at = () => w!.stub.turns.map((t) => [t.model, (t as { output_config?: { effort?: string } }).output_config?.effort]);
const routes = () => sc!.lines.filter((m: Msg) => m.type === "step" && m.step.kind === "route").map((m: Msg) => m.step.title as string);

describe("the move to Sonnet", () => {
  it("comes at the first browser call and stays", async () => {
    await run([toolUse(B("tabs"), { action: "list" }), toolUse(W("now")), text("Done.")]);
    await sc!.waitFor(isType("done"));
    expect(at()).toEqual([LOW, MOVED, MOVED]);
    expect(routes()).toEqual(["Switched to Sonnet to use the browser"]);
  }, T);

  it.each([
    ["a tool that fails", W("list_schedules"), {}],
    ["a call the gate refuses", W("remove_block"), { block_id: 999 }],
  ])("comes at the first failed step: %s", async (_what, tool, input) => {
    await run([toolUse(tool, input), text("It didn't work.")], {
      tool: (m) => (m.tool === "list_schedules" ? { ok: false, error: "busy" } : { ok: false, error: "not_found" }),
    });
    await sc!.waitFor(isType("done"));
    // AI-13: giving up in plain words is not accepted, so a next turn follows, at high effort.
    expect(at().slice(0, 3)).toEqual([LOW, MOVED, [SONNET, "high"]]);
    expect(routes()).toEqual(["Switched to Sonnet: a step failed"]);
  }, T);

  it("does not come at the user's no", async () => {
    await run([toolUse(W("cancel_schedule"), { id: 1 }), text("Left it.")], { approve: () => false });
    await sc!.waitFor(isType("done"));
    expect(at()).toEqual([LOW, LOW]);
    expect(routes()).toEqual([]);
  }, T);

  it("asks for high effort once the run that moved gives way to the next", async () => {
    await run([toolUse(B("tabs"), { action: "list" }), toolUse(W("cancel_schedule"), { id: 1 }), text("Left it.")], { approve: () => false });
    await sc!.waitFor(isType("done"));
    expect(at()).toEqual([LOW, MOVED, HIGH]);
  }, T);

  it("comes at once for a resumed job", async () => {
    await run([toolUse(W("cancel_schedule"), { id: 1 }), text("Left it.")]);
    const req = await sc!.waitFor(isType("approval_request"));
    const { session_id } = await sc!.waitFor(isType("session"));
    sc!.end();
    await sc!.done;
    sc = start({ env: w!.env, dataDir: w!.dataDir });
    sc.send({ ...job, resume_session: session_id });
    sc.send({ type: "approval", request_id: req.request_id, allow: false });
    await sc.waitFor(isType("done"));
    expect(at()).toEqual([LOW, HIGH]);
  }, T);

  const reply = (input: object) => ({
    history: [{ user: "open the news", typed: true, answer: "I couldn't.", ending: "failed", steps: [{ kind: "tool", title: "A step", status: "error", input: JSON.stringify(input) }] }],
  });
  it.each([
    ["a tab it opened", { action: "new", url: "https://example.test/" }, HIGH],
    ["a page it read", { page: 1 }, HIGH],
    ["no browser step", { id: 1 }, LOW],
  ])("a reply starts on Sonnet only for a browser job: %s", async (_what, input, expected) => {
    await run([text("Hello.")], undefined, reply(input));
    await sc!.waitFor(isType("done"));
    expect(at()).toEqual([expected]);
  }, T);

  it("keeps the job's spending limit", async () => {
    await run([toolUse(B("tabs"), { action: "list" }), { ...toolUse(W("now")), usage: { input_tokens: 5_000_000 } }, text("unreached")], undefined, { budget_usd: 1 });
    await sc!.waitFor(isType("error"));
    expect(at()).toEqual([LOW, MOVED]);
    expect(sc!.lines.some((m) => m.type === "step" && m.step.title === "Stopped at a spending limit")).toBe(true);
  }, T);

  it("leaves a model the user chose alone", async () => {
    const chosen = "claude-opus-5-5";
    await run([toolUse(B("tabs"), { action: "list" }), text("Done.")], undefined, {}, { WHISPER_AGENT_MODEL: chosen });
    await sc!.waitFor(isType("done"));
    expect(at()).toEqual([[chosen, "medium"], [chosen, "medium"]]);
  }, T);

  it("is the only place a run's model changes, and no run's effort does", () => {
    const src = join(import.meta.dirname, "..", "src");
    const found = (re: RegExp) =>
      readdirSync(src, { recursive: true })
        .map(String)
        .filter((f) => f.endsWith(".ts"))
        .flatMap((f) => [...readFileSync(join(src, f), "utf8").matchAll(re)].map(() => f));
    expect(found(/\bsetModel\b/g)).toEqual(["main.ts"]);
    expect(found(/\bapplyFlagSettings\b/g)).toEqual([]);
  });
});

describe("the locked options", () => {
  const dataDir = "C:\\data";
  const options = (model: string, raised?: boolean) =>
    lockedOptions({
      dataDir,
      env: buildEnv({ ANTHROPIC_API_KEY: "sk-test-123" }, dataDir),
      browserosUrl: "http://127.0.0.1:9239/mcp",
      whisperUrl: "http://127.0.0.1:5555/mcp",
      model,
      raised,
      systemPrompt: "x",
      canUseTool: async () => ({ behavior: "deny", message: "no" }),
      hook: async () => ({}),
    });

  it("have high effort on our own Sonnet and medium otherwise", () => {
    expect(() => assertLocked(options(HAIKU), dataDir)).not.toThrow();
    expect(() => assertLocked(options(SONNET, true), dataDir)).not.toThrow();
    expect(() => assertLocked(options(SONNET), dataDir)).toThrow(/effort/);
    expect(() => assertLocked(options(HAIKU, true), dataDir)).toThrow(/effort/);
    // A model the user chose stays at medium, whichever it is.
    expect(() => assertLocked(options(SONNET), dataDir, false, undefined, SONNET)).not.toThrow();
    expect(() => assertLocked(options(SONNET, true), dataDir, false, undefined, SONNET)).toThrow(/effort/);
  });

  it("have the two hooks after a tool, and only those beside PreToolUse", () => {
    const o = options(HAIKU);
    expect(Object.keys(o.hooks!)).toEqual(["PreToolUse", "PostToolUse", "PostToolUseFailure"]);
    delete (o.hooks as Record<string, unknown>).PostToolUseFailure;
    expect(() => assertLocked(o, dataDir)).toThrow(/hooks/);
  });
});

describe("the step costs", () => {
  const usd = (input: number, output: number) => (input + output) / 1_000_000;
  it("count Haiku's long-prompt price over 100,000 tokens", () => {
    expect(costFor(HAIKU, 100_000, 1000)).toBeCloseTo(usd(100_000 * 0.1, 1000 * 0.5), 12);
    expect(costFor(HAIKU, 100_001, 1000)).toBeCloseTo(usd(100_001 * 0.5, 1000 * 2.5), 12);
  });
  it("count cache reads at the cache-read price", () => {
    expect(costFor(SONNET, 100_000, 0, 90_000)).toBeCloseTo(usd(10_000 * 2 + 90_000 * 0.1, 0), 12);
    expect(costFor(HAIKU, 50_000, 0, 50_000)).toBeCloseTo(usd(50_000 * 0.01, 0), 12);
    expect(costFor(HAIKU, 150_000, 0, 150_000)).toBeCloseTo(usd(150_000 * 0.05, 0), 12);
  });
  // The limits count the program's own total, which has Haiku's long-prompt price already.
  it("charge a long Haiku request to the limits at the long price", async () => {
    await run([{ ...text("Read it all."), usage: { input_tokens: 150_000, output_tokens: 10 } }]);
    await sc!.waitFor(isType("done"));
    const paid = sc!.lines.filter((m) => m.type === "cost").reduce((sum, m) => sum + (m.cost_usd as number), 0);
    expect(paid).toBeCloseTo(usd(150_000 * 0.5, 10 * 2.5), 5);
  }, T);
});
