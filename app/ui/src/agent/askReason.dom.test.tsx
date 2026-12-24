// @vitest-environment happy-dom
// Every ask shows its kind and its reason without a click.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import type { RequestRow } from "@/bindings";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {}, emit: async () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@/bindings", () => ({
  commands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  events: { agent: { listen: async () => () => {} } },
}));

import { Request } from "./Panel";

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
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const base = { id: "a", job: "J1", tool: "mcp__browseros__click", summary: "Click Send", created_at: "2026-12-04T09:00:00Z", stale: false };
const card = async (extra: Record<string, unknown>) => {
  const row = { ...base, ...extra } as unknown as RequestRow;
  await act(async () => root.render(<Request key={JSON.stringify(extra)} row={row} wake={null} onDecided={() => {}} />));
  return el;
};
const shownReason = () => el.querySelector(".agent-request__why, .cs-why")?.textContent ?? "";

const KINDS: [string, Record<string, unknown>][] = [
  ["a click with its rule", { rule: "sends_to_people" }],
  ["a click with no rule recorded", {}],
  ["a rule this UI doesn't know", { rule: "brand_new_rule" }],
  ["a page script", { tool: "mcp__browseros__evaluate_script", action: "script", code: "x()", rule: null }],
  ["a repeating job", { tool: "mcp__whisper__schedule_job", rule: "repeating_job" }],
  ["a risky element", { element: { role: "button", name: "Pay" }, page: { title: "Shop", url: "https://shop.example/" }, risky: true }],
  ["a Save", { tool: "save_table", save: { kind: "csv", path: "C:\\a.csv", rows: 1, columns: 1, bytes: 10, guarded_cells: 0, replaces: false, synced: false } }],
];

test.each(KINDS)("%s shows a reason before any click", async (_name, extra) => {
  await card(extra);
  expect(shownReason()).toMatch(/^Asks because /);
});
