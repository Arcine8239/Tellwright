// @vitest-environment happy-dom
// vc-t10-4-L2 (4): a row of the "Learned …" notice has a busy state: while its Keep or Undo call runs, both of
// that row's buttons are off (aria-disabled, so a focused one keeps focus) and a second press sends nothing;
// another row stays usable.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  calls: [] as unknown[][],
  hold: null as unknown as Promise<unknown>,
  release: (() => {}) as () => void,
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
        wordsKeep: (id: number, heard: string) => {
          h.calls.push(["keep", id, heard]);
          return h.hold;
        },
        wordsUndo: (id: number, heard: string) => {
          h.calls.push(["undo", id, heard]);
          return h.hold;
        },
        wordsLearningGet: ok({ from_drafts: true, after_paste: null }),
        wordsLearningSet: ok({ from_drafts: true, after_paste: true }),
      },
    },
  };
});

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
  h.calls = [];
  h.hold = new Promise((r) => {
    h.release = () => r({ status: "ok", data: { id: 7 } });
  });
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
const row = (word: string) =>
  [...host.querySelectorAll<HTMLElement>(".wo-learned__row")].find((r) => r.textContent!.includes(word))!;
const buttonsOf = (r: HTMLElement) => [...r.querySelectorAll<HTMLButtonElement>("button")];
const press = async (b: HTMLElement) => {
  await act(async () => b.click());
  for (let i = 0; i < 3; i++) await act(async () => {});
};

test("vc-t10-4-L2 (4): while Keep runs, both of the row's buttons are aria-disabled, and a second press sends nothing", async () => {
  await fire({ type: "Show", placement: "centered" }, learned(), learned({ id: 8, text: "Tauri", heard: "Tori" }));
  const [undo, keep] = buttonsOf(row("Oriven"));
  keep.focus();
  await press(keep);
  expect(h.calls).toEqual([["keep", 7, "Orivan"]]);
  expect(keep.getAttribute("aria-disabled"), "the pressed button").toBe("true");
  expect(undo.getAttribute("aria-disabled"), "the row's other button").toBe("true");
  expect(document.activeElement, "focus stays on the pressed button").toBe(keep);
  await press(undo);
  await press(keep);
  expect(h.calls, "a press while it runs sends nothing").toHaveLength(1);
  const other = buttonsOf(row("Tauri"));
  expect(other.every((b) => b.getAttribute("aria-disabled") === null), "another row is still usable").toBe(true);
  await act(async () => h.release());
  for (let i = 0; i < 3; i++) await act(async () => {});
  expect(row("Oriven").textContent).toContain("Kept");
});
