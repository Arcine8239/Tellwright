// A3, A4: a job runs with BrowserOS closed; open_browser has the core start it, and the browser tools are there
// for the rest of the job.
import { afterEach, describe, expect, it } from "vitest";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse, type MessagesRequest, type Step } from "./stub-anthropic.ts";
import { HAIKU, SONNET } from "../src/gate.ts";
import { CAUSES } from "../src/cause.ts";

const B = (t: string) => `mcp__browseros__${t}`;
const OPEN = "mcp__whisper__open_browser";
const T = 180_000;

let w: World | undefined;
let sc: Sidecar | undefined;
let coreCalls: string[] = [];
afterEach(async () => {
  sc?.end();
  await sc?.done.catch(() => {});
  await w?.close();
  w = sc = undefined;
  coreCalls = [];
}, 30_000);

// The core's answer to open_browser; on an "ok" it brings the fake BrowserOS up, as the real start would.
const run = async (script: Step[], reply: { ok: boolean; data?: unknown; error?: string }, opts: { down?: boolean; comesUp?: boolean; openWaitMs?: number } = {}) => {
  w = await world(script);
  w.fb.page.live = true;
  w.fb.page.down = opts.down ?? true;
  const tool = (m: Msg) => {
    coreCalls.push(m.tool as string);
    if (m.tool === "open_browser" && reply.ok && (opts.comesUp ?? true)) w!.fb.page.down = false;
    return m.tool === "open_browser" ? reply : { ok: true };
  };
  sc = start({ env: w.env, dataDir: w.dataDir, core: { tool }, openWaitMs: opts.openWaitMs });
  sc.send({ type: "job", id: "j1", text: "open sample.test", shortcuts: [] });
  await sc.waitFor((m) => m.type === "done" || m.type === "error");
};
const offered = (req: MessagesRequest) => (req.tools ?? []).map((t) => t.name).filter((n) => n.startsWith("mcp__browseros__"));
const said = (req: MessagesRequest | undefined) => JSON.stringify(req?.messages ?? []);
const titles = () => sc!.lines.filter((m: Msg) => m.type === "step").map((m: Msg) => (m.step as { title: string }).title);
const STARTED = { ok: true, data: { state: "started" } };

describe("BrowserOS closed", () => {
  it("lets the job start, and open_browser brings the browser tools in", async () => {
    await run([toolUse(OPEN), toolUse(B("snapshot"), { page: 1 }), text("Done.")], STARTED);
    expect(sc!.lines.filter((m) => m.type === "error")).toEqual([]);
    expect(sc!.lines.filter((m) => m.type === "approval_request")).toEqual([]);
    expect(coreCalls).toEqual(["open_browser"]);
    const [first, second] = w!.stub.turns;
    expect(offered(first)).toEqual([]);
    expect(offered(second)).toContain(B("snapshot"));
    expect(w!.fb.calls.map((c) => c.tool)).toContain("snapshot");
    expect(titles()).toEqual(expect.arrayContaining(["Opening BrowserOS", "Opened BrowserOS"]));
    // The browser is why the job moves to Sonnet, and the run with the browser starts there.
    expect(w!.stub.turns.map((t) => t.model)).toEqual([HAIKU, SONNET, SONNET]);
    expect((second as { output_config?: { effort?: string } }).output_config?.effort).toBe("high");
  }, T);

  it.each([
    ["not_installed", "BrowserOS isn't installed on this computer"],
    ["only_neo", "Only BrowserOS neo is installed"],
    ["start_failed", "BrowserOS didn't start"],
  ])("says why when it can't be started: %s", async (error, words) => {
    await run([toolUse(OPEN), text("I couldn't open it.")], { ok: false, error });
    expect(said(w!.stub.turns.at(-1))).toContain(words);
    expect(sc!.lines.some((m) => m.type === "done")).toBe(true);
    expect(titles()).toContain("Couldn't open BrowserOS");
  }, T);

  it("gives up after its wait when BrowserOS never answers", async () => {
    await run([toolUse(OPEN), text("No answer.")], STARTED, { comesUp: false, openWaitMs: 1500 });
    expect(said(w!.stub.turns.at(-1))).toContain("did not answer");
    expect(titles()).toContain("Couldn't open BrowserOS");
  }, T);

  it("can be opened again after it closed mid-job", async () => {
    await run(
      [
        toolUse(B("snapshot"), { page: 1 }),
        async () => {
          w!.fb.page.down = true;
          return toolUse(B("snapshot"), { page: 1 });
        },
        toolUse(OPEN),
        toolUse(B("snapshot"), { page: 1 }),
        text("Done."),
      ],
      STARTED,
      { down: false },
    );
    expect(said(w!.stub.turns[2])).toContain(CAUSES.browser_closed);
    expect(coreCalls).toEqual(["open_browser"]);
    expect(w!.fb.calls.filter((c) => c.tool === "snapshot").length).toBeGreaterThanOrEqual(2);
    expect(sc!.lines.filter((m) => m.type === "error")).toEqual([]);
  }, T);

  it("is started once when another call is made beside it", async () => {
    const both = { content: [{ type: "tool_use" as const, name: OPEN, input: {} }, { type: "tool_use" as const, name: "mcp__whisper__now", input: {} }], stop_reason: "tool_use" as const };
    await run([both, text("Done.")], STARTED);
    expect(coreCalls).toEqual(["open_browser"]);
    expect(said(w!.stub.turns.at(-1))).toContain("BrowserOS is running");
    expect(offered(w!.stub.turns.at(-1)!)).toContain(B("snapshot"));
  }, T);
});
