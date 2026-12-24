import { expect, test } from "vitest";
import { capMissing } from "./missing";

const item = (text: string) => ({ kind: "Number" as const, text });

test("up to three items are named; the rest are counted (vf-36)", () => {
  expect(capMissing([item("not"), item("June 6")])).toEqual({ named: ["not", "June 6"], more: 0 });
  expect(capMissing([1, 2, 3, 4, 5].map((n) => item(`#${n}`)))).toEqual({ named: ["#1", "#2", "#3"], more: 2 });
});

test("one very long item is cut short with an ellipsis (vf-82)", () => {
  const long = "x".repeat(200);
  const { named } = capMissing([{ kind: "Name", text: long }]);
  expect(named[0]).toHaveLength(40);
  expect(named[0].endsWith("\u2026")).toBe(true);
});

test("cutting counts code points, so an emoji is never split in half (vf-82)", () => {
  const faces = "\u{1F600}".repeat(50);
  const { named } = capMissing([{ kind: "Name", text: faces }]);
  expect(Array.from(named[0])).toHaveLength(40);
  expect(named[0].endsWith("\u{1F600}\u2026")).toBe(true);
  expect(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])/.test(named[0])).toBe(false);
});
