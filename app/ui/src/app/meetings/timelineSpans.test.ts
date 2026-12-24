import { describe, expect, it } from "vitest";
import { timelineSpans } from "./timelineSpans";

const speakers = [{ label: "a" }, { label: "b" }];
const seg = (label: string, start_ms: number, end_ms: number) => ({ label, start_ms, end_ms });

describe("the meeting as stretches of voices", () => {
  it("merges a voice's neighbours that are closer than the smallest mark", () => {
    const s = timelineSpans([seg("a", 0, 1000), seg("a", 1200, 2000), seg("b", 9000, 9500)], speakers, 10_000, 500);
    expect(s).toEqual([
      { from: 0, to: 2000, voice: 0 },
      { from: 9000, to: 9500, voice: 1 },
    ]);
  });

  it("keeps every span inside the meeting", () => {
    const s = timelineSpans([seg("b", -50, 400), seg("a", 9000, 20_000)], speakers, 10_000, 100);
    expect(s).toEqual([
      { from: 0, to: 400, voice: 1 },
      { from: 9000, to: 10_000, voice: 0 },
    ]);
  });

  it("gives at most one span per smallest mark, however often the voices change", () => {
    const many = Array.from({ length: 5000 }, (_, i) => seg(i % 2 ? "a" : "b", i * 100, i * 100 + 90));
    expect(timelineSpans(many, speakers, 500_000, 2500).length).toBeLessThanOrEqual(200);
  });

  it("has nothing to draw without a length or a segment", () => {
    expect(timelineSpans([seg("a", 0, 1)], speakers, 0, 1)).toEqual([]);
    expect(timelineSpans([], speakers, 1000, 1)).toEqual([]);
  });
});
