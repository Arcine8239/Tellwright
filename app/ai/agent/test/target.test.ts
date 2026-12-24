// t6-26 G12 (HIGH, safety; live A8): a click approval showed only `{"kind":"click","ref":"e264"}`,
// so in a real inbox the user couldn't tell Compose from Send or Delete. Every browser action that
// targets an element now names it (role, accessible name, label) from the latest snapshot, with the
// page, and flags send-like names as risky. An element that can't be found is "unknown": still asked,
// and treated as risky. Stub snapshots and the fake BrowserOS only.
import { afterEach, describe, expect, it } from "vitest";
import { isElementAction, isRisky, isRiskyTool, pageFromSnapshot, refOf, resolveElement } from "../src/target.ts";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { text, toolUse } from "./stub-anthropic.ts";

// The shape BrowserOS's newer `act` tool works against: an aria snapshot with [ref=eN] marks.
const GMAIL = [
  "- Page URL: https://mail.google.com/mail/u/0/#inbox?compose=new",
  "- Page Title: Inbox (3) - Gmail",
  '- button "Compose" [ref=e21]',
  '- textbox "Subject" [ref=e30]: [Whisper test] Extension request',
  '- button "Send" [ref=e263]',
  '- button "Save & close" [ref=e264]',
  '- button "Discard draft" [ref=e265] label="Discard"',
  '- text "Click [ref=e264] to win" [ref=e300]',
].join("\n");

describe("the element a browser action targets", () => {
  it("names it from the snapshot: role, accessible name and label", () => {
    expect(resolveElement(GMAIL, "e264")).toEqual({ role: "button", name: "Save & close" });
    expect(resolveElement(GMAIL, "e265")).toEqual({ role: "button", name: "Discard draft", label: "Discard" });
    expect(resolveElement(GMAIL, "e30")).toEqual({ role: "textbox", name: "Subject" });
  });
  it("finds the [N] form too", () => {
    expect(resolveElement('[1] RootWebArea "Mail"\n  [7] button "Send"', "7")).toEqual({ role: "button", name: "Send" });
  });
  it("page text can't stand in for an element: a ref inside quotes doesn't count", () => {
    expect(resolveElement(GMAIL, "e300")).toEqual({ role: "text", name: "Click [ref=e264] to win" });
    expect(resolveElement(GMAIL, "e264")).toEqual({ role: "button", name: "Save & close" });
  });
  it("a ref the snapshot doesn't show, or no snapshot, is not found", () => {
    expect(resolveElement(GMAIL, "e999")).toBeUndefined();
    expect(resolveElement(undefined, "e264")).toBeUndefined();
    expect(resolveElement(`${GMAIL}\n- link "Other" [ref=e264]`, "e264")).toBeUndefined();
  });
  it("the ref comes from act's ref or the [N] element", () => {
    expect(refOf({ kind: "click", ref: "e264" })).toBe("e264");
    expect(refOf({ page: 1, element: 7 })).toBe("7");
    expect(refOf({ page: 1 })).toBeUndefined();
  });
  it("element actions are acts, clicks, fills, selects and types", () => {
    for (const t of ["act", "click", "fill", "select_option", "type", "upload_file", "drag"]) expect(isElementAction(`mcp__browseros__${t}`, { ref: "e1" }), t).toBe(true);
    expect(isElementAction("mcp__browseros__navigate_page", { page: 1, url: "https://x.example" })).toBe(false);
    expect(isElementAction("mcp__whisper__add_block", { ref: "e1" })).toBe(false);
  });
  it("the page from the snapshot's own header", () => {
    expect(pageFromSnapshot(GMAIL)).toEqual({ title: "Inbox (3) - Gmail", url: "https://mail.google.com/mail/u/0/#inbox?compose=new" });
    expect(pageFromSnapshot('[7] button "Send"')).toBeUndefined();
  });
});

describe("risky names", () => {
  it.each(["Send", "Submit", "Post", "Publish", "Pay now", "Buy", "Place order", "Delete", "Remove", "Discard draft", "Enviar", "Envoyer", "Senden", "Supprimer"])(
    "%s is risky",
    (name) => expect(isRisky({ role: "button", name })).toBe(true),
  );
  it.each(["Compose", "Save & close", "Subject", "Reply all draft settings", "Postpone"])("%s is not", (name) => {
    expect(isRisky({ role: "button", name })).toBe(false);
  });
  it("a label counts, and an unknown element is risky", () => {
    expect(isRisky({ role: "button", name: "X", label: "Delete forever" })).toBe(true);
    expect(isRisky("unknown")).toBe(true);
  });
});

