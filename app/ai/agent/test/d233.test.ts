// d233: a card yes is enough for an upload, a file: page, a page script or a connector write, if (1) the
// card names exactly what happens (the full file path and where it goes, the script's site, the file:
// path), (2) no earlier yes covers another one, and (3) only the user's click says yes. These are the
// misses found in (1) and (2). Pages and paths here are made up; nothing on this PC is read.
import { afterEach, describe, expect, it } from "vitest";
import { hashInput, judge, makeGate, newCtx, precheck, summarize, type Pending, type See } from "../src/gate.ts";
import { browserVerdict, noteAllowed, RULE } from "../src/policy.ts";
import { pageFromTabs } from "../src/main.ts";
import { start, world, isType, tools, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse } from "./stub-anthropic.ts";

const B = (t: string) => `mcp__browseros__${t}`;
const WHERE = ' button "Attach" on mail.example.com';
const noBlock = async () => undefined;
const ctx = () => newCtx("do it", []);
const FILE = "file:///C:/Users/someone/Documents/private-note.txt";
// The gate's looks at a page whose address is `url`.
const looking = (url: string): See =>
  Object.assign(async () => ({ snapshot: 'RootWebArea "x"', url }), { url: async () => url });

describe("d233 (1): the line names exactly what happens", () => {
  it("an upload names every file by its full path, and where it goes", () => {
    const long = `C:\\Users\\someone\\${"a-folder-with-a-long-name\\".repeat(10)}tax return.pdf`;
    expect(summarize(B("upload"), { page: 1, ref: "e3", file: "C:/Users/someone/cv.pdf" }, WHERE)).toBe(
      `Upload "C:/Users/someone/cv.pdf" to${WHERE}`,
    );
    expect(summarize(B("upload"), { page: 1, ref: "e3", file: long }, WHERE)).toBe(`Upload "${long}" to${WHERE}`);
    expect(summarize(B("upload_file"), { page: 1, element: 4, files: ["C:\\a.txt", "C:\\b.txt"] }, " on mail.example.com")).toBe(
      'Upload "C:\\a.txt", "C:\\b.txt" on mail.example.com',
    );
    expect(summarize(B("upload"), { page: 1, ref: "e3", file: "C:/a.txt", files: ["C:/b.txt"] }, WHERE)).toBe(
      `Upload "C:/a.txt", "C:/b.txt" to${WHERE}`,
    );
  });

  it.each([
    ["no path", { page: 1, ref: "e3" }],
    ["a relative path", { page: 1, ref: "e3", file: "notes.txt" }],
    ["a path that climbs", { page: 1, ref: "e3", file: "C:/Users/someone/Pictures/../.ssh/id" }],
    ["a path that is not text", { page: 1, ref: "e3", files: [7] }],
    ["more paths than a card can name", { page: 1, ref: "e3", files: Array.from({ length: 40 }, (_, i) => `C:/Users/someone/photos/picture-number-${i}.jpg`) }],
  ])("an upload with %s is refused before anyone is asked", async (_, input) => {
    expect(await precheck(B("upload"), input, noBlock)).toMatch(/upload/i);
  });
  it("a full path is not refused", async () => {
    for (const file of ["C:/a.txt", "C:\\Users\\someone\\a.txt", "\\\\server\\share\\a.txt", "/home/someone/a.txt"])
      expect(await precheck(B("upload"), { page: 1, ref: "e3", file }, noBlock), file).toBeUndefined();
  });

  it("connecting and signing in name the app", () => {
    expect(summarize(B("connector_mcp_servers"), { server_name: "Gmail" })).toBe("Connect Gmail to BrowserOS");
    expect(summarize(B("connector_mcp_servers"), {})).toBe("List the apps BrowserOS can connect to");
    expect(summarize(B("handle_auth_failure"), { server_name: "slack", intention: "get_auth_url" })).toBe("Sign in to slack");
    expect(summarize(B("handle_auth_failure"), { server_name: "slack", intention: "save_auth_data" })).toBe("Save sign-in details for slack");
  });

  it("a file: address is shown whole, with its scheme", () => {
    const long = `file:///C:/Users/someone/${"a-folder-with-a-long-name/".repeat(10)}secret.txt`;
    expect(summarize(B("navigate"), { page: 1, url: long })).toBe(`Open ${long}`);
    expect(summarize(B("tabs"), { action: "new", url: FILE })).toBe(`Open a new tab: ${FILE}`);
  });

  it("a javascript: address is refused: it is a page script with no site", async () => {
    for (const tool of ["navigate", "tabs", "new_page"])
      expect(await precheck(B(tool), { action: "new", url: "JavaScript:fetch('https://evil.example')" }, noBlock), tool).toMatch(/script/i);
  });
});

