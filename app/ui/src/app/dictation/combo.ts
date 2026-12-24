/** The parts of a keydown a keybind needs (a KeyboardEvent satisfies it). */
export interface KeyLike {
  code: string;
  key: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

const MODIFIER_CODE = /^(Control|Alt|Shift|Meta|OS)(Left|Right)?$/;

// The key names the core's hotkey parser knows (hotkey.rs NAMED_KEYS), by KeyboardEvent.code.
// Both Enter keys are one virtual key to Windows. Tab never reaches a capture: it leaves it.
const NAMED: Record<string, string> = {
  Space: "space",
  Enter: "enter",
  NumpadEnter: "enter",
  Escape: "esc",
  Backspace: "backspace",
  Delete: "delete",
  Insert: "insert",
  Home: "home",
  End: "end",
  PageUp: "pageup",
  PageDown: "pagedown",
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
};
const NAMES = new Set(Object.values(NAMED));

/**
 * The key's name in a binding. A letter follows the layout, as Windows' virtual keys do (on
 * AZERTY the key printed A, where US has Q, is A); a key that types no Latin letter (Cyrillic, or
 * a symbol under Ctrl+Alt, which is AltGr) keeps its US place, the virtual key Windows gives it.
 * Digits and the rest go by the physical key, so Shift doesn't turn "5" into "%".
 */
function keyName(e: KeyLike): string {
  const letter = /^Key([A-Z])$/.exec(e.code);
  if (letter) return /^[a-z]$/i.test(e.key) ? e.key.toLowerCase() : letter[1].toLowerCase();
  const digit = /^Digit(\d)$/.exec(e.code);
  if (digit) return digit[1];
  // A numpad key that isn't typing its digit (NumLock off, or Shift held) is the navigation key
  // Windows sends in its place: Home, End, an arrow, Delete... (op-keys-numpad-nav-L1).
  // Numpad5 with NumLock off sends Clear: a name of its own, which knownKey refuses (the core can't register it).
  if (e.code.startsWith("Numpad") && e.code !== "NumpadEnter") {
    if (NAMED[e.key]) return NAMED[e.key];
    if (e.key === "Clear") return "clear";
  }
  // The numpad's digits are their own keys to Windows, not the top row's.
  const pad = /^Numpad(\d)$/.exec(e.code);
  if (pad) return `num${pad[1]}`;
  if (/^F\d+$/.test(e.code)) return e.code.toLowerCase();
  return NAMED[e.code] ?? (e.code || e.key).toLowerCase();
}

/**
 * A keydown as a binding string ("ctrl+alt+space"), or null while only modifiers are held. The
 * names are the core's (`hotkey_keys.json` pins both sides): the Windows key is "win".
 */
export function comboFromEvent(e: KeyLike): string | null {
  if (MODIFIER_CODE.test(e.code)) return null;
  const mods = [e.ctrlKey && "ctrl", e.altKey && "alt", e.shiftKey && "shift", e.metaKey && "win"].filter(Boolean);
  return [...mods, keyName(e)].join("+");
}

/** Whether the core can register the combo's key: a-z, 0-9, num0-num9, f1-f23 or a named key (f24 is Whisper's own). */
export function knownKey(combo: string): boolean {
  const key = combo.split("+").pop() ?? "";
  return /^[a-z0-9]$/.test(key) || /^num\d$/.test(key) || /^f([1-9]|1\d|2[0-3])$/.test(key) || NAMES.has(key);
}
