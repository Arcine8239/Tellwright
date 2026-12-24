import { describe, expect, test } from "vitest";
import { initialState, overlayReducer, type OverlayAction, type OverlayState } from "./reducer";
import type { OverlayEvent } from "./events";

const RECT = { x: 100, y: 200, width: 400, height: 60 };

const run = (...events: OverlayEvent[]): OverlayState =>
  events.reduce(overlayReducer, initialState);

const shown = (...events: OverlayEvent[]) =>
  run({ type: "Show", placement: "over", rect: RECT }, ...events);

describe("Show", () => {
  test("over draws the highlight at the rect", () => {
    const s = run({ type: "Show", placement: "over", rect: RECT });
    expect(s.visible).toBe(true);
    expect(s.placement).toBe("over");
    expect(s.rect).toEqual(RECT);
    expect(s.view).toBe("dictation");
  });

  test("centered centres with no highlight rect", () => {
    const s = run({ type: "Show", placement: "centered" });
    expect(s.placement).toBe("centered");
    expect(s.rect).toBeNull();
  });

  test("none shows no highlight, even if a rect is sent", () => {
    const s = run({ type: "Show", placement: "none", rect: RECT });
    expect(s.placement).toBe("none");
    expect(s.rect).toBeNull();
  });

  test("a new Show starts a fresh session", () => {
    const s = shown(
      { type: "Live", done: "old", partial: "" },
      { type: "Error", message: "x" },
      { type: "Show", placement: "centered" },
    );
    expect(s.done).toBe("");
    expect(s.error).toBeNull();
  });
});

test("Mode sets the label", () => {
  expect(shown({ type: "Mode", label: "email" }).mode).toBe("email");
});

test("Hide resets state", () => {
  const s = shown({ type: "Mode", label: "email" }, { type: "Live", done: "hi", partial: "" }, { type: "Hide" });
  expect(s).toEqual(initialState);
});

test("Error shows the message and keeps the view", () => {
  const s = shown({ type: "Error", message: "Mic not found" });
  expect(s.error).toBe("Mic not found");
  expect(s.view).toBe("dictation");
});

test("Live shows done text plus partial", () => {
  const s = shown({ type: "Live", done: "Hello there", partial: " how ar" });
  expect(s.done).toBe("Hello there");
  expect(s.partial).toBe(" how ar");
  expect(s.view).toBe("dictation");
});

describe("context (hey whisper)", () => {
  test("ContextStart then Context shows the context view, never the dictation view", () => {
    const s = shown(
      { type: "Live", done: "Dear", partial: "" },
      { type: "ContextStart" },
      { type: "Context", text: "this note is for my landlord" },
      { type: "Live", done: "Dear", partial: "" },
    );
    expect(s.view).toBe("context");
    expect(s.context).toBe("this note is for my landlord");
  });

  test("ContextConfirmed triggers the pulse, then returns to dictation", () => {
    const before = shown({ type: "ContextStart" }, { type: "Context", text: "email to my landlord" });
    const s = overlayReducer(before, { type: "ContextConfirmed" });
    expect(s.pulse).toBe(before.pulse + 1);
    expect(s.view).toBe("dictation");
    expect(s.context).toBe("");
  });

  test("ContextCancelled moves the context text back into the dictation view", () => {
    const s = shown(
      { type: "Live", done: "Hi team", partial: "" },
      { type: "ContextStart" },
      { type: "Context", text: "hey whisper is cool" },
      { type: "ContextCancelled" },
    );
    expect(s.view).toBe("dictation");
    expect(s.context).toBe("");
    expect(s.done).toBe("Hi team hey whisper is cool");
  });

  test("ContextCancelled with nothing dictated yet does not add a leading space", () => {
    const s = shown({ type: "ContextStart" }, { type: "Context", text: "words" }, { type: "ContextCancelled" });
    expect(s.done).toBe("words");
  });
});

test("Loading shows the loading view (accept-plain offered)", () => {
  expect(shown({ type: "Loading" }).view).toBe("loading");
});

