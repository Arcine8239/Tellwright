// @vitest-environment happy-dom
// d264 zoom-5 (CL's design section 1): the call card and its start notice, in the real overlay. It never takes
// focus and has no default button, Enter is not bound to it, the 20 s wait pauses under the pointer and on
// focus, each button runs its own command, and the notice carries Undo only after an automatic start.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  calls: [] as string[],
  args: [] as unknown[],
  overlay: [] as string[],
  failOnly: null as string | null,
  fail: null as string | null,
  rects: [] as unknown[][],
}));

vi.mock("./events", () => ({
  events: {
    overlay: {
      listen: (cb: (e: { payload: unknown }) => void) => {
        h.fire = cb;
        return Promise.resolve(() => {});
      },
    },
  },
  overlayCommands: new Proxy(
    {},
    {
      get: (_t, k) => async () => {
        h.overlay.push(String(k));
        return { status: "ok", data: null };
      },
    },
  ),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
  emit: (name: string, payload: { rects: unknown[] }) => {
    if (name === "overlay-rects") h.rects.push(payload.rects);
    return Promise.resolve();
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (name: string, args?: unknown) => {
    h.calls.push(name);
    h.args.push([name, args]);
    return h.fail && (name.startsWith("call_") || name === "meeting_stop") && name !== "call_card_closed" && (!h.failOnly || h.failOnly === name) ? Promise.reject(h.fail) : Promise.resolve(null);
  },
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));
vi.mock("@/ipc", () => ({ ipc: { settings: { getKeybinds: () => Promise.resolve({ status: "ok", data: [] }) } } }));

import Overlay from "./Overlay";

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
beforeEach(async () => {
  vi.useFakeTimers();
  h.calls = [];
  h.args = [];
  h.overlay = [];
  h.failOnly = null;
  h.fail = null;
  h.rects = [];
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<Overlay />));
});
afterEach(async () => {
  await act(async () => root?.unmount());
  host.remove();
  root = null;
  vi.useRealTimers();
});

const send = (payload: object) => act(async () => h.fire?.({ payload }));
const q = (id: string) => host.querySelector<HTMLElement>(`[data-testid="${id}"]`);
const plain = (s: string | null | undefined) => (s ?? "").replace(/[⁨⁩]/g, "");
const advance = (ms: number) => act(async () => void vi.advanceTimersByTime(ms));
const press = (key: string, target: EventTarget = document.body) =>
  act(async () => void target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })));
const click = (id: string) => act(async () => q(id)!.click());
const zoom = { id: "zoom", display: "Zoom" };
// The buttons the page last reported to the core.
const lastRects = () => h.rects[h.rects.length - 1];
const ask = () => send({ type: "CallPrompt", app: zoom });
const commands = () => h.calls.filter((c) => c.startsWith("call_") && c !== "call_card_closed");
const closed = () => h.calls.filter((c) => c === "call_card_closed").length;

test("the card asks, names the app the core sent, and says nothing is recorded until the user chooses", async () => {
  await ask();
  const card = q("overlay-call-prompt")!;
  expect(plain(card.textContent)).toContain("Record this Zoom meeting?");
  expect(plain(card.textContent)).toContain("Nothing is recorded until you choose.");
  // The app's name is isolated, so it stays one run beside right-to-left words.
  expect(card.textContent).toContain(String.fromCharCode(0x2068) + "Zoom" + String.fromCharCode(0x2069));
  expect(q("call-record")).not.toBeNull();
  expect(q("call-not-now")).not.toBeNull();
  expect(q("call-always")).not.toBeNull();
});

test("set to Always but the core asks (locked or away): it says why and offers no Always button", async () => {
  await send({ type: "CallPrompt", app: zoom, always_held: true });
  const card = q("overlay-call-prompt")!;
  expect(plain(card.textContent)).toContain("Zoom is set to Always. Tellwright asks first because you have been away from this PC.");
  expect(q("call-always")).toBeNull();
  expect(q("call-record")).not.toBeNull();
  expect(q("call-not-now")).not.toBeNull();
});

