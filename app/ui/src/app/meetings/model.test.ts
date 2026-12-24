import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MeetingRow } from "@/bindings";
import { clock, flagSpan, newestFirst, notesSaver, transcriptLines, withFlagMarks } from "./model";

const row = (id: number, started_at: string, extra: Partial<MeetingRow> = {}): MeetingRow => ({
  id,
  started_at,
  ended_at: "2026-11-29T10:30:00Z",
  platform: "meet",
  title: `M${id}`,
  status: "ready",
  failure: null,
  ...extra,
});

describe("newestFirst", () => {
  it("orders meetings by start time, newest first, without changing the input", () => {
    const rows = [row(1, "2026-11-27T09:00:00Z"), row(3, "2026-11-29T09:00:00Z"), row(2, "2026-11-28T09:00:00+09:00")];
    expect(newestFirst(rows).map((r) => r.id)).toEqual([3, 2, 1]);
    expect(rows.map((r) => r.id)).toEqual([1, 3, 2]);
  });
});

describe("clock", () => {
  it.each([
    [0, "0:00"],
    [5_000, "0:05"],
    [65_000, "1:05"],
    [3_600_000, "1:00:00"],
    [3_725_000, "1:02:05"],
    [-10, "0:00"],
  ])("%i ms -> %s", (ms, text) => {
    expect(clock(ms)).toBe(text);
  });
});

describe("flagSpan", () => {
  it("marks the 30 s before the click as important and the 30 s before that as context", () => {
    expect(flagSpan(300_000)).toEqual({ important: [270_000, 300_000], context: [240_000, 270_000] });
  });
  it("clamps at the start of the meeting", () => {
    expect(flagSpan(20_000)).toEqual({ important: [0, 20_000], context: [0, 0] });
    expect(flagSpan(45_000)).toEqual({ important: [15_000, 45_000], context: [0, 15_000] });
  });
});

describe("transcriptLines", () => {
  const speakers = [
    { label: "S1", name: "Ada Lovelace", source: "page" },
    { label: "mic", name: "Sam", source: "user" },
  ];

  it("uses the core's segments when the detail has them", () => {
    const lines = transcriptLines(
      { transcript: "ignored", speakers, segments: [{ label: "S1", start_ms: 1000, end_ms: 2000, text: "Hi" }] },
    );
    expect(lines).toEqual([{ label: "S1", name: "Ada Lovelace", at_ms: 1000, text: "Hi" }]);
  });

  it("parses the Markdown transcript lines and finds each name's speaker label", () => {
    const md = ["# Transcript", "", "[0:05] **Ada Lovelace**: Welcome everyone.", "[1:02:03] **Sam**: Thanks.", "[1:02:09] **Speaker 3**: Hello?"].join(
      "\n",
    );
    expect(transcriptLines({ transcript: md, speakers })).toEqual([
      { label: "S1", name: "Ada Lovelace", at_ms: 5_000, text: "Welcome everyone." },
      { label: "mic", name: "Sam", at_ms: 3_723_000, text: "Thanks." },
      { label: null, name: "Speaker 3", at_ms: 3_729_000, text: "Hello?" },
    ]);
  });

  it("keeps lines it can't parse as plain text, so nothing is hidden", () => {
    expect(transcriptLines({ transcript: "Some free text", speakers })).toEqual([
      { label: null, name: "", at_ms: null, text: "Some free text" },
    ]);
  });

  it("gives nothing for an empty transcript", () => {
    expect(transcriptLines({ transcript: "  \n", speakers })).toEqual([]);
  });
});