describe("draft", () => {
  test("DraftChunk appends", () => {
    const s = shown({ type: "DraftChunk", text: "Dear " }, { type: "DraftChunk", text: "Alex" });
    expect(s.view).toBe("draft");
    expect(s.draft).toBe("Dear Alex");
    expect(s.draftDone).toBe(false);
  });

  test("DraftDone enables accept and comment", () => {
    const s = shown({ type: "DraftChunk", text: "Hi" }, { type: "DraftDone" });
    expect(s.draftDone).toBe(true);
  });

  test("a rewrite after a finished draft replaces it instead of appending", () => {
    const s = shown(
      { type: "DraftChunk", text: "First" },
      { type: "DraftDone" },
      { type: "Commenting", on: true },
      { type: "Commenting", on: false },
      { type: "DraftChunk", text: "Second" },
    );
    expect(s.draft).toBe("Second");
    expect(s.draftDone).toBe(false);
  });
});

describe("comment", () => {
  test("Commenting on shows the comment input", () => {
    const s = shown({ type: "DraftChunk", text: "Hi" }, { type: "DraftDone" }, { type: "Commenting", on: true });
    expect(s.commenting).toBe(true);
    expect(s.view).toBe("draft");
  });

  test("Commenting off hides it and clears the text", () => {
    const s = shown({ type: "Commenting", on: true }, { type: "CommentText", text: "shorter" }, { type: "Commenting", on: false });
    expect(s.commenting).toBe(false);
    expect(s.comment).toBe("");
  });

  test("CommentText fills the comment input (spoken comments)", () => {
    const s = shown({ type: "Commenting", on: true }, { type: "CommentText", text: "make it shorter" });
    expect(s.comment).toBe("make it shorter");
    expect(s.commenting).toBe(true);
  });
});

test("WorkPrompt shows the work-mode prompt for the feature", () => {
  const s = run({ type: "WorkPrompt", feature: "dictation" });
  expect(s.visible).toBe(true);
  expect(s.view).toBe("workPrompt");
  expect(s.workFeature).toBe("dictation");
});

describe("agent", () => {
  test("AgentStart shows the agent view, clearly not dictation", () => {
    const s = shown({ type: "Live", done: "typed", partial: "" }, { type: "AgentStart" });
    expect(s.view).toBe("agent");
    expect(s.agentText).toBe("");
    expect(s.agentSent).toBe(false);
  });

  test("AgentText shows what the user says", () => {
    const s = run({ type: "AgentStart" }, { type: "AgentText", text: "start a timer" });
    expect(s.visible).toBe(true);
    expect(s.view).toBe("agent");
    expect(s.agentText).toBe("start a timer");
  });

  test("AgentSent confirms the send", () => {
    const s = run({ type: "AgentStart" }, { type: "AgentText", text: "x" }, { type: "AgentSent" });
    expect(s.agentSent).toBe(true);
    expect(s.view).toBe("agent");
  });
});

