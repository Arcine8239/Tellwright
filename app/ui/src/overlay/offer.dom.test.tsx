// @vitest-environment happy-dom
// The light edit's time limit: while the edit is slow the card offers the words as
// said, tells the core when it has drawn them, and says so when they end up as the draft untidied.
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
      get: (_, name) => async () => {
        h.calls.push(String(name));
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
vi.mock("@tauri-apps/api/core", () => ({ invoke: () => Promise.resolve(null) }));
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
  h.calls = [];
  vi.spyOn(document, "hasFocus").mockImplementation(() => false);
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
const drawn = () => act(async () => new Promise((r) => setTimeout(r, 250)));
const take = [
  { type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } },
  { type: "Live", done: "um send the report", partial: "" },
];
const offer = (redraft = false) => ({ type: "Offer", text: "Send the report.", redraft });
const asDraft = [
  { type: "DraftReplace", text: "Send the report." },
  { type: "DraftDone", missing: [] },
  { type: "Untidied" },
];
const button = (name: string) =>
  [...host.querySelectorAll("button")].find((b) => b.textContent === name);
const reported = () => h.calls.filter((c) => c === "overlayOfferDrawn").length;
const words = en.overlay as unknown as Record<string, string>;

test("the offer shows the words as said, its button accepts, and the core hears it was drawn", async () => {
  fire(...take, offer());
  expect(host.textContent).toContain("Send the report.");
  expect(host.textContent).toContain(words.offerTidying);
  await drawn();
  expect(reported()).toBe(1);
  act(() => button(words.insertPlain)!.click());
  expect(h.calls).toContain("acceptDraft");
});

test("a draft that replaces the offer is reported drawn too", async () => {
  fire(...take, offer());
  await drawn();
  fire({ type: "DraftReplace", text: "Send the report, please." }, { type: "DraftDone", missing: [] });
  await drawn();
  expect(host.textContent).toContain("Send the report, please.");
  expect(host.textContent).not.toContain(words.offerTidying);
  expect(host.textContent).not.toContain(words.notTidied);
  expect(reported()).toBe(2);
});

test("an ordinary draft is not reported", async () => {
  fire(...take, { type: "DraftChunk", text: "Send the report." }, { type: "DraftDone", missing: [] });
  await drawn();
  expect(reported()).toBe(0);
});

test("stopped at the limit, the draft says it wasn't tidied; the next take doesn't", () => {
  fire(...take, offer(), ...asDraft);
  expect(host.textContent).toContain(words.notTidied);
  fire({ type: "Hide" }, ...take, { type: "DraftChunk", text: "Next." }, { type: "DraftDone", missing: [] });
  expect(host.textContent).not.toContain(words.notTidied);
});

test("a slow comment redraft offers the last draft, and says the comment wasn't applied", () => {
  fire(...take, offer(true));
  expect(host.textContent).toContain(words.offerRedrafting);
  expect(button(words.insertLastDraft)).toBeTruthy();
  fire(...asDraft);
  expect(host.textContent).toContain(words.commentNotApplied);
  expect(host.textContent).not.toContain(words.notTidied);
});

test("with the overlay holding the keys, Enter takes the offer through the same accept", () => {
  fire(...take, offer());
  act(() => void window.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
  expect(h.calls).toContain("acceptDraft");
});
