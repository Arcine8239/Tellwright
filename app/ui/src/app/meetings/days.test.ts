import { describe, expect, it } from "vitest";
import { groupByDay } from "./days";

const row = (id: number, at: Date | string) => ({ id, started_at: typeof at === "string" ? at : at.toISOString() });
const now = new Date(2026, 11, 24, 12, 0);

describe("meetings grouped by the local day they started", () => {
  it("splits two meetings one midnight apart, newest first, and names today and yesterday", () => {
    const groups = groupByDay([row(2, new Date(2026, 11, 24, 0, 1)), row(1, new Date(2026, 11, 23, 23, 59))], now);
    expect(groups.map((g) => [g.day, g.rows.map((r) => r.id)])).toEqual([
      ["today", [2]],
      ["yesterday", [1]],
    ]);
  });

  it("keeps the order inside a day and dates the older ones", () => {
    const groups = groupByDay([row(3, new Date(2026, 11, 2, 15, 0)), row(2, new Date(2026, 11, 2, 9, 0))], now);
    expect(groups).toHaveLength(1);
    expect(groups[0]!.day).toBe("date");
    expect(groups[0]!.date?.getDate()).toBe(2);
    expect(groups[0]!.rows.map((r) => r.id)).toEqual([3, 2]);
  });

  it("drops no meeting whose start can't be read", () => {
    const groups = groupByDay([row(1, "not a date"), row(2, new Date(2026, 11, 24, 9, 0))], now);
    expect(groups.map((g) => [g.day, g.rows.map((r) => r.id)])).toEqual([
      ["today", [2]],
      ["unknown", [1]],
    ]);
  });

  it("knows yesterday across a month's and a year's edge", () => {
    const groups = groupByDay([row(1, new Date(2026, 11, 31, 22, 0))], new Date(2027, 0, 1, 1, 0));
    expect(groups[0]!.day).toBe("yesterday");
  });
});