// d204 (vb-d197a-M1): Shift+Esc or Stop all says "Stopping agent jobs…" at once; the count follows as
// AgentStopped once the jobs really stopped, or an Error if the stop failed.
describe("AgentStopping (d204)", () => {
  // Read by name, so these fail on their assertions before the field exists.
  const stopping = (s: OverlayState) => (s as unknown as { agentStopping?: boolean }).agentStopping;
  const take: OverlayEvent[] = [{ type: "AgentStart" }, { type: "AgentText", text: "never mind" }];

  test("sets the stopping state in the agent view, at once", () => {
    const s = shown(...take, { type: "AgentStopping" });
    expect(stopping(s)).toBe(true);
    expect(s.visible).toBe(true);
    expect(s.view).toBe("agent");
    expect(s.agentStopped).toBeNull();
    expect(s.agentSent).toBe(false);
    expect(s.error).toBeNull();
  });

  test("clears an error card the take had", () => {
    const s = shown(...take, { type: "Error", message: "model_failed: x" }, { type: "AgentStopping" });
    expect(stopping(s)).toBe(true);
    expect(s.error).toBeNull();
  });

  test("AgentStopped then shows the count and clears stopping", () => {
    const s = shown(...take, { type: "AgentStopping" }, { type: "AgentStopped", stopped: 3 });
    expect(stopping(s)).toBe(false);
    expect(s.view).toBe("agent");
    expect(s.agentStopped).toBe(3);
  });

  test("an Error (the stop failed) clears it", () => {
    const s = shown(...take, { type: "AgentStopping" }, { type: "Error", message: "The agent jobs weren't stopped: busy" });
    expect(stopping(s)).toBe(false);
    expect(s.error).toBe("The agent jobs weren't stopped: busy");
  });

  test("Hide, a new Show, AgentStart or WorkPrompt clear it", () => {
    for (const next of [
      { type: "Hide" },
      { type: "Show", placement: "centered" },
      { type: "AgentStart" },
      { type: "WorkPrompt", feature: "agent" },
    ] as OverlayEvent[]) {
      expect(stopping(shown(...take, { type: "AgentStopping" }, next))).toBe(false);
    }
  });

  test("while hidden it does what AgentStopped does: nothing", () => {
    for (const late of [{ type: "AgentStopping" }, { type: "AgentStopped", stopped: 2 }] as OverlayEvent[]) {
      const s = shown(...take, { type: "Hide" }, late);
      expect(s.visible).toBe(false);
      expect(stopping(s)).toBeFalsy();
      expect(s.agentStopped).toBeNull();
    }
  });
});

test("events for another session arriving while hidden do not show stale text", () => {
  // A late Live after Hide (event burst race) must not resurrect the overlay.
  const s = shown({ type: "Hide" }, { type: "Live", done: "late", partial: "" });
  expect(s.visible).toBe(false);
});

describe("errors (vf-24)", () => {
  test("new content after an error clears it", () => {
    for (const next of [
      { type: "Loading" },
      { type: "DraftChunk", text: "x" },
      { type: "Live", done: "a", partial: "" },
      { type: "ContextStart" },
      { type: "AgentStart" },
    ] as OverlayEvent[]) {
      expect(shown({ type: "Error", message: "model_failed: x" }, next).error).toBeNull();
    }
  });

  test("a late Error after Hide does not reopen the overlay", () => {
    const s = shown({ type: "Hide" }, { type: "Error", message: "model_failed: late" });
    expect(s.visible).toBe(false);
  });
});

test("each Error is its own occurrence, even with the same text (vf-27)", () => {
  const a = shown({ type: "Error", message: "mic_missing: no device" });
  const b = overlayReducer(a, { type: "Error", message: "mic_missing: no device" });
  expect(b.errorSeq).toBe(a.errorSeq + 1);
});

describe("ruling t6-vf-29 (a): the core sends Show before any Error it wants seen", () => {
  test("Show (centered, keybind-press failure) then Error is visible", () => {
    const s = run({ type: "Show", placement: "centered" }, { type: "Error", message: "mic_permission: denied" });
    expect(s.visible).toBe(true);
    expect(s.error).toBe("mic_permission: denied");
  });

  test("an Error while hidden is dropped as stale", () => {
    const s = run({ type: "Error", message: "mic_permission: denied" });
    expect(s).toEqual(initialState);
  });
});

