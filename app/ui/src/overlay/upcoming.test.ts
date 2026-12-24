import { expect, test } from "vitest";
import { levelFrom, nextLevels, optionalCommand, pushLevel, WAVE_BARS } from "./upcoming";

test("mic-level payloads: a bare number or { level }, clamped to 0..1", () => {
  expect(levelFrom(0.4)).toBe(0.4);
  expect(levelFrom({ level: 0.7 })).toBe(0.7);
  expect(levelFrom(3)).toBe(1);
  expect(levelFrom(-1)).toBe(0);
  expect(levelFrom("loud")).toBeNull();
  expect(levelFrom({ level: Number.NaN })).toBeNull();
});

test("levels keep the newest WAVE_BARS, oldest first", () => {
  let levels: number[] = Array(WAVE_BARS).fill(0);
  for (let i = 1; i <= WAVE_BARS + 2; i++) levels = pushLevel(levels, i / 100);
  expect(levels).toHaveLength(WAVE_BARS);
  expect(levels[0]).toBe(0.03);
  expect(levels[levels.length - 1]).toBe((WAVE_BARS + 2) / 100);
});

test("an optional command is null until the bindings have it", () => {
  expect(optionalCommand("overlayDefinitelyNotACommand")).toBeNull();
  expect(typeof optionalCommand("cancel")).toBe("function");
});

test("mic-level is an f32 array (vf-21): it becomes the bars, resampled to WAVE_BARS", () => {
  const idle = Array(WAVE_BARS).fill(0);
  const bars = nextLevels(idle, [0, 1, 0.5, 2]);
  expect(bars).toHaveLength(WAVE_BARS);
  expect(bars?.[0]).toBe(0);
  expect(bars?.[WAVE_BARS - 1]).toBe(1); // clamped
  expect(Math.max(...(bars ?? []))).toBe(1);
});

test("a single number is still accepted defensively; anything else is ignored", () => {
  const idle = Array(WAVE_BARS).fill(0);
  const one = nextLevels(idle, 0.4);
  expect(one?.[one.length - 1]).toBe(0.4);
  expect(nextLevels(idle, "loud")).toBeNull();
  expect(nextLevels(idle, [])).toBeNull();
  expect(nextLevels(idle, ["x"])).toBeNull();
});
