// @vitest-environment happy-dom
// A draft shows once, through the real subscribe path: the generated events.overlay, @tauri-apps/api's
// listen and unlisten, and a core that drops a handler when told to. StrictMode mounts the effect twice.
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));
vi.mock("@/ipc", () => ({
  ipc: {
    settings: { getKeybinds: () => Promise.resolve({ status: "ok", data: [] }) },
    dictation: new Proxy({}, { get: () => () => Promise.resolve({ status: "ok", data: null }) }),
  },
}));

import Overlay from "./Overlay";

type Listener = { event: string; handler: number };
const callbacks = new Map<number, (e: unknown) => void>();
const listeners = new Map<number, Listener>();
let next = 1;
Object.assign(window, {
  __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
  __TAURI_INTERNALS__: {
    metadata: { currentWindow: { label: "overlay" }, currentWebview: { label: "overlay" } },
    transformCallback: (cb: (e: unknown) => void) => {
      const id = next++;
      callbacks.set(id, cb);
      return id;
    },
    unregisterCallback: (id: number) => callbacks.delete(id),
    invoke: async (cmd: string, args: { event: string; handler: number; eventId: number }) => {
      if (cmd === "plugin:event|listen") {
        const id = next++;
        listeners.set(id, { event: args.event, handler: args.handler });
        return id;
      }
      if (cmd === "plugin:event|unlisten") listeners.delete(args.eventId);
      return null;
    },
  },
});

const overlayListeners = () => [...listeners].filter(([, l]) => l.event === "overlay");
const settle = () => act(async () => void (await new Promise((done) => setTimeout(done, 0))));
const emit = (payload: unknown) =>
  act(async () => {
    for (const [id, l] of overlayListeners()) callbacks.get(l.handler)?.({ event: "overlay", id, payload });
  });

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
afterEach(async () => {
  act(() => root?.unmount());
  root = null;
  await settle();
  document.body.innerHTML = "";
});

test.each([
  ["on", true],
  ["off", false],
])("one subscription and the draft once, StrictMode %s", async (_name, strict) => {
  const host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(strict ? <StrictMode><Overlay /></StrictMode> : <Overlay />));
  await settle();
  expect(overlayListeners()).toHaveLength(1);
  await emit({ type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } });
  await emit({ type: "DraftChunk", text: "Dear Ms Lee," });
  await emit({ type: "DraftDone", missing: [] });
  expect(host.textContent!.split("Dear Ms Lee,")).toHaveLength(2);
});
