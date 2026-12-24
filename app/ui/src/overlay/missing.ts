import type { MissingItem } from "./reducer";

/** The meaning-check note names at most this many items, then counts the rest (vf-36). */
export const MISSING_SHOWN = 3;
/** Longest an item is shown, ellipsis included (vf-82). */
const ITEM_MAX = 40;
// By code points, not UTF-16 units, so an emoji or other astral character is never split (vf-82).
const cut = (s: string) => {
  const chars = Array.from(s);
  return chars.length > ITEM_MAX ? chars.slice(0, ITEM_MAX - 1).join("") + "\u2026" : s;
};

export function capMissing(items: readonly MissingItem[]): { named: string[]; more: number } {
  return { named: items.slice(0, MISSING_SHOWN).map((m) => cut(m.text)), more: Math.max(0, items.length - MISSING_SHOWN) };
}
