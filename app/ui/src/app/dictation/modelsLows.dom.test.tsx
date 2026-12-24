// @vitest-environment happy-dom
// CL's UI audit Lows on Dictation › Models: M1 (a failed models_info left the cards saying "Loads in
// work mode") and M3 (the outline skipped from h1 to h3). modelsInUse.dom.test.tsx's harness.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  info: null as unknown,
  reads: 0,
  workModeSet: [] as unknown[],
  workMode: true,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args?: unknown) => {
    if (cmd === "models_info") {
      h.reads++;
      return typeof h.info === "function"
        ? (h.info as () => unknown)()
        : h.info;
    }
    if (cmd === "work_mode_set") {
      h.workModeSet.push(args);
      return null;
    }
    if (cmd === "work_mode_get") return h.workMode;
    if (cmd === "work_mode_idle_get") return "30";
    throw `command ${cmd} not found`;
  },
}));
vi.mock("@/bindings", () => ({
  commands: {
    getAppSettings: async () => ({
      status: "ok",
      data: { autostart_enabled: false },
    }),
  },
}));
vi.mock("./NotesFolder", () => ({ NotesFolder: () => null }));

import { Models } from "./Models";

const M = en.dictationSettings.models;
type State =
  | { state: "Unloaded" | "Loading" | "Ready" }
  | { state: "Failed"; reason: string };
const role = (status: State, over: Record<string, unknown> = {}) => ({
  model: "gemma-4-e4b-it-Q4_K_M.gguf",
  present: true,
  ctx_size: 8192,
  need_bytes: 6 * 1024 ** 3,
  shared: false,
  status,
  ...over,
});
const base = {
  speech_present: true,
  writer_present: true,
  speech_loaded: true,
  writer_loaded: true,
  ctx_size: 8192,
  need_bytes: 6 * 1024 ** 3,
  used_bytes: null,
  budget_bytes: null,
};

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
beforeEach(() => {
  h.info = null;
  h.reads = 0;
  h.workModeSet = [];
  h.workMode = true;
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  vi.useRealTimers();
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const render = async () => {
  root = createRoot(host);
  await act(async () => root!.render(<Models />));
};
const card = (title: string) =>
  [...host.querySelectorAll("section")].find(
    (s) => s.querySelector("h3")?.textContent === title,
  );

test("cl-audit-M1: a failed models check claims no state on any card", async () => {
  h.info = () => {
    throw "engine not answering";
  };
  await render();
  expect(host.textContent).toContain(M.notChecked);
  expect(host.textContent).not.toContain(M.inWorkMode);
});

test("cl-audit-M3: the model cards sit under an h2", async () => {
  await render();
  const levels = Array.from(host.querySelectorAll("h1, h2, h3")).map((e) => e.tagName);
  expect(levels.indexOf("H2")).toBeLessThan(levels.indexOf("H3"));
  expect(levels.indexOf("H2")).toBeGreaterThan(-1);
});