describe("notesSaver", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("saves once, 1 s after typing stops", async () => {
    const saved: string[] = [];
    const s = notesSaver(async (t) => void saved.push(t));
    s.update("a");
    await vi.advanceTimersByTimeAsync(500);
    s.update("ab");
    await vi.advanceTimersByTimeAsync(999);
    expect(saved).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(saved).toEqual(["ab"]);
  });

  it("flush saves pending text at once (window closing, meeting stopping)", async () => {
    const saved: string[] = [];
    const s = notesSaver(async (t) => void saved.push(t));
    s.update("draft");
    await s.flush();
    await vi.advanceTimersByTimeAsync(2000);
    expect(saved).toEqual(["draft"]);
  });

  it("retries a failed save with backoff (2 s, then 4 s) until it works", async () => {
    const states: string[] = [];
    const saved: string[] = [];
    let failures = 2;
    const s = notesSaver(
      async (t) => {
        if (failures-- > 0) throw new Error("disk busy");
        saved.push(t);
      },
      (st) => states.push(st),
    );
    s.update("keep me");
    await vi.advanceTimersByTimeAsync(1000);
    expect(states).toEqual(["saving", "retrying"]);
    await vi.advanceTimersByTimeAsync(1999);
    expect(states).toEqual(["saving", "retrying"]);
    await vi.advanceTimersByTimeAsync(1);
    expect(states).toEqual(["saving", "retrying", "saving", "retrying"]);
    await vi.advanceTimersByTimeAsync(4000);
    expect(saved).toEqual(["keep me"]);
    expect(states[states.length - 1]).toBe("saved");
  });

  it("says not saved after 4 failed tries, keeps the text, and tries again on new typing or a flush", async () => {
    const states: string[] = [];
    let fail = true;
    const saved: string[] = [];
    const s = notesSaver(
      async (t) => {
        if (fail) throw new Error("disk full");
        saved.push(t);
      },
      (st) => states.push(st),
    );
    s.update("keep me");
    await vi.advanceTimersByTimeAsync(1000 + 2000 + 4000 + 8000 + 60_000);
    expect(states.filter((x) => x === "saving")).toHaveLength(4);
    expect(states[states.length - 1]).toBe("failed");
    fail = false;
    await s.flush();
    expect(saved).toEqual(["keep me"]);
    expect(states[states.length - 1]).toBe("saved");
  });

  it("t7-vf-09: dispose stops retries and state reports, so an old meeting's saver can't touch the next", async () => {
    const states: string[] = [];
    let calls = 0;
    const s = notesSaver(
      async () => {
        calls += 1;
        throw new Error("disk full");
      },
      (st) => states.push(st),
    );
    s.update("old meeting");
    await vi.advanceTimersByTimeAsync(1000);
    expect(states).toEqual(["saving", "retrying"]);
    s.dispose();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(calls).toBe(1);
    expect(states).toEqual(["saving", "retrying"]);
  });

  it("t7-vf-26: leave() keeps retrying a failed last save for a grace, silently, so the last words land", async () => {
    const states: string[] = [];
    const saved: string[] = [];
    let fails = 2;
    const s = notesSaver(
      async (t) => {
        if (fails-- > 0) throw new Error("disk busy");
        saved.push(t);
      },
      (st) => states.push(st),
    );
    s.update("the last words");
    await s.leave();
    await vi.advanceTimersByTimeAsync(2000 + 4000);
    expect(saved).toEqual(["the last words"]);
    expect(states).toEqual([]);
    // Landed: the saver is done, new typing is ignored.
    s.update("later");
    await vi.advanceTimersByTimeAsync(60_000);
    expect(saved).toEqual(["the last words"]);
  });

  it("t7-vf-26: leave() gives up when the grace is over and then touches nothing", async () => {
    let calls = 0;
    const s = notesSaver(async () => {
      calls += 1;
      throw new Error("disk full");
    });
    s.update("x");
    await s.leave();
    await vi.advanceTimersByTimeAsync(60_000);
    // At once, after 2 s and after 6 s; the try due at 14 s is past the 10 s grace.
    expect(calls).toBe(3);
  });

  it("t7-vf-26: leave() with nothing pending ends the saver at once", async () => {
    const save = vi.fn(async () => {});
    const s = notesSaver(save);
    await s.leave();
    s.update("x");
    await vi.advanceTimersByTimeAsync(5000);
    expect(save).not.toHaveBeenCalled();
  });

  it("t7-vf-26: leaving while a save is out and a newer one starts still retries the newer one's failure", async () => {
    const saved: string[] = [];
    const outs: { ok: () => void; fail: () => void }[] = [];
    const s = notesSaver(
      (t) =>
        new Promise<void>((res, rej) =>
          outs.push({
            ok: () => {
              saved.push(t);
              res();
            },
            fail: () => rej(new Error("disk busy")),
          }),
        ),
    );
    s.update("A");
    await vi.advanceTimersByTimeAsync(1000); // A is out
    s.update("B");
    void s.leave(); // B goes out beside it
    outs[0]!.ok();
    await vi.advanceTimersByTimeAsync(0);
    outs[1]!.fail();
    await vi.advanceTimersByTimeAsync(2000); // B's retry
    outs[2]!.ok();
    await vi.advanceTimersByTimeAsync(0);
    expect(saved).toEqual(["A", "B"]);
  });

  it("t7-vf-32: a save that was out when the notes were discarded doesn't bring its text back", async () => {
    const calls: string[] = [];
    let fail!: (e: Error) => void;
    const s = notesSaver((t) => {
      calls.push(t);
      return new Promise<void>((_, rej) => (fail = rej));
    });
    s.update("old");
    await vi.advanceTimersByTimeAsync(1000); // out
    s.discard();
    fail(new Error("disk busy"));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(calls).toEqual(["old"]);
  });

  it("newer typing wins over text that failed to save", async () => {
    const saved: string[] = [];
    let fail = true;
    const s = notesSaver(async (t) => {
      if (fail) throw new Error("x");
      saved.push(t);
    });
    s.update("old");
    await vi.advanceTimersByTimeAsync(1000);
    fail = false;
    s.update("new");
    await vi.advanceTimersByTimeAsync(1000);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(saved).toEqual(["new"]);
  });
});

// M3 (the live #11 meeting): each flag shows at its own press time, after the lines said before
// it; the lines it covers keep their highlight.
describe("withFlagMarks", () => {
  const line = (at_ms: number | null, text: string) => ({ label: null, name: "You", at_ms, text });
  it("puts each flag after the last line said before its press", () => {
    const items = withFlagMarks([line(2_000, "Yeah."), line(40_000, "Later.")], [22_000]);
    expect(items.map((x) => (x.kind === "flag" ? `flag@${x.at_ms}` : x.line.text))).toEqual(["Yeah.", "flag@22000", "Later."]);
  });
  it("orders several flags, puts one before every line first, and one after them all last", () => {
    const items = withFlagMarks([line(10_000, "A"), line(20_000, "B")], [90_000, 5_000, 15_000]);
    expect(items.map((x) => (x.kind === "flag" ? `flag@${x.at_ms}` : x.line.text))).toEqual(["flag@5000", "A", "flag@15000", "B", "flag@90000"]);
  });
  it("keeps every line's index for its key, and lines with no time stay in place", () => {
    const items = withFlagMarks([line(null, "untimed"), line(30_000, "B")], [10_000]);
    expect(items.map((x) => (x.kind === "flag" ? "flag" : `${x.i}:${x.line.text}`))).toEqual(["0:untimed", "flag", "1:B"]);
  });
});

