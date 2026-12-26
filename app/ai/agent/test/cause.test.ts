// B+5: a failed step comes back with a cause from a fixed list, and a sign-in page or a closed browser refuses
// the call instead of ending the job.
import { afterEach, describe, expect, it } from "vitest";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse, type MessagesRequest, type Step } from "./stub-anthropic.ts";
import { causeOf, CAUSES } from "../src/cause.ts";

const B = (t: string) => `mcp__browseros__${t}`;
const T = 180_000;
const SITE = "https://sample.test/";

describe("the cause of a failure", () => {
  it.each([
    ["net::ERR_NAME_NOT_RESOLVED at https://x.test/", "not_found"],
    ["net::ERR_CONNECTION_REFUSED", "refused"],
    ["net::ERR_CONNECTION_RESET", "refused"],
    ["net::ERR_INTERNET_DISCONNECTED", "offline"],
    ["net::ERR_CERT_AUTHORITY_INVALID", "certificate"],
    ["net::ERR_CONNECTION_TIMED_OUT", "timeout"],
    ["Timeout waiting for text", "timeout"],
    ["Element ref=e12 not found", "gone"],
    ["stale ref e3", "gone"],
    ["No page with id 4", "no_page"],
    ["tabs active: no active page found.", "no_page"],
    ["connect ECONNREFUSED 127.0.0.1:9239", "browser_closed"],
    ["TypeError: fetch failed", "browser_closed"],
    ["MCP error -32000: Connection closed", "browser_closed"],
    // The real BrowserOS's own words.
    ["snapshot failed: Unknown page 1. List pages to see what is open.", "no_page"],
    ["act failed: Unknown ref e9999; take a new snapshot.", "gone"],
    ["screenshot failed: Cannot take screenshot with 0 width.", "minimised"],
    ['- heading "This site can\u2019t be reached" [level=1]', "unreachable"],
    ['- heading "Your connection is not private" [level=1]', "certificate"],
    ["click failed", "unknown"],
    ["", "unknown"],
  ])("%s -> %s", (said, cause) => expect(causeOf(said)).toBe(cause));

  it("is a fixed sentence, and an unknown one says so", () => {
    expect(CAUSES.unknown).toBe("Cause: not known. Check it before you act on it.");
    for (const sentence of Object.values(CAUSES)) expect(sentence).toMatch(/^Cause: /);
  });
});

let w: World | undefined;
let sc: Sidecar | undefined;
afterEach(async () => {
  sc?.end();
  await sc?.done.catch(() => {});
  await w?.close();
  w = sc = undefined;
}, 30_000);

const run = async (script: Step[], setup?: (world: World) => void, approve?: (m: Msg) => boolean) => {
  w = await world(script);
  w.fb.page.live = true;
  setup?.(w);
  sc = start({ env: w.env, dataDir: w.dataDir, core: { approve } });
  sc.send({ type: "job", id: "j1", text: "open sample.test and send the form", shortcuts: [] });
  await sc.waitFor(isType("done"));
};
const said = (req: MessagesRequest | undefined) => JSON.stringify(req?.messages ?? []);
const count = (haystack: string, needle: string) => haystack.split(needle).length - 1;
const calls = (tool: string) => w!.fb.calls.filter((c) => c.tool === tool);
const asked = () => sc!.lines.filter((m: Msg) => m.type === "approval_request");

