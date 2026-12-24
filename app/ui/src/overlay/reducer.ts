import type { OverlayEvent, Placement, Rect } from "./events";
import type { CallEvent, CallFailKind, CallLocal, CallPhase } from "./callPrompt";

/** What check_meaning (Dictation AI) thinks the draft may have dropped (planner #29/#30). */
export interface MissingItem {
  kind: "Number" | "Name" | "Negation";
  text: string;
}

/** Every Inserted.via the reducer knows; the drift test holds it to the bindings' InsertedVia (vf-133). */
export const INSERTED_VIAS = ["pasted", "typed", "clipboard", "partly_typed"] as const;

/**
 * One word a draft fix taught (t10 W5, OverlayEvent::Learned): `heard` is the form it was fixed from;
 * `active` means it is already in use (the same fix twice), so only Undo is offered; `ask` carries the
 * one-time after-paste question.
 */
export interface LearnedItem {
  id: number;
  text: string;
  heard: string;
  active: boolean;
  ask: boolean;
}

export type OverlayView = "dictation" | "context" | "loading" | "offer" | "draft" | "workPrompt" | "agent" | "copied" | "partlyTyped" | "learned" | "callPrompt";

export interface OverlayState {
  visible: boolean;
  placement: Placement | null;
  rect: Rect | null;
  view: OverlayView;
  mode: string | null;
  done: string;
  partial: string;
  context: string;
  pulse: number;
  draft: string;
  draftDone: boolean;
  /** DraftReplace gave the whole text and its DraftDone hasn't come yet (t6-vf-89). */
  replaced: boolean;
  commenting: boolean;
  comment: string;
  workFeature: string | null;
  agentText: string;
  agentSent: boolean;
  /** t6-31: AgentStopped { stopped }: Stop all ran from the overlay; how many it stopped. */
  agentStopped: number | null;
  /** d204: AgentStopping: Stop all has started and not ended yet; AgentStopped or an Error ends it. */
  agentStopping: boolean;
  error: string | null;
  /** Bumped by every Error, so dismissing one never hides a later one with the same text (vf-27). */
  errorSeq: number;
  /** From DraftDone.missing; empty (or absent, older cores) = nothing flagged. */
  missing: MissingItem[];
  /** The edit was slow (Offer): what the card offered, kept for the draft that follows it. */
  offer?: { redraft: boolean };
  /** The edit was stopped: the draft is the offered text, not the model's. */
  untidied?: boolean;
  /** NeedsClick (r3-F1): the overlay needs the keyboard and Windows refused it the foreground. */
  needsClick: boolean;
  /**
   * Fallback { on } (t6-vf-185): the Enter hook is off for this piece, so only the overlay's keys drive
   * it and the card asks for a click whenever the window lacks the keyboard. Show and Hide reset it.
   */
  fallback: boolean;
  /** Words the inserted draft's fixes taught, in order (t10 W5); shown until Hide or a new Show. */
  learned: LearnedItem[];
  /**
   * What the insert left for the user (vb-hunt-d-M3): "copied" (press Ctrl+V) or "partlyTyped" (the
   * full text is copied). Kept when Learned notices take the card, so they never hide it.
   */
  pasteNote: "copied" | "partlyTyped" | null;
  /** d192 EscPending: a long take's first Esc asks for a second; the core ends it (and Hide does). */
  escPending: boolean;
  /** d264 zoom-5: the call card. The fixed app name the core sent (never a window title), and where the card is. */
  callApp: string | null;
  /** The app's id for the commands ("zoom"); no pid ever crosses the UI (Operator zoom-0). */
  callAppId: string | null;
  /** The app is set to Always but the core asks anyway (locked or away): the card says so and has no Always button. */
  callAlwaysHeld: boolean;
  /** Counts the card being raised: a card sent again is a new one to CallCard, so its countdown starts anew. */
  callShown: number;
  callPhase: CallPhase;
  /** The app's "Always" started this meeting (the notice then carries Undo). */
  callAuto: boolean;
  /** Why the recording could not start, in the core's words. */
  callFailure: string | null;
  /** What the failed card is about (start, or an Undo / Stop that left the recording on). */
  callFailKind: CallFailKind;
  /** A call that came while another card was up: shown when that card ends (never over a dictation). */
  queuedCall: QueuedCall | null;
}

