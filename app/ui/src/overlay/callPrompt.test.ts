// d264 zoom-5: the call card's reducer cases (CL's design section 1, section 4's fe1 list). The events are the
// core's (zoom-0 names read defensively until the bindings carry them); the card never takes the dictation's place.
import { describe, expect, test } from "vitest";
import { initialState, overlayReducer, type OverlayAction, type OverlayState } from "./reducer";
import { isolate, type CallEvent } from "./callPrompt";
import type { OverlayEvent } from "./events";

const run = (...actions: (OverlayAction | { type: string; [k: string]: unknown })[]): OverlayState =>
  actions.reduce((s, a) => overlayReducer(s, a as OverlayAction), initialState);

const zoom = { id: "zoom", display: "Zoom" };
const prompt = { type: "CallPrompt", app: zoom } as const;
const dictating = [{ type: "Show", placement: "centered" } as OverlayEvent, { type: "Live", done: "hello", partial: "" } as OverlayEvent];

describe("the call card", () => {
  test("a call raises the card on a hidden overlay, with the core's fixed app name and nothing chosen", () => {
    const s = run(prompt);
    expect(s.visible).toBe(true);
    expect(s.view).toBe("callPrompt");
    expect(s.callApp).toBe("Zoom");
    expect(s.callAppId).toBe("zoom");
    expect(s.callPhase).toBe("ask");
    expect(s.callAuto).toBe(false);
  });

  test("a call with no id raises nothing, and the core's CallGone names the app it ended", () => {
    expect(run({ type: "CallPrompt", app: { id: "", display: "Zoom" } }).visible).toBe(false);
    expect(run(prompt, { type: "CallGone", app: zoom }).visible).toBe(false);
  });

  test("a call with no app name raises nothing", () => {
    expect(run({ type: "CallPrompt", app: { id: "zoom", display: "" } }).visible).toBe(false);
    expect(run({ type: "CallPrompt", app: null }).visible).toBe(false);
  });

  test("the core's Hide takes the card away", () => {
    expect(run(prompt, { type: "Hide" }).visible).toBe(false);
  });

  test("Esc, Not now and the 20 s end are the card's own dismiss", () => {
    const s = run(prompt, { type: "CallDismiss" });
    expect(s.visible).toBe(false);
    expect(s.view).toBe("dictation");
  });

  test("the call ending while the card asks takes it away with no notice", () => {
    expect(run(prompt, { type: "CallGone" }).visible).toBe(false);
  });
});

describe("a call never takes the dictation's place, and a dictation keeps its own", () => {
  test("a call during a dictation waits: the dictation stays on screen", () => {
    const s = run(...dictating, prompt);
    expect(s.view).toBe("dictation");
    expect(s.done).toBe("hello");
    expect(s.queuedCall).toEqual({ app: "Zoom", id: "zoom", alwaysHeld: false, auto: null });
  });

  test("the card comes when the dictation's overlay ends", () => {
    const s = run(...dictating, prompt, { type: "Hide" });
    expect(s.visible).toBe(true);
    expect(s.view).toBe("callPrompt");
    expect(s.callApp).toBe("Zoom");
    expect(s.queuedCall).toBeNull();
  });

  test("a call that ended while it waited never shows", () => {
    const s = run(...dictating, prompt, { type: "CallGone" }, { type: "Hide" });
    expect(s.visible).toBe(false);
  });

  test("the dictation's own events during the wait keep the queue", () => {
    const s = run(...dictating, prompt, { type: "Live", done: "hello there", partial: "" });
    expect(s.queuedCall).toEqual({ app: "Zoom", id: "zoom", alwaysHeld: false, auto: null });
  });

  test("a dictation that starts over a card still asking queues that call for after it", () => {
    const s = run(prompt, { type: "Show", placement: "centered" });
    expect(s.view).toBe("dictation");
    expect(s.queuedCall).toEqual({ app: "Zoom", id: "zoom", alwaysHeld: false, auto: null });
    expect(run(prompt, { type: "Show", placement: "centered" }, { type: "Hide" }).view).toBe("callPrompt");
  });

  test("an automatic start during a dictation shows its notice after it, never silently dropped", () => {
    const s = run(...dictating, { type: "CallStarted", app: zoom, auto: true }, { type: "Hide" });
    expect(s.view).toBe("callPrompt");
    expect(s.callPhase).toBe("started");
    expect(s.callAuto).toBe(true);
  });
});