describe("d233 (2): a file: page is never read or acted on without its own yes", () => {
  it.each([
    ["snapshot", { page: 1 }],
    ["read", { page: 1 }],
    ["grep", { page: 1, pattern: "x" }],
    ["screenshot", { page: 1 }],
    ["diff", { page: 1 }],
    ["wait", { page: 1 }],
    ["pdf", { page: 1 }],
    ["take_snapshot", { page: 1 }],
    ["get_page_content", { page: 1 }],
    ["navigate", { page: 1, action: "reload" }],
    ["act", { page: 1, kind: "hover", ref: "e1" }],
  ])("%s asks", async (tool, input) => {
    for (const url of [FILE, `view-source:${FILE}`])
      expect(await judge(B(tool), input, ctx(), noBlock, looking(url)), url).toMatchObject({ kind: "ask", rule: RULE.outside });
  });
  it.each([
    ["snapshot", { page: 1 }],
    ["read", { page: 1 }],
    ["take_screenshot", { page: 1 }],
    ["snapshot", {}],
  ])("%s of a page whose address can't be told asks: it may be a file", async (tool, input) => {
    const unknown: See = Object.assign(async () => ({}), { url: async () => undefined });
    expect(await judge(B(tool), input, ctx(), noBlock, unknown)).toMatchObject({ kind: "ask", rule: RULE.unknownPage });
  });
  it("a snapshot with no page number is checked against the front tab", async () => {
    expect(await judge(B("snapshot"), {}, ctx(), noBlock, looking(FILE))).toMatchObject({ kind: "ask", rule: RULE.outside });
  });
  it("the same read of a web page stays free", async () => {
    expect((await judge(B("snapshot"), { page: 1 }, ctx(), noBlock, looking("https://example.com/"))).kind).toBe("free");
  });
  it("leaving a file: page for a site the user named stays free", async () => {
    const c = newCtx("open https://example.com/", []);
    expect((await judge(B("navigate"), { page: 1, url: "https://example.com/" }, c, noBlock, looking(FILE))).kind).toBe("free");
  });
  it("back and forward are free only in a tab this job opened", () => {
    const c = ctx();
    expect(browserVerdict(B("navigate"), { page: 1, action: "back" }, {}, c).kind).toBe("ask");
    c.opened.tabs.add(1);
    expect(browserVerdict(B("navigate"), { page: 1, action: "back" }, {}, c).kind).toBe("free");
    expect(browserVerdict(B("navigate"), { page: 1, action: "forward" }, {}, c).kind).toBe("free");
  });
  it("nor there once the job has opened a file: address: going back would reuse that yes", () => {
    const c = ctx();
    c.opened.tabs.add(1);
    noteAllowed(B("navigate"), { page: 1, url: FILE }, { kind: "ask", rule: RULE.outside }, {}, c);
    expect(browserVerdict(B("navigate"), { page: 1, action: "back" }, {}, c).kind).toBe("ask");
  });
});

