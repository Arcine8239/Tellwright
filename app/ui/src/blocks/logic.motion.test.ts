// When a block is drawn again, and what rolls or slides when it is.
import { describe, expect, it } from "vitest";
import { beatOf, rollCells, rollsUp, rowKeys } from "./logic";

const MIN = 60_000;
/** Exactly on a minute, so the numbers below are round. */
const NOW = Date.parse("2026-12-24T10:00:00Z");
const iso = (at: number) => new Date(at).toISOString();
const after = (type: string, f: Record<string, unknown>, now = NOW) => beatOf(type, f, now).next - now;

describe("beatOf: the next moment a block's words change", () => {
  it("a page of notes, and a clock that stands still, wait for the next minute", () => {
    for (const [type, f] of [
      ["text", {}],
      ["timer", { seconds: 600 }],
      ["timer", { seconds: 600, paused_remaining: 30 }],
      ["stopwatch", { elapsed_ms: 5000 }],
      ["pomodoro", {}],
      ["countdown", { target: iso(NOW - 1) }],
    ] as const) {
      expect(beatOf(type, f, NOW + 1000), type).toEqual({ next: NOW + MIN + 5 });
    }
  });
  it("a running timer: just past its own next second, not the wall clock's", () => {
    const f = { seconds: 600, started_at: iso(NOW - 700) };
    expect(after("timer", f)).toBe(305);
  });
  it("a running timer's end is the one moment it must not miss", () => {
    const f = { seconds: 90, started_at: iso(NOW - 700) };
    expect(beatOf("timer", f, NOW).must).toBe(NOW - 700 + 90_000 + 5);
  });
  it("a timer that is up needs no more waking", () => {
    expect(beatOf("timer", { seconds: 5, started_at: iso(NOW - 60_000) }, NOW).must).toBeUndefined();
  });
  it("a running stopwatch counts from what was already on it", () => {
    expect(after("stopwatch", { elapsed_ms: 400, started_at: iso(NOW) })).toBe(605);
  });
  it("a countdown moves by the second on its last day and by the minute before that", () => {
    expect(after("countdown", { target: iso(NOW + 3600_000 + 250) })).toBeLessThanOrEqual(1005);
    expect(after("countdown", { target: iso(NOW + 3 * 86400_000 + 30_000) })).toBeGreaterThan(1005);
  });
  it("a reminder comes due on time, not on the next minute; done ones are left alone", () => {
    const items = [{ text: "a", due: iso(NOW + 20_000) }, { text: "b", due: iso(NOW + 5000), done: true }];
    expect(after("reminder", { items })).toBe(20_005);
  });
  it("always lies ahead, so a clock can never spin", () => {
    for (let i = 0; i < 2500; i += 7) {
      for (const type of ["timer", "stopwatch", "pomodoro", "text"]) {
        expect(after(type, { seconds: 600, started_at: iso(NOW - 1234) }, NOW + i)).toBeGreaterThan(0);
      }
    }
  });
});

describe("rollCells: which digits roll", () => {
  it("only the ones that changed, lined up from the right", () => {
    expect(rollCells("4:59", "4:58")).toEqual([{ now: "4" }, { now: ":" }, { now: "5" }, { now: "8", was: "9" }]);
    expect(rollCells("9", "10")).toEqual([{ now: "1", was: "" }, { now: "0", was: "9" }]);
    expect(rollCells("10", "9")).toEqual([{ now: "9", was: "0" }]);
  });
  it("the same text changes nothing", () => expect(rollCells("128", "128").every((c) => c.was === undefined)).toBe(true));
  it("up rolls up and down rolls down", () => {
    expect([rollsUp("4", "5"), rollsUp("1,299", "1,300"), rollsUp("5:00", "4:59"), rollsUp("0", "-1")]).toEqual([true, true, false, false]);
  });
});

describe("rowKeys", () => {
  it("tells the same words apart, and keeps a row's key when another moves", () => {
    const name = (s: string) => s;
    expect(rowKeys(["milk", "eggs", "milk"], name)).toEqual(["milk#0", "eggs#0", "milk#1"]);
    expect(rowKeys(["eggs", "milk"], name)).toEqual(["eggs#0", "milk#0"]);
  });
});
