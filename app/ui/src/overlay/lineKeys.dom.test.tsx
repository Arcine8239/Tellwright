// @vitest-environment happy-dom
// On the line-only pill, Enter and Esc come up when speech pauses 2 s,
// at once on the first use of the app, and go when the voice comes back.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

type Cb = (e: { payload: unknown }) => void;
const h = vi.hoisted(() => ({ fire: null as Cb | null, mic: new Set<Cb>() }));

vi.mock("./events", () => ({
  events: {
    overlay: {
      listen: (cb: Cb) => {
        h.fire = cb;
        return Promise.resolve(() => {});
      },
    },
  },
  overlayCommands: new Proxy({}, { get: () => () => Promise.resolve({ status: "ok", data: null }) }),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, cb: Cb) => {
    if (name === "mic-level") h.mic.add(cb);
    return Promise.resolve(() => h.mic.delete(cb));
  },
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
  // This runtime has no localStorage of its own; the webview does.
  const kept = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => kept.get(k) ?? null,
    setItem: (k: string, v: string) => void kept.set(k, v),
  });
  h.mic.clear();
  vi.useFakeTimers();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<Overlay />));
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const fire = (...payloads: unknown[]) =>
  act(async () => {
    for (const payload of payloads) h.fire!({ payload });
  });
const mic = (level: number) =>
  act(() => {
    for (const cb of [...h.mic]) cb({ payload: [0, 0, level] }); // the newest level is last
  });
const wait = (ms: number) => act(() => void vi.advanceTimersByTime(ms));
const SHOW = { type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } };
const keysUp = () => host.querySelector<HTMLElement>(".wo-capsule")!.hasAttribute("data-keys");
/** A take after the app's first: a voice has been heard once before. */
const usedBefore = () => localStorage.setItem("tellwright.lineKeysSeen", "1");

test("on the app's first use the keys are up at once", async () => {
  await fire(SHOW);
  expect(keysUp()).toBe(true);
});

test("later they wait for 2 s without a voice; room noise does not count", async () => {
  usedBefore();
  await fire(SHOW);
  expect(keysUp()).toBe(false);
  wait(1900);
  mic(0.004);
  expect(keysUp()).toBe(false);
  wait(100);
  expect(keysUp()).toBe(true);
});

test("a voice takes them away until it pauses 2 s again, and ends the first use", async () => {
  await fire(SHOW);
  mic(0.08);
  expect(keysUp()).toBe(false);
  wait(1500);
  mic(0.08);
  wait(1900);
  expect(keysUp()).toBe(false);
  wait(100);
  expect(keysUp()).toBe(true);
  await fire({ type: "Hide" }); // the take ends, and its own render, before the next
  await fire(SHOW);
  expect(keysUp()).toBe(false);
});

test("a card keeps its keys: no line, no flag", async () => {
  await fire(SHOW, { type: "Live", done: "Dear ", partial: "" });
  expect(keysUp()).toBe(false);
  expect(host.querySelector<HTMLElement>(".wo-capsule")!.dataset.shape).toBe("card");
  expect(host.querySelector(".wo-pill")!.textContent).toContain("Enter");
});

test("the line hides its pill only while the keys are down", () => {
  const css = readFileSync(resolve(__dirname, "Overlay.css"), "utf8").replace(/\r\n/g, "\n");
  expect(css).toContain('.wo-capsule[data-shape="line"]:not([data-keys]) .wo-pill > :not(.wo-where[data-away])');
  expect(css).toContain('.wo-capsule[data-shape="line"]:not([data-keys]) .wo-pill:not(:has([data-away]))');
});