export interface QueuedCall {
  /** The app's fixed display name, and its id for the commands. */
  app: string;
  id: string;
  /** CallPrompt only: Always is set, the core asks anyway. */
  alwaysHeld: boolean;
  /** null: the ask card; else the start notice (true: the app's Always started it). */
  auto: boolean | null;
  /** The start failed: show the failed card with the core's reason (never dropped by CallGone). */
  failure?: string;
}

export const initialState: OverlayState = {
  visible: false,
  placement: null,
  rect: null,
  view: "dictation",
  mode: null,
  done: "",
  partial: "",
  context: "",
  pulse: 0,
  draft: "",
  draftDone: false,
  replaced: false,
  commenting: false,
  comment: "",
  workFeature: null,
  agentText: "",
  agentSent: false,
  agentStopped: null,
  agentStopping: false,
  error: null,
  errorSeq: 0,
  missing: [],
  needsClick: false,
  fallback: false,
  learned: [],
  pasteNote: null,
  escPending: false,
  callApp: null,
  callAppId: null,
  callAlwaysHeld: false,
  callShown: 0,
  callPhase: "ask",
  callAuto: false,
  callFailure: null,
  callFailKind: "start",
  queuedCall: null,
};

/** The core's events, plus what the overlay window itself reports. */
export type OverlayAction = OverlayEvent | { type: "Focused" } | CallEvent | CallLocal;

const joinText = (a: string, b: string) => (a && b ? `${a} ${b}` : a || b);

// Only these may open a hidden overlay; anything else arriving after Hide is a stale burst and is dropped.
// Not Error: a late Error after Hide (a rewrite failing after cancel) must not reopen it.
const OPENERS = new Set<OverlayEvent["type"]>(["Show", "WorkPrompt", "AgentStart"]);

export function overlayReducer(s: OverlayState, a: OverlayAction): OverlayState {
  // The window got focus (the user clicked it): the click prompt has done its job.
  if (a.type === "Focused") return s.needsClick ? { ...s, needsClick: false } : s;
  // NeedsClick (r3-F1, Dict Backend 28b59f5): Whisper asked Windows for the foreground (a comment
  // starting, or Enter with the Enter hook dead) and was refused; it never forces focus, so the card
  // asks for a click.
  if (a.type === "NeedsClick") return s.visible ? { ...s, needsClick: true } : s;
  // NoClickNeeded (t6-vf-183, Dict Backend): after a refused foreground, the Enter
  // hook re-armed (end_comment / end_edit -> arm), so Enter works from the app and the prompt is
  // stale. Like Focused it clears, visible or not. A re-arm that fails sends NeedsClick instead.
  // shortcut: not in the generated OverlayEvent yet; read defensively until it is.
  if ((a as { type: string }).type === "NoClickNeeded") return s.needsClick ? { ...s, needsClick: false } : s;
  // Fallback { on } (t6-vf-185, Operator): on each time the core falls back (an
  // elevated target, a hook that won't arm or died, Retry that can't arm), off when a later arm works.
  // Unlike NeedsClick a focus doesn't end it: the next blur needs the click again. Show and Hide start
  // from initialState, so a new piece starts with it off.
  if (a.type === "Fallback") return s.visible ? { ...s, fallback: a.on } : s;
  // d264 zoom-5: the call card has its own events and its own state, apart from the dictation's: a dictation
  // never eats it and it never eats one.
  if (isCallAction(a)) return callStep(s, a);
  const stepped = step(s, a);
  // A call that came during a dictation waits for the dictation's end, then takes the overlay. A dictation
  // that starts over a call card still asking puts that call in the same queue: the dictation is in use.
  if (a.type === "Hide" && s.queuedCall) return showCall(stepped, s.queuedCall);
  const waiting: QueuedCall | null =
    a.type === "Show" && s.visible && s.view === "callPrompt" && s.callPhase === "ask" && s.callApp
      ? { app: s.callApp, id: s.callAppId ?? "", alwaysHeld: s.callAlwaysHeld, auto: null }
      : s.queuedCall;
  const next = waiting && stepped.view !== "callPrompt" && stepped.visible ? { ...stepped, queuedCall: waiting } : stepped;
  // Once the Enter hook has died the overlay is the only way to accept, so the prompt holds through
  // the rest of the piece (loading, the draft streaming, context) until the window has focus
  // (t6-vf-175). Only a new piece, its end, or an Error replace it; above, Focused (a click) and
  // NoClickNeeded (a re-arm that worked, no click at all; t6-vf-183, 184) take it away.
  return next.needsClick && CLEARS_NEEDS_CLICK.has(a.type) ? { ...next, needsClick: false } : next;
}

