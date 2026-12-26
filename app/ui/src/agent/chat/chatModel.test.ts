// chat-5 adapter, the pure part: Agent AI's thread shapes (chat-0) become what the components draw.
// No IO here: the page fetches, these functions only map.
import { describe, expect, it } from "vitest";
import type { RequestRow } from "@/bindings";
import type { JobStep } from "../jobModel";
import { buildTurns, jobState, summarize, type ThreadMessage, type ThreadRow, type ThreadView } from "./chatModel";

const row = (over: Partial<ThreadRow> = {}): ThreadRow => ({
  id: "th1",
  title: "Laptop prices",
  created_at: "2026-12-10T09:00:00Z",
  updated_at: "2026-12-10T10:42:00Z",
  busy: false,
  waiting: false,
  messages: 3,
  ...over,
});
const msg = (job: string, status: string, over: Partial<ThreadMessage> = {}): ThreadMessage => ({
  job,
  text: `message for ${job}`,
  status,
  created_at: "2026-12-10T10:00:00Z",
  headline: null,
  ...over,
});
const step = (seq: number, over: Partial<JobStep> = {}): JobStep => ({
  seq,
  at: "2026-12-10T10:00:00Z",
  kind: "tool",
  model: null,
  title: `Step ${seq}`,
  input: null,
  result_summary: null,
  result_full: null,
  thinking: null,
  status: "ok",
  duration_ms: 1,
  input_tokens: 0,
  output_tokens: 0,
  cost_usd: 0,
  decided: null,
  answered_by: null,
  answered_at: null,
  ...over,
});
const view = (messages: ThreadMessage[]): ThreadView => ({ thread: row(), messages });
const ask = (id: string, job: string) => ({ id, job }) as unknown as RequestRow;

describe("jobState", () => {
  it("queued, running and paused jobs are going; a waiting ask and the $2 pause need the user (the Jobs tab's own rule)", () => {
    for (const s of ["queued", "running", "not_responding", "paused"]) expect(jobState(s), s).toBe("working");
    for (const s of ["waiting", "ceiling"]) expect(jobState(s), s).toBe("waiting");
  });
  it("done is done, a cancelled job is stopped, a job that ended badly is failed", () => {
    expect(jobState("done")).toBe("done");
    expect(jobState("cancelled")).toBe("stopped");
    for (const s of ["error", "declined"]) expect(jobState(s), s).toBe("failed");
  });
  it("a status it does not know is failed, not silently done", () => {
    expect(jobState("something-new")).toBe("failed");
  });
});

describe("summarize", () => {
  it("carries the title, the count and the time; busy says working", () => {
    expect(summarize(row())).toEqual({ id: "th1", title: "Laptop prices", messages: 3, updatedAt: "2026-12-10T10:42:00Z", state: "idle" });
    expect(summarize(row({ busy: true })).state).toBe("working");
  });
  it("needs wins over working when a card waits on the user", () => {
    expect(summarize(row({ busy: true }), true).state).toBe("needs");
    expect(summarize(row(), true).state).toBe("needs");
  });
});

describe("buildTurns", () => {
  it("one turn per message, oldest first as the core sends them, with the user's words alone", () => {
    const t = buildTurns(view([msg("j1", "done"), msg("j2", "running")]), {}, []);
    expect(t.map((x) => [x.id, x.user, x.state])).toEqual([
      ["j1", "message for j1", "done"],
      ["j2", "message for j2", "working"],
    ]);
  });

  it("the answer is the last answer step's full text, else its summary, else its title", () => {
    const steps = { j1: [step(1), step(2, { kind: "answer", result_full: "Full answer.", result_summary: "Short." })] };
    expect(buildTurns(view([msg("j1", "done")]), steps, [])[0].answer).toBe("Full answer.");
    const s2 = { j1: [step(1, { kind: "answer", result_summary: "Short." })] };
    expect(buildTurns(view([msg("j1", "done")]), s2, [])[0].answer).toBe("Short.");
    const s3 = { j1: [step(1, { kind: "answer", title: "Title only" })] };
    expect(buildTurns(view([msg("j1", "done")]), s3, [])[0].answer).toBe("Title only");
  });

  it("with no answer step the turn has no answer, and a later answer step wins over an earlier one", () => {
    expect(buildTurns(view([msg("j1", "done")]), { j1: [step(1)] }, [])[0].answer).toBeUndefined();
    const two = { j1: [step(1, { kind: "answer", result_full: "first" }), step(2, { kind: "answer", result_full: "second" })] };
    expect(buildTurns(view([msg("j1", "done")]), two, [])[0].answer).toBe("second");
  });

  it("a failed turn says why from the headline, with a fallback left to the thread", () => {
    const t = buildTurns(view([msg("j1", "error", { headline: "The page did not load." }), msg("j2", "declined")]), {}, []);
    expect(t[0].state).toBe("failed");
    expect(t[0].error).toBe("The page did not load.");
    expect(t[1].error).toBeUndefined();
  });

  // A stuck job sends its words as the answer and again as the reason; the core's headline is their first line.
  const answered = (words: string, headline: string, status = "error") =>
    buildTurns(view([msg("j1", status, { headline })]), { j1: [step(1, { kind: "answer", result_full: words })] }, [])[0];

  it("a reason that is only the answer's first line is not said again", () => {
    const t = answered("\n  I could not book it.\tThe form is closed.\r\nI tried the site and a search.", "I could not book it. The form is closed.");
    expect(t.state).toBe("failed");
    expect(t.error).toBeUndefined();
    // Cut at 200 as the core cuts it, by characters and not by UTF-16 units.
    expect(answered("\u{1F642}".repeat(210), `${"\u{1F642}".repeat(199)}\u2026`).error).toBeUndefined();
    expect(answered("I left it as it was.", "I left it as it was.", "declined").error).toBeUndefined();
  });

  it("a reason that differs from the answer is still said", () => {
    expect(answered("Half of the list.", "This job stopped at a spending limit.").error).toBe("This job stopped at a spending limit.");
    expect(answered("I could not book it.\nThe agent stopped.", "The agent stopped.").error).toBe("The agent stopped.");
  });

  it("steps and asks go to their own turn only", () => {
    const steps = { j1: [step(1), step(2)], j2: [step(1)] };
    const t = buildTurns(view([msg("j1", "waiting"), msg("j2", "done")]), steps, [ask("a1", "j1"), ask("a2", "other")]);
    expect(t[0].steps).toHaveLength(2);
    expect(t[1].steps).toHaveLength(1);
    expect(t[0].asks.map((a) => a.id)).toEqual(["a1"]);
    expect(t[1].asks).toEqual([]);
  });

  it("a turn whose steps are not loaded yet has an empty list, not a crash", () => {
    expect(buildTurns(view([msg("j1", "running")]), {}, [])[0].steps).toEqual([]);
  });
});

describe("waiting and the spending limit (chat-core 500cd7d2)", () => {
  it("a chat that waits on the user needs them, open or not", () => {
    expect(summarize(row({ busy: true, waiting: true })).state).toBe("needs");
  });
  it("only a job at its spending limit is paused; an ask is waiting but not paused", () => {
    const turns = buildTurns(view([msg("j1", "ceiling"), msg("j2", "waiting"), msg("j3", "done")]), {}, []);
    expect(turns.map((x) => [x.state === "waiting", !!x.paused])).toEqual([
      [true, true],
      [true, false],
      [false, false],
    ]);
  });
});