describe("meaning check (planner #29/#30)", () => {
  const done = (missing?: unknown) => ({ type: "DraftDone", ...(missing === undefined ? {} : { missing }) }) as OverlayEvent;

  test("DraftDone's missing list is kept for the chip", () => {
    const s = shown({ type: "DraftChunk", text: "Meet Friday" }, done([{ kind: "Negation", text: "not" }, { kind: "Number", text: "June 6" }]));
    expect(s.missing).toEqual([{ kind: "Negation", text: "not" }, { kind: "Number", text: "June 6" }]);
  });

  test("an empty list means nothing flagged", () => {
    expect(shown({ type: "DraftChunk", text: "x" }, done([])).missing).toEqual([]);
  });

  test("an absent missing (older core) is treated as empty (final contract, runtime-2 839a883)", () => {
    expect(shown({ type: "DraftChunk", text: "x" }, done()).missing).toEqual([]);
  });

  // t6-vf-38: the filter drops an item whose text is empty or only spaces (a chip with nothing to show), and
  // one whose kind the overlay doesn't know, while the good ones around it stay in order.
  test("an item with blank text or an unknown kind is dropped; the rest stay in order", () => {
    const s = shown(
      { type: "DraftChunk", text: "x" },
      done([
        { kind: "Number", text: "" },
        { kind: "Name", text: "   " },
        { kind: "Negation", text: "not" },
        { kind: "Date", text: "June 6" },
        { kind: "Number", text: " 40 " },
        { kind: "Name" },
      ]),
    );
    expect(s.missing).toEqual([
      { kind: "Negation", text: "not" },
      { kind: "Number", text: " 40 " },
    ]);
  });

  // t6-vf-90: the switch has no catch-all that hides a missing case at compile time; at run time an event
  // type this build doesn't know (a newer core) still leaves the state as it was.
  test("an event type the overlay doesn't know leaves the state unchanged", () => {
    const before = shown({ type: "DraftChunk", text: "x" });
    expect(overlayReducer(before, { type: "SomethingNewer" } as unknown as OverlayEvent)).toBe(before);
  });

  test("a rewrite clears the old list; malformed entries are ignored", () => {
    const s = shown(
      { type: "DraftChunk", text: "First" },
      done([{ kind: "Name", text: "Priya" }, { kind: 1 }, "junk"]),
    );
    expect(s.missing).toEqual([{ kind: "Name", text: "Priya" }]);
    const r = overlayReducer(s, { type: "DraftChunk", text: "Second" });
    expect(r.missing).toEqual([]);
  });
});

describe("DraftReplace (Dict AI: the final cleaned draft replaces what streamed)", () => {
  const replace = (text: unknown) => ({ type: "DraftReplace", text }) as unknown as OverlayEvent;

  test("streamed text, then replace, then done: the final text is what shows when Accept enables", () => {
    const streaming = shown({ type: "DraftChunk", text: "Hey Alex, " }, { type: "DraftChunk", text: "can we mee" });
    const replaced = overlayReducer(streaming, replace("Dear Alex, could we meet on Friday?"));
    expect(replaced.draft).toBe("Dear Alex, could we meet on Friday?");
    expect(replaced.draftDone).toBe(false);
    const done = overlayReducer(replaced, { type: "DraftDone" });
    expect(done.draft).toBe("Dear Alex, could we meet on Friday?");
    expect(done.draftDone).toBe(true);
  });

  test("never arriving changes nothing; a malformed one is ignored; hidden drops it", () => {
    const s = shown({ type: "DraftChunk", text: "As streamed" }, { type: "DraftDone" });
    expect(s.draft).toBe("As streamed");
    expect(overlayReducer(s, replace(42)).draft).toBe("As streamed");
    expect(overlayReducer(initialState, replace("late")).visible).toBe(false);
  });
});

describe("Inserted (D1-FLOW: how the text went in)", () => {
  const inserted = (via: unknown) => ({ type: "Inserted", via }) as unknown as OverlayEvent;
  const ready = () => shown({ type: "DraftChunk", text: "Hi" }, { type: "DraftDone" });

  test("clipboard: the overlay switches to the copied note", () => {
    const s = overlayReducer(ready(), inserted("clipboard"));
    expect(s.view).toBe("copied");
    expect(s.visible).toBe(true);
  });

  test("pasted or typed: no note, nothing changes", () => {
    const before = ready();
    expect(overlayReducer(before, inserted("pasted"))).toBe(before);
    expect(overlayReducer(before, inserted("typed"))).toBe(before);
  });

  // planner #36, Task 4 overlay_shows_partly_typed_note: a terminal lost the front part way.
  test("partly_typed: the overlay switches to the partly-typed note", () => {
    const s = overlayReducer({ ...ready(), commenting: true }, inserted("partly_typed"));
    expect(s.view).toBe("partlyTyped");
    expect(s.visible).toBe(true);
    expect(s.error).toBeNull();
    expect(s.commenting).toBe(false);
    expect(overlayReducer(initialState, inserted("partly_typed")).visible).toBe(false);
  });

  // t6-vf-135: the core owns the note's lifetime (Hide after a dwell); the latest event wins.
  test("an Error after the note sets the error; a note after an Error clears it", () => {
    const noted = overlayReducer(ready(), inserted("partly_typed"));
    const failed = overlayReducer(noted, { type: "Error", message: "mic_missing" });
    expect(failed.error).toBe("mic_missing");
    expect(overlayReducer(failed, inserted("clipboard")).error).toBeNull();
  });

  test("absent or malformed changes nothing; while hidden it is dropped", () => {
    const before = ready();
    expect(overlayReducer(before, inserted(undefined))).toBe(before);
    expect(overlayReducer(initialState, inserted("clipboard")).visible).toBe(false);
  });
});

