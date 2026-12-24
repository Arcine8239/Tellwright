// @vitest-environment happy-dom
// vb-hunt-d-H1: Copy shown after a core error. The core's error card is Show (centred), then Error;
// Show starts the overlay afresh, so the core sends the words heard between the two (session.rs
// fail()) and the card's "Copy what was heard" copies them. These are the core's events for a
// rewrite that fails, and for a Retry that fails again.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  copied: [] as string[],
  /** How many of the next writeText calls reject, as the clipboard plugin does when the copy fails. */
  copyFails: 0,
  commands: [] as string[],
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
vi.mock("@tauri-apps/api/core", () => ({
  invoke: () => Promise.resolve(null),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: (text: string) => {
    h.copied.push(text);
    if (h.copyFails > 0) {
      h.copyFails -= 1;
      return Promise.reject(new Error("clipboard busy"));
    }
    return Promise.resolve();
  },
}));
vi.mock("@/ipc", () => ({
  ipc: {
    settings: {
      getKeybinds: () => Promise.resolve({ status: "ok", data: [] }),
    },
  },
}));

import Overlay from "./Overlay";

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
beforeEach(async () => {
  h.copied = [];
  h.copyFails = 0;
  h.commands = [];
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
const copyButton = () =>
  [...host.querySelectorAll("button")].find((b) => b.textContent?.includes(en.overlay.copyHeard)) ?? null;

const heard = { type: "Live", done: "hello world", partial: "" };
const dictated = [
  { type: "Show", placement: "over", rect: { x: 100, y: 200, width: 400, height: 60 } },
  { type: "Mode", label: "email" },
  heard,
  { type: "Loading" },
];
// session.rs fail(): the card is shown centred (a fresh overlay), the words heard, then the error.
const coreError = [{ type: "Show", placement: "centered" }, heard, { type: "Error", message: "model_failed: the server is down" }];

test("Copy shown after a core error: the card offers the words heard, and copies them", async () => {
  fire(...dictated, ...coreError);
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  const copy = copyButton();
  expect(copy).not.toBeNull();
  await act(async () => copy!.click());
  expect(h.copied).toEqual(["hello world"]);
});

test("Copy shown after a core error that repeats: a Retry that fails again still offers it", () => {
  fire(...dictated, ...coreError, { type: "Loading" }, ...coreError);
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(copyButton()).not.toBeNull();
});

test("an error with nothing heard offers no Copy", () => {
  fire({ type: "Show", placement: "centered" }, { type: "Error", message: "mic_missing: no input device" });
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(copyButton()).toBeNull();
});

// vb-dfcard-L1: a Copy that failed was silent, and the card never showed the words, so a failed Copy
// then Close lost the take. Now the card says the copy failed, politely (the card is the alert), and
// shows the words in a read-only block the user can select and copy by hand. Copy again retries.
const COPY_FAILED = en.overlay.copyFailed;
const card = () => host.querySelector<HTMLElement>('[role="alert"]');
/** The card's "couldn't copy" line: a polite status inside the card, never a second alert. */
const failedLine = () =>
  [...(card()?.querySelectorAll<HTMLElement>('[role="status"], [aria-live="polite"]') ?? [])].find(
    (el) => el.textContent === COPY_FAILED,
  ) ?? null;
const wordsBlock = () => card()?.querySelector<HTMLElement>('[data-testid="overlay-error-heard"]') ?? null;
const shownText = (el: HTMLElement) => (el instanceof HTMLTextAreaElement ? el.value : el.textContent);
const closeButton = () => [...host.querySelectorAll("button")].find((b) => b.textContent === en.overlay.close) ?? null;

test("a Copy that fails says so on the card, and shows the words heard to copy by hand", async () => {
  h.copyFails = 1;
  fire(...dictated, ...coreError);
  await act(async () => copyButton()!.click());
  expect(h.copied).toEqual(["hello world"]);

  // The card stays up and says the copy failed, politely: the line is not an alert of its own.
  expect(card()).not.toBeNull();
  const line = failedLine();
  expect(line).not.toBeNull();
  expect(line!.getAttribute("role")).not.toBe("alert");
  expect(line!.getAttribute("aria-live")).not.toBe("assertive");

  // The words heard are on the card, read-only, reachable and selectable.
  const words = wordsBlock();
  expect(words).not.toBeNull();
  expect(card()!.contains(words)).toBe(true);
  expect(shownText(words!)).toBe("hello world");
  expect(words!.hidden).toBe(false);
  expect(words!.hasAttribute("data-interactive")).toBe(true);
  if (words instanceof HTMLTextAreaElement) expect(words.readOnly).toBe(true);
  else expect(words!.isContentEditable).toBe(false);

  // The button never claims it copied.
  expect(copyButton()).not.toBeNull();
  expect(copyButton()!.textContent).not.toBe(en.overlay.copied);
});

test("after a failed Copy the card stays open, and Close still cancels the take", async () => {
  h.copyFails = 1;
  fire(...dictated, ...coreError);
  await act(async () => copyButton()!.click());
  expect(failedLine()).not.toBeNull();
  expect(card()).not.toBeNull();
  expect(h.commands).not.toContain("cancel");

  await act(async () => closeButton()!.click());
  expect(h.commands).toContain("cancel");
  expect(card()).toBeNull();
});

test("Copy again after a failure retries the copy; once it works, the button reads Copied", async () => {
  h.copyFails = 1;
  fire(...dictated, ...coreError);
  await act(async () => copyButton()!.click());
  expect(failedLine()).not.toBeNull();

  await act(async () => copyButton()!.click());
  expect(h.copied).toEqual(["hello world", "hello world"]);
  expect(failedLine()).toBeNull();
  expect([...host.querySelectorAll("button")].some((b) => b.textContent === en.overlay.copied)).toBe(true);
});

test("a Copy that works shows no failure line and no words block: the button reads Copied", async () => {
  fire(...dictated, ...coreError);
  await act(async () => copyButton()!.click());
  expect(h.copied).toEqual(["hello world"]);
  expect(failedLine()).toBeNull();
  expect(card()!.textContent).not.toContain(COPY_FAILED);
  expect(wordsBlock()).toBeNull();
  expect([...host.querySelectorAll("button")].some((b) => b.textContent === en.overlay.copied)).toBe(true);
});

// vb-dfcard-L2: the hint promised selecting and copying by hand, which the error card can't keep (the
// core makes the overlay non-focusable then, so Ctrl+C goes to the app behind). It now promises only
// the Copy retry; the words stay on the card, read-only, so they're never lost unseen.
test("after a failed Copy the line says to press Copy again, and never to select the words", async () => {
  h.copyFails = 1;
  fire(...dictated, ...coreError);
  await act(async () => copyButton()!.click());
  const line = card()?.querySelector<HTMLElement>('[role="status"]') ?? null;
  expect(line).not.toBeNull();
  expect(line!.textContent).toBe("Couldn't copy. Press Copy to try again.");
  expect(line!.textContent).not.toMatch(/select/i);
  expect(wordsBlock()).not.toBeNull();
});
