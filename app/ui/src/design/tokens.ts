/**
 * JS mirror of tokens.css for code that needs values at runtime (motion in JS,
 * chart series, mode colours). CSS stays the source of truth: prefer
 * `var(--w-*)` strings, and use these only where a number is required.
 * tokens.test.ts keeps the two in sync.
 */

/** Voices: speakers, chart series, writing styles. Never states. */
// Ultramarine, moss, orchid, sun, sky, then ink. Orange is what is live: never a speaker or a series.
export const HUES = ["cobalt", "foam", "lilac", "amber", "aqua", "ink"] as const;
/** A voice; "coral" is the old name of danger, kept for the surfaces that still say it. */
export type Hue = (typeof HUES)[number] | "coral";

/** CSS var references for one hue, for inline styles. */
export function hueVars(hue: Hue) {
  return {
    base: `var(--w-${hue})`,
    tint: `var(--w-${hue}-tint)`,
    ink: `var(--w-${hue}-ink)`,
  };
}

/** Fixed colours for the modes the user named; every other mode hashes to a stable hue. */
const MODE_HUES: Record<string, Hue> = {
  basic: "aqua",
  email: "cobalt",
  message: "foam",
  "chill message": "foam",
  chat: "foam",
  prompt: "lilac",
  "ai prompt": "lilac",
  notes: "amber",
  note: "amber",
};

export function modeHue(mode: string): Hue {
  const key = mode.trim().toLowerCase();
  const fixed = MODE_HUES[key];
  if (fixed) return fixed;
  let h = 0;
  for (let i = 0; i < key.length; i++) h = (h * 31 + key.charCodeAt(i)) >>> 0;
  return HUES[h % HUES.length];
}

/** Chart series order: distinct neighbours, readable on light and dark. */
export const SERIES: readonly Hue[] = HUES;

/** What charts draw their series in, in order: each names a `--w-` token. Speakers keep `SERIES`. */
export const CHART_SERIES = ["ink", "yellow", "meetings-ink", "dictation-ink", "teal-ink", "settings-ink"] as const;

export const DURATION = {
  instant: 80,
  quick: 120,
  base: 200,
  settle: 320,
  slow: 320,
  pulse: 900,
} as const;

export const EASE = {
  settle: "cubic-bezier(0.2, 0.8, 0.2, 1)",
  glide: "cubic-bezier(0.2, 0.8, 0.2, 1)",
  exit: "cubic-bezier(0.4, 0, 1, 1)",
} as const;

export const RADIUS = { xs: 6, sm: 9, md: 13, lg: 20, xl: 26, pebble: 999 } as const;

export const SPACE = { 0: 0, 1: 4, 2: 8, 3: 12, 4: 16, 5: 20, 6: 24, 8: 32, 10: 40, 12: 48, 16: 64 } as const;

export const CONTROL = { sm: 30, md: 38, lg: 44, overlayPill: 44 } as const;

export const Z = {
  base: 0,
  sticky: 10,
  dropdown: 30,
  popover: 40,
  modal: 50,
  toast: 60,
  tooltip: 70,
} as const;

/** True when the user asked the OS for less motion. */
export function prefersReducedMotion(): boolean {
  return typeof window !== "undefined" && window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true;
}
