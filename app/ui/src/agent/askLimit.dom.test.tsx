// @vitest-environment happy-dom
// d194: one job limit, 16,000 characters, for typed jobs as for spoken ones. The ask box sends a job
// exactly at the limit; one over it is not sent, says the limit, and keeps the words in the box.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  impl: {} as Record<string, (...a: unknown[]) => Promise<unknown>>,
  sent: [] as string[],
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@/bindings", () => ({
  commands: new Proxy(
    {},
    { get: (_t, name: string) => h.impl[name] ?? (async () => ({ status: "ok", data: null })) },
  ),
  events: { agent: { listen: async () => () => {} } },
}));
vi.mock("./agentKey", () => ({ useAgentKey: () => null }));

import { AgentPanel } from "./Panel";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

let root: Root;
let el: HTMLDivElement;
beforeEach(() => {
  h.sent = [];
  h.impl = {
    agentState: async () => ({ status: "ok", data: { state: "idle", badge: 0, detail: null } }),
    agentJobSend: async (text: unknown) => {
      h.sent.push(String(text));
      return { status: "ok", data: null };
    },
  };
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));
const input = () => el.querySelector<HTMLInputElement>(`input[aria-label="${en.agent.ask.label}"]`)!;
async function ask(text: string) {
  await act(async () => root.render(<AgentPanel />));
  await settle();
  const box = input();
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => box.form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
  await settle();
}
const alerts = () => [...el.querySelectorAll('[role="alert"]')].map((a) => a.textContent ?? "");

test("a typed job exactly at the limit is sent", async () => {
  const text = "a".repeat(16_000);
  await ask(text);
  expect(h.sent).toEqual([text]);
});

test("a typed job over the limit is not sent, says the limit and keeps the words", async () => {
  const text = "a".repeat(16_001);
  await ask(text);
  expect(h.sent).toEqual([]);
  expect(alerts().some((a) => a.includes("16,000"))).toBe(true);
  expect(input().value).toBe(text);
});
