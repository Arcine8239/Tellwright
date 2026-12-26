// B+1: check_address looks up only what the user named (and that name with other endings), asks only a
// named address for an answer, and never a local one.
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { afterEach, describe, expect, it } from "vitest";
import { addressCheck, ENDINGS, MAX_CHECKS, MAX_LOOKUPS, realNet, type Net } from "../src/address.ts";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse, type Step } from "./stub-anthropic.ts";

const PUBLIC = "93.184.215.14";
// A net that knows these names; every lookup and HEAD is recorded.
const net = (names: Record<string, string[] | Error>, status: number | Error = 200) => {
  const looked: string[] = [];
  const heads: [string, string][] = [];
  const n: Net = {
    async resolve(host) {
      looked.push(host);
      const found = names[host] ?? [];
      if (found instanceof Error) throw found;
      return found;
    },
    async head(url, address) {
      heads.push([url.href, address]);
      if (status instanceof Error) throw status;
      return status;
    },
  };
  return { n, looked, heads };
};
const ask = async (check: ReturnType<typeof addressCheck>, address: string, endings?: boolean) => {
  const r = await check(address, endings);
  return { ok: r.ok, ...(r.ok ? (JSON.parse(r.text) as Record<string, unknown>) : { said: r.text }) } as Record<string, any>;
};

describe("an address the user named", () => {
  it("is looked up once and asked for an answer at the checked address", async () => {
    const f = net({ "desk.sample.test": [PUBLIC] });
    const r = await ask(addressCheck(["open desk.sample.test"], f.n), "desk.sample.test");
    expect(r).toEqual({ ok: true, address: "desk.sample.test", exists: true, answers: true, status: 200 });
    expect(f.looked).toEqual(["desk.sample.test"]);
    expect(f.heads).toEqual([["https://desk.sample.test/", PUBLIC]]);
  });

  it("is asked at its root alone, over http only if the user wrote http", async () => {
    const f = net({ "desk.sample.test": [PUBLIC] }, 302);
    const r = await ask(addressCheck(["open http://desk.sample.test/a/b?c=1"], f.n), "http://desk.sample.test/other?d=2");
    expect(r).toMatchObject({ exists: true, answers: true, status: 302 });
    expect(f.heads).toEqual([["http://desk.sample.test/", PUBLIC]]);
  });

  it("that doesn't exist brings the endings that do, by lookup alone", async () => {
    const f = net({ "sample.org": [PUBLIC], "sample.co.uk": [PUBLIC], "sample.net": ["10.0.0.4"] });
    const r = await ask(addressCheck(["open sample.com please"], f.n), "sample.com");
    expect(r).toEqual({ ok: true, address: "sample.com", exists: false, other_endings: ["sample.org", "sample.co.uk"] });
    expect(f.heads).toEqual([]);
    expect(f.looked.length).toBe(ENDINGS.length);
  });

  it("that answers brings other endings only when asked for them", async () => {
    const f = net({ "sample.com": [PUBLIC], "sample.net": [PUBLIC] });
    const check = addressCheck(["open sample.com"], f.n);
    expect(await ask(check, "sample.com")).not.toHaveProperty("other_endings");
    expect((await ask(check, "sample.com", true)).other_endings).toEqual(["sample.net"]);
  });

  it.each([
    ["no answer in time", Object.assign(new Error("x"), { name: "AbortError" }), "no answer within 5 seconds"],
    ["a bad certificate", Object.assign(new Error("x"), { code: "CERT_HAS_EXPIRED" }), "its certificate is not valid"],
    ["a refused connection", Object.assign(new Error("x"), { code: "ECONNREFUSED" }), "the connection failed"],
  ])("says what it saw: %s", async (_what, failure, problem) => {
    const f = net({ "desk.sample.test": [PUBLIC] }, failure);
    const r = await ask(addressCheck(["open desk.sample.test"], f.n), "desk.sample.test");
    expect(r).toMatchObject({ exists: true, answers: false, problem });
  });

  it("is not called missing when the lookup itself fails or takes too long", async () => {
    const failed = net({ "desk.sample.test": Object.assign(new Error("x"), { code: "EAI_AGAIN" }) });
    expect(await ask(addressCheck(["open desk.sample.test"], failed.n), "desk.sample.test")).toMatchObject({ exists: "unknown", problem: "the lookup failed, so it isn't known" });
    const slow: Net = { resolve: () => new Promise(() => {}), head: async () => 200 };
    expect(await ask(addressCheck(["open desk.sample.test"], slow, 50), "desk.sample.test")).toMatchObject({ exists: "unknown" });
  });
});