describe("an app set to Always that the core still asks about (the d271 guard chose the card)", () => {
  test("CallPrompt carries always_held: the card knows", () => {
    expect(run({ type: "CallPrompt", app: zoom, always_held: true }).callAlwaysHeld).toBe(true);
    expect(run(prompt).callAlwaysHeld).toBe(false);
    expect(run({ type: "CallPrompt", app: zoom, always_held: false }).callAlwaysHeld).toBe(false);
  });

  test("it survives waiting behind a dictation", () => {
    const s = run(...dictating, { type: "CallPrompt", app: zoom, always_held: true }, { type: "Hide" });
    expect(s.view).toBe("callPrompt");
    expect(s.callAlwaysHeld).toBe(true);
  });

  test("it survives a dictation starting over the card that was still asking", () => {
    const s = run({ type: "CallPrompt", app: zoom, always_held: true }, { type: "Show", placement: "centered" } as OverlayEvent, { type: "Hide" });
    expect(s.view).toBe("callPrompt");
    expect(s.callAlwaysHeld).toBe(true);
  });

  test("a later ordinary prompt does not inherit it", () => {
    expect(run({ type: "CallPrompt", app: zoom, always_held: true }, { type: "CallDismiss" }, prompt).callAlwaysHeld).toBe(false);
  });
});

describe("the card's states", () => {
  test("Record or Always shows Starting, then the notice", () => {
    const s = run(prompt, { type: "CallStarting" });
    expect(s.callPhase).toBe("starting");
    const done = overlayReducer(s, { type: "CallStarted", app: zoom, auto: false } as OverlayAction);
    expect(done.callPhase).toBe("started");
    expect(done.callAuto).toBe(false);
  });

  test("Starting only follows a question that was asked", () => {
    expect(run({ type: "CallStarting" }).visible).toBe(false);
    expect(run(prompt, { type: "CallStarting" }, { type: "CallStarting" }).callPhase).toBe("starting");
  });

  test("an automatic start has no question: the notice comes alone, carrying Undo", () => {
    const s = run({ type: "CallStarted", app: zoom, auto: true });
    expect(s.visible).toBe(true);
    expect(s.callPhase).toBe("started");
    expect(s.callAuto).toBe(true);
  });

  test("the core's own CallFailed (the pid or exe changed) shows its one line on the card", () => {
    const s = run(prompt, { type: "CallFailed", app: zoom, reason: "Zoom was closed" });
    expect(s.callPhase).toBe("failed");
    expect(s.callFailure).toBe("Zoom was closed");
  });

  test("the core's CallStarted after the card's own Record changes nothing (no restart of the notice)", () => {
    const a = run(prompt, { type: "CallStarting" }, { type: "CallStarted", app: zoom, auto: false });
    expect(overlayReducer(a, { type: "CallStarted", app: zoom, auto: false } as OverlayAction)).toBe(a);
  });

  test("a recording that could not start says why, in the core's words", () => {
    const s = run(prompt, { type: "CallStarting" }, { type: "CallFailed", reason: "Your mic is in use" });
    expect(s.callPhase).toBe("failed");
    expect(s.callFailure).toBe("Your mic is in use");
  });

  test("a notice for a recording that started is not undone by a late failure or the call ending", () => {
    const s = run({ type: "CallStarted", app: zoom, auto: true }, { type: "CallFailed", reason: "late" }, { type: "CallGone" });
    expect(s.callPhase).toBe("started");
    expect(s.visible).toBe(true);
  });

  test("a failed card the call ends under stays until it is dismissed", () => {
    const s = run(prompt, { type: "CallFailed", reason: "x" }, { type: "CallGone" });
    expect(s.visible).toBe(true);
    expect(s.callPhase).toBe("failed");
  });
});

describe("a dictation that has only just started (a bare Show, the mic live) is never replaced by a call (vc-zoom5-bareshow-H1)", () => {
  const bareShow = { type: "Show", placement: "centered" } as OverlayEvent;

  test("Show (a take just started, nothing heard yet) then CallPrompt: the dictation stays, the call waits", () => {
    const s = run(bareShow, prompt);
    expect(s.view).toBe("dictation");
    expect(s.visible).toBe(true);
    expect(s.queuedCall).toEqual({ app: "Zoom", id: "zoom", alwaysHeld: false, auto: null });
  });

  test("the same for an automatic start's notice", () => {
    const s = run(bareShow, { type: "CallStarted", app: zoom, auto: true });
    expect(s.view).toBe("dictation");
    expect(s.queuedCall).toEqual({ app: "Zoom", id: "zoom", alwaysHeld: false, auto: true });
  });

  test("the call comes when the take's overlay ends, and not before", () => {
    expect(run(bareShow, prompt, { type: "Mode", label: "Email" }).view).toBe("dictation");
    expect(run(bareShow, prompt, { type: "Hide" }).view).toBe("callPrompt");
  });

  test("a CallPrompt with no Show before it opens the card itself (the core sends no Show for a call)", () => {
    const s = run(prompt);
    expect(s.visible).toBe(true);
    expect(s.view).toBe("callPrompt");
  });
});

