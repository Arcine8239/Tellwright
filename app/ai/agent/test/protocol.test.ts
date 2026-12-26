import { describe, expect, it } from "vitest";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { Ajv } from "ajv";
import { BROWSER_REFUSALS, BROWSER_STATES, parseIn, PAST_ENDINGS } from "../src/protocol.ts";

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

  // open_browser (A1, A3): the core builds on these, so each answer it may give has its own fixture.
  it("has the open_browser fixtures: the call and each answer", () => {
    const read = (f: string) => JSON.parse(readFileSync(join(root, "fixtures", f), "utf8"));
    const call = read("sidecar-tool-call-open-browser.json");
    expect(call).toMatchObject({ type: "tool_call", tool: "open_browser", input: {} });
    expect(call.request_id, "free: it never comes from a card").toBeUndefined();
    const ok = read("core-tool-result-open-browser.json");
    expect(ok).toMatchObject({ call_id: call.call_id, ok: true });
    expect(BROWSER_STATES).toContain(ok.data.state);
    expect(BROWSER_STATES).toEqual(["running", "started"]);
    const no = read("core-tool-result-open-browser-refused.json");
    expect(no).toMatchObject({ call_id: call.call_id, ok: false });
    expect(BROWSER_REFUSALS).toContain(no.error);
    expect(BROWSER_REFUSALS).toEqual(["not_installed", "only_neo", "start_failed"]);
    for (const m of [ok, no]) expect(parseIn(JSON.stringify(m))).toEqual(m);
  });

  // browser_status and past_jobs (B+2, B+3): free and read only; the core answers both.
  it("has the fixtures for browser_status and past_jobs", () => {
    const read = (f: string) => JSON.parse(readFileSync(join(root, "fixtures", f), "utf8"));
    for (const tool of ["browser_status", "past_jobs"]) {
      const slug = tool.replace("_", "-");
      const call = read(`sidecar-tool-call-${slug}.json`);
      expect(call).toMatchObject({ type: "tool_call", tool, input: {} });
      expect(call.request_id, "free").toBeUndefined();
      const reply = read(`core-tool-result-${slug}.json`);
      expect(reply).toMatchObject({ call_id: call.call_id, ok: true });
      expect(parseIn(JSON.stringify(reply))).toEqual(reply);
    }
    const state = read("core-tool-result-browser-status.json").data;
    expect(Object.keys(state)).toEqual(["installed", "running", "neo_open", "can_start"]);
    for (const v of Object.values(state)) expect(typeof v).toBe("boolean");
    const jobs = read("core-tool-result-past-jobs.json").data.jobs;
    expect(jobs.length).toBeGreaterThan(1);
    for (const j of jobs) {
      expect(Object.keys(j)).toEqual(["at", "text", "status", "reason"]);
      expect(PAST_ENDINGS).toContain(j.status);
      expect(j.reason === null, "a job that succeeded has no reason").toBe(j.status === "done");
    }
    expect(PAST_ENDINGS).toEqual(["done", "failed", "stopped", "declined"]);
    expect([...jobs].sort((a, b) => b.at.localeCompare(a.at)), "newest first").toEqual(jobs);
  });

  // C2: an earlier turn says how it ended and whether the user typed it; the answered job's own turn has its steps.
  it("takes history turns with how they ended, who wrote them and their steps", () => {
    const msg = JSON.parse(readFileSync(join(root, "fixtures", "core-job-history.json"), "utf8"));
    expect(parseIn(JSON.stringify(msg))).toEqual(msg);
    expect(msg.history.map((t: { typed: boolean }) => t.typed)).toEqual([false, true]);
    expect(msg.history[1].ending).toBe("failed");
    expect(msg.history[1].steps.map((s: { kind: string }) => s.kind)).toEqual(["text", "tool"]);
    const job = (turn: object) => JSON.stringify({ type: "job", id: "j1", text: "x", shortcuts: [], history: [turn] });
    const turn = { user: "a", typed: true, answer: "b", ending: "done" };
    expect(() => parseIn(job(turn))).not.toThrow();
    for (const ending of PAST_ENDINGS) expect(() => parseIn(job({ ...turn, ending }))).not.toThrow();
    expect(() => parseIn(job({ ...turn, ending: "lost" }))).toThrow();
    expect(() => parseIn(job({ ...turn, typed: "yes" }))).toThrow();
    expect(() => parseIn(job({ ...turn, steps: [{ title: "no kind" }] }))).toThrow();
    // A reply replays the turns: there is no reply field.
    expect(() => parseIn(job({ ...turn, reply: true }))).toThrow();
    // A turn that doesn't say is not counted as typed.
    expect(() => parseIn(job({ user: "a", answer: "b" }))).not.toThrow();
  });

  it("parseIn takes a core message and refuses anything else", () => {
    expect(parseIn('{"type":"approval","request_id":"toolu_1","allow":true}')).toEqual({ type: "approval", request_id: "toolu_1", allow: true });
    expect(() => parseIn('{"type":"approval","request_id":"toolu_1"}')).toThrow();
    expect(() => parseIn('{"type":"approval","request_id":"toolu_1","allow":true,"extra":1}')).toThrow();
    expect(() => parseIn('{"type":"done","job":"j1","result":"x"}')).toThrow();
    expect(() => parseIn("not json")).toThrow();
  });
});