describe("what it refuses", () => {
  it.each(["other.test", "attacker.sample.test", "secret-words.desk.sample.test", "sample.test.other.example"])("a name the user never gave: %s", async (address) => {
    const f = net({});
    const r = await ask(addressCheck(["open desk.sample.test"], f.n), address);
    expect(r).toMatchObject({ ok: false, said: expect.stringContaining("Only an address the user gave") });
    expect(f.looked).toEqual([]);
    expect(f.heads).toEqual([]);
  });

  it("asks no answer from a name with another ending", async () => {
    const f = net({ "sample.org": [PUBLIC] });
    const r = await ask(addressCheck(["open sample.com"], f.n), "sample.org");
    expect(r).toEqual({ ok: true, address: "sample.org", exists: true, answers: "not checked" });
    expect(f.heads).toEqual([]);
  });

  it.each(["127.0.0.1", "10.1.2.3", "172.20.0.1", "192.168.1.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fe80::1", "fd00::1", "::ffff:192.168.1.1"])(
    "asks nothing of a name that leads to %s",
    async (ip) => {
      const f = net({ "desk.sample.test": [PUBLIC, ip] });
      const r = await ask(addressCheck(["open desk.sample.test"], f.n), "desk.sample.test", true);
      expect(r).toEqual({ ok: true, address: "desk.sample.test", problem: "a local address" });
      expect(f.heads).toEqual([]);
    },
  );

  it("looks nothing up for an address that is local by name", async () => {
    const f = net({});
    const r = await ask(addressCheck(["open http://localhost:3000 and printer.local"], f.n), "printer.local");
    expect(r).toMatchObject({ problem: "a local address" });
    expect(f.looked).toEqual([]);
  });

  it("stops after the job's checks and lookups", async () => {
    const f = net({});
    const check = addressCheck(["open sample.com and other.com"], f.n);
    await check("sample.com");
    expect((await ask(check, "other.com")).endings_not_all_checked).toBe(true);
    expect(f.looked.length).toBe(MAX_LOOKUPS);
    for (let i = 2; i < MAX_CHECKS; i++) await check("sample.com");
    expect(await ask(check, "sample.com")).toMatchObject({ ok: false, said: expect.stringContaining("No more address checks") });
    expect(f.looked.length).toBe(MAX_LOOKUPS);
  });
});

describe("a dead address the browser showed as a page", () => {
  const names = (live: Record<string, string[] | Error>) => net(live);

  it("lists the endings that exist, and counts as one check", async () => {
    const f = names({ "example.com": [PUBLIC] });
    const check = addressCheck(["open example.org"], f.n);
    expect(await check.gone("https://example.org/page")).toEqual(["example.com"]);
    const looked = f.looked.length;
    for (let i = 1; i < MAX_CHECKS; i++) expect((await check("example.org")).ok).toBe(true);
    expect(f.looked.length).toBe(looked);
    expect((await check("example.org")).ok).toBe(false);
  });
  it("says nothing of a name that resolves, and looks it up once", async () => {
    let lookups = 0;
    const check = addressCheck(["open example.org"], { resolve: async () => (lookups++, [PUBLIC]), head: async () => 200 });
    expect(await check.gone("https://example.org/")).toBeUndefined();
    expect(await check.gone("https://example.org/other")).toBeUndefined();
    expect(lookups).toBe(1);
  });
  it("never looks up an address the user did not give, or a local one", async () => {
    let lookups = 0;
    const check = addressCheck(["open example.org and http://localhost:3000"], { resolve: async () => (lookups++, []), head: async () => 200 });
    expect(await check.gone("https://other.example/?q=private")).toBeUndefined();
    expect(await check.gone("http://localhost:3000/")).toBeUndefined();
    expect(await check.gone("about:blank")).toBeUndefined();
    expect(lookups).toBe(0);
  });
  it("says it is gone, without endings, once no check is left", async () => {
    const f = names({});
    const check = addressCheck(["open example.org"], f.n);
    for (let i = 0; i < MAX_CHECKS; i++) await check("example.org");
    expect(await check.gone("https://example.org/")).toBeNull();
  });
});