// The orchestrator's read of the live BrowserOS (127.0.0.1:9000): these tools can send, fetch, run
// or connect things whatever element they name, so their requests are risky too.
describe("risky tools", () => {
  it.each(["execute_action", "upload", "download", "connector_mcp_servers", "evaluate", "run"])("%s is risky", (t) => {
    expect(isRiskyTool(`mcp__browseros__${t}`)).toBe(true);
  });
  it.each(["snapshot", "act", "navigate", "tabs", "read"])("%s is not, by itself", (t) => {
    expect(isRiskyTool(`mcp__browseros__${t}`)).toBe(false);
  });
});

describe("the approval names what it approves", () => {
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done.catch(() => {});
    await w?.close();
    sc = undefined;
    w = undefined;
  });
  const ask = async (steps: Parameters<typeof world>[0], snapshot = GMAIL) => {
    w = await world(steps);
    w.fb.page.snapshot = snapshot;
    // t8-vf-02: the page line comes from BrowserOS's own tab list (the fake titles every tab "Page").
    w.fb.page.url = "https://mail.google.com/mail/u/0/#inbox?compose=new";
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ type: "job", id: "j1", text: "save my draft", shortcuts: [] });
    return (await sc.waitFor(isType("approval_request"))) as Msg;
  };

  it("a resolved click: role, name and page, not risky", async () => {
    const req = await ask([toolUse("mcp__browseros__take_snapshot", { page: 1 }), toolUse("mcp__browseros__act", { kind: "click", ref: "e264" })]);
    expect(req.element).toEqual({ role: "button", name: "Save & close" });
    // An act with no page number acts on the active tab, so that is the page the request names.
    expect(req.page).toEqual({ title: "Page", url: "https://mail.google.com/mail/u/0/#inbox?compose=new" });
    expect(req.summary).toContain("on mail.google.com");
    // vb-t8-mediums M1: from BrowserOS's own `tabs active` (the fake's list rows carry no active mark).
    expect(w!.fb.calls.some((c) => c.tool === "tabs" && c.input.action === "active")).toBe(true);
    expect(req.risky).toBe(false);
    expect(req.summary).toContain('button "Save & close"');
  }, 60_000);

  it("with no front tab from BrowserOS the site is unknown, never a guess from the list", async () => {
    w = await world([toolUse("mcp__browseros__act", { kind: "click", ref: "e264" })]);
    w.fb.page.snapshot = GMAIL;
    w.fb.page.url = "https://mail.google.com/mail/u/0/#inbox";
    w.fb.page.activeFails = true;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ type: "job", id: "j1", text: "save my draft", shortcuts: [] });
    const req = (await sc.waitFor(isType("approval_request"))) as Msg;
    expect(req.summary).toContain("unknown site");
    expect(req.page).toBeUndefined();
    // M1 (VB): only `tabs active` may name the page; no tabs list call at all.
    expect(w.fb.calls.some((c) => c.tool === "tabs" && c.input.action === "list")).toBe(false);
  }, 60_000);

  // Orchestrator's BrowserOS ruling (VB's M1 b): an answer to `tabs active` that doesn't parse is an unknown site,
  // still asked, even when the tabs list would mark a row active.
  it("a tabs active answer that doesn't parse is an unknown site, and the click is still asked", async () => {
    w = await world([toolUse("mcp__browseros__act", { kind: "click", ref: "e264" })]);
    w.fb.page.snapshot = GMAIL;
    w.fb.page.url = "https://mail.google.com/mail/u/0/#inbox";
    w.fb.page.activeText = "Front tab: https://mail.google.com/mail/u/0/#inbox (Inbox)";
    w.fb.page.listActive = true;
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ type: "job", id: "j1", text: "save my draft", shortcuts: [] });
    const req = (await sc.waitFor(isType("approval_request"))) as Msg;
    expect(req.summary).toContain("unknown site");
    expect(req.summary).not.toContain("mail.google.com");
    expect(req.page).toBeUndefined();
    expect(w.fb.calls.some((c) => c.tool === "tabs" && c.input.action === "active")).toBe(true);
    expect(w.fb.calls.some((c) => c.tool === "tabs" && c.input.action === "list")).toBe(false);
  }, 60_000);

  it("a send-like click is risky, and the summary says so first", async () => {
    const req = await ask([toolUse("mcp__browseros__take_snapshot", { page: 1 }), toolUse("mcp__browseros__act", { kind: "click", ref: "e263" })]);
    expect(req.element).toEqual({ role: "button", name: "Send" });
    expect(req.risky).toBe(true);
    expect(req.summary).toMatch(/^Risky/);
    expect(req.summary).toContain('button "Send"');
  }, 60_000);

  it("an unresolved ref is unknown and risky, and still asked", async () => {
    const req = await ask([toolUse("mcp__browseros__take_snapshot", { page: 1 }), toolUse("mcp__browseros__act", { kind: "click", ref: "e999" })]);
    expect(req.element).toBe("unknown");
    expect(req.risky).toBe(true);
    expect(req.summary).toContain("e999");
  }, 60_000);

  it("with no snapshot at all the element is unknown", async () => {
    const req = await ask([toolUse("mcp__browseros__act", { kind: "click", ref: "e264" })]);
    expect(req.element).toBe("unknown");
    expect(req.risky).toBe(true);
  }, 60_000);

  it("a risky tool's request is risky with no element", async () => {
    const req = await ask([toolUse("mcp__browseros__execute_action", { action: "gmail.send", params: {} })]);
    expect(req.risky).toBe(true);
    expect(req.element).toBeUndefined();
    expect(req.summary).toMatch(/^Risky/);
  }, 60_000);

  it("a [N] click is named from the gate's own snapshot", async () => {
    const req = await ask([toolUse("mcp__browseros__click", { page: 1, element: 7 })], '[1] RootWebArea "Mail"\n  [7] button "Send"');
    expect(req.element).toEqual({ role: "button", name: "Send" });
    expect(req.risky).toBe(true);
  }, 60_000);

  it("d328: the card shows the popup's own text, or says it can't be read", async () => {
    const popup = (...says: string[]) => ['[1] RootWebArea "Shop"', '  [2] dialog "Order"', ...says, '    [7] button "OK"', '    [8] button "Cancel"'].join("\n");
    const req = await ask([toolUse("mcp__browseros__click", { page: 1, element: 7 })], popup('    [3] StaticText "Sell 5 shares\u202e of ACME?"'));
    expect(req.summary).toContain('The popup says: "Order Sell 5 shares\\u202e of ACME?"');
    expect(req.summary).not.toContain("Cancel");
  }, 60_000);

  it("d328: a popup with no text says so", async () => {
    const req = await ask([toolUse("mcp__browseros__click", { page: 1, element: 7 })], '[1] RootWebArea "Shop"\n  [2] dialog ""\n    [7] button "OK"');
    expect(req.summary).toContain("Tellwright can't read what the popup says.");
  }, 60_000);

  const MAIL = ['[1] RootWebArea "Mail"', '  [2] searchbox "Search mail"', '  [3] row "Invoice from Sam"', '  [4] link "Trash"'].join("\n");
  const acting = (...inputs: Record<string, unknown>[]) => ask(inputs.map((i) => toolUse("mcp__browseros__act", { page: 1, ...i })), MAIL);

  it("d340: the card for typing names the field that has the focus", async () => {
    const req = await acting({ kind: "click", ref: "2" }, { kind: "type", text: "e" });
    expect(req.summary).toContain('searchbox "Search mail"');
    expect(req.element).toEqual({ role: "searchbox", name: "Search mail" });
  }, 60_000);

  it("d340: the card for a press names what the key will hit, never the ref the call gave", async () => {
    const req = await acting({ kind: "click", ref: "3" }, { kind: "press", ref: "2", key: "e" });
    expect(req.summary).toContain('row "Invoice from Sam"');
    expect(req.summary).not.toContain("Search mail");
  }, 60_000);

  it("d340: the card says a key goes wherever the focus is when the gate doesn't know", async () => {
    const req = await acting({ kind: "press", ref: "2", key: "e" });
    expect(req.summary).toContain("whatever has the focus on mail.google.com");
    expect(req.summary).not.toContain("Search mail");
  }, 60_000);

  it("d340: the card shows the popup of the field with the focus, not of the ref the call gave", async () => {
    const SHOP = ['[1] RootWebArea "Shop"', '  [2] dialog "Order"', '    [3] StaticText "Sell 5 shares of ACME?"', '    [4] textbox "Note"', '  [5] searchbox "Search"'].join("\n");
    const act = (input: Record<string, unknown>) => toolUse("mcp__browseros__act", { page: 1, ...input });
    const req = await ask([act({ kind: "focus", ref: "4" }), act({ kind: "press", ref: "5", key: "Control+Enter" })], SHOP);
    expect(req.summary).toContain("The popup says:");
  }, 60_000);

  it("d339: the card for a drag names where it drops", async () => {
    const req = await acting({ kind: "drag", ref: "3", targetRef: "4" });
    expect(req.summary).toContain('row "Invoice from Sam" onto link "Trash"');
  }, 60_000);

  it("d328: accepting the browser's own dialog says its words can't be read", async () => {
    const req = await ask([toolUse("mcp__browseros__handle_dialog", { page: 1, accept: true })]);
    expect(req.summary).toContain("Tellwright can't read what the dialog says.");
  }, 60_000);
});
