// The block catalogue v2 (the Component Library's app/ui/src/blocks/catalogue.json), as the sidecar reads it,
// plus ruling 2's limits. The sidecar checks before it sends an op; the core checks again.
import { describe, expect, it } from "vitest";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { CATALOGUE, limits, loadCatalogue } from "../src/catalogue.ts";

const V1 = ["text", "list", "notes_table", "timer", "link"];
const URL_KEYS = /^(url|src|link|thumbnail|maps_url|image_url|.*_url)$/;
type Schema = Record<string, any>;

// Every string and array in a schema, with its path (property names; [] for array items).
function walk(s: Schema, path: string, out: { path: string; s: Schema }[] = []) {
  if (!s || typeof s !== "object") return out;
  if (s.type === "string" || s.type === "array") out.push({ path, s });
  for (const [k, v] of Object.entries(s.properties ?? {})) walk(v as Schema, `${path}.${k}`, out);
  if (s.items) walk(s.items, `${path}[]`, out);
  for (const k of ["anyOf", "oneOf", "allOf"]) (s[k] ?? []).forEach((v: Schema, i: number) => walk(v, `${path}|${i}`, out));
  if (s.additionalProperties && typeof s.additionalProperties === "object") walk(s.additionalProperties, `${path}{}`, out);
  return out;
}

describe("catalogue v2 (drift: the sidecar's view of the Component Library's catalogue)", () => {
  it("is version 2 and keeps the five v1 types", () => {
    expect(CATALOGUE.version).toBe(2);
    expect(CATALOGUE.types.length).toBeGreaterThanOrEqual(50);
    for (const t of V1) expect(CATALOGUE.types).toContain(t);
  });

  it("v1 blocks still pass, field for field", () => {
    expect(CATALOGUE.check("text", { body: "hi" })).toBeUndefined();
    expect(CATALOGUE.check("list", { items: ["milk"] })).toBeUndefined();
    expect(CATALOGUE.check("notes_table", { columns: ["Note"], rows: [["Dentist Tuesday 3pm"]] })).toBeUndefined();
    expect(CATALOGUE.check("timer", { label: "Tea", seconds: 180, started_at: "2026-11-29T21:00:00+09:00" })).toBeUndefined();
    expect(CATALOGUE.check("link", { title: "Bookings", url: "https://bookings.example.org" })).toBeUndefined();
  });

  it.each(CATALOGUE.types)("%s: its own example passes the schema and ruling 2's limits", (t) => {
    expect(CATALOGUE.check(t, CATALOGUE.describe(t)!.example)).toBeUndefined();
  });

  it.each(CATALOGUE.types)("%s: every URL field is http(s) or https only, and at most 2048 characters", (t) => {
    for (const { path, s } of walk(CATALOGUE.describe(t)!.fields, t)) {
      const key = path.split(".").at(-1)!.replace(/\[\]$/, "");
      if (s.type !== "string" || !URL_KEYS.test(key)) continue;
      // http(s), or https only where decision 16 asks for it (remote images).
      expect(["^https?:\\/\\/", "^https:\\/\\/"], path).toContain(s.pattern);
      expect(s.maxLength, path).toBeLessThanOrEqual(2048);
    }
  });

  it.each(CATALOGUE.types)("%s: every string and array is bounded within ruling 2", (t) => {
    for (const { path, s } of walk(CATALOGUE.describe(t)!.fields, t)) {
      if (s.type === "array") expect(s.maxItems, path).toBeLessThanOrEqual(1000);
      const bounded = s.enum !== undefined || s.const !== undefined || s.pattern !== undefined || s.maxLength !== undefined;
      if (s.type === "string") expect(bounded, `${path} has no bound`).toBe(true);
      if (s.type === "string" && s.maxLength !== undefined) expect(s.maxLength, path).toBeLessThanOrEqual(20000);
    }
  });
});

// Decision 19: every field that stores job text a click runs later is marked `job_text: true` in the catalogue.
describe("job_text fields (decision 19)", () => {
  it("knows the job-text fields of actions and form, and that a list has none", () => {
    expect(CATALOGUE.jobText("actions")).toContain("buttons[].job");
    expect(CATALOGUE.jobText("form")).toContain("submit_job");
    expect(CATALOGUE.jobText("list")).toEqual([]);
    expect(CATALOGUE.jobText("iframe")).toEqual([]);
  });
  it("reads the mark from the catalogue for any type", () => {
    const dir = mkdtempSync(join(tmpdir(), "cat-"));
    const file = join(dir, "catalogue.json");
    const fields = { type: "object", properties: { steps: { type: "array", maxItems: 5, items: { type: "object", properties: { run: { type: "string", maxLength: 100, job_text: true } } } } } };
    writeFileSync(file, JSON.stringify({ version: 2, blocks: [{ type: "macro", title: "Macro", category: "inputs", summary: "", use_when: "", size: "s", live: false, append: null, fields, example: {} }] }));
    expect(loadCatalogue(file).jobText("macro")).toEqual(["steps[].run"]);
  });
  it("finds the job texts a block's fields set", () => {
    expect(CATALOGUE.jobTexts("actions", { buttons: [{ label: "A", job: "list unread mail" }, { label: "B", job: "start a timer" }] })).toEqual(["list unread mail", "start a timer"]);
    expect(CATALOGUE.jobTexts("form", { fields: [], submit_job: "Add {kind}" })).toEqual(["Add {kind}"]);
    expect(CATALOGUE.jobTexts("form", { fields: [] })).toEqual([]);
    expect(CATALOGUE.jobTexts("list", { items: ["job"] })).toEqual([]);
  });
});