describe("an Undo or a Stop that did not work is never silent", () => {
  const started = [prompt, { type: "CallStarted", app: zoom, auto: true }] as const;

  test("a failed Undo turns the notice into a failure that says the recording is still on", () => {
    const s = run(...started, { type: "CallActionFailed", kind: "undo", reason: "Too late to undo" });
    expect(s.callPhase).toBe("failed");
    expect(s.callFailKind).toBe("undo");
    expect(s.callFailure).toBe("Too late to undo");
  });

  test("a failed Stop does the same, and a second failure keeps the card", () => {
    const s = run(...started, { type: "CallActionFailed", kind: "stop", reason: "a" }, { type: "CallActionFailed", kind: "stop", reason: "b" });
    expect(s.callFailKind).toBe("stop");
    expect(s.callFailure).toBe("b");
  });

  test("a failure with no card up changes nothing", () => {
    expect(run({ type: "CallActionFailed", kind: "undo", reason: "x" }).visible).toBe(false);
  });
});

describe("the app's name", () => {
  test("is isolated so it reads as one run beside right-to-left words, and an empty name stays empty", () => {
    const wrapped = isolate("Zoom");
    expect(wrapped).toHaveLength(6);
    expect(wrapped.codePointAt(0)).toBe(0x2068);
    expect(wrapped.codePointAt(5)).toBe(0x2069);
    expect(isolate("")).toBe("");
  });
});

// The card reads the core's call events as CallEvent. tsc fails here when the generated bindings rename a
// field, add one the card doesn't know, or change a type.
test("the generated call events are what the card reads", () => {
  type Core = Extract<OverlayEvent, { type: CallEvent["type"] }>;
  // The fields the core sends that the card doesn't know: one union, so that one unknown field is enough (a true|false
  // per event would widen to boolean and pass).
  type Unknown = {
    [K in Core["type"]]: Exclude<keyof Extract<Core, { type: K }>, keyof Extract<CallEvent, { type: K }>>;
  }[Core["type"]];
  const fits: Core extends CallEvent ? ([Unknown] extends [never] ? true : false) : false = true;
  expect(fits).toBe(true);
});

// dictfe-zoom-autofail-silent-M1: with "Always" no card is up when the start fails; the core's CallFailed (it names
// the app) is the only thing that says the call is not being recorded.
describe("a start that failed with no card up is never silent", () => {
  const failed = { type: "CallFailed", app: zoom, reason: "Zoom was closed" } as const;

  test("on a hidden overlay it raises the failed card", () => {
    const s = run(failed);
    expect(s.visible).toBe(true);
    expect(s.view).toBe("callPrompt");
    expect(s.callPhase).toBe("failed");
    expect(s.callFailKind).toBe("start");
    expect(s.callFailure).toBe("Zoom was closed");
    expect(s.callApp).toBe("Zoom");
  });

  test("during a dictation it waits, then shows after it", () => {
    const during = run(...dictating, failed);
    expect(during.view).toBe("dictation");
    expect(during.done).toBe("hello");
    const after = run(...dictating, failed, { type: "Hide" });
    expect(after.view).toBe("callPrompt");
    expect(after.callPhase).toBe("failed");
    expect(after.callFailure).toBe("Zoom was closed");
  });

  test("the call ending while the failure waits does not drop it", () => {
    const s = run(...dictating, failed, { type: "CallGone", app: zoom }, { type: "Hide" });
    expect(s.visible).toBe(true);
    expect(s.callPhase).toBe("failed");
  });

  test("the card's own failed command names no app and raises nothing once the card is gone", () => {
    expect(run(prompt, { type: "CallDismiss" }, { type: "CallFailed", reason: "late" }).visible).toBe(false);
  });
});

// dictfe-zoom-card-lost-M2: after a dictation took the card the core reopens the window and sends CallPrompt again,
// so the page gets it twice (the queued card at Hide, then the event).
test("a repeated CallPrompt after a dictation is one asking card with nothing left queued", () => {
  const s = run(...dictating, prompt, { type: "Hide" }, prompt);
  expect(s.visible).toBe(true);
  expect(s.view).toBe("callPrompt");
  expect(s.callPhase).toBe("ask");
  expect(s.queuedCall).toBeNull();
  expect(run(...dictating, prompt, { type: "Hide" }, prompt, { type: "CallDismiss" }).visible).toBe(false);
});

// The page's half of the core's 0edd6517 rule: a failure still waiting to be shown is not replaced by a later question.
test("a CallPrompt does not replace a start failure that is still waiting", () => {
  const failed = { type: "CallFailed", app: zoom, reason: "Zoom was closed" } as const;
  const s = run(...dictating, failed, prompt, { type: "Hide" });
  expect(s.view).toBe("callPrompt");
  expect(s.callPhase).toBe("failed");
  expect(s.callFailure).toBe("Zoom was closed");
});
