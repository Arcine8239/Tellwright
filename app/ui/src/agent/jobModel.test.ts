// t6-31 (decision 70): the job list's order and the run line's numbers.
import { describe, expect, test } from "vitest";
import type { JobRow, RequestRow } from "@/bindings";
import { formatDuration, formatTokens, isLive, jobsWithAsks, modelName, orderJobs, placeAsks } from "./jobModel";

const job = (id: string, status: string, created_at: string) => ({ id, status, created_at });

describe("orderJobs", () => {
  test("jobs that need you first, then live ones, then the rest, newest first in each group", () => {
    const jobs = [
      job("done-old", "done", "2026-12-01T08:00:00Z"),
      job("running", "running", "2026-12-01T09:42:00Z"),
      job("waiting", "waiting", "2026-12-01T09:41:00Z"),
      job("done-new", "done", "2026-12-01T09:15:00Z"),
      job("ceiling", "ceiling", "2026-11-29T20:10:00Z"),
      job("queued", "queued", "2026-12-01T09:43:00Z"),
      job("error", "error", "2026-11-30T16:02:00Z"),
    ];
    expect(orderJobs(jobs).map((j) => j.id)).toEqual(["waiting", "ceiling", "queued", "running", "done-new", "done-old", "error"]);
  });

  test("an unknown status sorts with the finished jobs", () => {
    expect(orderJobs([job("x", "mystery", "2026-12-01T10:00:00Z"), job("w", "waiting", "2026-12-01T09:00:00Z")]).map((j) => j.id)).toEqual([
      "w",
      "x",
    ]);
  });
});

describe("isLive", () => {
  test("a job Stop all can still stop", () => {
    expect(["running", "waiting", "ceiling", "queued", "paused"].every(isLive)).toBe(true);
    expect(["done", "error", "cancelled", "mystery"].some(isLive)).toBe(false);
  });
});

describe("the run line", () => {
  test("durations read as seconds, then minutes and seconds", () => {
    expect(formatDuration(38_400)).toBe("38 s");
    expect(formatDuration(91_000)).toBe("1 m 31 s");
    expect(formatDuration(362_000)).toBe("6 m 02 s");
    expect(formatDuration(400)).toBe("0.4 s");
    expect(formatDuration(null)).toBe("");
  });

  test("tokens read in thousands", () => {
    expect(formatTokens(36_000)).toBe("36k");
    expect(formatTokens(9_800)).toBe("9.8k");
    expect(formatTokens(412)).toBe("0.4k");
    expect(formatTokens(690_400)).toBe("690k");
    expect(formatTokens(0)).toBe("0");
  });
});

describe("modelName", () => {
  test("model ids read as names", () => {
    expect(modelName("claude-haiku-5-5")).toBe("Haiku 5.5");
    expect(modelName("claude-sonnet-5-5")).toBe("Sonnet 5.5");
    expect(modelName("claude-opus-5-5")).toBe("Opus 5.5");
    expect(modelName("some-other-model")).toBe("some-other-model");
  });
});

