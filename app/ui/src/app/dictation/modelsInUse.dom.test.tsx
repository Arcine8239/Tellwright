// @vitest-environment happy-dom
// orch16-models-empty (orchestrator, on the installed #16; Medium for #17): Settings › Models showed only
// "No models match these filters" with no filter on, so nobody could tell missing models from a broken
// page. In #17 that page is gone (vc-hunt-H2, d149) and Dictation › Models is where the models in use
// are shown: every row is drawn whatever is on disk, and a missing file says so by name. Its own file,
// with Models.dom.test.tsx's harness, so other branches' tests there merge without touching these.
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
import { parseMainSection } from "@/app/mainSection";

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

const OLD_EMPTY_TEXT = /No models match/i;

test("orch16: the models in use are listed by role and by file, never as an empty filtered table", async () => {
  h.info = {
    ...base,
    dictation_model: role({ state: "Ready" }),
    meeting_model: role({ state: "Unloaded" }, { model: "qwen3-8b-Q4_K_M.gguf" }),
  };
  await render();
  expect(card(M.speech)).toBeTruthy();
  expect(card(M.dictationModel)!.textContent).toContain("gemma-4-e4b-it-Q4_K_M.gguf");
  expect(card(M.meetingModel)!.textContent).toContain("qwen3-8b-Q4_K_M.gguf");
  expect(host.textContent).not.toMatch(OLD_EMPTY_TEXT);
});

test("orch16: with no model files on disk every row still shows, each saying it isn't downloaded", async () => {
  h.info = {
    ...base,
    speech_present: false,
    writer_present: false,
    speech_loaded: false,
    writer_loaded: false,
    dictation_model: role({ state: "Unloaded" }, { present: false }),
    meeting_model: role({ state: "Unloaded" }, { present: false }),
  };
  await render();
  for (const title of [M.speech, M.dictationModel, M.meetingModel]) {
    expect(card(title)?.textContent, title).toContain(M.missing);
  }
  expect(host.textContent).not.toMatch(OLD_EMPTY_TEXT);
});

test("orch16: a Models link from the tray or a notice opens this page; nothing opens a Settings › Models", () => {
  expect(parseMainSection("dictation/models")).toEqual({ section: "dictation", page: "models" });
  expect(parseMainSection("models")).toBeNull();
  expect(parseMainSection("settings/models")).toBeNull();
  expect(JSON.stringify(en)).not.toMatch(OLD_EMPTY_TEXT);
});