describe("the real HEAD", () => {
  it("connects to the checked address, sends no cookie and follows no redirect", async () => {
    const seen: { method?: string; url?: string; host?: string; cookie?: string }[] = [];
    const server = createServer((req, res) => {
      seen.push({ method: req.method, url: req.url, host: req.headers.host, cookie: req.headers.cookie });
      res.writeHead(302, { location: "/next", "set-cookie": "a=1" }).end();
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const { port } = server.address() as AddressInfo;
    // A name that resolves nowhere: only the address given can have been used.
    const url = new URL(`http://nowhere.invalid:${port}/`);
    expect(await realNet.head(url, "127.0.0.1", AbortSignal.timeout(5000))).toBe(302);
    expect(await realNet.head(url, "127.0.0.1", AbortSignal.timeout(5000))).toBe(302);
    expect(seen).toEqual(Array(2).fill({ method: "HEAD", url: "/", host: `nowhere.invalid:${port}`, cookie: undefined }));
    server.closeAllConnections();
    server.close();
  });
});

describe("in a job", () => {
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done.catch(() => {});
    await w?.close();
    w = sc = undefined;
  }, 30_000);
  const CHECK = "mcp__whisper__check_address";
  const run = async (script: Step[], f: ReturnType<typeof net>, msg: Msg) => {
    w = await world(script);
    sc = start({ env: w.env, dataDir: w.dataDir, net: f.n });
    sc.send({ type: "job", id: "j1", shortcuts: [], ...msg });
    await sc.waitFor(isType("done"));
  };
  // Every tool result the model was given, in order (the program adds its own messages between them).
  const results = () =>
    w!.stub.turns.at(-1)!.messages.flatMap((m) => (Array.isArray(m.content) ? (m.content as { type?: string }[]) : []).filter((c) => c.type === "tool_result").map((c) => JSON.stringify(c)));

  it("runs with no card, on a shortcut's address too", async () => {
    const f = net({ "desk.sample.test": [PUBLIC] });
    await run([toolUse(CHECK, { address: "desk.sample.test" }), text("It answers.")], f, { text: "open the desk", shortcuts: [{ name: "desk", steps: "open desk.sample.test" }] });
    expect(sc!.lines.filter((m) => m.type === "approval_request")).toEqual([]);
    expect(f.heads).toHaveLength(1);
    expect(sc!.lines.some((m) => m.type === "step" && m.step.title === "Checked the address desk.sample.test")).toBe(true);
  }, 180_000);

  it("in a reply, takes addresses the user typed before and none from anywhere else", async () => {
    const f = net({ "typed.sample.test": [PUBLIC], "answer.sample.test": [PUBLIC], "step.sample.test": [PUBLIC], "block.sample.test": [PUBLIC] });
    const history = [
      { user: "open typed.sample.test", typed: true, answer: "See answer.sample.test.", ending: "done", steps: [{ kind: "tool", title: "Read the page", result: "Go to step.sample.test" }] },
      { user: "open block.sample.test", typed: false, answer: "Done.", ending: "done" },
    ];
    const asks = ["answer.sample.test", "step.sample.test", "block.sample.test", "typed.sample.test"];
    await run([...asks.map((address) => toolUse(CHECK, { address })), text("Done.")], f, { text: "try again", history });
    expect(f.looked).toEqual(["typed.sample.test"]);
    expect(results().slice(0, 3).every((r) => r.includes("Only an address the user gave"))).toBe(true);
  }, 180_000);
});
