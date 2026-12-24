// The call card (d264 zoom-5, CL's design section 1): when a call app (Zoom) is in a call the overlay asks
// "Record this Zoom meeting?" and, after Record or an automatic start, shows the start notice.
// The card shows the fixed app name the core sends, never a window title.
import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";

/** The card waits this long for an answer, then it is "Not now" (CL 1.1). */
export const CALL_ASK_MS = 20_000;
/** After the pointer or the focus has left the card, the wait restarts at this (WCAG 2.2.1). */
export const CALL_RESUME_MS = 10_000;
/** The start notice after Record (CL 1.3). */
export const START_NOTICE_MS = 6_000;
/** The start notice after an automatic start keeps Undo for this long (CL 1.4). */
export const UNDO_MS = 10_000;
/** A card that could not start the recording stays this long unless it is dismissed (CL 1.2). */
export const FAILED_MS = 30_000;
/** The "Starting..." state never lasts longer than this (CL 1.2). */
export const STARTING_MAX_MS = 3_000;

export type CallPhase = "ask" | "starting" | "started" | "failed";

/** A call app as the core names it (Operator zoom-0): `display` is the FIXED name from the core's table ("Zoom"). */
export interface CallAppInfo {
  id: string;
  display: string;
}

/**
 * What the core says about a call (the generated OverlayEvent's call variants fit this; the card's own failed
 * command is a CallFailed with no app): `CallPrompt` raises the
 * card, `CallStarted` is the notice (auto: the app's "Always" started it), `CallFailed` says why the recording
 * could not start (one line), `CallGone` says the call ended while the card was up.
 */
export type CallEvent =
  // always_held: the app is set to Always, but the d271 guard (session locked, or no input for 5 minutes) chose the card.
  | { type: "CallPrompt"; app: CallAppInfo; always_held?: boolean }
  | { type: "CallStarted"; app: CallAppInfo; auto: boolean }
  | { type: "CallFailed"; app?: CallAppInfo; reason: string }
  | { type: "CallGone"; app?: CallAppInfo };

/** What the card itself reports to its reducer (a failed command is a CallFailed too). */
export type CallLocal =
  | { type: "CallStarting" }
  | { type: "CallDismiss" }
  // Undo or Stop did not work: the recording is still on, and the card says so (never silent).
  | { type: "CallActionFailed"; kind: "undo" | "stop"; reason: string };

/** What a failed card is about: the start (nothing recorded), or an Undo / Stop that did not end the recording. */
export type CallFailKind = "start" | "undo" | "stop";

/** The commands that answer the card. record, notNow and always name the app by id; undo is one call for the last auto start. */
export type CallCommand = "record" | "notNow" | "always" | "undo";

// By name until the regenerated bindings carry them (as agent_overlay_stop_all was): one place to rename.
const COMMAND: Record<CallCommand, string> = {
  record: "call_record",
  notNow: "call_not_now",
  always: "call_always",
  undo: "call_undo",
};

/** The main window's listener opens the Meetings page on this (App.tsx). */
export const OPEN_MEETINGS_EVENT = "open-meetings";

/** The app's name from the core, isolated (first strong isolate .. pop) so it stays one run next to right-to-left words. */
export const isolate = (name: string) => (name ? String.fromCharCode(0x2068) + name + String.fromCharCode(0x2069) : name);

/** Stops the live meeting (the existing meeting_stop). Resolves null when it worked. */
export async function stopMeeting(): Promise<string | null> {
  try {
    await invoke("meeting_stop");
    return null;
  } catch (err) {
    return String(err);
  }
}

/**
 * Tells the core a call view has ended (the card answered or timed out, the start notice, the failure line), so it
 * hides the overlay window, but only if no dictation has taken it since (Operator zoom-0, d264). Said once per card;
 * the core also hides it itself 30 s after the last call event, and CallGone ends the card without this.
 */
export async function cardClosed(): Promise<void> {
  try {
    await invoke("call_card_closed");
  } catch {
    // The core's own 30 s backstop hides the window.
  }
}

/** Brings the main window forward on Meetings. */
export async function openMeetings(): Promise<void> {
  try {
    await invoke("show_main_window_command");
    await emit(OPEN_MEETINGS_EVENT);
  } catch {
    // The window stays where it was; the card goes either way.
  }
}

/** Runs one of the card's commands. Resolves null when it worked, else the core's reason in words. */
export async function callCommand(which: CallCommand, id: string | null): Promise<string | null> {
  try {
    const r = (await invoke(COMMAND[which], which === "undo" ? undefined : { id })) as { status?: string; error?: unknown } | null | undefined;
    return r && r.status === "error" ? String(r.error) : null;
  } catch (err) {
    return String(err);
  }
}

/**
 * A countdown that holds while the pointer is over the card or focus is inside it, and starts again at
 * `resumeMs` when both have left. `onDone` runs once, when the time is up. `epoch` changes with every
 * restart so the hairline can start its glide again; `half` is true once half of this run is spent
 * (the reduced-motion hairline has no movement: it drops to half there).
 */
export function useCountdown(ms: number, resumeMs: number, onDone: () => void, active = true) {
  const [held, setHeld] = useState({ hover: false, focus: false });
  const [run, setRun] = useState({ epoch: 0, ms });
  const [half, setHalf] = useState(false);
  const done = useRef(onDone);
  done.current = onDone;
  const paused = held.hover || held.focus;
  const wasPaused = useRef(false);
  useEffect(() => {
    if (wasPaused.current && !paused) setRun((r) => ({ epoch: r.epoch + 1, ms: resumeMs }));
    wasPaused.current = paused;
  }, [paused, resumeMs]);
  useEffect(() => {
    setHalf(false);
    if (!active || paused) return;
    const end = setTimeout(() => done.current(), run.ms);
    const mid = setTimeout(() => setHalf(true), run.ms / 2);
    return () => {
      clearTimeout(end);
      clearTimeout(mid);
    };
  }, [active, paused, run]);
  return {
    epoch: run.epoch,
    durationMs: run.ms,
    paused,
    half,
    hold: {
      onPointerEnter: () => setHeld((h) => ({ ...h, hover: true })),
      onPointerLeave: () => setHeld((h) => ({ ...h, hover: false })),
      onFocus: () => setHeld((h) => ({ ...h, focus: true })),
      onBlur: (e: { currentTarget: Element; relatedTarget: EventTarget | null }) => {
        // Focus moving between the card's own buttons never leaves it.
        if (e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)) return;
        setHeld((h) => ({ ...h, focus: false }));
      },
    },
  };
}