// Not Commenting{on:false} or ContextCancelled (t6-vf-180). Ending a comment re-arms the hook before
// it says the comment is over (session.rs end_comment: arm(), then Commenting{on:false}), so a failed
// re-arm's NeedsClick comes first and clearing on the off would drop the one the user needs; with the
// hook already dead (fallback) the overlay still needs the keyboard. A cancelled context changes
// nothing about the hook. A prompt kept past a re-arm that worked goes in one of two ways: the core
// sends NoClickNeeded before Commenting{on:false}, with no click (t6-vf-183), or a click on the
// overlay fires Focused. A click is not the only way out (t6-vf-184).
const CLEARS_NEEDS_CLICK = new Set<OverlayEvent["type"]>([
  "Show",
  "Hide",
  "Error",
  "Inserted",
  "WorkPrompt",
  "AgentStart",
]);

function step(s: OverlayState, e: OverlayEvent): OverlayState {
  if (!s.visible && !OPENERS.has(e.type)) return s;
  // DraftReplace { text } (runtime-2, Dict AI): the final cleaned draft replaces what streamed. It
  // comes before DraftDone, so the text shown when Accept enables is the text inserted.
  // shortcut: not in the generated OverlayEvent yet; read defensively until it is.
  const raw = e as { type: string; text?: unknown; via?: unknown; stopped?: unknown };
  // AgentStopped { stopped } (Dict Backend t6-31): Stop all from the overlay; the core hides after a dwell.
  // shortcut: not in the generated OverlayEvent yet; read defensively until it is.
  if (raw.type === "AgentStopped")
    return {
      ...s,
      view: "agent",
      agentSent: false,
      agentStopping: false,
      agentStopped: typeof raw.stopped === "number" ? raw.stopped : 0,
    };
  // Inserted { via } (runtime-2 afd5274, D1-FLOW): only "clipboard" needs the user's hand (the
  // target app couldn't be brought back, so nothing was typed); pasted and typed change nothing.
  if (raw.type === "Inserted") {
    // "partly_typed" (planner #36): a terminal lost the front part way; the note says what is on
    // the clipboard.
    const view = raw.via === "clipboard" ? "copied" : raw.via === "partly_typed" ? "partlyTyped" : null;
    // t6-vf-137: the text went in, so an earlier error is stale, whichever way it went.
    return view ? { ...s, view, pasteNote: view, error: null, commenting: false } : s.error === null ? s : { ...s, error: null };
  }
  // Learned { id, text, heard, active, ask_after_paste } (t10 W5, Dict Backend 0ae48e9): one per
  // word the insert's fixes taught, after Inserted. shortcut: read defensively until the generated
  // OverlayEvent carries it.
  if (raw.type === "Learned") {
    const item = learnedItem(raw);
    return item ? { ...s, view: "learned", error: null, learned: [...s.learned, item] } : s;
  }
  if (raw.type === "DraftReplace") {
    // t6-vf-88/89: it is the whole text, so Accept waits for its DraftDone, and a later chunk starts anew.
    return typeof raw.text === "string"
      ? { ...s, view: "draft", error: null, draft: raw.text, replaced: true, draftDone: false, missing: [] }
      : s;
  }
  switch (e.type) {
    case "Show":
      return {
        ...initialState,
        visible: true,
        placement: e.placement,
        rect: e.placement === "over" ? (e.rect ?? null) : null,
        pulse: s.pulse,
        errorSeq: s.errorSeq,
      };
    case "Hide":
      return { ...initialState, errorSeq: s.errorSeq };
    case "Mode":
      return { ...s, mode: e.label };
    case "Live":
      return { ...s, error: null, done: e.done, partial: e.partial };
    case "ContextStart":
      return { ...s, error: null, view: "context", context: "" };
    case "Context":
      return { ...s, view: "context", context: e.text };
    case "ContextConfirmed":
      return { ...s, view: "dictation", context: "", pulse: s.pulse + 1 };
    case "ContextCancelled":
      return { ...s, view: "dictation", done: joinText(s.done, s.context), context: "" };
    case "Loading":
      return { ...s, error: null, view: "loading" };
    case "Offer":
      return { ...s, view: "offer", error: null, draft: e.text, draftDone: false, missing: [], offer: { redraft: e.redraft }, untidied: false };
    case "Untidied":
      return { ...s, untidied: true };
    case "DraftChunk":
      // A chunk after a finished draft is a rewrite (comment path): start over.
      return {
        ...s,
        view: "draft",
        error: null,
        draft: s.draftDone || s.replaced ? e.text : s.draft + e.text,
        missing: s.draftDone ? [] : s.missing,
        draftDone: false,
        replaced: false,
        offer: undefined,
        untidied: false,
      };
    case "DraftDone": {
      // runtime-2 839a883: DraftDone { missing: [{kind, text}] }; absent (older cores) = empty.
      // shortcut: read defensively until the generated OverlayEvent carries the field.
      const raw = (e as { missing?: unknown }).missing;
      return { ...s, view: "draft", draftDone: true, replaced: false, missing: Array.isArray(raw) ? raw.filter(isMissingItem) : [] };
    }
    case "Commenting":
      return { ...s, commenting: e.on, comment: e.on ? s.comment : "", untidied: e.on ? false : s.untidied };
    // d192: a long take's first Esc asks for a second; the core ends the ask (3 s, Enter, the
    // draft, a failure, an edit, a comment). Hide and a new Show start from initialState, so clear it.
    case "EscPending":
      return { ...s, escPending: e.on };
    case "CommentText":
      return { ...s, commenting: true, comment: e.text };
    case "WorkPrompt":
      return { ...initialState, visible: true, view: "workPrompt", workFeature: e.feature, pulse: s.pulse, errorSeq: s.errorSeq };
    case "AgentStart":
      return {
        ...s,
        visible: true,
        error: null,
        view: "agent",
        agentText: "",
        agentSent: false,
        agentStopped: null,
        agentStopping: false,
      };
    case "AgentText":
      return { ...s, view: "agent", agentText: e.text };
    case "AgentSent":
      return { ...s, agentSent: true };
    // d204 (Agent AI c691b591): Stop all has started; the session never waits for it (d197), so the
    // overlay says so at once. Not an opener: like AgentStopped, it never reopens a hidden overlay.
    case "AgentStopping":
      return { ...s, view: "agent", agentStopping: true, agentStopped: null, agentSent: false, error: null };
    case "Error":
      // A failed stop arrives as an Error: the card replaces "Stopping", never "stopped".
      return { ...s, error: e.message, errorSeq: s.errorSeq + 1, agentStopping: false };
    // These are handled before the switch (above it, or in overlayReducer). They are listed so the switch
    // stays exhaustive: a variant added to the generated OverlayEvent that nobody handles no longer
    // compiles here (t6-vf-90; the bindings carry DraftReplace now, so the catch-all that stood in for it
    // is gone).
    case "DraftReplace":
    case "Inserted":
    case "Learned":
    case "NeedsClick":
    case "NoClickNeeded":
    case "Fallback":
    case "AgentStopped":
    case "CallPrompt":
    case "CallStarted":
    case "CallFailed":
    case "CallGone":
      return s;
    default: {
      // At run time an event type this build doesn't know (a newer core) changes nothing.
      const unhandled: never = e;
      void unhandled;
      return s;
    }
  }
}

