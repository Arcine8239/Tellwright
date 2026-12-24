// @vitest-environment happy-dom
// d192: during a plain take Esc cancels it, nothing inserted. The pill's cancel hint names Esc; the
// keybind stands beside it only with the hook off (fallback), when Esc is not ours. Shown only while
// Esc is the take's: listening, rewriting and the draft, not the agent, the context state, a comment,
// an edit or the error card. A take over 10 s asks first: the core sends EscPending { on: true } and
// the pill says "Press Esc again to cancel" (said politely, never as an alert) until EscPending off
// or Hide.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  commands: [] as string[],
  binds: [] as { action: string; binding: string }[],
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
      get: (_t, name: string) => async () => {
        h.commands.push(name);
        return { status: "ok", data: null };
      },
    },
  ),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));
vi.mock("@/ipc", () => ({
  ipc: { settings: { getKeybinds: () => Promise.resolve({ status: "ok", data: h.binds }) } },
}));

import Overlay from "./Overlay";

const O = en.overlay;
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
  h.commands = [];
  h.binds = [{ action: "dictation", binding: "ctrl+alt+d" }];
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<Overlay />));
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const flush = async () => {
  for (let i = 0; i < 5; i++) await act(async () => {});
};
const fire = async (...payloads: unknown[]) => {
  act(() => {
    for (const payload of payloads) h.fire!({ payload });
  });
  await flush();
};

const SHOW = { type: "Show", placement: "centered" };
const LIVE = { type: "Live", done: "so the plan for Thursday is", partial: "that we" };
const ESC_ON = { type: "EscPending", on: true };
const ESC_OFF = { type: "EscPending", on: false };
const DRAFT = [{ type: "DraftChunk", text: "The plan for Thursday is that we meet." }, { type: "DraftDone", missing: [] }];

/** The pill under the card (the error card's own pill included). */
const pill = () => host.querySelector<HTMLElement>(".wo-pill");
/** Every Esc keycap in the pill (Kbd names its keys in aria-label). */
const escKeys = () => Array.from(pill()?.querySelectorAll('[aria-label="Esc"]') ?? []);
/** The pill hint that holds the Esc keycap. */
const escHint = () => escKeys()[0]?.closest(".wo-hint") ?? null;
const pending = () => host.querySelector<HTMLElement>("[data-testid=overlay-esc-pending]");
const status = () => host.querySelector<HTMLElement>("[role=status]");
const box = () => host.querySelector<HTMLTextAreaElement>("textarea[data-testid=overlay-draft]")!;

test("listening: the cancel hint names Esc alone, as one quiet hint; with the hook off the keybind joins it", async () => {
  await fire(SHOW, LIVE);
  expect(escKeys()).toHaveLength(1);
  const hint = escHint();
  expect(hint).not.toBeNull();
  expect(hint!.textContent).toContain(O.cancel);
  expect(hint!.textContent).not.toContain(O.or);
  // The keybind still cancels too, in the same hint.
  expect(hint!.querySelector('[aria-label="Ctrl plus Alt plus D"]')).toBeNull();
  // Read before the flush (it brings the click prompt, a pill too), then finish it: a flush left
  // running overlaps the next test's act() calls and its events are lost.
  const fallen = fire({ type: "Fallback", on: true });
  expect(escHint()!.textContent).toContain(O.or);
  expect(escHint()!.querySelector('[aria-label="Ctrl plus Alt plus D"]')).not.toBeNull();
  await fallen;
});

test("rewriting (the writing model loading): Esc cancels, and the pill says so", async () => {
  await fire(SHOW, LIVE, { type: "Loading" });
  expect(escKeys()).toHaveLength(1);
  expect(escHint()!.textContent).toContain(O.cancel);
});

test("the draft, streaming and done: Esc discards", async () => {
  await fire(SHOW, LIVE, DRAFT[0]);
  expect(escKeys()).toHaveLength(1);
  expect(escHint()!.textContent).toContain(O.discard);
  await fire(DRAFT[1]);
  expect(escKeys()).toHaveLength(1);
  expect(escHint()!.textContent).toContain(O.discard);
});

test("no Esc hint while a comment has the keys (Esc ends the comment there)", async () => {
  await fire(SHOW, ...DRAFT, { type: "Commenting", on: true });
  expect(escKeys()).toHaveLength(0);
});