describe("jobsWithAsks: every waiting ask shows, under its job", () => {
  // A whole JobRow as t6-31-be's bindings have it (b2f64303: every field required), so the test
  // types the same rows the app gets.
  const row = (id: string, status: string): JobRow => ({ ...({ can_reply: false } as { can_reply: boolean }),
    id,
    text: `job ${id}`,
    status,
    created_at: "2026-12-01T09:00:00Z",
    due_at: null,
    late: false,
    cost_usd: 0.42,
    headline: `found it for ${id}`,
    source: "voice",
    models: ["claude-haiku-5-5", "claude-sonnet-5-5"],
    started_at: "2026-12-01T09:00:01Z",
    ended_at: null,
    input_tokens: 1200,
    output_tokens: 340,
    seen: false,
    seen_at: null,
  });
  const ask = (id: string, job: string) => ({
    id,
    job,
    tool: "mcp__browseros__click",
    summary: `ask ${id}`,
    created_at: "2026-12-01T09:30:00Z",
    stale: false,
  }) as unknown as RequestRow;

  test("an ask joins its job, which then reads as waiting", () => {
    const out = jobsWithAsks([row("j1", "running"), row("j2", "done")], [ask("toolu_1", "j1")]);
    expect(out.map((j) => [j.id, j.status, j.asks.map((a) => a.id)])).toEqual([
      ["j1", "waiting", ["toolu_1"]],
      ["j2", "done", []],
    ]);
  });

  test("a listed job keeps every field of its row", () => {
    const [out] = jobsWithAsks([row("j1", "running")], [ask("toolu_1", "j1")]);
    const { status: _status, asks: _asks, ...rest } = out;
    const { status: _rowStatus, ...whole } = row("j1", "running");
    expect(rest).toEqual(whole);
  });

  test("a job at its $2 ceiling stays ceiling", () => {
    expect(jobsWithAsks([row("j1", "ceiling")], [ask("toolu_1", "j1")])[0].status).toBe("ceiling");
  });

  test("an ask whose job isn't listed still shows, as a waiting job of its own", () => {
    const out = jobsWithAsks([], [ask("toolu_9", "job-9"), ask("toolu_10", "job-9")]);
    expect(out).toHaveLength(1);
    expect(out[0]).toMatchObject({ id: "job-9", status: "waiting", text: "ask toolu_9", created_at: "2026-12-01T09:30:00Z" });
    expect(out[0].asks.map((a) => a.id)).toEqual(["toolu_9", "toolu_10"]);
  });

  test("an ask whose job isn't listed has no row, so none of the row's fields is made up for it", () => {
    const [out] = jobsWithAsks([], [ask("toolu_9", "job-9")]);
    for (const field of ["headline", "source", "models", "started_at", "ended_at", "input_tokens", "output_tokens", "seen", "seen_at"])
      expect(out).not.toHaveProperty(field);
  });

  test("such a job's title is the ask's first line, kept short; the ask itself shows in full", () => {
    const long = { ...ask("toolu_11", "job-11"), summary: `Type a reply into the message box: ${"long words ".repeat(60)}end` } as unknown as RequestRow;
    const [j] = jobsWithAsks([], [long]);
    expect(j.text.length).toBeLessThanOrEqual(121);
    expect(j.text.endsWith("…")).toBe(true);
    expect(j.text.startsWith("Type a reply into the message box:")).toBe(true);
    expect(j.asks[0].summary).toBe(long.summary);
  });
});

describe("placeAsks: each ask at its own approval step (JobStep.request_id, Agent AI 4943832)", () => {
  const ask = (id: string) => ({ id }) as unknown as RequestRow;
  const step = (kind: string, status: string, request_id?: string | null) => ({ kind, status, request_id });

  test("an ask goes to the step that carries its id, even with two asks on one job", () => {
    const steps = [step("tool", "ok"), step("approval", "waiting", "toolu_1"), step("tool", "ok"), step("approval", "waiting", "toolu_2")];
    const placed = placeAsks(steps, [ask("toolu_2"), ask("toolu_1")]);
    expect([...placed.at.entries()].map(([i, a]) => [i, a.map((x) => x.id)])).toEqual([
      [3, ["toolu_2"]],
      [1, ["toolu_1"]],
    ]);
    expect(placed.rest).toEqual([]);
  });

  test("without ids, asks go to the last waiting approval step", () => {
    const placed = placeAsks([step("approval", "waiting"), step("tool", "ok"), step("approval", "waiting")], [ask("toolu_9")]);
    expect([...placed.at.entries()].map(([i, a]) => [i, a.map((x) => x.id)])).toEqual([[2, ["toolu_9"]]]);
  });

  test("an ask with no step to sit at goes to the end, never dropped", () => {
    const placed = placeAsks([step("tool", "ok"), step("approval", "approved", "toolu_old")], [ask("toolu_5")]);
    expect(placed.at.size).toBe(0);
    expect(placed.rest.map((a) => a.id)).toEqual(["toolu_5"]);
    expect(placeAsks([], [ask("toolu_6")]).rest.map((a) => a.id)).toEqual(["toolu_6"]);
  });
});

// vc-dfp-L3: a job's text and headline (the agent's words) show no hidden or direction controls.
describe("jobsWithAsks: no hidden or direction controls in a job's words", () => {
  test("the job's text and headline are cleaned", () => {
    const row: JobRow = { ...({ can_reply: false } as { can_reply: boolean }),
      id: "j1", text: "Pay \u202Emoc.knab", status: "done", created_at: "2026-12-01T09:00:00Z", due_at: null, late: false, cost_usd: 0,
      headline: "Paid \u202Emoc.knab", source: "voice", models: [], started_at: null, ended_at: null, input_tokens: 0, output_tokens: 0, seen: true, seen_at: null,
    };
    const [out] = jobsWithAsks([row], []);
    expect(out.text).toBe("Pay moc.knab");
    expect(out.headline).toBe("Paid moc.knab");
  });
});