test("an ordinary card keeps its Always button and says nothing about being away", async () => {
  await ask();
  expect(q("call-always")).not.toBeNull();
  expect(plain(q("overlay-call-prompt")!.textContent)).not.toContain("away from this PC");
});

test("no button is the default: nothing has focus and nothing is autofocused", async () => {
  await ask();
  expect(document.activeElement === document.body || document.activeElement === null).toBe(true);
  for (const b of host.querySelectorAll("button")) {
    expect(b.hasAttribute("autofocus")).toBe(false);
    expect(b.getAttribute("type") === "submit").toBe(false);
  }
});

test("Enter is not the card's: in a call Enter is a chat message, so it answers nothing and is never swallowed", async () => {
  await ask();
  const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
  await act(async () => void document.body.dispatchEvent(enter));
  await advance(500);
  // No command (the card's or the dictation's), no preventDefault (the key still reaches the call app), the card stays.
  expect(commands()).toEqual([]);
  expect(h.overlay).toEqual([]);
  expect(enter.defaultPrevented).toBe(false);
  expect(q("overlay-call-prompt")).not.toBeNull();
});

test("the card is announced once, in a polite status, with the way to answer without the mouse", async () => {
  await ask();
  const live = q("overlay-call-prompt")!.querySelector('[role="status"]');
  expect(plain(live?.textContent)).toContain("Zoom meeting detected.");
  expect(plain(live?.textContent)).toContain("tray menu or Meetings");
});

test("Record starts the recording, then the notice says so with Stop and no Undo", async () => {
  await ask();
  await click("call-record");
  expect(commands()).toEqual(["call_record"]);
  // The app is named by its id; no pid and no window title ever cross.
  expect(h.args).toContainEqual(["call_record", { id: "zoom" }]);
  const notice = q("overlay-call-started")!;
  expect(plain(notice.textContent)).toContain("Recording this Zoom meeting.");
  expect(q("call-stop")).not.toBeNull();
  expect(q("call-undo")).toBeNull();
});

test("Always for Zoom starts at once, says Zoom is set to Always, and keeps Undo, which says what it does", async () => {
  await ask();
  await click("call-always");
  expect(commands()).toEqual(["call_always"]);
  const notice = q("overlay-call-started")!;
  expect(plain(notice.textContent)).toContain("Zoom is set to Always.");
  const undo = q("call-undo")!;
  expect(plain(undo.getAttribute("aria-description"))).toBe("Stops this recording, deletes it and sets Zoom back to Ask each time.");
  await click("call-undo");
  expect(commands()).toEqual(["call_always", "call_undo"]);
  // Undo is ONE call with no arguments: the core knows which recording just auto-started.
  expect(h.args).toContainEqual(["call_undo", undefined]);
  expect(q("overlay-call-started")).toBeNull();
});

test("an automatic start has no question: the core's notice shows Undo, and Stop is the existing meeting stop", async () => {
  await send({ type: "CallStarted", app: zoom, auto: true });
  expect(q("overlay-call-prompt")).toBeNull();
  expect(q("call-undo")).not.toBeNull();
  await click("call-stop");
  expect(h.calls).toContain("meeting_stop");
});

test("Not now answers and the card goes", async () => {
  await ask();
  await click("call-not-now");
  expect(commands()).toEqual(["call_not_now"]);
  expect(q("overlay-call-prompt")).toBeNull();
});

test("the core is told once when a call view ends: Not now, the notice's end, Stop, Undo and the failure's Dismiss", async () => {
  await ask();
  expect(closed()).toBe(0);
  await click("call-not-now");
  expect(closed()).toBe(1);
  await ask();
  await click("call-record");
  expect(closed()).toBe(1);
  await advance(6_100);
  expect(closed()).toBe(2);
  await send({ type: "CallStarted", app: zoom, auto: true });
  await click("call-undo");
  expect(closed()).toBe(3);
  await send({ type: "CallStarted", app: zoom, auto: true });
  await click("call-stop");
  expect(closed()).toBe(4);
  h.fail = "Your mic is in use";
  await ask();
  await click("call-record");
  expect(closed()).toBe(4);
  await click("call-dismiss");
  expect(closed()).toBe(5);
});