describe("NeedsClick (r3-F1: Windows refused the overlay the foreground)", () => {
  const NEEDS_CLICK: OverlayEvent = { type: "NeedsClick" };
  const draftReady: OverlayEvent[] = [
    { type: "DraftChunk", text: "Hello there" },
    { type: "DraftDone", missing: [] },
  ];

  test("asks for a click and keeps the card it's on", () => {
    const s = shown(...draftReady, NEEDS_CLICK);
    expect(s.needsClick).toBe(true);
    expect(s.view).toBe("draft");
    expect(s.draftDone).toBe(true);
  });

  test("right after Commenting on, the comment box stays open", () => {
    const s = shown(...draftReady, { type: "Commenting", on: true }, NEEDS_CLICK);
    expect(s.needsClick).toBe(true);
    expect(s.commenting).toBe(true);
  });

  test("the window gaining focus clears it", () => {
    const s = [{ type: "Focused" } as const].reduce(overlayReducer, shown(...draftReady, NEEDS_CLICK));
    expect(s.needsClick).toBe(false);
    expect(s.view).toBe("draft");
  });

  test("updates to the same card keep it", () => {
    for (const e of [
      { type: "CommentText", text: "shorter" },
      { type: "Mode", label: "email" },
      { type: "Live", done: "hi", partial: "" },
    ] as OverlayEvent[])
      expect(overlayReducer(shown(...draftReady, NEEDS_CLICK), e).needsClick, e.type).toBe(true);
  });

  // t6-vf-175: the core sends NeedsClick when the Enter hook dies mid-piece (dictating, context,
  // rewriting, draft) or is unavailable at the start; from then on only the overlay takes Enter, so
  // the prompt holds through the piece until the window has focus.
  // t6-vf-180: end_comment re-arms the hook, and a failed re-arm sends NeedsClick, before it sends
  // Commenting{on:false}; the off must not take that prompt away. The Commenting off below pins it
  // (t6-vf-186: one test, not two that say the same).
  test("it holds through the rest of the piece: loading, the draft streaming, done, context", () => {
    let s = shown({ type: "Loading" }, NEEDS_CLICK);
    for (const e of [
      { type: "DraftChunk", text: "Dear Alex, " },
      { type: "DraftReplace", text: "Dear Alex," },
      { type: "DraftDone", missing: [] },
      { type: "ContextStart" },
      { type: "Context", text: "an email" },
      { type: "ContextConfirmed" },
      { type: "ContextCancelled" },
      { type: "Commenting", on: true },
      { type: "Commenting", on: false },
      { type: "AgentText", text: "x" },
      { type: "AgentSent" },
    ] as unknown as OverlayEvent[]) {
      s = overlayReducer(s, e);
      expect(s.needsClick, e.type).toBe(true);
    }
    s = overlayReducer(s, { type: "Focused" });
    expect(s.needsClick).toBe(false);
  });

  test("Show, Hide, Error, Inserted, WorkPrompt and AgentStart clear it", () => {
    for (const e of [
      { type: "Show", placement: "centered" },
      { type: "Hide" },
      { type: "Error", message: "The writing model stopped" },
      { type: "Inserted", via: "pasted" },
      { type: "Inserted", via: "clipboard" },
      { type: "WorkPrompt", feature: "agent" },
      { type: "AgentStart" },
    ] as unknown as OverlayEvent[])
      expect(overlayReducer(shown(...draftReady, NEEDS_CLICK), e).needsClick, e.type).toBe(false);
  });

  // t6-vf-183: a comment or an edit asks for the keyboard (take_focus), Windows refuses, and the
  // prompt shows. Ending it hands focus back and re-arms the Enter hook (session.rs end_comment /
  // end_edit -> arm); when that works after a refused foreground, the core says NoClickNeeded (Dict
  // Backend) and Enter works from the app again, so the prompt must go. A failed
  // re-arm sends NeedsClick instead (fall_back -> take_focus).
  const NO_CLICK = { type: "NoClickNeeded" } as unknown as OverlayEvent;

  test("a re-arm that worked (NoClickNeeded) takes the prompt away: the comment's end", () => {
    let s = shown(...draftReady);
    for (const e of [{ type: "Commenting", on: true }, NEEDS_CLICK, NO_CLICK, { type: "Commenting", on: false }] as OverlayEvent[])
      s = overlayReducer(s, e);
    expect(s.needsClick).toBe(false);
    expect(s.view).toBe("draft");
    expect(s.commenting).toBe(false);
  });

  test("a re-arm that worked (NoClickNeeded) takes the prompt away: an edit given up", () => {
    const s = overlayReducer(shown(...draftReady, NEEDS_CLICK), NO_CLICK);
    expect(s.needsClick).toBe(false);
    expect(s.draftDone).toBe(true);
    expect(s.draft).toBe("Hello there");
  });

  test("a NeedsClick after a NoClickNeeded (the hook died again) shows the prompt again", () => {
    expect(overlayReducer(shown(...draftReady, NEEDS_CLICK, NO_CLICK), NEEDS_CLICK).needsClick).toBe(true);
  });

  test("NoClickNeeded while hidden changes nothing", () => {
    expect(run(NO_CLICK)).toEqual(initialState);
  });

  test("while hidden it is dropped", () => {
    expect(run(NEEDS_CLICK)).toEqual(initialState);
  });
});