const CALL_TYPES = new Set(["CallPrompt", "CallStarted", "CallGone", "CallStarting", "CallFailed", "CallDismiss", "CallActionFailed"]);
const isCallAction = (a: { type: string }): a is CallEvent | CallLocal => CALL_TYPES.has(a.type);

/** Raises the call card (ask) or the start notice over `s` (which holds nothing else the user is using). */
function showCall(s: OverlayState, c: QueuedCall): OverlayState {
  return {
    ...initialState,
    visible: true,
    view: "callPrompt",
    callApp: c.app,
    callAppId: c.id,
    callAlwaysHeld: c.alwaysHeld,
    callShown: s.callShown + 1,
    callPhase: c.failure !== undefined ? "failed" : c.auto === null ? "ask" : "started",
    callAuto: c.auto === true,
    callFailure: c.failure ?? null,
    pulse: s.pulse,
    errorSeq: s.errorSeq,
  };
}

/** The core's app info, or null when the event has no usable name (the card never shows a blank or a window title). */
function appInfo(x: unknown): { id: string; display: string } | null {
  const o = x as { id?: unknown; display?: unknown } | null;
  return o && typeof o.id === "string" && o.id !== "" && typeof o.display === "string" && o.display !== ""
    ? { id: o.id, display: o.display }
    : null;
}

