// Contract names that the core has not built
// yet. Each one is feature-detected, so the overlay works before and after the backend lands them.
import { commands } from "@/bindings";

/** Core emits about 20 Hz while listening: an f32 array of levels 0..1 (ruling, vf-21; overlay-only). */
export const MIC_LEVEL_EVENT = "mic-level";
/** Core emits this, then hides the window 160 ms later (t6 Task 2), so the stack can glide out. */
export const OVERLAY_EXIT_EVENT = "overlay-exit";
export const WAVE_BARS = 14;

export function levelFrom(payload: unknown): number | null {
  const raw = typeof payload === "object" && payload !== null ? (payload as { level?: unknown }).level : payload;
  if (typeof raw !== "number" || Number.isNaN(raw)) return null;
  return Math.max(0, Math.min(1, raw));
}

/** The newest WAVE_BARS levels, oldest first. */
export const pushLevel = (levels: number[], level: number): number[] => [...levels, level].slice(-WAVE_BARS);

const clamp = (v: number) => Math.max(0, Math.min(1, v));

/**
 * The bars after one `mic-level` payload: an f32 array becomes the bars (resampled to WAVE_BARS);
 * a single number (defensive) is pushed on the end. Null for anything else.
 */
export function nextLevels(levels: number[], payload: unknown): number[] | null {
  if (Array.isArray(payload)) {
    if (payload.length === 0 || !payload.every((v) => typeof v === "number" && !Number.isNaN(v))) return null;
    const last = payload.length - 1;
    return Array.from({ length: WAVE_BARS }, (_, i) => clamp(payload[Math.round((i * last) / (WAVE_BARS - 1))]));
  }
  const one = levelFrom(payload);
  return one === null ? null : pushLevel(levels, one);
}

type Command = () => Promise<{ status: "ok"; data: unknown } | { status: "error"; error: string }>;

/** A command from the generated bindings, or null while the core has not shipped it yet. */
export function optionalCommand(name: string): Command | null {
  const fn = (commands as unknown as Record<string, unknown>)[name];
  return typeof fn === "function" ? (fn as Command) : null;
}