// t6-vf-185 (Operator): Fallback { on } says the Enter hook is off for this piece
// (an elevated target, or a hook that won't arm or died), so only the overlay's keys drive it. Unlike
// NeedsClick, the window gaining focus doesn't end it: the card asks again whenever the window loses the
// keyboard. Planner: askForClick = (needsClick || fallback) && !windowFocused && !error; fallback resets on
// Show and Hide (a new piece starts with the hook on); on: false comes when a later arm works.
describe("Fallback (t6-vf-185: the Enter hook is off for this piece)", () => {
  const ON = { type: "Fallback", on: true } as unknown as OverlayEvent;
  const OFF = { type: "Fallback", on: false } as unknown as OverlayEvent;
  const draftReady: OverlayEvent[] = [
    { type: "DraftChunk", text: "Hello there" },
    { type: "DraftDone", missing: [] },
  ];
  const fallback = (s: OverlayState) => (s as OverlayState & { fallback?: boolean }).fallback;

  test("on sets it and keeps the card it's on", () => {
    const s = shown(...draftReady, ON);
    expect(fallback(s)).toBe(true);
    expect(s.view).toBe("draft");
    expect(s.draftDone).toBe(true);
    expect(s.needsClick).toBe(false);
  });

  test("the window gaining focus clears NeedsClick but not the fallback", () => {
    const s = overlayReducer(shown(...draftReady, ON, { type: "NeedsClick" }), { type: "Focused" });
    expect(s.needsClick).toBe(false);
    expect(fallback(s)).toBe(true);
  });

  test("off (a later arm that worked) clears it", () => {
    expect(fallback(shown(...draftReady, ON, OFF))).toBe(false);
  });

  test("it holds through the rest of the piece, an Error and NoClickNeeded included", () => {
    let s = shown({ type: "Loading" }, ON);
    for (const e of [
      { type: "DraftChunk", text: "Dear Alex, " },
      { type: "DraftReplace", text: "Dear Alex," },
      { type: "DraftDone", missing: [] },
      { type: "ContextStart" },
      { type: "Context", text: "an email" },
      { type: "ContextCancelled" },
      { type: "Commenting", on: true },
      { type: "CommentText", text: "shorter" },
      { type: "Commenting", on: false },
      { type: "NoClickNeeded" },
      { type: "Error", message: "The writing model stopped" },
      { type: "Focused" },
    ] as unknown as OverlayAction[]) {
      s = overlayReducer(s, e);
      expect(fallback(s), e.type).toBe(true);
    }
  });

  test("Show and Hide reset it: a new piece starts with the hook on", () => {
    for (const e of [{ type: "Show", placement: "centered" }, { type: "Hide" }] as unknown as OverlayEvent[])
      expect(fallback(overlayReducer(shown(...draftReady, ON), e)), e.type).toBe(false);
  });

  test("a Fallback on after a reset (Retry can't arm again) sets it again", () => {
    expect(fallback(overlayReducer(shown(...draftReady, ON, OFF), ON))).toBe(true);
  });

  test("starts off, and while hidden it is dropped", () => {
    expect(fallback(initialState)).toBe(false);
    expect(run(ON)).toEqual(initialState);
  });
});

