// @vitest-environment happy-dom
// cl-read18-M1: the overlay's own status region is what a screen reader hears, because the card takes no
// focus. Over the call card it says what the card says, never "Listening".
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  hang: null as string | null,
  fail: null as string | null,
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
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}), emit: () => Promise.resolve() }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (name: string) => {
    if (name === h.hang) return new Promise(() => {});
    return name === h.fail ? Promise.reject("no sound device") : Promise.resolve(null);
  },
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));
vi.mock("@/ipc", () => ({ ipc: { settings: { getKeybinds: () => Promise.resolve({ status: "ok", data: [] }) } } }));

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
  vi.useFakeTimers();
  h.hang = null;
  h.fail = null;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<Overlay />));
});
afterEach(async () => {
  await act(async () => root?.unmount());
  host.remove();
  root = null;
  vi.useRealTimers();
});

const send = (payload: object) => act(async () => h.fire?.({ payload }));
const click = (id: string) => act(async () => host.querySelector<HTMLElement>(`[data-testid="${id}"]`)!.click());
const ask = (over: object = {}) => send({ type: "CallPrompt", app: { id: "zoom", display: "Zoom" }, ...over });
// The stack's own region, not the card's.
const said = () => {
  const region = host.querySelector(".wo-stack > .wo-sr-only[role=status]");
  expect(region).not.toBeNull();
  return region!.textContent!.replace(/[⁨⁩]/g, "");
};

test("over the question it says the question, not Listening", async () => {
  await ask();
  expect(said()).toBe("Record this Zoom meeting?");
});

test("the app's name stays isolated, as on the card", async () => {
  await ask();
  const region = host.querySelector(".wo-stack > .wo-sr-only[role=status]")!;
  expect(region.textContent).toContain(String.fromCharCode(0x2068) + "Zoom" + String.fromCharCode(0x2069));
});

test("set to Always but asking: the same question", async () => {
  await ask({ always_held: true });
  expect(said()).toBe("Record this Zoom meeting?");
});

test("while the recording starts it says it is starting", async () => {
  h.hang = "call_record";
  await ask();
  await click("call-record");
  expect(said()).toBe("Starting the recording.");
});

test("once it records it says so", async () => {
  await ask();
  await click("call-record");
  expect(said()).toBe("Recording this Zoom meeting.");
});

test("a failed start is the alert's to say: the region is empty, and never Listening", async () => {
  h.fail = "call_record";
  await ask();
  await click("call-record");
  expect(host.querySelector('[data-testid="overlay-call-failed"]')?.getAttribute("role")).toBe("alert");
  expect(said()).toBe("");
});

test("a dictation still says Listening", async () => {
  await send({ type: "Show", placement: "centered" });
  expect(said()).toBe("Listening…");
});