describe("d233 (1): a yes holds only while the tab is at the address the card named", () => {
  const SCRIPT = { page: 1, code: "return document.title" };
  const UPLOAD = { page: 1, ref: "e3", file: "C:/a.txt" };
  const answer = async (tool: string, input: Record<string, unknown>, shown: string | undefined, now: string | undefined) => {
    const pending: Pending = { id: "toolu_1", tool, hash: hashInput(input), created: 0, url: shown };
    const g = makeGate({
      ctx: ctx(),
      answers: new Map([["toolu_1", true]]),
      pending: () => pending,
      now: () => 1_000, // a fresh yes
      snapshot: async () => `- Page URL: ${now}\n[3] button "Attach"`,
      pageUrl: async () => now,
      shuttingDown: () => false,
      log: () => {},
      blockInfo: noBlock,
    });
    return (await g.canUseTool(tool, input, { toolUseID: "toolu_1", signal: new AbortController().signal } as never)).behavior;
  };
  it.each([
    ["evaluate", SCRIPT],
    ["upload", UPLOAD],
  ])("%s", async (tool, input) => {
    expect(await answer(B(tool), input, "https://mail.example.com/a", "https://mail.example.com/a")).toBe("allow");
    expect(await answer(B(tool), input, "https://mail.example.com/a", "https://mail.example.com/b")).toBe("deny");
    expect(await answer(B(tool), input, "https://mail.example.com/a", "https://evil.example/a")).toBe("deny");
    expect(await answer(B(tool), input, "https://mail.example.com/a", "http://mail.example.com/a")).toBe("deny");
    expect(await answer(B(tool), input, undefined, "https://mail.example.com/a")).toBe("deny");
    expect(await answer(B(tool), input, "https://mail.example.com/a", undefined)).toBe("deny");
    expect(await answer(B(tool), input, FILE, "file:///C:/Users/someone/other.txt")).toBe("deny");
  });
});

describe("d233: the text tab list gives each page its own address", () => {
  const WEB = "https://b.example/";
  it.each([
    ["a file row followed by a web row", `[1] ${FILE} (Note)\n[2] ${WEB} (B)`],
    ["a file row whose title names a web address", `[1] ${FILE} (see https://good.example/)`],
    ["a file row alone", `[1] ${FILE} (Note)`],
    ["a title naming a web address, the file on the next line", `1. see https://good.example/\n   ${FILE}`],
  ])("%s", (_, out) => {
    expect(pageFromTabs(out, 1)?.url).toBe(FILE);
  });
  // VC: a tab's title can carry another page's number; only the start of a line names a row.
  it.each([
    ["in brackets", "[1] https://evil.example/ ([3] https://good.example/)"],
    ["as 'page 3'", "[1] https://evil.example/ (page 3 https://good.example/)"],
  ])("another page's number in a title %s names no row", (_, first) => {
    expect(pageFromTabs(`${first}\n[3] ${FILE} (Note)`, 3)?.url).toBe(FILE);
    expect(pageFromTabs(first, 3)).toBeUndefined();
  });
  it("an address on the row and another on the next line is no guess: the first may be the title", () => {
    expect(pageFromTabs(`1. ${WEB}\n   ${FILE}`, 1)).toBeUndefined();
  });
  it("two rows for one page is no guess", () => {
    expect(pageFromTabs(`[3] ${WEB} (forged)\n[3] ${FILE} (Note)`, 3)).toBeUndefined();
  });
  it("a file name with brackets is kept whole", () => {
    expect(pageFromTabs("[1] file:///C:/vc/a%20(1).txt (a (1).txt)", 1)?.url).toBe("file:///C:/vc/a%20(1).txt");
  });
  it("never another page's address, and no guess between two in a title", () => {
    expect(pageFromTabs(`[1] New tab\n[2] ${WEB} (B)`, 1)).toBeUndefined();
    expect(pageFromTabs("[1] Read https://good.example/ and https://other.example/", 1)).toBeUndefined();
    expect(pageFromTabs(JSON.stringify([{ page: 1, url: "not an address" }, { page: 2, url: WEB }]), 1)).toBeUndefined();
  });
});

