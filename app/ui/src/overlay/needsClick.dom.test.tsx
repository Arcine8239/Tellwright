// @vitest-environment happy-dom
// r3-F1 (CoS ruling, Dict Backend b15a04f): when Windows refuses the overlay the foreground, the core
// sends NeedsClick and the card asks for a click. The prompt sits in the clickable area (the rest of
// the window is click-through), is announced, and goes once the window has focus.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  fail: false,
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
      get: () => async () =>
        h.fail
          ? { status: "error", error: "The writing model stopped" }
          : { status: "ok", data: null },
    },
  ),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: () => Promise.resolve(null),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: () => Promise.resolve(),
}));
vi.mock("@/ipc", () => ({
  ipc: {
    settings: {
      getKeybinds: () => Promise.resolve({ status: "ok", data: [] }),
    },
  },
}));

import Overlay from "./Overlay";

const PROMPT = '[data-testid="overlay-needs-click"]';
let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
let focused = false;
beforeEach(async () => {
  focused = false;
  h.fail = false;
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<Overlay />));
});
afterEach(() => {
  vi.restoreAllMocks();
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const fire = (...payloads: unknown[]) =>
  act(() => {
    for (const payload of payloads) h.fire!({ payload });
  });
const draftReady = [
  { type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } },
  { type: "DraftChunk", text: "Hello there" },
  { type: "DraftDone", missing: [] },
];
const status = () => host.querySelector('[role="status"]')?.textContent ?? "";

test("NeedsClick shows a clickable Click here to continue on the card, and announces it", () => {
  fire(...draftReady, { type: "NeedsClick" });
  const prompt = host.querySelector<HTMLElement>(PROMPT);
  expect(prompt?.textContent).toContain(en.overlay.needsClick);
  // In the clickable area the overlay reports to the core, or the click falls through to the app.
  expect(prompt?.hasAttribute("data-interactive")).toBe(true);
  expect(status()).toContain(en.overlay.needsClick);
  // The draft card is still there under it.
  expect(host.querySelector('[data-view="draft"]')).not.toBeNull();
});

test("clicking the prompt clears it, without taking focus from the comment box", () => {
  fire(...draftReady, { type: "Commenting", on: true }, { type: "NeedsClick" });
  const prompt = host.querySelector<HTMLElement>(PROMPT)!;
  const down = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
  prompt.dispatchEvent(down);
  expect(down.defaultPrevented).toBe(true);
  act(() => prompt.click());
  expect(host.querySelector(PROMPT)).toBeNull();
});

test("the window gaining focus clears it", () => {
  fire(...draftReady, { type: "NeedsClick" });
  act(() => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(host.querySelector(PROMPT)).toBeNull();
});

test("the next card replaces it", () => {
  fire(
    ...draftReady,
    { type: "NeedsClick" },
    { type: "Inserted", via: "clipboard" },
  );
  expect(host.querySelector(PROMPT)).toBeNull();
});

// t6-vf-176: the core's foreground request can land after its own check reported a refusal, so the
// focus can arrive before NeedsClick. A window that already has focus needs no click, so the prompt
// isn't shown or said; it is kept, hidden, for the blur (t6-vf-178, below; t6-vf-184).
test("a NeedsClick that lands while the window has focus is kept hidden and not announced", () => {
  focused = true;
  fire(...draftReady, { type: "NeedsClick" });
  expect(host.querySelector(PROMPT)).toBeNull();
  expect(status()).not.toContain(en.overlay.needsClick);
});

// t6-vf-178: end_comment gives focus back to the app and re-arms; when the re-arm fails, NeedsClick
// can land before the page has seen the blur, so hasFocus() is still true. The prompt is kept and
// shows once the blur arrives.
test("a NeedsClick that lands before the blur shows when the blur arrives", () => {
  focused = true;
  fire(...draftReady, { type: "NeedsClick" });
  expect(host.querySelector(PROMPT)).toBeNull();
  focused = false;
  act(() => {
    window.dispatchEvent(new Event("blur"));
  });
  expect(host.querySelector(PROMPT)?.textContent).toContain(
    en.overlay.needsClick,
  );
  expect(status()).toContain(en.overlay.needsClick);
});

test("NeedsClick re-reads the focus, not the focus the overlay had when it mounted", () => {
  // The overlay mounts with focus (a comment), then loses it before the request is refused.
  act(() => {
    window.dispatchEvent(new Event("focus"));
  });
  focused = false;
  fire(...draftReady, { type: "NeedsClick" });
  expect(host.querySelector(PROMPT)).not.toBeNull();
});

// t6-vf-179: one interpolated string, so a locale whose prompt ends in a period gets no double one.
// t6-vf-186: the status takes the prompt's own words from overlay.needsClick (one key, no drift),
// and the locale's overlay.needsClickStatus says how the two join.
test("the status joins the prompt and the card in one translated string", () => {
  // i18n holds the imported en object itself, so the originals are kept aside to put back.
  const prompt = en.overlay.needsClick;
  const joined = en.overlay.needsClickStatus;
  i18n.addResource("en", "translation", "overlay.needsClick", "Klicken.");
  i18n.addResource("en", "translation", "overlay.needsClickStatus", "{{prompt}} {{status}}");
  try {
    fire(...draftReady, { type: "NeedsClick" });
    expect(status()).not.toContain("..");
    expect(status()).toBe(`Klicken. ${en.overlay.draftReady}`);
  } finally {
    i18n.addResource("en", "translation", "overlay.needsClick", prompt);
    i18n.addResource("en", "translation", "overlay.needsClickStatus", joined);
  }
});

// t6-vf-186: "Click here to continue" lives in one key; the status line only joins it to the card.
test("the prompt's words are in overlay.needsClick only, not repeated in the status key", () => {
  const joined = en.overlay.needsClickStatus as string;
  expect(joined).toContain("{{prompt}}");
  expect(joined).toContain("{{status}}");
  expect(joined).not.toContain(en.overlay.needsClick);
});

// t6-vf-177: the status line says what the card says.
test("while the prompt holds, the status still says the draft is ready", () => {
  fire(...draftReady, { type: "NeedsClick" });
  expect(status()).toContain(en.overlay.needsClick);
  expect(status()).toContain(en.overlay.draftReady);
});

test("while an error card hides the prompt, the status doesn't announce it", async () => {
  fire(...draftReady, { type: "NeedsClick" });
  h.fail = true;
  const accept = [...host.querySelectorAll("button")].find(
    (b) => b.textContent === en.overlay.accept,
  )!;
  await act(async () => accept.click());
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(host.querySelector(PROMPT)).toBeNull();
  expect(status()).not.toContain(en.overlay.needsClick);
});

// t6-vf-185 (Operator): Fallback { on: true } means the Enter hook is off for this
// piece, so Enter only works in the overlay: the card asks for a click whenever the window lacks the
// keyboard, with or without a NeedsClick, and a focus doesn't end that (the next blur asks again).
const FALLBACK_ON = { type: "Fallback", on: true };
const FALLBACK_OFF = { type: "Fallback", on: false };

test("Fallback on asks for a click, with no NeedsClick, and announces it", () => {
  fire(...draftReady, FALLBACK_ON);
  const prompt = host.querySelector<HTMLElement>(PROMPT);
  expect(prompt?.textContent).toContain(en.overlay.needsClick);
  expect(prompt?.hasAttribute("data-interactive")).toBe(true);
  expect(status()).toContain(en.overlay.needsClick);
  expect(host.querySelector('[data-view="draft"]')).not.toBeNull();
});

test("with Fallback on, the prompt hides while the window has focus and comes back on the blur", () => {
  fire(...draftReady, FALLBACK_ON);
  act(() => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(host.querySelector(PROMPT)).toBeNull();
  focused = false;
  act(() => {
    window.dispatchEvent(new Event("blur"));
  });
  expect(host.querySelector(PROMPT)?.textContent).toContain(en.overlay.needsClick);
  expect(status()).toContain(en.overlay.needsClick);
});

test("clicking the Fallback prompt hides it", () => {
  fire(...draftReady, FALLBACK_ON);
  const prompt = host.querySelector<HTMLElement>(PROMPT)!;
  act(() => prompt.click());
  expect(host.querySelector(PROMPT)).toBeNull();
});

test("Fallback re-reads the focus: a window that already has the keyboard shows no prompt", () => {
  focused = true;
  fire(...draftReady, FALLBACK_ON);
  expect(host.querySelector(PROMPT)).toBeNull();
  expect(status()).not.toContain(en.overlay.needsClick);
});

test("Fallback off takes the prompt away", () => {
  fire(...draftReady, FALLBACK_ON, FALLBACK_OFF);
  expect(host.querySelector(PROMPT)).toBeNull();
  expect(status()).not.toContain(en.overlay.needsClick);
});

test("a new Show starts without it", () => {
  fire(...draftReady, FALLBACK_ON, ...draftReady);
  expect(host.querySelector(PROMPT)).toBeNull();
});
