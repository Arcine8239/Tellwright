// @vitest-environment happy-dom
// d204 (vb-d197a-M1): Shift+Esc or the overlay's Stop all says "Stopping agent jobs…" at once, with
// only Close; it says stopped (the count) only once the jobs really stopped, and a failed stop shows
// the error card.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  commands: [] as string[],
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
        h.commands.push(name);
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
vi.mock("@tauri-apps/api/core", () => ({
  invoke: () => Promise.resolve(null),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: () => Promise.resolve(),
}));
vi.mock("@/ipc", () => ({
  ipc: {
    settings: {
      getKeybinds: () => Promise.resolve({ status: "ok", data: [] }),
    },
  },
}));

import Overlay from "./Overlay";

// The en copy (d204); read by name so the test fails on its assertion before the key exists.
const STOPPING = "Stopping agent jobs…";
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
  h.commands = [];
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
const take = [{ type: "AgentStart" }, { type: "AgentText", text: "never mind" }];
const status = () => host.querySelector('[role="status"]')?.textContent ?? "";
const buttons = () => Array.from(host.querySelectorAll("button"), (b) => b.textContent?.trim() ?? "");

test("the en copy is Stopping agent jobs…", () => {
  expect((en.overlay as Record<string, unknown>).stopping).toBe(STOPPING);
});

test("AgentStopping shows Stopping agent jobs… at once, with only Close, and says it politely", () => {
  fire(...take, { type: "AgentStopping" });
  expect(host.querySelector('[data-view="agent"]')).not.toBeNull();
  expect(host.textContent).toContain(STOPPING);
  // Only Close: no Stop all, no live take, no Send or Enter hints.
  expect(buttons()).toEqual([en.overlay.close]);
  expect(host.textContent).not.toContain(en.overlay.stopAll);
  expect(host.textContent).not.toContain("never mind");
  expect(host.textContent).not.toContain(en.overlay.send);
  expect(host.querySelector('[data-testid="overlay-agent"]')).toBeNull();
  expect(status()).toBe(STOPPING);
  // The overlay is click-through except where it reports: Close must be in that area.
  const close = host.querySelector("button")!;
  expect(close.hasAttribute("data-interactive")).toBe(true);
});

test("Close does what Esc does in the agent view: cancel", async () => {
  fire(...take, { type: "AgentStopping" });
  const close = Array.from(host.querySelectorAll("button")).find((b) => b.textContent?.trim() === en.overlay.close);
  expect(close).toBeDefined();
  await act(async () => close!.click());
  expect(h.commands).toContain("cancel");
});

test("AgentStopped then shows the count, not Stopping", () => {
  fire(...take, { type: "AgentStopping" });
  expect(host.textContent).toContain(STOPPING);
  fire({ type: "AgentStopped", stopped: 3 });
  const count = i18n.t("overlay.stopped", { count: 3 });
  expect(host.textContent).toContain(count);
  expect(host.textContent).not.toContain(STOPPING);
  expect(status()).toBe(count);
  expect(buttons()).toEqual([]);
});

test("a failed stop shows the error card, not Stopping", () => {
  fire(...take, { type: "AgentStopping" });
  expect(host.textContent).toContain(STOPPING);
  fire({ type: "Error", message: "The agent jobs weren't stopped: busy" });
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(host.textContent).not.toContain(STOPPING);
});

test("a new take after Stopping listens again", () => {
  fire(...take, { type: "AgentStopping" });
  expect(host.textContent).toContain(STOPPING);
  fire({ type: "AgentStart" });
  expect(host.textContent).not.toContain(STOPPING);
  expect(host.querySelector('[data-testid="overlay-agent"]')).not.toBeNull();
  expect(host.textContent).toContain(en.overlay.stopAll);
});
