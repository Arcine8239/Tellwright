// @vitest-environment happy-dom
// t6-vf-137/138: a command's error around Inserted. The latest event wins: Inserted clears an earlier
// command error, and an error that only lands after the Inserted of its own call never covers the note.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  /** Resolves the pending command with an error. */
  refuse: null as (() => void) | null,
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
      get: (_t, name: string) => () =>
        name === "acceptDraft"
          ? new Promise((resolve) => {
              h.refuse = () => resolve({ status: "error", error: "insert_failed: the app went away" });
            })
          : Promise.resolve({ status: "ok", data: null }),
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
  ipc: { settings: { getKeybinds: () => Promise.resolve({ status: "ok", data: [] }) } },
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
  h.refuse = null;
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

const fire = (...payloads: unknown[]) =>
  act(() => {
    for (const payload of payloads) h.fire!({ payload });
  });
const flush = async () => {
  for (let i = 0; i < 5; i++) await act(async () => {});
};
const accept = async () => {
  fire(
    { type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } },
    { type: "DraftChunk", text: "Hello there." },
    { type: "DraftDone", missing: [] },
  );
  const button = Array.from(host.querySelectorAll("button")).find((b) => b.textContent?.trim() === en.overlay.accept);
  await act(async () => button!.click());
};
const refuse = async () => {
  await act(async () => h.refuse!());
  await flush();
};
const alert = () => host.querySelector('[role="alert"]');

test("t6-vf-138: an error that lands after its Inserted doesn't cover the note", async () => {
  await accept();
  fire({ type: "Inserted", via: "partly_typed" });
  await refuse();
  expect(alert()).toBeNull();
  expect(host.querySelector('[data-testid="overlay-partly-typed"]')).not.toBeNull();
});

test("t6-vf-137: Inserted clears a command's error that was already showing", async () => {
  await accept();
  await refuse();
  expect(alert()).not.toBeNull();
  fire({ type: "Inserted", via: "typed" });
  expect(alert()).toBeNull();
});

test("t6-vf-138: an error with no Inserted since its call still shows", async () => {
  await accept();
  fire({ type: "Mode", label: "email" });
  await refuse();
  expect(alert()).not.toBeNull();
});