function callStep(s: OverlayState, a: CallEvent | CallLocal): OverlayState {
  // Another card (a dictation, the work prompt, the agent) is up: the call waits, it never replaces it. A
  // dictation's own Show is indistinguishable from any other bare Show (Mode and Live come later), so the page
  // cannot tell "the core opened the window for this call" from "a take just started": the core sends NO Show
  // for a call (vc-zoom5-bareshow-H1); CallPrompt and CallStarted open the card themselves.
  const busy = s.visible && s.view !== "callPrompt";
  switch (a.type) {
    case "CallPrompt": {
      const app = appInfo(a.app);
      if (!app) return s;
      const c: QueuedCall = { app: app.display, id: app.id, alwaysHeld: a.always_held === true, auto: null };
      // A failure still waiting to be shown is kept (as in the core): a later question doesn't replace it.
      if (busy) return s.queuedCall?.failure !== undefined ? s : { ...s, queuedCall: c };
      return showCall(s, c);
    }
    case "CallStarted": {
      const app = appInfo(a.app);
      if (!app) return s;
      const auto = a.auto === true;
      // The card's own Record already moved it here: the core's event then changes nothing.
      if (s.view === "callPrompt" && s.callPhase === "started" && s.callAuto === auto && s.callAppId === app.id) return s;
      const c: QueuedCall = { app: app.display, id: app.id, alwaysHeld: false, auto };
      return busy ? { ...s, queuedCall: c } : showCall(s, c);
    }
    case "CallGone":
      // The call ended before the user answered: the card goes, with no notice (nothing was recorded).
      // A notice for a recording that already started stays: the recording did. So does a failure's, until
      // it is dismissed (CL 1.2).
      if (s.queuedCall?.auto === null && s.queuedCall.failure === undefined) return { ...s, queuedCall: null };
      return s.visible && s.view === "callPrompt" && s.callPhase === "ask" ? { ...initialState, errorSeq: s.errorSeq } : s;
    case "CallStarting":
      return s.view === "callPrompt" && s.callPhase === "ask" ? { ...s, callPhase: "starting" } : s;
    case "CallFailed": {
      if (s.view === "callPrompt")
        return s.callPhase === "ask" || s.callPhase === "starting"
          ? { ...s, callPhase: "failed", callFailure: a.reason, callFailKind: "start" }
          : s;
      // No card up: an "Always" start failed, or a dictation took the card while it was starting. The core's
      // event names the app and raises the failed card (dictfe-zoom-autofail-silent-M1); the card's own failed
      // command names none, so it raises nothing.
      const app = appInfo(a.app);
      if (!app) return s;
      const c: QueuedCall = { app: app.display, id: app.id, alwaysHeld: false, auto: null, failure: a.reason };
      return busy ? { ...s, queuedCall: c } : showCall(s, c);
    }
    case "CallActionFailed":
      // An Undo or Stop that did not work: the recording is still on, so the card says so and offers Stop again.
      return s.view === "callPrompt" && (s.callPhase === "started" || s.callPhase === "failed")
        ? { ...s, callPhase: "failed", callFailure: a.reason, callFailKind: a.kind }
        : s;
    case "CallDismiss":
      return s.view === "callPrompt" ? { ...initialState, errorSeq: s.errorSeq, queuedCall: s.queuedCall } : s;
  }
}

const KINDS = new Set(["Number", "Name", "Negation"]);
const isMissingItem = (x: unknown): x is MissingItem =>
  typeof x === "object" &&
  x !== null &&
  KINDS.has((x as MissingItem).kind) &&
  typeof (x as MissingItem).text === "string" &&
  (x as MissingItem).text.trim() !== "";

function learnedItem(raw: unknown): LearnedItem | null {
  const e = raw as Record<string, unknown>;
  if (typeof e.id !== "number" || typeof e.text !== "string" || typeof e.heard !== "string") return null;
  return { id: e.id, text: e.text, heard: e.heard, active: e.active === true, ask: e.ask_after_paste === true };
}