test("no Esc hint while the draft is being fixed (Esc undoes the fix there); it is back after", async () => {
  await fire(SHOW, ...DRAFT);
  act(() => box().focus());
  await flush();
  expect(h.commands).toContain("startDraftEdit");
  expect(escKeys()).toHaveLength(0);
  act(() => box().blur());
  await flush();
  expect(h.commands).toContain("endDraftEdit");
  expect(escKeys()).toHaveLength(1);
});

test("the context state and the error card show no Esc hint", async () => {
  await fire(SHOW, LIVE, { type: "ContextStart" });
  expect(escKeys()).toHaveLength(0);
  await fire({ type: "ContextConfirmed" }, { type: "Error", message: "mic_silent: only silence" });
  expect(host.querySelector("[role=alert]")).not.toBeNull();
  expect(escKeys()).toHaveLength(0);
});

test("the agent's pill is as it was: one Esc, Cancel, and Stop all on Shift+Esc", async () => {
  await fire(SHOW, { type: "AgentStart" });
  expect(escKeys()).toHaveLength(1);
  // Kbd keeps its key name in the text ("Esc"), then the label.
  expect(escHint()!.textContent).toBe(`Esc${O.cancel}`);
  expect(pending()).toBeNull();
});

test("EscPending on: the pill asks for the second Esc, in place of the cancel hint", async () => {
  await fire(SHOW, LIVE, ESC_ON);
  expect(pending()).not.toBeNull();
  expect(pending()!.textContent).toBe(O.escAgain);
  expect(pill()!.contains(pending())).toBe(true);
  expect(escKeys()).toHaveLength(0);
  // The take carries on: the live words and Enter's hint are untouched.
  expect(host.querySelector("[data-testid=overlay-live]")!.textContent).toBe(`${LIVE.done}${LIVE.partial}`);
  expect(pill()!.querySelector('[aria-label="Enter"]')).not.toBeNull();
});

test("EscPending on is said politely to screen readers, never as an alert", async () => {
  await fire(SHOW, LIVE, ESC_ON);
  expect(status()!.textContent).toBe(O.escAgain);
  expect(status()!.getAttribute("aria-live")).not.toBe("assertive");
  for (const el of host.querySelectorAll("[role=alert], [aria-live=assertive]")) expect(el.textContent).not.toContain(O.escAgain);
});

test("EscPending off: the ask goes and the resting hint is back", async () => {
  await fire(SHOW, LIVE, ESC_ON, ESC_OFF);
  expect(pending()).toBeNull();
  expect(escKeys()).toHaveLength(1);
  expect(status()!.textContent).not.toContain(O.escAgain);
});

test("the ask shows on the rewrite and the draft too", async () => {
  await fire(SHOW, LIVE, { type: "Loading" }, ESC_ON);
  expect(pending()!.textContent).toBe(O.escAgain);
  await fire(ESC_OFF, ...DRAFT, ESC_ON);
  expect(pending()!.textContent).toBe(O.escAgain);
  expect(box().value).toBe("The plan for Thursday is that we meet.");
});

test("Hide ends the ask, and the next take starts without it", async () => {
  await fire(SHOW, LIVE, ESC_ON, { type: "Hide" });
  expect(pending()).toBeNull();
  await fire(SHOW);
  expect(pending()).toBeNull();
  expect(escKeys()).toHaveLength(1);
});

// vb-d192-M1: the overlay's own Esc goes to the core (overlay_esc), which picks cancel or the ask.
test("the overlay's own Esc goes to the core, never straight to cancel", async () => {
  await fire(SHOW, LIVE);
  await act(async () => {
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  });
  await flush();
  expect(h.commands).toEqual(["overlayEsc"]);
});

test("with no key known, the hook off leaves Esc alone: no guessed key", async () => {
  h.binds = [];
  await fire(SHOW, LIVE, { type: "Fallback", on: true });
  // The click prompt is a pill too: the take's own is the capsule's.
  const own = host.querySelector<HTMLElement>(".wo-capsule .wo-pill")!;
  const hint = own.querySelector('[aria-label="Esc"]')!.closest(".wo-hint")!;
  expect(hint.textContent).toContain(O.cancel);
  expect(hint.textContent).not.toContain(O.or);
  expect(own.querySelector('[aria-label^="Ctrl"]')).toBeNull();
});
