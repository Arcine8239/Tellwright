import { expect, test } from "vitest";
import * as keyboard from "./keyboard";
import { keycapLabel, keycapLabels } from "./keyboard";

// t6-vf-197: the shortcut capture helpers (getKeyName, formatKeyCombination, normalizeKey, MODIFIERS,
// bindingKeys, isOnlyModifiers, spaceDoesNotClick) went with the legacy shortcut inputs. What is left
// is what the keybind labels, the overlay and Custom Words use.
test("keyboard.ts keeps only the helpers the app uses", () => {
  expect(Object.keys(keyboard).sort()).toEqual(["isComposingKeyEvent", "keycapLabel", "keycapLabels"]);
});

test("compound key names print as two words on the keycaps", () => {
  for (const [stored, shown] of [
    ["scrolllock", "Scroll Lock"],
    ["capslock", "Caps Lock"],
    ["numlock", "Num Lock"],
    ["pageup", "Page Up"],
    ["pagedown", "Page Down"],
    ["printscreen", "Print Screen"],
  ] as const) {
    expect(keycapLabels(stored, "linux")).toEqual([shown]);
  }
});

test("keycaps drop a key's side and use the platform's labels", () => {
  expect(keycapLabels("option_left+shift+space", "macos")).toEqual(["⌥", "⇧", "Space"]);
  expect(keycapLabel("ctrl_right+f1", "windows")).toBe("Ctrl + F1");
  expect(keycapLabel("option+space", "macos")).toBe("⌥ Space");
});

test("an IME's composing keydown counts as composing", () => {
  expect(keyboard.isComposingKeyEvent({ isComposing: false, keyCode: 229 })).toBe(true);
  expect(keyboard.isComposingKeyEvent({ isComposing: true, keyCode: 65 })).toBe(true);
  expect(keyboard.isComposingKeyEvent({ isComposing: false, keyCode: 65 })).toBe(false);
});
