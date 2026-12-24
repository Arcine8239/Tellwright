// @vitest-environment happy-dom
// vc-hunt-M22 (5): the overlay's "Learned …" notice can't take focus and is gone after a few seconds,
// so it names where to act without it: "Review in Dictation › Your words." The path is built from
// the nav's own titles (the sidebar's Dictation tab, then its Your words page), as in vb-fr-L2, so a
// renamed page can't leave the notice pointing nowhere. Its announcement says the same.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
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
  overlayCommands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));
vi.mock("@/ipc", () => {
  const ok = (data: unknown) => () => Promise.resolve({ status: "ok", data });
  return {
    ipc: {
      settings: {
        getKeybinds: ok([]),
        wordsKeep: ok({ id: 7 }),
        wordsUndo: ok({ id: 7 }),
        wordsLearningGet: ok({ from_drafts: true, after_paste: null }),
        wordsLearningSet: ok({ from_drafts: true, after_paste: true }),
      },
    },
  };
});

import Overlay from "./Overlay";

// The titles the user follows: the sidebar's Dictation tab (Sidebar.tsx, sidebar.dictation), then
// its sub-nav's page (routes/dictation.tsx, dictationSettings.nav.words).
const WHERE = `Review in ${en.sidebar.dictation} › ${en.dictationSettings.nav.words}.`;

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

const fire = async (...payloads: unknown[]) => {
  await act(async () => {
    for (const payload of payloads) h.fire!({ payload });
  });
  for (let i = 0; i < 5; i++) await act(async () => {});
};
const learned = (over: Record<string, unknown> = {}) => ({
  type: "Learned",
  id: 7,
  text: "Oriven",
  heard: "Orivan",
  active: false,
  ask_after_paste: false,
  ...over,
});
const notice = () => host.querySelector<HTMLElement>("[data-testid=overlay-learned]");
const announced = () => host.querySelector<HTMLElement>(".wo-sr-only[role=status]");

test("vc-hunt-M22 (5): the named path is the nav's own titles, Dictation › Your words", () => {
  expect(WHERE).toBe("Review in Dictation › Your words.");
  expect((en.overlay as unknown as Record<string, unknown>).learnedWhere).toBe(WHERE);
});

test("vc-hunt-M22 (5): the learned notice names where to act: Review in Dictation › Your words", async () => {
  await fire({ type: "Show", placement: "centered" }, learned());
  expect(notice(), "the learned notice").not.toBeNull();
  expect(notice()!.textContent).toContain(WHERE);
});

test("vc-hunt-M22 (5): a word already in use (Undo only) names the place too, once for several words", async () => {
  await fire(
    { type: "Show", placement: "centered" },
    learned({ active: true }),
    learned({ id: 8, text: "Tauri", heard: "Tori" }),
  );
  expect(notice()!.textContent!.split(WHERE)).toHaveLength(2);
});

test("vc-hunt-M22 (5): the notice's announcement says where to act", async () => {
  await fire({ type: "Show", placement: "centered" }, learned());
  expect(announced()!.textContent).toBe(`Learned “Oriven”. ${WHERE}`);
});
