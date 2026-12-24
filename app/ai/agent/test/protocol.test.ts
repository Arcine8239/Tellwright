import { describe, expect, it } from "vitest";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { Ajv } from "ajv";
import { parseIn } from "../src/protocol.ts";

const root = join(import.meta.dirname, "..", "protocol");
const schema = JSON.parse(readFileSync(join(root, "schema.json"), "utf8"));
const fixtures = readdirSync(join(root, "fixtures")).filter((f) => f.endsWith(".json"));

describe("protocol_fixtures_valid", () => {
  const validate = new Ajv({ allErrors: true }).compile(schema);

  it("has a fixture for every message type", () => {
    const types = fixtures.map((f) => JSON.parse(readFileSync(join(root, "fixtures", f), "utf8")).type);
    expect(new Set(types)).toEqual(
      new Set(["job", "approval", "cancel", "op_result", "tool_result", "session", "approval_request", "log", "op", "tool_call", "done", "error", "cost", "step"]),
    );
  });

  it.each(fixtures)("%s validates against schema.json", (f) => {
    const msg = JSON.parse(readFileSync(join(root, "fixtures", f), "utf8"));
    expect(validate(msg), JSON.stringify(validate.errors)).toBe(true);
  });

  it("matches t12's dashboard op shapes: tab and block ids are integers", () => {
    const op = (o: object) => validate({ type: "op", op_id: "x", job: "j1", op: o });
    expect(validate({ type: "op_result", op_id: "x", ok: true, block_id: 12 })).toBe(true);
    expect(validate({ type: "op_result", op_id: "x", ok: true, tab_id: 3 })).toBe(true);
    expect(validate({ type: "op_result", op_id: "x", ok: true, block_id: "12" })).toBe(false);
    expect(op({ op: "create_tab", name: "Notes" })).toBe(true);
    expect(op({ op: "add_block", tab: 3, block_type: "text", fields: {} })).toBe(true);
    expect(op({ op: "add_block", tab: "Notes", block_type: "text", fields: {} })).toBe(false);
    expect(op({ op: "update_block", block_id: "b-1", fields: {} })).toBe(false);
    expect(op({ op: "remove_block", block_id: 4 })).toBe(true);
    expect(op({ op: "pin_block", block_id: 4, pinned: true })).toBe(true);
  });

  it("has R1's additive ops: append_rows and append_items", () => {
    const op = (o: object) => validate({ type: "op", op_id: "x", job: "j1", op: o });
    expect(op({ op: "append_rows", block_id: 5, rows: [["Dentist", 3, null]] })).toBe(true);
    expect(op({ op: "append_rows", block_id: 5, rows: [[{ a: 1 }]] })).toBe(false);
    expect(op({ op: "append_rows", block_id: 5, rows: ["flat"] })).toBe(false);
    expect(op({ op: "append_items", block_id: 6, items: ["eggs", { text: "milk", done: false }, { title: "Bug", column: "Doing" }] })).toBe(true);
    expect(op({ op: "append_items", block_id: "6", items: [] })).toBe(false);
    // Catalogue v2: table rows are objects keyed by column; a kanban append names its column.
    expect(op({ op: "append_rows", block_id: 5, rows: [{ item: "Compost", count: 87, done: true, note: null }] })).toBe(true);
    expect(op({ op: "append_items", block_id: 7, items: [{ title: "Report" }], column: "To do" })).toBe(true);
    expect(op({ op: "append_items", block_id: 7, items: [{ title: "Report" }], column: "" })).toBe(false);
  });

  it("has R1's fixtures: get_block lookup and the core's needs_approval refusal", () => {
    const names = new Set(fixtures);
    for (const f of ["sidecar-tool-call-get-block.json", "core-tool-result-get-block.json", "core-tool-result-get-block-missing.json", "core-op-result-needs-approval.json", "sidecar-op-append-rows.json", "sidecar-op-append-items.json", "sidecar-op-append-items-kanban.json"])
      expect(names.has(f), f).toBe(true);
  });

  it("parseIn takes a core message and refuses anything else", () => {
    expect(parseIn('{"type":"approval","request_id":"toolu_1","allow":true}')).toEqual({ type: "approval", request_id: "toolu_1", allow: true });
    expect(() => parseIn('{"type":"approval","request_id":"toolu_1"}')).toThrow();
    expect(() => parseIn('{"type":"approval","request_id":"toolu_1","allow":true,"extra":1}')).toThrow();
    expect(() => parseIn('{"type":"done","job":"j1","result":"x"}')).toThrow();
    expect(() => parseIn("not json")).toThrow();
  });
});
