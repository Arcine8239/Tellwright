// @vitest-environment happy-dom
// Settings > Models says the same as first run: writing that runs elsewhere needs no model here and
// none is called missing for it. Speech always runs on this PC.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ info: null as unknown, config: null as unknown }));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string) => {
    if (cmd === "models_info") return h.info;
    if (cmd === "get_ai_config") return h.config;
    if (cmd === "work_mode_get") return true;
    if (cmd === "work_mode_idle_get") return "30";
    throw `command ${cmd} not found`;
  },
}));
vi.mock("@/bindings", () => ({
  commands: { getAppSettings: async () => ({ status: "ok", data: { autostart_enabled: false } }) },
}));
vi.mock("./NotesFolder", () => ({ NotesFolder: () => null }));

import { Models } from "./Models";

const M = en.dictationSettings.models;
const builtin = { source: "builtin", provider: "", api: "openai", base_url: "", model: "", gguf_path: null, context_tokens: null, price: null, allow_http: false };
const ALL = ["live_speech", "final_speech", "writing", "rulesheet", "meeting_speech", "meeting_summary", "agent"];
/** Every feature built in but the ones named; a server on this PC is still "local" to the core. */
const config = (away: Record<string, "online" | "local_server" | "off"> = {}) => ({
  providers: [],
  features: ALL.map((feature) => {
    const source = away[feature] ?? "builtin";
    const name = source === "online" ? "OpenAI" : source === "local_server" ? "Ollama" : "Built-in model";
    return {
      feature,
      choice: { ...builtin, source },
      sources: ["builtin", "local_server", "online"],
      state: "ready",
      has_key: false,
      key_from_env: false,
      not_tested: false,
      runs_on: { local: source !== "online", name },
    };
  }),
});
const role = (present: boolean) => ({ model: "gemma-4-e4b-it-Q4_K_M.gguf", present, ctx_size: 8192, need_bytes: 6 * 1024 ** 3, shared: false, status: { state: "Unloaded" } });
const info = (there: boolean, more: Record<string, unknown> = {}) => ({
  speech_present: there,
  writer_present: there,
  speech_loaded: false,
  writer_loaded: false,
  ctx_size: 8192,
  need_bytes: 6 * 1024 ** 3,
  used_bytes: null,
  budget_bytes: null,
  dictation_model: role(there),
  meeting_model: role(there),
  final_pass_present: there,
  meeting_speech_present: there,
  ...more,
});

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false }, react: { useSuspense: false } });
});
beforeEach(() => {
  h.info = info(false);
  h.config = config();
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const render = async () => {
  root = createRoot(host);
  await act(async () => root!.render(<Models />));
  await act(async () => void (await new Promise((r) => setTimeout(r, 0))));
};
const card = (title: string) => [...host.querySelectorAll("section")].find((s) => s.querySelector("h3")?.textContent === title);
const ONLINE = { writing: "online", rulesheet: "online", meeting_summary: "online" } as const;
const SPEECH = [M.speech, M.finalPass, M.meetingSpeech];
const WRITING = [M.dictationModel, M.meetingModel];

test("no writing model is called missing for writing done online; speech still is", async () => {
  h.config = config(ONLINE);
  await render();
  for (const title of WRITING) {
    const text = card(title)!.textContent!;
    expect(text, title).not.toContain(M.missing);
    expect(text, title).toContain(M.runsAt.replace("{{name}}", "OpenAI"));
    expect(text, title).toContain(M.nothingToDownload);
  }
  for (const title of SPEECH) {
    const text = card(title)!.textContent!;
    expect(text, title).toContain(M.missing);
    expect(text, title).not.toContain(M.missingElsewhere);
  }
});

test("a server of your own counts as elsewhere", async () => {
  h.config = config({ writing: "local_server", rulesheet: "local_server", meeting_summary: "local_server" });
  await render();
  for (const title of WRITING) {
    expect(card(title)!.textContent, title).toContain(M.runsAt.replace("{{name}}", "Ollama"));
    expect(card(title)!.textContent, title).not.toContain(M.missing);
  }
});

test("a missing writing model says it can run elsewhere instead", async () => {
  await render();
  for (const title of WRITING) {
    expect(card(title)!.textContent, title).toContain(M.missing);
    expect(card(title)!.textContent, title).toContain(M.missingElsewhere);
  }
});

test("the meeting notes model is still needed while the weekly rulesheet uses it", async () => {
  h.config = config({ meeting_summary: "online" });
  await render();
  expect(card(M.meetingModel)!.textContent).toContain(M.missing);
});

test("live words off is said on the speech card, not called missing", async () => {
  h.config = config({ live_speech: "off" });
  await render();
  expect(card(M.speech)!.textContent).toContain(M.liveOff);
  expect(card(M.speech)!.textContent).not.toContain(M.missing);
});