describe("CATALOGUE.check", () => {
  it("refuses an unknown type", () => {
    expect(CATALOGUE.check("iframe", {})).toMatch(/Unknown block type "iframe"/);
  });
  it("refuses a non-http(s) URL", () => {
    expect(CATALOGUE.check("link", { title: "x", url: "javascript:alert(1)" })).toMatch(/url/);
    expect(CATALOGUE.check("link", { title: "x", url: "file:///C:/Windows" })).toMatch(/url/);
  });
  it("refuses a missing required field and an extra field, saying which", () => {
    expect(CATALOGUE.check("text", {})).toMatch(/body/);
    expect(CATALOGUE.check("text", { body: "x", html: "<b>x</b>" })).toMatch(/html/);
  });
  it("refuses over-limit data (ruling 2)", () => {
    const rows = Array.from({ length: 501 }, () => ["x"]);
    expect(CATALOGUE.check("notes_table", { columns: ["a"], rows })).toBeDefined();
    expect(CATALOGUE.check("notes_table", { columns: Array.from({ length: 13 }, (_, i) => `c${i}`), rows: [] })).toBeDefined();
    expect(CATALOGUE.check("notes_table", { columns: ["a"], rows: [["x".repeat(2001)]] })).toBeDefined();
    expect(CATALOGUE.check("text", { body: "x".repeat(20001) })).toBeDefined();
    expect(CATALOGUE.check("text", { body: "x".repeat(20000) })).toBeUndefined();
  });
  it("keeps its error short enough for a tool result", () => {
    const e = CATALOGUE.check("notes_table", { columns: [1, 2, 3], rows: [[{}], [{}], [{}]] })!;
    expect(e.length).toBeLessThan(1000);
  });
});

describe("limits (ruling 2, defence in depth on any fields)", () => {
  it.each([
    ["a 1001-point series", { values: Array.from({ length: 1001 }, () => 1) }],
    ["501 rows", { rows: Array.from({ length: 501 }, () => ["x"]) }],
    ["13 columns", { columns: Array.from({ length: 13 }, () => "c") }],
    ["a 2001-character string", { label: "x".repeat(2001) }],
    ["a 20001-character body", { body: "x".repeat(20001) }],
    ["a block over 256 KB", { body: "x".repeat(20000), more: Array.from({ length: 300 }, () => "y".repeat(1000)) }],
  ])("refuses %s", (_name, fields) => {
    expect(limits(fields)).toMatch(/too_large/);
  });
  it.each([
    ["a 1000-point series", { values: Array.from({ length: 1000 }, () => 1) }],
    ["500 rows of 12", { columns: Array.from({ length: 12 }, () => "c"), rows: Array.from({ length: 500 }, () => Array.from({ length: 12 }, () => "x")) }],
    ["a 20000-character body", { body: "x".repeat(20000) }],
    ["a 20000-character code", { code: "x".repeat(20000) }],
  ])("allows %s", (_name, fields) => {
    expect(limits(fields)).toBeUndefined();
  });
});

describe("CATALOGUE.describe and index", () => {
  it("describe_block gives the summary, when to use it, the fields schema and an example", () => {
    const d = CATALOGUE.describe("checklist")!;
    expect(d).toMatchObject({ type: "checklist", summary: expect.any(String), use_when: expect.any(String), append: "items" });
    expect(d.fields.properties.items).toBeDefined();
    expect(d.example).toBeDefined();
    expect(CATALOGUE.describe("iframe")).toBeUndefined();
  });
  it("the index names every type, and stays short (add_block's description carries only this)", () => {
    const index = CATALOGUE.index();
    for (const t of CATALOGUE.types) expect(index).toMatch(new RegExp(`\\b${t}\\b`));
    expect(index.length).toBeLessThan(2000);
  });
});

describe("CATALOGUE.checkAppend (R1's additive ops, against each block's own item schema)", () => {
  it("rows for notes_table and table, in each one's row shape", () => {
    expect(CATALOGUE.checkAppend("notes_table", "append_rows", [["Dentist Tuesday 3pm"]])).toBeUndefined();
    expect(CATALOGUE.checkAppend("table", "append_rows", [{ name: "Soil", mark: 87, done: true }])).toBeUndefined();
    expect(CATALOGUE.checkAppend("notes_table", "append_rows", [[{ a: 1 }]])).toBeDefined();
  });
  it("items for list, checklist and the other append types", () => {
    expect(CATALOGUE.checkAppend("list", "append_items", ["eggs"])).toBeUndefined();
    expect(CATALOGUE.checkAppend("checklist", "append_items", [{ text: "Buy milk", done: false }])).toBeUndefined();
    expect(CATALOGUE.checkAppend("checklist", "append_items", ["Buy milk"])).toBeDefined();
  });
  it("kanban needs a column name", () => {
    expect(CATALOGUE.checkAppend("kanban", "append_items", [{ title: "Report" }])).toMatch(/column/);
    expect(CATALOGUE.checkAppend("kanban", "append_items", [{ title: "Report" }], "To do")).toBeUndefined();
  });
  it("refuses the wrong op or a type with no append", () => {
    expect(CATALOGUE.checkAppend("list", "append_rows", [["x"]])).toMatch(/wrong_block_type/);
    expect(CATALOGUE.checkAppend("notes_table", "append_items", ["x"])).toMatch(/wrong_block_type/);
    expect(CATALOGUE.checkAppend("text", "append_items", ["x"])).toMatch(/wrong_block_type/);
    expect(CATALOGUE.checkAppend("iframe", "append_items", ["x"])).toMatch(/Unknown block type/);
  });
  it("refuses more than 500 at once", () => {
    expect(CATALOGUE.checkAppend("list", "append_items", Array.from({ length: 501 }, () => "x"))).toMatch(/too_large/);
  });
});