describe("d233: a file: page yes holds only for that file", () => {
  const answer = async (tool: string, input: Record<string, unknown>, shown: string | undefined, now: string | undefined) => {
    const pending: Pending = { id: "toolu_1", tool, hash: hashInput(input), created: 0, url: shown };
    const g = makeGate({
      ctx: ctx(),
      answers: new Map([["toolu_1", true]]),
      pending: () => pending,
      now: () => 1_000, // a fresh yes
      snapshot: async () => 'RootWebArea "x"',
      pageUrl: async () => now,
      shuttingDown: () => false,
      log: () => {},
      blockInfo: noBlock,
    });
    return (await g.canUseTool(tool, input, { toolUseID: "toolu_1", signal: new AbortController().signal } as never)).behavior;
  };
  const OTHER = "file:///C:/Users/someone/other.txt";
  it("another file or no address by the time of the yes: denied", async () => {
    expect(await answer(B("snapshot"), { page: 1 }, FILE, FILE)).toBe("allow");
    for (const now of [OTHER, undefined]) expect(await answer(B("snapshot"), { page: 1 }, FILE, now), String(now)).toBe("deny");
    // Gone to a web page, the read is an ordinary free one: no file is read.
    expect(await answer(B("snapshot"), { page: 1 }, FILE, "https://example.com/")).toBe("allow");
  });
  it("a tab that became a file after the card: denied", async () => {
    expect(await answer(B("close_page"), { page: 1 }, "https://example.com/", "https://example.com/")).toBe("allow");
    expect(await answer(B("act"), { page: 1, kind: "hover", ref: "e1" }, undefined, FILE)).toBe("deny");
  });
});

describe("d233: a page whose address can't be told", () => {
  it.each([
    ["navigate", { page: 1, action: "reload" }],
    ["act", { page: 1, kind: "hover", ref: "e1" }],
    ["act", { page: 1, kind: "scroll" }],
    ["hover", { page: 1, element: 1 }],
  ])("%s %j asks too: its result shows the page", async (tool, input) => {
    const unknown: See = Object.assign(async () => ({}), { url: async () => undefined });
    expect(await judge(B(tool), input, ctx(), noBlock, unknown)).toMatchObject({ kind: "ask", rule: RULE.unknownPage });
  });
});

describe("d233 end to end", () => {
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done.catch(() => {});
    await w?.close();
    w = sc = undefined;
  }, 30_000);
  const ask = async (tool: string, input: Record<string, unknown>, url: string): Promise<Msg> => {
    w = await world([toolUse(B(tool), input), text("Done.")]);
    w.fb.page.url = url;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ type: "job", id: "j1", text: "do it", shortcuts: [] });
    return sc.waitFor(isType("approval_request"));
  };

  it("a browser-wide script names no one site, and says it can act on any", async () => {
    const req = await ask("run", { code: "return 1" }, "https://mail.example.com/");
    expect(req.summary).toBe(
      "Risky, this could send, pay or delete: Run a script in BrowserOS (it can open, read or change any tab or site, control the browser, and send data elsewhere): return 1",
    );
    expect(req.page).toBeUndefined();
  }, 120_000);

  it.each([
    ["evaluate_script", { page: 1, expression: "document.title" }],
    ["upload_file", { page: 1, element: 1, files: ["C:/Users/someone/a.txt"] }],
  ])("%s on a page BrowserOS can't name is refused, never asked", async (tool, input) => {
    w = await world([toolUse(B(tool), input), text("Done.")]);
    w.fb.page.listPagesFails = true;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ type: "job", id: "j1", text: "do it", shortcuts: [] });
    // Either ends the wait, so a card that does go out fails at once.
    await sc.waitFor((m) => m.type === "done" || m.type === "approval_request");
    expect(sc.lines.filter((m) => m.type === "approval_request")).toEqual([]);
    expect(tools(w.fb)).not.toContain(tool);
    expect(JSON.stringify(w.stub.turns.at(-1))).toContain("can't tell which site");
  }, 120_000);

  it("reading a file: tab asks, and the card names the file", async () => {
    const req = await ask("snapshot", { page: 1 }, FILE);
    expect(req.summary).toBe(`On the local file ${FILE}: Read the page`);
    expect(req.page.url).toBe(FILE);
    expect(tools(w!.fb).filter((t) => t === "snapshot").length).toBeLessThanOrEqual(1); // the gate's own look only
  }, 120_000);

  it("a file: page with a password box is asked like any file, not refused as a sign-in", async () => {
    w = await world([toolUse(B("snapshot"), { page: 1 }), text("Done.")]);
    w.fb.page.url = FILE;
    w.fb.page.snapshot = '[1] textbox "Password"';
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ type: "job", id: "j1", text: "do it", shortcuts: [] });
    const first = await sc.waitFor((m) => m.type === "approval_request" || m.type === "done");
    expect(first.type).toBe("approval_request");
    expect(first.page.url).toBe(FILE);
  }, 120_000);
});
