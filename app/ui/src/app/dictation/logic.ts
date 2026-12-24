import type { ModeRow } from "@/bindings";

/** Rules in a rulesheet: its top-level list lines (`-`, `*` or `1.`). */
export const ruleCount = (text: string) => text.split(/\r?\n/).filter((l) => /^(?:[-*]|\d+\.)\s+\S/.test(l)).length;

/**
 * The app-to-mode table as the user reads it: first match first. The core stores `priority`
 * (higher wins); ties keep their stored order.
 */
export const inMatchOrder = <T extends Pick<ModeRow, "priority">>(rows: T[]): T[] =>
  rows
    .map((r, i) => ({ r, i }))
    .sort((a, b) => b.r.priority - a.r.priority || a.i - b.i)
    .map(({ r }) => r);

/** Rows in match order back to priorities: the first row is the highest. */
export const withPriorities = <T extends Pick<ModeRow, "priority">>(rows: T[]): T[] =>
  rows.map((r, i) => ({ ...r, priority: rows.length - i }));

/** A global combo needs Ctrl or Alt, so it never fires while you type (Design: Keybinds board). */
export const hasCtrlOrAlt = (combo: string) => combo.split("+").some((k) => k === "ctrl" || k === "alt");

// Editing keys, window and system shortcuts: binding one globally would break it everywhere
// (ctrl+v would break paste, including Whisper's own insert). Any Win-key combo is Windows' own.
// Spelled as combo.ts writes them, which is how the core spells them (esc, win).
const RESERVED = new Set([
  "ctrl+c", "ctrl+v", "ctrl+x", "ctrl+z", "ctrl+y", "ctrl+shift+z", "ctrl+shift+v", "ctrl+a", "ctrl+s", "ctrl+f", "ctrl+p",
  "ctrl+n", "ctrl+t", "ctrl+w", "ctrl+r", "ctrl+tab", "ctrl+shift+tab", "ctrl+esc",
  "ctrl+shift+esc", "ctrl+alt+delete", "alt+tab", "alt+shift+tab", "alt+f4", "alt+space", "alt+esc",
]);

/** A combo Windows or every editor already owns (vf-44). */
export const isReserved = (combo: string) => RESERVED.has(combo) || combo.split("+").includes("win");

type Rule = Pick<ModeRow, "exe" | "title_contains" | "mode">;
const same = (a: Rule, b: Rule) =>
  a.exe.toLowerCase() === b.exe.toLowerCase() &&
  a.title_contains.toLowerCase() === b.title_contains.toLowerCase() &&
  a.mode.toLowerCase() === b.mode.toLowerCase();

/** The table as it is now, plus the new rule at the end (lowest priority); a duplicate is a no-op. */
export const addRule = <T extends Rule>(latest: T[], row: T): T[] =>
  latest.some((r) => same(r, row)) ? latest : [...latest, row];

/** The table as it is now, without that rule. */
export const removeRule = <T extends Rule>(latest: T[], row: T): T[] => latest.filter((r) => !same(r, row));

/** A mode's name as shown: the stored name stays as it is, the first letter is a capital. */
export const modeName = (mode: string) => mode.charAt(0).toLocaleUpperCase() + mode.slice(1);

/** A mode's tile colour, by its place in the list: identity only, never a status. */
const MODE_TILES = ["dictation", "pink", "teal", "agent", "meetings", "home"] as const;
export const modeTile = (place: number) => MODE_TILES[Math.max(0, place) % MODE_TILES.length]!;
