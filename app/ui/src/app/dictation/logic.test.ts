import { expect, test } from "vitest";
import { addRule, hasCtrlOrAlt, inMatchOrder, isReserved, removeRule, ruleCount, withPriorities } from "./logic";

test("ruleCount counts top-level list lines; nested lines are detail under a rule", () => {
  expect(ruleCount("")).toBe(0);
  expect(ruleCount("## Always\n- Short.\n* Thanks.\n  - nested\nplain line\n1. numbered\n")).toBe(3);
});

const row = (exe: string, priority: number) => ({ exe, title_contains: "", mode: "m", priority });

test("rows show first match first: highest priority on top, ties keep their order", () => {
  expect(inMatchOrder([row("a", 1), row("b", 3), row("c", 1)]).map((r) => r.exe)).toEqual(["b", "a", "c"]);
});

test("saving writes priorities from the order: the first row is the highest", () => {
  expect(withPriorities([row("b", 0), row("a", 0)]).map((r) => [r.exe, r.priority])).toEqual([
    ["b", 2],
    ["a", 1],
  ]);
});

test("a combo needs Ctrl or Alt", () => {
  expect(hasCtrlOrAlt("ctrl+d")).toBe(true);
  expect(hasCtrlOrAlt("alt+shift+x")).toBe(true);
  expect(hasCtrlOrAlt("shift+d")).toBe(false);
  expect(hasCtrlOrAlt("f9")).toBe(false);
});

test("reserved combos are refused: editing keys, window and system shortcuts, any Win combo (vf-44); spelled as the page writes them, esc and win (VB batch 5)", () => {
  for (const c of ["ctrl+c", "ctrl+v", "ctrl+x", "ctrl+z", "ctrl+y", "ctrl+a", "ctrl+s", "alt+f4", "alt+tab", "alt+space", "ctrl+esc", "ctrl+shift+esc", "alt+esc", "ctrl+alt+delete", "ctrl+win+d", "ctrl+tab"]) {
    expect(isReserved(c), c).toBe(true);
  }
  for (const c of ["ctrl+alt+space", "ctrl+alt+a", "ctrl+shift+d", "alt+shift+m"]) expect(isReserved(c), c).toBe(false);
});

const rule = (exe: string, mode = "m") => ({ exe, title_contains: "", mode, priority: 0 });

test("adding merges onto the table as it is now, never onto a stale or empty copy (vf-40)", () => {
  const latest = [rule("a"), rule("b")];
  expect(addRule(latest, rule("c")).map((r) => r.exe)).toEqual(["a", "b", "c"]);
  expect(addRule(latest, rule("a")).map((r) => r.exe)).toEqual(["a", "b"]); // already there
});

test("removing takes out that rule from the table as it is now (vf-40)", () => {
  const latest = [rule("a"), rule("x"), rule("b")];
  expect(removeRule(latest, rule("x")).map((r) => r.exe)).toEqual(["a", "b"]);
  expect(removeRule(latest, rule("zzz")).map((r) => r.exe)).toEqual(["a", "x", "b"]);
});

test("redo and paste-plain variants are reserved too (vf-49)", () => {
  expect(isReserved("ctrl+shift+z")).toBe(true);
  expect(isReserved("ctrl+shift+v")).toBe(true);
});