// d192: a long take's first Esc asks for a second (EscPending on) while the dictation carries on; the
// core ends the ask (on: false) at 3 s, on Enter, the draft and the rest. On close it sends only Hide.
describe("EscPending (d192: Press Esc again to cancel)", () => {
  const ON = { type: "EscPending", on: true } as const;
  const OFF = { type: "EscPending", on: false } as const;

  test("on asks for the second Esc and keeps the take as it is", () => {
    const before = shown({ type: "Mode", label: "email" }, { type: "Live", done: "so the plan is", partial: "we" });
    const s = overlayReducer(before, ON);
    expect(s.escPending).toBe(true);
    expect({ ...s, escPending: false }).toEqual(before);
  });

  test("off ends the ask and keeps the take", () => {
    const s = shown({ type: "Live", done: "so the plan is", partial: "" }, ON, OFF);
    expect(s.escPending).toBe(false);
    expect(s.done).toBe("so the plan is");
  });

  test("the ask holds through the rewrite and the draft until the core ends it", () => {
    expect(shown(ON, { type: "Loading" }).escPending).toBe(true);
    expect(shown({ type: "DraftChunk", text: "Hi" }, ON, { type: "DraftChunk", text: " there" }).escPending).toBe(true);
  });

  test("Hide ends it (on close the core sends only Hide)", () => {
    expect(shown(ON, { type: "Hide" })).toEqual(initialState);
    expect(shown(ON, { type: "Hide" }).escPending).toBe(false);
  });

  test("a new take (Show) starts without it", () => {
    expect(shown(ON, { type: "Show", placement: "centered" }).escPending).toBe(false);
  });

  test("while hidden it is dropped", () => {
    expect(run(ON)).toEqual(initialState);
  });
});

describe("t6-vf-88/89/137: a replaced draft, and Inserted over an error", () => {
  const ev = (e: object) => e as unknown as OverlayEvent;
  const replace = (text: string) => ev({ type: "DraftReplace", text });

  test("88: a replace over a finished draft closes Accept and drops the old chip until DraftDone", () => {
    const done = shown(
      { type: "DraftChunk", text: "Meet at 5." },
      ev({ type: "DraftDone", missing: [{ kind: "number", text: "5" }] }),
    );
    const s = overlayReducer(done, replace("Meet later."));
    expect(s.draftDone).toBe(false);
    expect(s.missing).toEqual([]);
  });

  test("89: a chunk after a replace starts a new draft, not an appendix to the final one", () => {
    const s = shown({ type: "DraftChunk", text: "Hey " }, replace("Dear Alex,"), { type: "DraftChunk", text: "Hi" });
    expect(s.draft).toBe("Hi");
    expect(overlayReducer(s, { type: "DraftChunk", text: " there" }).draft).toBe("Hi there");
  });

  test("137: Inserted clears the core's error for every via, as it does a command's", () => {
    for (const via of ["pasted", "typed", "clipboard", "partly_typed"]) {
      const s = shown({ type: "Error", message: "model_failed: x" }, ev({ type: "Inserted", via }));
      expect(s.error, via).toBeNull();
    }
  });
});
