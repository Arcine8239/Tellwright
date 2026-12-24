// @vitest-environment happy-dom
// FB1 (CL's vf-185 note): with the Enter hook off (Fallback on) the listening pills still said "Enter",
// and pressing it in the focused overlay did nothing. Their Enter now calls accept_draft, which the core
// takes as the hook's Enter (Operator): it ends a dictation, confirms a context and
// sends an agent take.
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
const SHOW = { type: "Show", placement: "centered" };
const FALLBACK = { type: "Fallback", on: true };
const LIVE = { type: "Live", done: "hello there", partial: "" };
/** Enter as the window gets it with the overlay focused; the calls it made. */
async function enter(init: KeyboardEventInit = {}) {
  h.calls = [];
  await act(async () => {
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...init }));
  });
  return h.calls;
}

test("FB1: in a fallback, Enter on the dictating pill ends the take", async () => {
  fire(SHOW, FALLBACK, LIVE);
  expect(await enter()).toEqual(["acceptDraft"]);
});

test("FB1: in a fallback, Enter on the context pill confirms the context", async () => {
  fire(SHOW, FALLBACK, { type: "ContextStart" }, { type: "Context", text: "an email to my landlord" });
  expect(await enter()).toEqual(["acceptDraft"]);
});

test("FB1: in a fallback, Enter on the agent pill sends the take, once", async () => {
  fire({ type: "AgentStart" }, FALLBACK);
  expect(await enter()).toEqual(["acceptDraft"]);
  fire({ type: "AgentSent" });
  expect(await enter()).toEqual([]);
});

test("FB1: with the hook on, the pills leave Enter to it", async () => {
  fire(SHOW, LIVE);
  expect(await enter()).toEqual([]);
  fire(FALLBACK, { type: "Fallback", on: false });
  expect(await enter()).toEqual([]);
});

test("FB1: a held Enter sends nothing more, and an error card keeps Enter to itself", async () => {
  fire(SHOW, FALLBACK, LIVE);
  expect(await enter({ repeat: true })).toEqual([]);
  fire({ type: "Error", message: "model_failed: the server is down" });
  expect(await enter()).toEqual([]);
});

test("vb-fb1-L1: an Enter still held when the view changes accepts nothing", async () => {
  fire(SHOW, FALLBACK, LIVE, { type: "Loading" });
  expect(await enter({ repeat: true })).toEqual([]);
  fire({ type: "DraftChunk", text: "Hello there." }, { type: "DraftDone", missing: [] });
  expect(await enter({ repeat: true })).toEqual([]);
  expect(await enter()).toEqual(["acceptDraft"]);
});
