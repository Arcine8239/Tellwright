import { expect, test } from "vitest";
import { keycapLabel } from "@/lib/utils/keyboard";
import { comboFromEvent } from "./combo";
// The one table this page and the core's hotkey parser share (VB batch 5, t6-vf-46).
import table from "../../../../core/src/input/hotkey_keys.json";

const ev = (code: string, key: string, mods: Partial<Record<"ctrlKey" | "altKey" | "shiftKey" | "metaKey", boolean>> = {}) => ({
  code,
  key,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...mods,
});

test("modifiers come first in a fixed order", () => {
  expect(comboFromEvent(ev("KeyD", "D", { shiftKey: true, ctrlKey: true }))).toBe("ctrl+shift+d");
  expect(comboFromEvent(ev("Space", " ", { altKey: true, ctrlKey: true }))).toBe("ctrl+alt+space");
});

test("digits and function keys", () => {
  expect(comboFromEvent(ev("Digit5", "%", { ctrlKey: true, shiftKey: true }))).toBe("ctrl+shift+5");
  expect(comboFromEvent(ev("F9", "F9"))).toBe("f9");
});

test("a modifier on its own is not a combo yet", () => {
  expect(comboFromEvent(ev("ControlLeft", "Control", { ctrlKey: true }))).toBeNull();
  expect(comboFromEvent(ev("ShiftRight", "Shift", { shiftKey: true }))).toBeNull();
});

test("the Windows key is win, as the core spells it", () => {
  expect(comboFromEvent(ev("KeyK", "k", { metaKey: true }))).toBe("win+k");
});

// Each keydown gives the binding the core parses to the key the user pressed: numpad digits are
// num0-num9 (not the top row), arrows are up/down/left/right, and letters follow the layout as
// Windows' virtual keys do (hotkey.rs reads the same file in the_keybinds_page_table_parses_to_the_same_keys).
test.each(table.rows)("$code ($key) is $binding, as the core reads it", (row) => {
  const has = (m: string) => (row.mods as string[]).includes(m);
  const e = ev(row.code, row.key, { ctrlKey: has("ctrl"), altKey: has("alt"), shiftKey: has("shift"), metaKey: has("win") });
  expect(comboFromEvent(e)).toBe(row.binding);
});

// A numpad digit reads as its own key, so it isn't mistaken for the top row's.
test("a numpad digit is labelled Num", () => {
  expect(keycapLabel("ctrl+alt+num5", "windows")).toBe("Ctrl + Alt + Num 5");
  expect(keycapLabel("ctrl+alt+up", "windows")).toBe("Ctrl + Alt + Up");
});
