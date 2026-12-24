// @vitest-environment happy-dom
// Daylight (5-DAYLIGHT.md): the capsule's shapes, and d240: the card drops into the text box only once the paste is
// confirmed. A clipboard, part-typed or failed insert never plays it.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ fire: null as ((e: { payload: unknown }) => void) | null }));

vi.mock("./events", () => ({
  events: {
    overlay: {
      listen: (cb: (e: { payload: unknown }) => void) => {
        h.fire = cb;
        return Promise.resolve(() => {});
      },
    },
  },
  overlayCommands: new Proxy({}, { get: () => () => Promise.resolve({ status: "ok", data: null }) }),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}), emit: () => Promise.resolve() }));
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
  document.querySelectorAll(".wo-drop").forEach((el) => el.remove());
});

const fire = (...payloads: unknown[]) =>
  act(() => {
    for (const payload of payloads) h.fire!({ payload });
  });
const SHOW = { type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } };
const DRAFT = [{ type: "DraftChunk", text: "Hello there." }, { type: "DraftDone", missing: [] }];
const capsule = () => host.querySelector<HTMLElement>(".wo-capsule")!;
const ghost = () => document.body.querySelector<HTMLElement>(":scope > .wo-drop");

test("listening is the line alone until the first words, then the card", () => {
  fire(SHOW);
  expect(capsule().dataset.shape).toBe("line");
  fire({ type: "Live", done: "Dear Ms ", partial: "Lee" });
  expect(capsule().dataset.shape).toBe("card");
  const words = Array.from(host.querySelectorAll(".wo-word"), (w) => [w.textContent, w.classList.contains("wo-faint")]);
  expect(words).toEqual([["Dear", false], ["Ms", false], ["Lee", true]]);
  expect(host.querySelector("[data-testid=overlay-live]")!.textContent).toBe("Dear Ms Lee");
});

test("right-to-left speech keeps its word order", () => {
  fire(SHOW, { type: "Live", done: "\u05e9\u05dc\u05d5\u05dd \u05dc\u05db\u05dd ", partial: "\u05d7\u05d1\u05e8\u05d9\u05dd" });
  const words = host.querySelector<HTMLElement>("[data-testid=overlay-live]")!;
  // The paragraph takes its direction from the words, and no word is a box of its own: an inline-block
  // is placed by the line's direction, not the text's. No layout here, so the stylesheet is read.
  expect(words.getAttribute("dir")).toBe("auto");
  expect(words.textContent).toBe("\u05e9\u05dc\u05d5\u05dd \u05dc\u05db\u05dd \u05d7\u05d1\u05e8\u05d9\u05dd");
  const css = readFileSync(resolve(__dirname, "Overlay.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  for (const [, body] of css.matchAll(/\.wo-word[^{}]*\{([^{}]*)\}/g)) expect(body).not.toMatch(/display|transform/);
});

test("with no text box the card says so from the start", () => {
  fire({ type: "Show", placement: "centered" });
  expect(capsule().dataset.shape).toBe("card");
});

test("waiting on the model is the small capsule with the nib", () => {
  fire(SHOW, { type: "Loading" });
  expect(capsule().dataset.shape).toBe("writing");
  expect(host.querySelector(".wo-nib")).not.toBeNull();
  expect(capsule().textContent).toContain(en.overlay.insertPlain);
});

test("the nib writes while the draft streams and stop when it is ready", () => {
  fire(SHOW, { type: "DraftChunk", text: "Hello" });
  expect(host.querySelector(".wo-nib")).not.toBeNull();
  fire({ type: "DraftDone", missing: [] });
  expect(host.querySelector(".wo-nib")).toBeNull();
});

test.each(["pasted", "typed"])("d240: a confirmed insert (%s) drops a copy of the card", (via) => {
  fire(SHOW, ...DRAFT);
  fire({ type: "Inserted", via });
  expect(ghost()).not.toBeNull();
  expect(ghost()!.getAttribute("aria-hidden")).toBe("true");
  expect(ghost()!.querySelector("[data-interactive], [data-testid], [role]")).toBeNull();
  expect(capsule().hasAttribute("data-dropped")).toBe(true);
  fire({ type: "Hide" });
  expect(ghost()).not.toBeNull();
  fire(SHOW);
  expect(ghost()).toBeNull();
  expect(capsule().hasAttribute("data-dropped")).toBe(false);
});

test.each([
  { type: "Inserted", via: "clipboard" },
  { type: "Inserted", via: "partly_typed" },
  { type: "Error", message: "Not pasted. Copy last dictation in the tray menu has your words." },
])("d240: $type $via never plays the drop", (event) => {
  fire(SHOW, ...DRAFT);
  fire(event);
  expect(ghost()).toBeNull();
});

test("the falling copy hangs off the body, so its own rule gives it the root's type", () => {
  const css = readFileSync(resolve(__dirname, "Overlay.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const rule = /\.wo-capsule\.wo-drop\s*\{([^{}]*)\}/.exec(css)![1];
  for (const want of ["font-family: var(--w-font-ui)", "font-size: var(--w-text-body)", "line-height: var(--w-leading-body)", "color: var(--w-ink)"])
    expect(rule).toContain(want);
});
