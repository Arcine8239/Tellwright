// The charts' pure logic: which mark is "now", clean axis ticks, week columns, numeral sizes, and places
// along a line.
import { describe, expect, it } from "vitest";
import { axisTicks, dayFraction, heatWeeks, isNowLabel, monthMarks, nowIndex, numSize,
  spreadLabels, pad01, rangeSpan } from "./logic";

// Thursday 24 December 2026, 10:00 local time.
const NOW = new Date(2026, 11, 24, 10, 0).getTime();

describe("isNowLabel: a label that names this moment", () => {
  it.each(["2026-12-24", "Thu", "thursday", "Dec", "December", "2026-12", "Today", "now", " Thu "])("%s is now", (l) =>
    expect(isNowLabel(l, NOW)).toBe(true),
  );
  it.each(["2026-12-23", "Wed", "Nov", "Food", "", "Decor", "24"])("%s is not", (l) => expect(isNowLabel(l, NOW)).toBe(false));
  it("a bare number is an amount or a place, never now", () => expect(isNowLabel(2026, NOW)).toBe(false));
});

describe('nowIndex: at most one mark is "now", and only when the data says it is now', () => {
  it("a week so far: today, with the days ahead still empty", () => {
    expect(nowIndex(["Mon", "Tue", "Wed", "Thu", "Fri"], [2, 3, 1, 4, 0], NOW)).toBe(3);
    expect(nowIndex(["Wed", "Thu"], [1, 4], NOW)).toBe(1);
  });
  it("last week, or a typical week: nothing is now, because a later day already has a value", () => {
    expect(nowIndex(["Mon", "Tue", "Wed", "Thu", "Fri"], [2, 3, 1, 4, 5], NOW)).toBe(-1);
  });
  it("a real date is now whatever follows it (a forecast)", () => {
    expect(nowIndex(["2026-12-23", "2026-12-24", "2026-12-25"], [1, 2, 3], NOW)).toBe(1);
  });
  it("no label names now", () => expect(nowIndex(["Food", "Fun"], [1, 2], NOW)).toBe(-1));
});

describe("axisTicks: clean numbers that hold every value", () => {
  it.each([
    [0, 4, [0, 1, 2, 3, 4]],
    [139, 151, [135, 140, 145, 150, 155]],
    [0, 86, [0, 50, 100]],
    [-5, 10, [-5, 0, 5, 10]],
    [0, 0.3, [0, 0.1, 0.2, 0.3]],
  ])("%s to %s", (lo, hi, want) => expect(axisTicks(lo, hi)).toEqual(want));
  it("never leaves a value outside, and never draws more than five", () => {
    for (const [lo, hi] of [[1, 2], [3, 1003], [-7.3, -1.1], [58, 63], [0, 1e9], [0.001, 0.002], [12, 12]]) {
      const t = axisTicks(lo, hi);
      expect(t[0], `${lo}..${hi}`).toBeLessThanOrEqual(lo);
      expect(t[t.length - 1], `${lo}..${hi}`).toBeGreaterThanOrEqual(hi);
      expect(t.length).toBeGreaterThanOrEqual(2);
      expect(t.length).toBeLessThanOrEqual(5);
    }
  });
});

describe("the activity grid", () => {
  it("columns are Monday-first weeks and the last day is today", () => {
    const days = heatWeeks("2026-12-24", 3);
    expect(days[0]).toBe("2026-12-07"); // a Monday
    expect(days[days.length - 1]).toBe("2026-12-24");
    expect(days).toHaveLength(18);
  });
  it("names a month at the week its first day falls in, never two on touching columns", () => {
    const marks = monthMarks(heatWeeks("2026-12-24", 12));
    expect(marks.map((m) => m.month)).toEqual(["2026-11", "2026-12"]);
    // 1 November is a Sunday: the column that starts on 26 October.
    expect(marks[0].col).toBe(3);
    for (let i = 1; i < marks.length; i++) expect(marks[i].col - marks[i - 1].col).toBeGreaterThan(2);
  });
});

describe("places along a line", () => {
  it("a range sits between the lowest and the highest, and a single value still shows", () => {
    expect(rangeSpan(21, 29, 21, 31)).toEqual({ start: 0, size: 80 });
    expect(rangeSpan(25, 25, 21, 31).size).toBeGreaterThan(0);
    expect(rangeSpan(5, 5, 5, 5)).toEqual({ start: 0, size: 100 });
  });
  it("pad01 keeps a fraction on the line", () => {
    expect([pad01(-1), pad01(0.4), pad01(9), pad01(NaN)]).toEqual([0, 0.4, 1, 0]);
  });
  it("the part of a zone's day that has gone, and midnight for a zone the PC doesn't know", () => {
    const noonUtc = Date.UTC(2026, 11, 24, 12, 0);
    expect(dayFraction(noonUtc, "UTC")).toBeCloseTo(0.5, 5);
    expect(dayFraction(noonUtc, "Asia/Tokyo")).toBeCloseTo(21 / 24, 5);
    expect(dayFraction(noonUtc, "Not/AZone")).toBe(0);
  });
});

describe("numSize: a value never outgrows its cell", () => {
  it.each([
    ["5:00", "xl"],
    ["$2,340", "xl"],
    ["1,204,331", "l"],
    ["Wednesday 4:12 pm", "m"],
  ])("%s", (text, size) => expect(numSize(text)).toBe(size));
});

describe("spreadLabels", () => {
  it("leaves labels that already have room where they are", () => {
    expect(spreadLabels([10, 50, 90], 13)).toEqual([10, 50, 90]);
  });
  it("moves crowded ones apart, keeps their order and stays inside", () => {
    const out = spreadLabels([98, 97, 99, 20], 13);
    const sorted = [...out].sort((a, b) => a - b);
    expect(out[3]).toBe(20);
    expect(out[1]).toBeLessThan(out[0]!);
    expect(out[0]).toBeLessThan(out[2]!);
    expect(sorted[3]).toBeLessThanOrEqual(100);
    for (let i = 1; i < 4; i++) expect(sorted[i]! - sorted[i - 1]!).toBeGreaterThanOrEqual(13);
  });
  it("shares the height out when there are too many", () => {
    expect(spreadLabels([5, 5, 5], 80)).toEqual([0, 50, 100]);
  });
  it("copes with none", () => {
    expect(spreadLabels([], 13)).toEqual([]);
  });
});
