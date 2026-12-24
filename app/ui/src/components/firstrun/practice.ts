import { useEffect, useState } from "react";
import { callOptional } from "./optionalCommands";
import { listenOverlay } from "./useFirstRunBackend";

/**
 * All set's practice box (t9 onboarding-tryit): one take of the real dictation flow (D1-FLOW,
 * dictation/session.rs), taught as planner #39's lesson. The keybind is a toggle:
 *   1. press the keybind (Show);
 *   2. speak, the words show on the overlay (Live);
 *   3. optionally "hey whisper", what it's for, Enter (ContextStart / Context / ContextConfirmed:
 *      the overlay pulses);
 *   4. speak on, then Enter for the draft (Loading / DraftChunk / DraftReplace, then DraftDone);
 *   5. Enter or click Accept to put it in (Inserted);
 *   6. the keybind again at any time cancels, nothing inserted (a Hide with nothing inserted).
 * Error carries the reason. The core keeps a failed take open (t9-vf-102): Try again rewrites
 * (Loading / DraftChunk, no new Show) or listens again (Show); Use my words and accept plain insert
 * at once (Inserted). Each of those scores like any take. Scored only on the core's "overlay" event.
 */
export type PracticePhase =
  | "ready"
  | "listening"
  | "writing"
  | "draft"
  | "done"
  | "copied"
  | "partly"
  | "cancelled"
  | "failed";

export interface PracticeState {
  phase: PracticePhase;
  /** The core's Error message (a code like "mic_permission", or free text); null otherwise. */
  error: string | null;
  /** Words came back this take (Live with text). */
  heard: boolean;
  /** "hey whisper" context this take: none asked, open (being said), or added (Enter, the pulse). */
  context: "none" | "open" | "added";
}

export const PRACTICE_START: PracticeState = {
  phase: "ready",
  error: null,
  heard: false,
  context: "none",
};

/** The fields of an overlay event the practice box reads. */
export interface OverlayLike {
  type: string;
  via?: unknown;
  message?: unknown;
  done?: unknown;
  partial?: unknown;
  [k: string]: unknown;
}

const TAKING = new Set<PracticePhase>(["listening", "writing", "draft"]);
/** A take still open in the core: under way, or failed with its error card up (t9-vf-102). */
const OPEN = new Set<PracticePhase>([...TAKING, "failed"]);
/** Events that only come mid-take, so they start one when its Show was missed (t9-vf-106). */
const JOINS = new Set([
  "Live",
  "ContextStart",
  "Loading",
  "DraftChunk",
  "DraftReplace",
  "DraftDone",
  "Inserted",
]);
const nonEmpty = (v: unknown) => typeof v === "string" && v.trim() !== "";

export function practiceStep(s: PracticeState, e: OverlayLike): PracticeState {
  const go = (phase: PracticePhase): PracticeState => ({
    ...s,
    phase,
    error: null,
  });
  // A take event while ready means the take's Show came before the box listened (t9-vf-106):
  // join the take where it is.
  if (s.phase === "ready" && JOINS.has(e.type)) s = { ...s, phase: "listening" };
  switch (e.type) {
    case "Show":
      // Mid-take, a Show is the core's error card opening (fail() shows the overlay before the
      // Error): the take goes on, keeping its words and context. Otherwise it starts a fresh take.
      return TAKING.has(s.phase)
        ? go("listening")
        : { ...PRACTICE_START, phase: "listening" };
    case "Live":
      return s.phase === "listening" &&
        (nonEmpty(e.done) || nonEmpty(e.partial))
        ? { ...s, heard: true }
        : s;
    case "ContextStart":
      return s.phase === "listening" ? { ...s, context: "open" } : s;
    case "ContextConfirmed":
      return s.phase === "listening" ? { ...s, context: "added" } : s;
    case "ContextCancelled":
      return s.phase === "listening" ? { ...s, context: "none" } : s;
    case "Loading":
    case "DraftChunk":
    case "DraftReplace":
      // From a draft: rewriting after a comment (t9-vf-105); from failed: Try again (t9-vf-102).
      return OPEN.has(s.phase) ? go("writing") : s;
    case "DraftDone":
      return OPEN.has(s.phase) ? go("draft") : s;
    case "Inserted":
      // From failed too: Use my words or accept plain (t9-vf-102). "clipboard": nothing could be
      // typed; "partly_typed": a terminal lost the front part way (t9-vf-104). Either way the user
      // still has a paste to do.
      if (!OPEN.has(s.phase)) return s;
      return go(
        e.via === "clipboard"
          ? "copied"
          : e.via === "partly_typed"
            ? "partly"
            : "done",
      );
    case "Hide":
      return TAKING.has(s.phase) ? go("cancelled") : s;
    case "Error": {
      const m = typeof e.message === "string" ? e.message.trim() : "";
      return { ...s, phase: "failed", error: m || null };
    }
    default:
      return s;
  }
}

/** Each lesson line: done, the one to do now, still to come, or (the context line) optional. */
export type StepState = "done" | "now" | "todo" | "optional";

/** The five lesson lines in order: press, speak, context (optional), Enter for the draft, accept. */
export function takeSteps(
  s: PracticeState,
): [StepState, StepState, StepState, StepState, StepState] {
  const ctx: StepState = s.context === "added" ? "done" : "optional";
  switch (s.phase) {
    case "ready":
    case "cancelled":
    case "failed":
      return ["now", "todo", "optional", "todo", "todo"];
    case "listening":
      if (s.context === "open") return ["done", "done", "now", "todo", "todo"];
      return s.heard || s.context === "added"
        ? ["done", "done", ctx, "now", "todo"]
        : ["done", "now", ctx, "todo", "todo"];
    case "writing":
      return ["done", "done", ctx, "done", "todo"];
    case "draft":
      return ["done", "done", ctx, "done", "now"];
    case "done":
    case "copied":
    case "partly":
      return ["done", "done", ctx, "done", "done"];
  }
}

export type OverlaySubscribe = (
  fn: (e: OverlayLike) => void,
) => Promise<() => void>;

/** The practice take's state, from the moment the box shows. */
export function usePractice(
  subscribe: OverlaySubscribe = listenOverlay,
): PracticeState {
  const [state, setState] = useState(PRACTICE_START);
  useEffect(() => {
    let alive = true;
    // Listen first, then wire the keybind, so a take's first events can't beat the listener
    // (t9-vf-106). Typing and the keybind may only be wired once first run ends; the take needs
    // them now. Optional: a build without these commands just skips them.
    const off = subscribe((e) => setState((s) => practiceStep(s, e)));
    // Wired even if listening failed: the take itself still needs them.
    void off
      .catch(() => {})
      .then(() => {
        if (!alive) return;
        void callOptional("initializeEnigo");
        void callOptional("initializeShortcuts");
      });
    return () => {
      alive = false;
      off.then((f) => f()).catch(() => {});
    };
  }, [subscribe]);
  return state;
}