describe("in a job", () => {
  it("adds the cause to a failed browser step, without the error's own words", async () => {
    await run([toolUse(B("navigate"), { page: 1, url: SITE }), text("It isn't there.")], (world) => {
      world.fb.page.errors = { navigate: "net::ERR_NAME_NOT_RESOLVED secret-words" };
    });
    const after = said(w!.stub.turns[1]);
    expect(count(after, CAUSES.not_found)).toBe(1);
    expect(CAUSES.not_found).not.toContain("secret-words");
  }, T);

  // A dead address can come back as a page that worked, with no error word on it: the name is looked up.
  it.each([
    ["has no address", [], 1],
    ["has one", ["93.184.215.14"], 0],
  ])("says the address does not exist when its name %s", async (_what, addresses, times) => {
    w = await world([toolUse(B("navigate"), { page: 1, url: SITE }), toolUse(B("snapshot"), { page: 1 }), text("Looked."), text("Looked."), text("Looked.")]);
    w.fb.page.live = true;
    sc = start({ env: w.env, dataDir: w.dataDir, net: { resolve: async () => addresses, head: async () => 200 } });
    sc.send({ type: "job", id: "j1", text: "open sample.test", shortcuts: [] });
    await sc.waitFor(isType("done"));
    expect(count(said(w.stub.turns[1]), CAUSES.not_found)).toBe(times);
  }, T);

  it("names the endings of a dead address that do exist", async () => {
    w = await world([toolUse(B("navigate"), { page: 1, url: SITE }), text("Looked."), text("Looked."), text("Looked.")]);
    w.fb.page.live = true;
    w.fb.page.dead = [SITE];
    sc = start({ env: w.env, dataDir: w.dataDir, net: { resolve: async (host) => (host === "sample.com" ? ["93.184.215.14"] : []), head: async () => 200 } });
    sc.send({ type: "job", id: "j1", text: "open sample.test", shortcuts: [] });
    await sc.waitFor(isType("done"));
    expect(said(w.stub.turns[1])).toContain("Endings of this name that do exist: sample.com.");
  }, T);

  it("says nothing of a cause when the step worked", async () => {
    await run([toolUse(B("navigate"), { page: 1, url: SITE }), text("Done.")]);
    expect(said(w!.stub.turns[1])).not.toContain("Cause: ");
  }, T);

  const form = (world: World) => {
    world.fb.page.url = SITE;
    world.fb.page.snapshot = 'RootWebArea "Sign in"\n  [ref=e1] textbox "Password"\n  [ref=e2] button "Sign in"\n  [ref=e3] link "Help"';
    world.fb.page.openedText = JSON.stringify({ page: 1 });
  };

  it("refuses a call on a sign-in page, takes no further action there, and leaves the tab open", async () => {
    await run(
      [
        toolUse(B("tabs"), { action: "new", url: SITE, session: "S1" }),
        toolUse(B("act"), { page: 1, kind: "fill", ref: "e1", value: "hunter2", session: "S1" }),
        toolUse(B("act"), { page: 1, kind: "scroll", session: "S1" }),
        toolUse(B("snapshot"), { page: 1, session: "S1" }),
        text("Sign in on that page, then send the job again."),
      ],
      form,
    );
    expect(asked()).toEqual([]);
    expect(calls("act")).toEqual([]);
    expect(count(said(w!.stub.turns.at(-1)), CAUSES.sign_in)).toBe(2);
    expect(calls("snapshot").length).toBeGreaterThan(0);
    await new Promise((r) => setTimeout(r, 500));
    expect(calls("tabs").filter((c) => c.input.action === "close")).toEqual([]);
    expect(sc!.lines.some((m) => m.type === "step" && m.step.title === "Left tab 1 open: it needs your sign-in")).toBe(true);
  }, T);

  it("refuses, with no card, a call that would ask while the browser is closed", async () => {
    await run([
      async () => {
        await w!.fb.close();
        return toolUse(B("act"), { page: 1, kind: "click", ref: "e2" });
      },
      text("BrowserOS is closed."),
    ]);
    expect(asked()).toEqual([]);
    expect(said(w!.stub.turns[1])).toContain(CAUSES.browser_closed);
  }, T);
});

// The real browser reports these as loads and steps that worked: they are told by their shape.
describe("a failure that comes back as a success", () => {
  const page = (heading: string) => (world: World) => void (world.fb.page.snapshot = `- image\n- heading "${heading}" [level=1]\n- button "Reload"`);
  const nav = toolUse(B("navigate"), { page: 1, url: SITE });
  it.each([
    ["This site can\u2019t be reached", CAUSES.unreachable],
    ["Your connection is not private", CAUSES.certificate],
  ])("counts the page headed %s as a failed step, and says why", async (heading, cause) => {
    await run([nav, text("Looked."), text("Looked."), text("Looked.")], page(heading));
    expect(count(said(w!.stub.turns[1]), cause)).toBe(1);
    expect(said(w!.stub.turns[2])).toContain("a step failed");
  }, T);

  it("does not take a look at that page as showing the result", async () => {
    const done = toolUse("mcp__whisper__end_job", { ending: "done", goal: "g" });
    await run([nav, toolUse(B("snapshot"), { page: 1 }), done, text("Sent."), text("Looked."), text("Looked.")], page("This site can\u2019t be reached"));
    expect(said(w!.stub.turns[4])).toContain("shows the result");
  }, T);

  it("says so when the wait ran out, without calling it a failed step", async () => {
    await run([toolUse(B("wait"), { page: 1, for: "text", value: "Sent" }), text("Waited.")], (world) => void (world.fb.page.waitSays = "timed out after 3000ms waiting for text"));
    expect(count(said(w!.stub.turns[1]), CAUSES.waited)).toBe(1);
    expect(w!.stub.turns.length).toBe(2);
  }, T);

  it("takes an ordinary page that only mentions the words as a page", async () => {
    await run([nav, text("Done.")], (world) => void (world.fb.page.snapshot = 'paragraph "This site can\u2019t be reached from abroad. Your connection is not private on open wifi."'));
    expect(said(w!.stub.turns[1])).not.toContain("Cause: ");
  }, T);
});
