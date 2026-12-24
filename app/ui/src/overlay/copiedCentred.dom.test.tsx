// @vitest-environment happy-dom
// t6-vf-93: the copied pill said the text went to the clipboard, but it was still placed beside the
// text box it came from, which may be stale by then. It is centred, like the other notes with no box.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  calls: [] as string[],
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
        h.calls.push(name);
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
const SHOW_OVER = { type: "Show", placement: "over", rect: { x: 100, y: 100, width: 300, height: 60 } };
const DRAFT = [{ type: "DraftChunk", text: "Dear Alex, could we meet on Friday?" }, { type: "DraftDone", missing: [] }];
const stack = () => host.querySelector<HTMLElement>(".wo-stack")!;

test("t6-vf-93: a draft is placed by its text box, the copied pill is centred", async () => {
  fire(SHOW_OVER, ...DRAFT);
  expect(stack().style.left).not.toBe("");
  expect(stack().getAttribute("data-centred")).toBeNull();
  fire({ type: "Inserted", via: "clipboard" });
  expect(host.querySelector('[data-testid="overlay-copied"]')).not.toBeNull();
  expect(stack().getAttribute("data-centred")).toBe("true");
  expect(stack().style.left).toBe("");
  expect(stack().style.top).toBe("");
  expect(stack().style.bottom).toBe("");
});

test("t6-vf-93: the partly-typed note still sits by the box the text went into", async () => {
  fire(SHOW_OVER, ...DRAFT, { type: "Inserted", via: "partly_typed" });
  expect(host.querySelector('[data-testid="overlay-partly-typed"]')).not.toBeNull();
  expect(stack().style.left).not.toBe("");
});
