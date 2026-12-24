// @vitest-environment happy-dom
// d194: a spoken agent job over the limit (16,000 characters) is never sent and its words are never
// lost. The core shows d-H1's card (Show centred, the words heard, then Error "job_too_long: ...").
// The card has its own copy, "Copy what was heard" and Close, and no "Try again": it would only show
// the same card again. Its own file, apart from Dict FE's errorCopy.dom.test.tsx.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  copied: [] as string[],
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
  // Every command exists, overlayRetry too: the card itself must leave Try again out.
  overlayCommands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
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
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
beforeEach(async () => {
  h.copied = [];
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
const button = (label: string) =>
  [...host.querySelectorAll("button")].find((b) => b.textContent?.includes(label)) ?? null;

const said = "please summarise the whole thread";
// session.rs send_agent over the limit: fail() shows the card centred, the words heard, the error.
const tooLong = [
  { type: "Show", placement: "centered" },
  { type: "Live", done: said, partial: "" },
  { type: "Error", message: "job_too_long: 16,001 characters; the most is 16,000" },
];
const copyOf = (en.overlay.errors as Record<string, { title?: string; fix?: string } | undefined>).jobTooLong;

test("a job over the limit: its own copy, the words to copy, Close, and no Try again", async () => {
  fire(...tooLong);
  const card = host.querySelector('[role="alert"]');
  expect(card).not.toBeNull();
  expect(copyOf?.title, "overlay.errors.jobTooLong.title in en").toBeTruthy();
  expect(card!.textContent).toContain(copyOf!.title);
  expect(card!.textContent).toContain(copyOf!.fix);
  expect(card!.textContent).toContain("16,001 characters");
  expect(button(en.overlay.close)).not.toBeNull();
  expect(button(en.overlay.retry), "no Try again on this card").toBeNull();
  const copy = button(en.overlay.copyHeard);
  expect(copy).not.toBeNull();
  await act(async () => copy!.click());
  expect(h.copied).toEqual([said]);
});

test("another error still has Try again (control)", () => {
  fire(
    { type: "Show", placement: "centered" },
    { type: "Live", done: said, partial: "" },
    { type: "Error", message: "model_failed: the server is down" },
  );
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(button(en.overlay.retry)).not.toBeNull();
});