test("the call ending under the card needs no call: the core ends it itself", async () => {
  await ask();
  await send({ type: "CallGone", app: zoom });
  expect(closed()).toBe(0);
});

test("Esc is Not now once the user has the card", async () => {
  await ask();
  await press("Escape");
  expect(commands()).toEqual(["call_not_now"]);
});

test("unanswered, the card is Not now after 20 s, and not before", async () => {
  await ask();
  await advance(19_900);
  expect(commands()).toEqual([]);
  await advance(200);
  expect(commands()).toEqual(["call_not_now"]);
});

test("the wait holds while the pointer is over the card and starts again at 10 s when it leaves", async () => {
  await ask();
  const card = q("overlay-call-prompt")!;
  await advance(5_000);
  await act(async () => void card.dispatchEvent(new MouseEvent("pointerover", { bubbles: true })));
  await advance(60_000);
  expect(commands()).toEqual([]);
  await act(async () => void card.dispatchEvent(new MouseEvent("pointerout", { bubbles: true })));
  await advance(9_900);
  expect(commands()).toEqual([]);
  await advance(200);
  expect(commands()).toEqual(["call_not_now"]);
});

test("the wait holds while focus is inside the card, and starts again when it leaves", async () => {
  await ask();
  const record = q("call-record") as HTMLButtonElement;
  await act(async () => record.focus());
  await advance(60_000);
  expect(commands()).toEqual([]);
  await act(async () => record.blur());
  await advance(10_100);
  expect(commands()).toEqual(["call_not_now"]);
});

test("a start that fails says why in the core's words, with Open Meetings and Dismiss, and stays", async () => {
  h.fail = "Your mic is in use";
  await ask();
  await click("call-record");
  const failed = q("overlay-call-failed")!;
  expect(failed.getAttribute("role")).toBe("alert");
  expect(plain(failed.textContent)).toContain("Couldn't start the recording");
  expect(plain(failed.textContent)).toContain("Your mic is in use");
  expect(q("call-open-meetings")).not.toBeNull();
  await advance(29_000);
  expect(q("overlay-call-failed")).not.toBeNull();
  await advance(2_000);
  expect(q("overlay-call-failed")).toBeNull();
});

test("the start notice ends by itself: 6 s after Record, 10 s after an automatic start", async () => {
  await ask();
  await click("call-record");
  await advance(5_900);
  expect(q("overlay-call-started")).not.toBeNull();
  await advance(200);
  expect(q("overlay-call-started")).toBeNull();
  // The notice's end is the card's own: no core command.
  expect(commands()).toEqual(["call_record"]);
  await send({ type: "CallStarted", app: zoom, auto: true });
  await advance(6_100);
  expect(q("overlay-call-started")).not.toBeNull();
  await advance(4_000);
  expect(q("overlay-call-started")).toBeNull();
});

test("an Undo that fails says the recording is still on, offers Stop, and does not tell the core the card closed", async () => {
  await send({ type: "CallStarted", app: zoom, auto: true });
  h.fail = "Too late to undo";
  h.failOnly = "call_undo";
  await click("call-undo");
  const failed = q("overlay-call-failed")!;
  expect(plain(failed.textContent)).toContain("Couldn't undo. The recording is still on.");
  expect(plain(failed.textContent)).toContain("Too late to undo");
  expect(q("call-stop")).not.toBeNull();
  expect(closed()).toBe(0);
  // Stop is the way out and it works from the failure card.
  h.fail = null;
  await click("call-stop");
  expect(h.calls).toContain("meeting_stop");
  expect(q("overlay-call-failed")).toBeNull();
  expect(closed()).toBe(1);
});

