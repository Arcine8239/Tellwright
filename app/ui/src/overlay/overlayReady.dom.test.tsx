// @vitest-environment happy-dom
// t6-21: the core holds a new overlay page's events (the work prompt among them) until the page says
// overlay_ready, so the page must say it once its overlay listener is in place, never before. Rendered
// here without StrictMode, as the production build runs: exactly one call. (In `vite dev`, StrictMode
// mounts the effect twice, so the e2e sees two; both come after a listener is registered.)
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ log: [] as string[] }));

vi.mock("./events", () => ({
  events: {
    overlay: {
      listen: () => {
        h.log.push("listen");
        // The core answers the listen a moment later; only then is the page really listening.
        return new Promise((resolve) =>
          setTimeout(() => {
            h.log.push("listening");
            resolve(() => {});
          }, 10),
        );
      },
    },
  },
  overlayCommands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@/bindings", () => ({
  commands: {
    overlayReady: async () => {
      h.log.push("ready");
      return { status: "ok", data: null };
    },
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}), emit: () => Promise.resolve() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: () => Promise.resolve(null) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));
vi.mock("@/ipc", () => ({
  ipc: { settings: { getKeybinds: () => Promise.resolve({ status: "ok", data: [] }) } },
}));

import Overlay from "./Overlay";

let root: Root | null = null;
let host: HTMLDivElement;
beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

test("says overlay_ready once, after its overlay listener is in place", async () => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<Overlay />));
  await act(async () => void (await new Promise((r) => setTimeout(r, 40))));
  expect(h.log).toEqual(["listen", "listening", "ready"]);
});
