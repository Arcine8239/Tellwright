import type { AgentState } from "./state";

// What the character shows. Only the agent's real state decides it (and whether it just finished or
// was stopped); the words stay in the icon's name.

export type Mood = "idle" | "sleep" | "work" | "ask" | "happy" | "nod" | "oops" | "talk";

/** Waiting because it needs an answer (a request or a paused job), not only finished jobs to open. */
export const needsAnswer = (a: AgentState) => !a.parts || a.parts.asks + a.parts.paused > 0;

export function moodOf(a: AgentState, is: { asleep?: boolean; cheering?: boolean; nodding?: boolean; shaking?: boolean; listening?: boolean }): Mood {
  if (a.unreachable || a.state === "error" || is.shaking) return "oops";
  if (is.listening) return "talk";
  if (a.state === "waiting" && needsAnswer(a)) return "ask";
  if (is.cheering) return "happy";
  if (is.nodding) return "nod";
  if (a.state === "busy") return "work";
  return is.asleep ? "sleep" : "idle";
}

/** A job just finished: one more finished job to open, or (with no counts) busy went quiet. */
export function finished(before: AgentState | null, now: AgentState): boolean {
  if (!before || before.unreachable || now.unreachable || now.state === "error") return false;
  if (before.parts && now.parts) return now.parts.unopened > before.parts.unopened;
  return before.state === "busy" && now.state === "idle";
}
