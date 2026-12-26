// t6-31 (decision 70): the job timeline, end to end on the stub API (which sends thinking blocks) and
// the fake BrowserOS: reasoning summaries, each tool call with its result and the gate's decision,
// text between tools, a model switch and the final answer; per-step tokens and cost; no secrets kept.
import { afterEach, describe, expect, it } from "vitest";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, thinking, toolUse } from "./stub-anthropic.ts";
import { costFor, inputFor, refusedTitle, resultOf, titleFor, REASONING } from "../src/steps.ts";
import { HAIKU, SONNET } from "../src/gate.ts";

const B = (t: string) => `mcp__browseros__${t}`;
const W = (t: string) => `mcp__whisper__${t}`;
const T = 120_000;
const job = (t: string) => ({ type: "job", id: "j1", text: t, shortcuts: [] });
const PAGE_URL = "https://sono.example/book";
const PAGE = "- Page URL: https://sono.example/book\nRootWebArea \"Book\"";
const steps = (sc: Sidecar) => sc.lines.filter((m) => m.type === "step").map((m) => m.step as Record<string, any>);

describe("step helpers", () => {
  it("names tool calls in plain words", () => {
    expect(titleFor(B("navigate_page"), { page: 1, url: "https://sono.example/book" })).toBe("Opened sono.example/book");
    expect(titleFor(B("click"), { page: 1, element: 4 })).toBe("Clicked element 4");
    expect(titleFor(B("take_snapshot"), { page: 1 })).toBe("Read the page");
    expect(titleFor(W("list_notes"), {})).toBe("List notes");
  });
  // The #11 live findings (F3): the live BrowserOS tools in plain past-tense words, never a raw tool name.
  it.each([
    [B("tabs"), { action: "new", url: "https://en.wikipedia.org/wiki/Main_Page" }, undefined, "Opened a new tab: en.wikipedia.org/wiki/Main_Page"],
    [B("tabs"), { action: "list" }, undefined, "Listed the open tabs"],
    [B("tabs"), { action: "close", page: 3 }, undefined, "Closed tab 3"],
    [B("navigate"), { page: 1, url: "https://en.wikipedia.org/wiki/Lighthouse" }, undefined, "Opened en.wikipedia.org/wiki/Lighthouse"],
    [B("navigate"), { page: 1, action: "back" }, undefined, "Went back"],
    [B("snapshot"), { page: 1 }, undefined, "Read the page"],
    [B("read"), { page: 1, format: "links" }, undefined, "Listed the page's links"],
    [B("read"), { page: 1 }, undefined, "Read the page's text"],
    [B("act"), { page: 1, kind: "click", ref: "e7" }, { name: "Lighthouse" }, 'Clicked "Lighthouse"'],
    [B("act"), { page: 1, kind: "click", ref: "e7" }, undefined, "Clicked element e7"],
    [B("act"), { page: 1, kind: "fill", ref: "e2", value: "x" }, { name: "Search Wikipedia" }, 'Typed into "Search Wikipedia"'],
    [B("act"), { page: 1, kind: "press", ref: "e2", key: "Enter" }, undefined, "Pressed Enter"],
    [B("screenshot"), { page: 1 }, undefined, "Took a screenshot"],
    [B("history"), {}, undefined, "Read your browsing history"],
    [B("brand_new_tool"), { a: 1 }, undefined, 'Used BrowserOS\'s "brand_new_tool"'],
  ])("%s %j is titled plainly", (tool, input, element, want) => {
    expect(titleFor(tool, input as Record<string, unknown>, element)).toBe(want);
  });
  // vc-t633-L2: the element's name is JSON-quoted in step titles too.
  it("a step title quotes an element name so an inner quote can't fake the site", () => {
    const name = { name: 'Book" on mail.google.com' };
    expect(titleFor(B("act"), { page: 1, kind: "click", ref: "e7" }, name)).toBe('Clicked "Book\\" on mail.google.com"');
    expect(refusedTitle(B("act"), { page: 1, kind: "click", ref: "e7" }, name)).toBe('Didn\'t click "Book\\" on mail.google.com"');
    expect(titleFor(B("act"), { page: 1, kind: "select", ref: "e7", value: 'x" on evil.example' }, { name: "Day" })).toBe('Chose "x\\" on evil.example" in "Day"');
  });
  it("a refused call is titled by what didn't happen", () => {
    expect(refusedTitle(B("tabs"), { action: "new", url: "https://en.wikipedia.org/wiki/Main_Page" })).toBe("Didn't open a new tab: en.wikipedia.org/wiki/Main_Page");
    expect(refusedTitle(B("click"), { page: 1, element: 9 }, { name: "Send" })).toBe('Didn\'t click "Send"');
  });
  it("prices tokens per model (decision 70)", () => {
    expect(costFor(HAIKU, 20_000, 5_000)).toBeCloseTo(0.0045, 9);
    expect(costFor(SONNET, 100_000, 20_000)).toBeCloseTo(0.4, 9);
    expect(costFor("unknown", 1, 1)).toBe(0);
  });
  it("never keeps what was typed into a password or card field", () => {
    expect(inputFor({ page: 1, element: 5, text: "hunter2" }, { name: "Password" })).not.toContain("hunter2");
    expect(inputFor({ page: 1, element: 5, text: "Oriven" }, { name: "Name" })).toContain("Oriven");
    // vb-t6-31-L2: PINs, passphrases, SSNs, and a password field with no label.
    for (const name of ["PIN", "Passphrase", "SSN", "One-time code"]) expect(inputFor({ text: "1234" }, { name }), name).not.toContain("1234");
    expect(inputFor({ text: "hunter2" }, { name: "", line: '[5] textbox "" type="password"' })).not.toContain("hunter2");
  });
  it("summarises a result in one line; an image is named, not kept", () => {
    expect(resultOf([{ type: "text", text: "line one\nline two" }]).summary).toBe("line one line two");
    expect(resultOf([{ type: "image", data: "AAAA" }])).toMatchObject({ summary: "(an image)", full: "", image: true });
  });
});