test("an Undo or Stop failure card never times out while the recording is on (a start failure's still does at 30 s)", async () => {
  await send({ type: "CallStarted", app: zoom, auto: true });
  h.fail = "Too late to undo";
  h.failOnly = "call_undo";
  await click("call-undo");
  await advance(120_000);
  expect(q("overlay-call-failed")).not.toBeNull();
  expect(closed()).toBe(0);
  // Esc is the user's own way to close it.
  await press("Escape");
  expect(q("overlay-call-failed")).toBeNull();
});

test("a Stop that fails says so and stays, never silently", async () => {
  await send({ type: "CallStarted", app: zoom, auto: false });
  h.fail = "The meeting is busy";
  h.failOnly = "meeting_stop";
  await click("call-stop");
  const failed = q("overlay-call-failed")!;
  expect(plain(failed.textContent)).toContain("Couldn't stop the recording.");
  expect(plain(failed.textContent)).toContain("The meeting is busy");
  expect(closed()).toBe(0);
});

test("a Not now that does not reach the core records nothing: the card still goes", async () => {
  await ask();
  h.fail = "core away";
  h.failOnly = "call_not_now";
  await click("call-not-now");
  expect(q("overlay-call-prompt")).toBeNull();
  expect(q("overlay-call-failed")).toBeNull();
  expect(closed()).toBe(1);
});

test("the call ending while the card asks takes it away with no notice", async () => {
  await ask();
  await send({ type: "CallGone", app: zoom });
  expect(q("overlay-call-prompt")).toBeNull();
  expect(q("overlay-call-started")).toBeNull();
});

test("the card is its own clickable area, so the pointer over it is the card's (the rest stays click-through)", async () => {
  await ask();
  expect(q("overlay-call-prompt")!.hasAttribute("data-interactive")).toBe(true);
});

// dictfe-zoom-card-lost-M2: the queued card shows at Hide while the window is still hidden; the 20 s run from the
// core's repeated CallPrompt, which comes with the window.
test("a CallPrompt sent again keeps one card and starts its 20 s anew", async () => {
  await ask();
  await advance(15_000);
  await ask();
  await advance(10_000);
  expect(q("overlay-call-prompt")).not.toBeNull();
  expect(commands()).toEqual([]);
  await advance(10_100);
  expect(commands()).toEqual(["call_not_now"]);
});

// cl-zoomui-card-rects-M1: a call view comes back with the window, which the core shows with its copy of the
// button rects cleared, and with a call event, never Show. The page must say them again, or every button lets
// the click through to the window underneath.
test("the card brought back after a dictation reports its buttons again, though they have not moved", async () => {
  const box = vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ left: 10, top: 20, width: 100, height: 30 } as DOMRect);
  await ask();
  await send({ type: "Show", placement: "centered" });
  await send({ type: "Hide" });
  const before = lastRects()!;
  expect(before.length).toBeGreaterThan(0);
  h.rects = [];
  // The core's repeated question, after it has shown the window again.
  await ask();
  expect(lastRects()).toEqual(before);
  box.mockRestore();
});

// d317: the same for every event the core sends after showing the window with no Show. Sent again onto a page
// that already shows it, it changes nothing there, so nothing but the event itself says the rects are gone.
test.each([
  ["a start notice", { type: "CallStarted", app: { id: "zoom", display: "Zoom" }, auto: true }],
  ["a failed start", { type: "CallFailed", app: { id: "zoom", display: "Zoom" }, reason: "The microphone is off" }],
  ["the work mode prompt", { type: "WorkPrompt", feature: "dictation" }],
])("%s sent again, which changes nothing on the page, reports its buttons again", async (_name, event) => {
  const box = vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ left: 10, top: 20, width: 100, height: 30 } as DOMRect);
  await send(event);
  const before = lastRects()!;
  expect(before.length).toBeGreaterThan(0);
  h.rects = [];
  await send(event);
  expect(lastRects()).toEqual(before);
  box.mockRestore();
});
