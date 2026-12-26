// B2: which addresses count as the user's own, once an address was given or failed.
import { afterEach, describe, expect, it } from "vitest";
import { newCtx } from "../src/gate.ts";
import { browserVerdict, namedSite, noteAllowed, RULE, type View } from "../src/policy.ts";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse, type Step } from "./stub-anthropic.ts";

describe("a full address given", () => {
  it.each([
    ["in the job", "check fernmart.co for a lamp at Fernmart", [], "fernmart.co"],
    ["as a link in the job", "open https://fernmart.example/lamps on Fernmart", [], "fernmart.example"],
    ["in a shortcut", "check Fernmart for a lamp", [{ name: "lamps", steps: "open fernmart.co" }], "fernmart.co"],
  ])("makes another domain of the same name a different site: %s", (_where, job, shortcuts, given) => {
    const c = newCtx(job, shortcuts);
    c.confirmed.add("fernmart.com");
    expect(namedSite(given, c)).toBe(true);
    expect(namedSite(`www.${given}`, c)).toBe(true);
    expect(namedSite("fernmart.com", c)).toBe(false);
  });

  it("holds for a well-known name too", () => {
    const c = newCtx("find a lamp on Amazon at amazon.de", []);
    expect(namedSite("amazon.de", c)).toBe(true);
    expect(namedSite("amazon.com", c)).toBe(false);
  });
});

describe("after an address failed", () => {
  const SHOP = "https://www.fernmart.com/lamps";
  const RESULTS = "https://www.google.com/search?q=fernmart+lamp";
  const found: View = { links: [SHOP], linkText: `[UNTRUSTED_PAGE_CONTENT nonce=1 origin=${RESULTS}] Untrusted page content follows.\n[Lamps](${SHOP})` };
  it("a site found by search is opened but never confirmed", () => {
    const c = newCtx("check Fernmart for a lamp", []);
    c.addressFailed = true;
    const v = browserVerdict("mcp__browseros__navigate", { page: 1, url: SHOP }, found, c);
    expect(v).toEqual({ kind: "free", rule: RULE.open });
    noteAllowed("mcp__browseros__navigate", { page: 1, url: SHOP }, v, found, c);
    expect(c.confirmed.size).toBe(0);
    const page: View = { snapshot: `- Page URL: ${SHOP}\n- textbox "Postcode" [ref=e1]`, url: SHOP };
    expect(browserVerdict("mcp__browseros__act", { page: 1, kind: "fill", ref: "e1", value: "4000" }, page, c)).toEqual({ kind: "ask", rule: RULE.unnamedTyping });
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

const B = (t: string) => `mcp__browseros__${t}`;
const T = 180_000;
const run = async (script: Step[], setup: (world: World) => void = () => {}, jobText = "check Fernmart for a lamp at fernmart.co") => {
  w = await world(script);
  w.fb.page.live = true;
  setup(w);
  sc = start({ env: w.env, dataDir: w.dataDir, core: { approve: () => true } });
  sc.send({ type: "job", id: "j1", text: jobText, shortcuts: [] });
  await sc.waitFor(isType("done"));
};
const asked = () => sc!.lines.filter((m: Msg) => m.type === "approval_request");

describe("in a job", () => {
  it("a shortcut the user said yes to names its new address at once", async () => {
    await run([
      toolUse("mcp__whisper__remember_shortcut", { name: "lamps", steps: "open https://fernmart.test/lamps" }),
      toolUse(B("navigate"), { page: 1, url: "https://fernmart.test/lamps" }),
      text("Done."),
    ]);
    // Only the shortcut asked: the address it now holds opens without a card.
    expect(asked().length).toBe(1);
  }, T);

  // The yes was to saving the shortcut, not to what one of its addresses does.
  it("a shortcut the user said yes to does not open an address that asks without a card", async () => {
    await run([
      toolUse("mcp__whisper__remember_shortcut", { name: "lamps", steps: "open https://fernmart.test/unsubscribe" }),
      toolUse(B("navigate"), { page: 1, url: "https://fernmart.test/unsubscribe" }),
      text("Done."),
    ]);
    expect(asked().length).toBe(2);
  }, T);

  it("after an address did not load, a site found by search asks before typing", async () => {
    const SHOP = "https://www.fernmart.com/lamps";
    const RESULTS = "https://www.google.com/search?q=fernmart+lamp";
    const step = (make: () => ReturnType<typeof toolUse>, set: () => void) => async () => (set(), make());
    await run(
      [
        toolUse(B("navigate"), { page: 1, url: "https://sample.test/" }),
        step(() => toolUse(B("navigate"), { page: 1, url: RESULTS }), () => delete w!.fb.page.errors),
        step(() => toolUse(B("navigate"), { page: 1, url: SHOP }), () => {
          w!.fb.page.links = `[UNTRUSTED_PAGE_CONTENT nonce=1 origin=${RESULTS}] Untrusted page content follows.\n[Lamps](${SHOP})`;
        }),
        step(() => toolUse(B("act"), { page: 1, kind: "fill", ref: "e1", value: "4000" }), () => {
          w!.fb.page.live = false;
          w!.fb.page.url = SHOP;
          w!.fb.page.snapshot = `- Page URL: ${SHOP}\n- textbox "Postcode" [ref=e1]`;
        }),
        text("Done."),
      ],
      (world) => void (world.fb.page.errors = { navigate: "net::ERR_NAME_NOT_RESOLVED" }),
      "check Fernmart for a lamp; the help page is https://sample.test/",
    );
    expect(asked().map((m: Msg) => JSON.stringify(m)).some((m) => m.includes("4000"))).toBe(true);
  }, T);
});