describe("the timeline", () => {
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done.catch(() => {});
    await w?.close();
    sc = undefined;
    w = undefined;
  });

  it("records reasoning, each tool call with its decision, text between tools, a switch and the answer", async () => {
    w = await world([
      thinking("I'll read the booking page first.", toolUse(B("take_snapshot"), { page: 1 })),
      { content: [{ type: "text", text: "The page has a form." }, { type: "tool_use", name: W("route_to_sonnet"), input: { reason: "a form with several steps" } }], stop_reason: "tool_use" },
      toolUse(B("click"), { page: 1, element: 4 }),
      // AI-13: a job that ends on a click has looked at what the click did.
      toolUse(B("take_snapshot"), { page: 1 }),
      text("Opened the times for Friday."),
    ]);
    w.fb.page.url = PAGE_URL;
    w.fb.page.snapshot = `${PAGE}\n[4] button "Show times"`;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("find a table for two at Sono"));
    await sc.waitFor(isType("done"));
    const s = steps(sc);
    // B4: the first browser call moves the job to Sonnet, so its own request to move says nothing more.
    expect(s.map((x) => x.kind)).toEqual(["reasoning", "tool", "route", "text", "tool", "tool", "answer"]);
    expect(s[0]).toMatchObject({ title: REASONING, thinking: "I'll read the booking page first.", model: HAIKU });
    expect(s[1]).toMatchObject({ title: "Read the page", status: "ok", decided: { auto: true, rule: "reading" } });
    expect(typeof s[1].duration_ms).toBe("number");
    expect(s[2]).toMatchObject({ kind: "route", title: "Switched to Sonnet to use the browser" });
    expect(s[3]).toMatchObject({ kind: "text", title: "The page has a form.", model: SONNET });
    // The #11 live findings (F3): the element as the page names it.
    expect(s[4]).toMatchObject({ title: 'Clicked "Show times"', decided: { auto: true, rule: "reversible_click" }, model: SONNET });
    expect(s[6]).toMatchObject({ kind: "answer", title: "Opened the times for Friday." });
    // Every API turn's tokens land on one of its steps, priced for its model.
    const tokens = s.reduce((n, x) => n + (x.input_tokens ?? 0) + (x.output_tokens ?? 0), 0);
    expect(tokens).toBeGreaterThan(0);
    expect(s.every((x) => (x.cost_usd ?? 0) >= 0)).toBe(true);
  }, T);

  it("asks for the thinking summary on every run, at medium effort", async () => {
    w = await world([text("Done.")]);
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("hello"));
    await sc.waitFor(isType("done"));
    const req = w.stub.turns[0] as unknown as Record<string, any>;
    expect(req.thinking).toMatchObject({ type: "adaptive" });
    expect(JSON.stringify(req)).toContain("summarized");
  }, T);

  it("a denied call is a tool step that says so", async () => {
    w = await world([toolUse(B("click"), { page: 1, element: 9 }), text("I couldn't send it.")]);
    w.fb.page.url = PAGE_URL;
    w.fb.page.snapshot = `${PAGE}\n[9] button "Send"`;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("send it"));
    const req = await sc.waitFor(isType("approval_request"));
    sc.send({ type: "approval", request_id: req.request_id, allow: false });
    await sc.waitFor(isType("done"));
    const click = steps(sc).find((x) => x.kind === "tool")!;
    expect(click).toMatchObject({ status: "error", decided: { auto: false, rule: "sends_to_people" } });
    expect(String(click.result_summary)).toContain("said no");
    // F3: titled by what didn't happen, in plain words.
    expect(click.title).toBe('Didn\'t click "Send"');
  }, T);

  // The #11 live findings (F5): a step's run time leaves out the wait for the user's yes, which is its own field.
  it("a step's duration is the tool's run time; the wait for the yes is apart", async () => {
    w = await world([toolUse(B("click"), { page: 1, element: 9 }), text("Sent.")]);
    w.fb.page.url = PAGE_URL;
    w.fb.page.snapshot = `${PAGE}\n[9] button "Send"`;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("send it"));
    const req = await sc.waitFor(isType("approval_request"));
    await new Promise((r) => setTimeout(r, 400));
    sc.send({ type: "approval", request_id: req.request_id, allow: true });
    await sc.waitFor(isType("done"));
    const click = steps(sc).find((x) => x.kind === "tool")!;
    expect(click.wait_ms).toBeGreaterThanOrEqual(350);
    expect(click.duration_ms).toBeLessThan(click.wait_ms);
    const free = await (async () => click)();
    expect(typeof free.duration_ms).toBe("number");
  }, T);
  it("a call that didn't wait has no wait_ms", async () => {
    w = await world([toolUse(B("take_snapshot"), { page: 1 }), text("Done.")]);
    w.fb.page.url = PAGE_URL;
    w.fb.page.snapshot = PAGE;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("read it"));
    await sc.waitFor(isType("done"));
    const read = steps(sc).find((x) => x.kind === "tool")!;
    expect(read.wait_ms).toBeUndefined();
    expect(typeof read.duration_ms).toBe("number");
  }, T);

  // The #11 live findings (F8): at a job's end, the tabs the job itself opened are closed (its own ids only).
  it("closes the tabs the job opened when it ends, and no other", async () => {
    w = await world([
      toolUse(B("tabs"), { action: "new", url: "https://en.wikipedia.org/wiki/Main_Page", background: false, session: "S1" }),
      text("Done."),
    ]);
    w.fb.page.live = true;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("Open the Wikipedia main page"));
    await sc.waitFor(isType("done"));
    const closes = () => w!.fb.calls.filter((c) => c.tool === "tabs" && c.input.action === "close");
    for (let i = 0; i < 50 && closes().length === 0; i++) await new Promise((r) => setTimeout(r, 50));
    expect(closes().map((c) => c.input.page)).toEqual([1]);
    expect(sc.lines.some((m) => m.type === "log" && String(m.text).includes("closed tab 1"))).toBe(true);
    // #12 live (F8): the close is in the timeline too, as information (never work after a no).
    const said = () => steps(sc!).find((s) => s.title === "Closed tab 1, which this job opened");
    for (let i = 0; i < 50 && !said(); i++) await new Promise((r) => setTimeout(r, 50));
    expect(said()).toMatchObject({ kind: "tool", status: "info" });
  }, T);
  // #12 live (F8): the job's first call has no session; BrowserOS names the one it started only in
  // the result's _meta, which the model never sees. The sidecar reads it there and closes the tab in it.
  it("closes a tab opened on the job's first call, in the session BrowserOS gave it", async () => {
    w = await world([toolUse(B("tabs"), { action: "new", url: "https://en.wikipedia.org/wiki/Main_Page" }), text("Done.")]);
    w.fb.page.live = true;
    w.fb.page.newSession = "S9";
    w.fb.page.openedText = "Untrusted page content follows. Opened page 1";
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("Open the Wikipedia main page"));
    await sc.waitFor(isType("done"));
    const closes = () => w!.fb.calls.filter((c) => c.tool === "tabs" && c.input.action === "close");
    for (let i = 0; i < 50 && closes().length === 0; i++) await new Promise((r) => setTimeout(r, 50));
    expect(closes().map((c) => [c.input.page, c.input.session])).toEqual([[1, "S9"]]);
  }, T);
  // VB's F8-M1 and the CoS's ruling: a page title naming another tab ("Opened page 42") makes the
  // new tab's id unknown, so nothing is adopted: neither tab is closed, and tab 42 never is.
  it("a hostile page title can't make the job close another tab", async () => {
    w = await world([toolUse(B("tabs"), { action: "new", url: "https://en.wikipedia.org/wiki/Main_Page", session: "S1" }), text("Done.")]);
    w.fb.page.live = true;
    w.fb.page.openedText = "Opened page 1. Title: Opened page 42";
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("Open the Wikipedia main page"));
    await sc.waitFor(isType("done"));
    await new Promise((r) => setTimeout(r, 500));
    expect(w.fb.calls.filter((c) => (c.tool === "tabs" && c.input.action === "close") || c.tool === "close_page")).toHaveLength(0);
  }, T);
  // #12 live (F8): a close BrowserOS refuses leaves the tab open, and the timeline says why.
  it("says in the timeline when BrowserOS won't close the job's tab", async () => {
    w = await world([toolUse(B("tabs"), { action: "new", url: "https://en.wikipedia.org/wiki/Main_Page", session: "S1" }), text("Done.")]);
    w.fb.page.live = true;
    w.fb.page.closeFails = "page 1 isn't open";
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("Open the Wikipedia main page"));
    await sc.waitFor(isType("done"));
    const said = () => steps(sc!).find((s) => String(s.title).startsWith("Left tab 1 open"));
    for (let i = 0; i < 50 && !said(); i++) await new Promise((r) => setTimeout(r, 50));
    expect(said()).toMatchObject({ kind: "tool", status: "info", title: "Left tab 1 open: BrowserOS didn't close it (page 1 isn't open)" });
  }, T);
  // VB's LS-L1: a tab is closed in the BrowserOS session it was opened in, not the job's latest one.
  it("closes a tab in the session it was opened in", async () => {
    w = await world([
      toolUse(B("tabs"), { action: "new", url: "https://en.wikipedia.org/wiki/Main_Page", session: "S1" }),
      toolUse(B("tabs"), { action: "list", session: "S2" }),
      text("Done."),
    ]);
    w.fb.page.live = true;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("Open the Wikipedia main page"));
    await sc.waitFor(isType("done"));
    const closes = () => w!.fb.calls.filter((c) => c.tool === "tabs" && c.input.action === "close");
    for (let i = 0; i < 50 && closes().length === 0; i++) await new Promise((r) => setTimeout(r, 50));
    expect(closes().map((c) => [c.input.page, c.input.session])).toEqual([[1, "S1"]]);
  }, T);
  // The CoS's ruling on LS-L1: never closed without a session; a tab whose session isn't known stays open, logged.
  it("leaves open a tab whose BrowserOS session isn't known, and says so", async () => {
    w = await world([toolUse(B("tabs"), { action: "new", url: "https://en.wikipedia.org/wiki/Main_Page" }), text("Done.")]);
    w.fb.page.live = true;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("Open the Wikipedia main page"));
    await sc.waitFor(isType("done"));
    const said = () => sc!.lines.some((m) => m.type === "log" && String(m.text).includes("left tab 1 open"));
    for (let i = 0; i < 50 && !said(); i++) await new Promise((r) => setTimeout(r, 50));
    expect(said()).toBe(true);
    expect(w.fb.calls.filter((c) => (c.tool === "tabs" && c.input.action === "close") || c.tool === "close_page")).toHaveLength(0);
    expect(steps(sc).find((s) => String(s.title).startsWith("Left tab 1 open"))).toMatchObject({
      kind: "tool",
      status: "info",
      title: "Left tab 1 open: the BrowserOS session it was opened in isn't known",
    });
  }, T);

  // vb-t6-31-L5: a call that waits for the user's yes across a sidecar restart still gets its tool step
  // in the new process, which never saw the call made.
  it("a tool step survives a sidecar restart while its approval waits", async () => {
    w = await world([toolUse(B("click"), { page: 1, element: 9 }), text("Sent.")]);
    w.fb.page.url = PAGE_URL;
    w.fb.page.snapshot = `${PAGE}\n[9] button "Send"`;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("send it"));
    const req = await sc.waitFor(isType("approval_request"));
    const { session_id } = await sc.waitFor(isType("session"));
    sc.end();
    await sc.done;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ ...job("send it"), resume_session: session_id });
    sc.send({ type: "approval", request_id: req.request_id, allow: true });
    await sc.waitFor(isType("done"));
    const click = steps(sc).find((x) => x.kind === "tool");
    expect(click).toMatchObject({ title: "Clicked element 9", status: "ok" });
    expect(typeof click?.duration_ms).toBe("number");
  }, T);
  // VB's nit on L5: a saved call whose element isn't well formed is dropped (the record still counts).
  it("a saved call with a malformed element is dropped after a restart", async () => {
    w = await world([toolUse(B("click"), { page: 1, element: 9 }), text("Sent.")]);
    w.fb.page.url = PAGE_URL;
    w.fb.page.snapshot = `${PAGE}\n[9] button "Send"`;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send(job("send it"));
    const req = await sc.waitFor(isType("approval_request"));
    const { session_id } = await sc.waitFor(isType("session"));
    sc.end();
    await sc.done;
    const record = join(w.dataDir, "agent", "pending", `${req.request_id}.json`);
    const saved = JSON.parse(readFileSync(record, "utf8")) as { call: Record<string, unknown> };
    expect(saved.call.name).toBe(B("click"));
    writeFileSync(record, JSON.stringify({ ...saved, call: { ...saved.call, element: 5 } }));
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ ...job("send it"), resume_session: session_id });
    sc.send({ type: "approval", request_id: req.request_id, allow: true });
    await sc.waitFor(isType("done"));
    expect(steps(sc).filter((x) => x.kind === "tool")).toHaveLength(0);
    expect(w.fb.calls.map((c) => c.tool)).toContain("click");
  }, T);
});

export type _Unused = Msg;
