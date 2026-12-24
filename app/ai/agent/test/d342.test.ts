import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { ACT_ALWAYS, ACT_FIELDS, actProblem, browserVerdict, focusResult, noteFocus, RULE, type View } from "../src/policy.ts";
import { newCtx, precheck, summarize } from "../src/gate.ts";

// d342: BrowserOS's act uses only some of a call's fields, by kind, and ignores the rest. The gate and
// the card read only those, and a call carrying any other is refused.
const ACT = "mcp__browseros__act";
const URL_ = "https://app.example.com/home";
const page: View = { url: URL_, snapshot: ["- Page URL: " + URL_, 'RootWebArea "Home"', '[3] textbox "Subject"', '[4] button "Pay"'].join("\n") };
const ctx = () => newCtx("tidy my things on app.example.com", []);
const on = (ref: string) => {
  const c = ctx();
  noteFocus(ACT, { page: 1, kind: "focus", ref }, "f", page, c);
  focusResult(c, "f", false);
  return c;
};
const judged = (input: Record<string, unknown>, c = ctx()) => browserVerdict(ACT, { page: 1, ...input }, page, c);

describe("d342: the gate judges the field the browser uses", () => {
  it("fill is judged by value, not by text", () => {
    expect(judged({ kind: "fill", ref: "3", text: "ok", value: "Hello\n" })).toEqual({ kind: "ask", rule: RULE.submit });
  });
  it("type is judged by text, not by value", () => {
    expect(judged({ kind: "type", text: "ok", value: "Hello\n" }, on("3"))).toEqual({ kind: "free", rule: RULE.typing });
    expect(judged({ kind: "type", value: "Hello\n" }, on("3"))).toEqual({ kind: "free", rule: RULE.typing });
  });
  it("press is judged by key alone, without modifiers", () => {
    expect(judged({ kind: "press", key: "a" }, on("4")).kind).toBe("ask");
    expect(judged({ kind: "press", key: "a", modifiers: ["Control"] }, on("4")).kind).toBe("ask");
  });
  it("the older press_key tool still reads modifiers", () => {
    const play: View = { url: URL_, snapshot: ["- Page URL: " + URL_, 'RootWebArea "Home"', '[5] button "Play"'].join("\n") };
    const c = ctx();
    noteFocus(ACT, { page: 1, kind: "focus", ref: "5" }, "f", play, c);
    focusResult(c, "f", false);
    expect(browserVerdict("mcp__browseros__press_key", { page: 1, key: "Enter", modifiers: ["Control"] }, play, c).kind).toBe("ask");
  });
  it("the card's line reads the same fields", () => {
    expect(summarize(ACT, { page: 1, kind: "press", text: "Delete" })).toBe("Press a key");
    expect(summarize(ACT, { page: 1, kind: "press", key: "Tab", value: "Delete" })).toBe("Press Tab");
    expect(summarize(ACT, { page: 1, kind: "press", key: "Enter", fields: [] })).toBe("Press Enter");
  });
  it("an empty list on a click doesn't lose what it focused", () => {
    const c = ctx();
    noteFocus(ACT, { page: 1, kind: "click", ref: "3", fields: [] }, "f", page, c);
    focusResult(c, "f", false);
    expect(judged({ kind: "type", text: "x" }, c).kind).toBe("free");
  });
});

describe("d342: a call with a field its kind doesn't use is refused", () => {
  const problem = (input: Record<string, unknown>) => actProblem(ACT, { page: 1, ...input });
  it.each<[string, Record<string, unknown>, string]>([
    ["text on fill", { kind: "fill", ref: "3", value: "x", text: "ok" }, "act kind=fill uses only ref, value, fields. Leave out text and send the call again."],
    ["text on press", { kind: "press", key: "Enter", text: "a" }, "act kind=press uses only key, ref. Leave out text and send the call again."],
    ["modifiers on press", { kind: "press", key: "a", modifiers: ["Control"] }, "act kind=press uses only key, ref. Leave out modifiers and send the call again."],
    ["another name beside ref", { kind: "click", ref: "3", element: 4 }, "act kind=click uses only ref. Leave out element and send the call again."],
    ["a point beside ref", { kind: "click", ref: "3", x: 0, y: 0 }, "act kind=click uses only ref. Leave out x, y and send the call again."],
    ["value on type", { kind: "type", text: "x", value: "y" }, "act kind=type uses only text, ref. Leave out value and send the call again."],
    ["a key alias with text", { kind: "key", text: "Enter" }, "act kind=key uses only key, ref. Leave out text and send the call again."],
    ["a double click with a value", { kind: "dblclick", ref: "3", value: "x" }, "act kind=dblclick uses only ref. Leave out value and send the call again."],
  ])("%s", (_name, input, want) => {
    expect(problem(input)).toBe(want);
  });
  it("empty extras and the fields that change nothing judged are fine", () => {
    expect(problem({ kind: "click", ref: "3", text: "", value: null, key: undefined, fields: [], uid: {} })).toBeUndefined();
    expect(problem({ kind: "click", ref: "3", session: "s", diff: "none", clear: true, button: "left", clickCount: 2, direction: "up", amount: 1 })).toBeUndefined();
  });
  it("type and press may still carry a ref, as d340 has it", () => {
    expect(problem({ kind: "type", ref: "3", text: "x" })).toBeUndefined();
    expect(problem({ kind: "press", ref: "3", key: "Enter" })).toBeUndefined();
  });
  it("only act is held to the table, and only for a kind it knows", () => {
    expect(actProblem("mcp__browseros__fill", { page: 1, element: 3, text: "x" })).toBeUndefined();
    expect(problem({ kind: "constructor", zap: 1 })).toBeUndefined();
  });
  it("the gate refuses it before anything else", async () => {
    expect(await precheck(ACT, { page: 1, kind: "fill", ref: "3", value: "x", text: "ok" }, async () => undefined)).toContain("Leave out text");
  });
});

// The installed BrowserOS's own list: a new kind or field fails here until the table places it.
describe("d342: the table covers act's schema", () => {
  const list = JSON.parse(readFileSync(fileURLToPath(new URL("./browseros-tools-list.json", import.meta.url)), "utf8")) as {
    tools: { name: string; inputSchema: { properties: Record<string, { enum?: string[] }>; additionalProperties: boolean } }[];
  };
  const schema = list.tools.find((t) => t.name === "act")!.inputSchema;
  const fields = Object.keys(schema.properties);
  it("is a strict schema", () => {
    expect(schema.additionalProperties).toBe(false);
  });
  it.each(schema.properties.kind.enum!)("kind %s has a row", (kind) => {
    expect(ACT_FIELDS.has(kind), kind).toBe(true);
  });
  it.each(fields)("field %s is placed", (field) => {
    expect(ACT_ALWAYS.has(field) || [...ACT_FIELDS.values()].some((row) => row.includes(field)), field).toBe(true);
  });
  it("the table names nothing the schema lacks", () => {
    expect([...ACT_FIELDS.keys()].sort()).toEqual([...schema.properties.kind.enum!].sort());
    for (const f of [...ACT_ALWAYS, ...[...ACT_FIELDS.values()].flat()]) expect(fields, f).toContain(f);
  });
});
