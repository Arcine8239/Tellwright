// @vitest-environment happy-dom
// First run without the writing model: a choice of where writing runs, not a fault. Nothing is set
// before the yes, speech stays on this PC, and no model is called missing for writing done elsewhere.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import type { AiChoice, AiConfig, AiFeature } from "@/components/settings/ai/contract";

const h = vi.hoisted(() => ({
  calls: [] as unknown[][],
  cmds: {} as Record<string, unknown>,
  config: null as unknown,
  changed: [] as (() => void)[],
  testError: null as unknown,
  saveError: null as unknown,
  hold: undefined as Promise<void> | undefined,
  /** The sets a download was asked about, and where its reports go. */
  planned: [] as string[],
  report: undefined as ((d: unknown) => void) | undefined,
  checks: 0,
  /** What the core says the PC can take, and when it says it. */
  enough: {} as { memory_enough?: boolean; space_enough?: boolean },
  holdPlan: undefined as Promise<void> | undefined,
  /** What the plan says of a download already going. */
  download: undefined as Record<string, unknown> | undefined,
}));
vi.mock("@/components/settings/ai/download", () => ({
  downloadApi: {
    plan: async (set: string) => {
      h.planned.push(set);
      await h.holdPlan;
      return {
        ...h.enough,
        set, total_bytes: 10.45e9, left_bytes: set === "full" ? 8.6e9 : 1.84e9, need_bytes: 9e9, free_bytes: 100e9,
        folder: "Whisper-models", models: [],
        download: h.download ?? { set: null, state: "idle", reason: null, done_bytes: 0, total_bytes: 0 },
      };
    },
    start: async () => {},
    pause: async () => void h.calls.push(["pause"]),
    onChanged: async (f: (d: unknown) => void) => ((h.report = f), () => {}),
  },
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => null }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => h.config }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/bindings", () => ({
  commands: h.cmds,
  events: { overlay: { listen: async () => () => {} }, noticesChanged: { listen: async () => () => {} } },
}));
vi.mock("@/hooks/useSettings", () => ({ useSettings: () => ({ getSetting: () => undefined, updateSetting: async () => {} }) }));
vi.mock("@/components/settings/ai/api", async (actual) => {
  const real = await actual<typeof import("@/components/settings/ai/api")>();
  /** The core, as far as this page sees it: a saved choice is in the next read. */
  const save = (feature: string, choice: AiChoice) => {
    const c = h.config as AiConfig;
    h.config = {
      ...c,
      features: c.features.map((i) =>
        i.feature !== feature
          ? i
          : { ...i, choice, runs_on: { local: false, name: c.providers.find((p) => p.id === choice.provider && p.source === choice.source)?.name ?? "" } },
      ),
    };
    h.changed.forEach((f) => f());
  };
  const note = (name: string, result: (...args: never[]) => unknown = () => null) =>
    async (...args: unknown[]) => {
      h.calls.push([name, ...args]);
      return (result as (...a: unknown[]) => unknown)(...args);
    };
  return {
    toAiError: real.toAiError,
    aiApi: {
      getConfig: async () => h.config,
      setFeature: note("setFeature", save as never),
      // The core saves the three together, or none.
      setWriting: note("setWriting", (async (choice: AiChoice) => {
        await h.hold;
        if (h.saveError) throw h.saveError;
        for (const f of ["writing", "rulesheet", "meeting_summary"]) save(f, choice);
        return h.config;
      }) as never),
      setKey: note("setKey"),
      copyKey: note("copyKey"),
      clearKey: note("clearKey"),
      listModels: note("listModels", () => []),
      test: note("test", () => {
        if (h.testError) throw h.testError;
        return { ms: 5, sample: "hello" };
      }),
      onChanged: async (f: () => void) => (h.changed.push(f), () => {}),
    },
  };
});

import { AgentStep, DoneStep, ModelsStep } from "./screens";

const P = en.firstrun.place;
const M = en.firstrun.models;
const A = en.aiModels;

const builtin: AiChoice = {
  source: "builtin",
  provider: "",
  api: "openai",
  base_url: "",
  model: "",
  gguf_path: null,
  context_tokens: null,
  price: null,
  allow_http: false,
};
const FEATURES: AiFeature[] = ["live_speech", "final_speech", "writing", "rulesheet", "meeting_speech", "meeting_summary", "agent"];
const provider = (id: string, name: string, source: "online" | "local_server", speech: boolean, base_url: string, api: "openai" | "anthropic" = "openai") => ({
  id, name, source, api, base_url, text: true, speech, needs_key: source === "online", can_list_models: true,
});
const PROVIDERS = [
  provider("openai", "OpenAI", "online", true, "https://api.openai.com/v1"),
  provider("anthropic", "Anthropic", "online", false, "https://api.anthropic.com/v1", "anthropic"),
  provider("ollama", "Ollama", "local_server", false, "http://localhost:11434/v1"),
];
const config = (choices: Partial<Record<AiFeature, AiChoice>> = {}): AiConfig => ({
  providers: PROVIDERS,
  features: FEATURES.map((feature) => {
    const choice = choices[feature] ?? builtin;
    const at = PROVIDERS.find((p) => p.id === choice.provider && p.source === choice.source);
    return {
      feature,
      choice,
      sources: feature === "live_speech" ? ["builtin", "off"] : ["builtin", "local_server", "online"],
      state: "ready",
      has_key: false,
      key_from_env: false,
      not_tested: false,
      // A server on this PC is "local" to the core, and still needs none of Tellwright's models.
      runs_on: { local: !at || at.base_url.includes("localhost"), name: at?.name ?? "" },
    };
  }),
});
const at = (source: "online" | "local_server", id: string, api: "openai" | "anthropic" = "openai"): AiChoice => ({
  ...builtin, source, provider: id, api, model: "some-model",
});

/** The speech models are there and the writing model is as said, unless `more` says otherwise. */
const presence = (writer: boolean, more: Record<string, unknown> = {}) => async () => ({
  status: "ok",
  data: { speech_present: true, writer_present: writer, final_pass_present: true, meeting_speech_present: true, ...more },
});

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});

let root: Root;
let host: HTMLElement;
beforeEach(() => {
  h.calls = [];
  h.changed = [];
  h.testError = null;
  h.saveError = null;
  h.hold = undefined;
  h.planned = [];
  h.report = undefined;
  h.checks = 0;
  h.enough = {};
  h.holdPlan = undefined;
  h.download = undefined;
  h.config = config();
  h.cmds.modelsInfo = presence(false);
  // What the last step also asks.
  h.cmds.getAvailableMicrophones = async () => ({ status: "ok", data: [] });
  h.cmds.getSelectedMicrophone = async () => ({ status: "ok", data: "default" });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  document.body.innerHTML = "";
});

// happy-dom looks a datalist up by "datalist#<id>", which fails on React's ":r0:" ids.
Object.defineProperty(HTMLInputElement.prototype, "list", { configurable: true, get: () => null });

const flush = () => act(async () => void (await new Promise((r) => setTimeout(r, 0))));
const mount = async () => {
  await act(async () => root.render(<ModelsStep next={() => {}} back={() => {}} />));
  await flush();
};
const text = () => document.body.textContent ?? "";
const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]');
const press = async (el: Element | null | undefined) => {
  if (!el) throw new Error(`nothing to press in: ${text()}`);
  await act(async () => (el as HTMLElement).click());
  await flush();
};
const button = (name: string, within: ParentNode = document) =>
  [...within.querySelectorAll("button")].find((b) => b.textContent === name);
const row = (place: "pc" | "server" | "online") => document.querySelector<HTMLElement>(`[data-testid="fr-place-${place}"]`);
const choose = (place: "pc" | "server" | "online") => press(row(place));
const downloadButton = (size: string) => button(en.aiModels.download.start.replace("{{size}}", size));
const FULL = "8.6 GB";
const SPEECH_ONLY = "1.8 GB";
const fieldOf = (input: string) => document.querySelector(`[role="dialog"] ${input}`)!.closest(".w-field")!;
const typeInto = (input: string, value: string) =>
  act(async () => {
    const field = document.querySelector<HTMLInputElement>(`[role="dialog"] ${input}`)!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
/** What was set: the one call's [source, yes]. */
const sets = () => h.calls.filter((c) => c[0] === "setWriting").map((c) => [(c[1] as AiChoice).source, c[2]]);
const names = () => h.calls.map((c) => c[0]);
const said = (s: string, name: string) => s.replace("{{name}}", name);
const sends = (feature: keyof typeof A.sends) => A.sends[feature].replace("{{name}}", "OpenAI").replace("{{host}}", "https://api.openai.com");
const nameModel = (value: string) =>
  act(async () => {
    const field = document.querySelector<HTMLInputElement>('[role="dialog"] input[list]')!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
/** Online, up to the question: a model and the panel's Save. */
const askOnline = async () => {
  await choose("online");
  await nameModel("some-model");
  await press(button(A.save, dialog()!));
};
const consent = () => document.querySelector(`[role="group"][aria-label="${A.consentLabel}"]`);

describe("The writing model missing on a first run", () => {
  it("offers three short places, each with its line and its cost, and no details before one is picked", async () => {
    await mount();
    expect(document.querySelector("h1")?.textContent).toBe(P.title);
    expect(text()).toContain(P.lede);
    for (const [place, words] of [
      // Not preselected here (the plan says nothing about room), so This PC says its size.
      ["pc", [P.pcTitle, P.pcBody, P.pcCost.replace("{{size}}", FULL)]],
      ["server", [P.serverTitle, P.serverCost]],
      ["online", [P.onlineTitle, P.onlineCost]],
    ] as const) {
      for (const w of words) expect(row(place)?.textContent).toContain(w);
    }
    expect(document.querySelector("code")).toBeNull();
    expect(text()).not.toContain(P.pcModel);
    expect(text()).not.toContain("published benchmarks");
    expect(text()).not.toContain(M.titleMissing);
    expect(sets()).toEqual([]);
  });

  it("This PC, picked: the two writing models and the download of the full set", async () => {
    await mount();
    expect(downloadButton(FULL)).toBeUndefined();
    await choose("pc");
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("true");
    expect(text()).toContain(P.pcModel);
    expect(downloadButton(FULL)).toBeTruthy();
    // No command to type any more.
    expect(document.querySelector("code")).toBeNull();
  });

  it("only the picked place shows its details", async () => {
    await mount();
    await choose("pc");
    await choose("online");
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("false");
    expect(downloadButton(FULL)).toBeUndefined();
  });

  it("one size on the page: the row says it while closed, the button once it is open", async () => {
    await mount();
    const cost = P.pcCost.replace("{{size}}", FULL);
    expect(row("pc")?.textContent).toContain(cost);
    await choose("pc");
    expect(row("pc")?.textContent).not.toContain(cost);
    expect(downloadButton(FULL)).toBeTruthy();
    expect(text().split(FULL)).toHaveLength(2);
  });

  it("the model talk is one line; the rest, the licences and the folder are behind More about the models", async () => {
    await mount();
    await choose("pc");
    const more = document.querySelector<HTMLDetailsElement>(".fr-place-details details")!;
    expect(more.open).toBe(false);
    expect(more.querySelector("summary")?.textContent).toBe(A.download.more);
    expect(more.textContent).toContain(P.pcModelMore);
    expect(more.textContent).toContain(A.download.licences);
    expect(more.textContent).toContain(A.download.folder.replace("{{folder}}", ""));
    expect(more.textContent).not.toContain(P.pcModel);
    expect(more.contains(downloadButton(FULL)!)).toBe(false);
    expect(P.pcModel).toBe("Two writing models: a small one tidies dictation, Gemma 4 E4B writes summaries. Weaker models make more mistakes.");
  });

  it("the page's intro is one sentence", async () => {
    for (const lede of [P.lede, M.ledeUnchecked, M.ledeUncheckedAway]) expect(lede.match(/[.?!](\s|$)/g)).toHaveLength(1);
  });

  it("a model never had is said to be not here yet, not gone", async () => {
    for (const words of [M.finalPassMissing, M.meetingSpeechMissing]) {
      expect(words).toContain("Until it's here");
      expect(words).not.toContain("back");
    }
  });

  it("the panel is titled for all three it saves, not for drafts alone", async () => {
    await mount();
    await choose("online");
    expect(dialog()?.textContent).toContain(A.whereWriting);
    expect(dialog()?.textContent).toContain(A.whereWritingAbout);
    expect(dialog()?.textContent).not.toContain(A.feature.writing.about);
  });

  it("Online: the panel opens on an online service and sets nothing by itself", async () => {
    await mount();
    await choose("online");
    expect(dialog()?.textContent).toContain(A.provider);
    expect(dialog()?.textContent).toContain("OpenAI");
    expect(h.calls).toEqual([]);
  });

  it("with no model named there is no Save: writing couldn't run there", async () => {
    await mount();
    await choose("server");
    expect((button(A.save, dialog()!) as HTMLButtonElement).disabled).toBe(true);
    await nameModel("some-model");
    expect((button(A.save, dialog()!) as HTMLButtonElement).disabled).toBe(false);
  });

  it("Online: one question says what all three writing features send, and nothing is set before the yes", async () => {
    await mount();
    await askOnline();
    for (const f of ["writing", "rulesheet", "meeting_summary"] as const) expect(consent()?.textContent).toContain(sends(f));
    expect(h.calls).toEqual([]);
    await press(button(said(A.consentYes, "OpenAI")));
    // One call for all three, and no speech feature: speech always runs on this PC.
    expect(sets()).toEqual([["online", true]]);
    expect(names()).toEqual(["setWriting"]);
    expect(dialog()).toBeNull();
    expect(text()).toContain(said(P.done, "OpenAI"));
  });

  // One yes covers the three, so it is asked while any one of them hasn't been agreed to.
  it.each([
    ["writing is already online, the other two are not", { writing: at("online", "openai") }],
    ["the other two are already online, writing is not", { rulesheet: at("online", "openai"), meeting_summary: at("online", "openai") }],
  ])("Online: still asks when %s", async (_name, choices) => {
    h.config = config(choices);
    h.cmds.modelsInfo = presence(true);
    await mount();
    await press(button(P.otherWays));
    await askOnline();
    expect(consent()?.textContent).toContain(sends("rulesheet"));
    expect(h.calls).toEqual([]);
  });

  it("Online: going back from the question sets nothing", async () => {
    await mount();
    await askOnline();
    await press(button(A.back, dialog()!));
    expect(h.calls).toEqual([]);
    expect(text()).not.toContain(said(P.done, "OpenAI"));
  });

  it("Your own server: the three writing features go there at once, with nothing said to leave this PC", async () => {
    await mount();
    await choose("server");
    await nameModel("some-model");
    await press(button(A.save, dialog()!));
    expect(consent()).toBeNull();
    expect(sets()).toEqual([["local_server", false]]);
    expect(names()).toEqual(["setWriting"]);
    expect(dialog()).toBeNull();
  });

  it("a typed key is stored before the one save", async () => {
    await mount();
    await choose("online");
    await nameModel("some-model");
    const key = document.querySelector<HTMLInputElement>('[role="dialog"] input[type="password"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(key, "sk-test-not-a-real-key");
      key.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await press(button(A.save, dialog()!));
    expect(h.calls).toEqual([]);
    await press(button(said(A.consentYes, "OpenAI")));
    expect(names()).toEqual(["setKey", "setWriting"]);
  });

  // Writing has no key of its own for the core to hand on, so the call names the feature that has one.
  it("a key reused from another feature goes with the one save", async () => {
    const withKey = config({ agent: at("online", "openai") });
    withKey.features.find((f) => f.feature === "agent")!.has_key = true;
    h.config = withKey;
    await mount();
    await choose("online");
    await nameModel("some-model");
    await press(document.querySelector('[role="dialog"] .ai-check input'));
    await press(button(A.save, dialog()!));
    await press(button(said(A.consentYes, "OpenAI")));
    expect(names()).toEqual(["setWriting"]);
    expect(h.calls[0]![3]).toBe("agent");
  });

  it("a save that fails says nothing was changed, and can be tried again", async () => {
    h.saveError = { code: "key_store", detail: null };
    await mount();
    await askOnline();
    await press(button(said(A.consentYes, "OpenAI")));
    expect(dialog()?.textContent).toContain(A.nothingChanged);
    expect(text()).not.toContain(said(P.done, "OpenAI"));
    h.saveError = null;
    await press(button(said(A.consentYes, "OpenAI")));
    expect(dialog()).toBeNull();
    expect(text()).toContain(said(P.done, "OpenAI"));
  });

  it("a key the service refuses at Test is said under the key, with what to do, and isn't called saved", async () => {
    h.testError = { code: "bad_key", detail: null };
    await mount();
    await choose("online");
    await nameModel("some-model");
    await typeInto('input[type="password"]', "sk-test-not-a-real-key");
    await press(button(A.test, dialog()!));
    expect(fieldOf('input[type="password"]').textContent).toContain(`${A.error.bad_key} ${A.checkKey}`);
    expect(dialog()!.textContent!.split(A.error.bad_key).length).toBe(2);
    expect(dialog()?.textContent).not.toContain(A.keySaved);
    expect(dialog()!.querySelector('input[type="password"]')!.getAttribute("placeholder")).toBeNull();
    expect(sets()).toEqual([]);
  });

  it("a server that doesn't answer is said under the address, with what to ask", async () => {
    h.testError = { code: "unreachable", detail: null };
    await mount();
    await choose("server");
    await nameModel("some-model");
    await press(button(A.test, dialog()!));
    expect(fieldOf('input[placeholder^="http://localhost"]').textContent).toContain(`${A.error.unreachable} ${A.serverRunning}`);
    expect(dialog()!.textContent!.split(A.error.unreachable).length).toBe(2);
  });

  it("decide later: nothing is set, what drafts do until then is said, and the places come back on request", async () => {
    await mount();
    await press(button(P.later));
    expect(text()).toContain(P.laterNote);
    // No bordered boxes left standing above the model rows.
    expect(document.querySelector(".fr-card")).toBeNull();
    expect(document.querySelector('[data-testid="fr-place-pc"]')).toBeNull();
    expect(h.calls).toEqual([]);
    await press(button(P.otherWays));
    expect(document.querySelector('[data-testid="fr-place-online"]')).not.toBeNull();
  });
});

// "On this PC" is a pick like the others: once it shows as picked, nothing is written elsewhere.
describe("This PC, picked while some writing runs elsewhere", () => {
  const online = at("online", "openai");
  const allOnline = () => config({ writing: online, rulesheet: online, meeting_summary: online });
  const where = () => ["writing", "rulesheet", "meeting_summary"].map((f) => (h.config as AiConfig).features.find((i) => i.feature === f)!.choice.source);
  const HERE = ["builtin", "builtin", "builtin"];
  const backToTheStep = async () => {
    await act(async () => root.render(<ModelsStep key="again" next={() => {}} back={() => {}} />));
    await flush();
    await press(button(P.otherWays));
  };

  it("Online, then back and This PC: all three are built in again, in one call", async () => {
    await mount();
    await askOnline();
    await press(button(said(A.consentYes, "OpenAI")));
    await backToTheStep();
    h.calls = [];
    await choose("pc");
    // The plain built-in choice, nothing to agree to, and no key touched.
    expect(h.calls).toEqual([["setWriting", builtin, false]]);
    expect(where()).toEqual(HERE);
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("true");
    expect(downloadButton(FULL)).toBeTruthy();
  });

  it.each([
    ["only the summaries are online", { meeting_summary: online }],
    ["only the rulesheet is on your own server", { rulesheet: at("local_server", "ollama") }],
  ])("brings the rest back when %s", async (_name, choices) => {
    h.config = config(choices);
    await mount();
    await choose("pc");
    expect(sets()).toEqual([["builtin", false]]);
    expect(where()).toEqual(HERE);
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("true");
  });

  it("with all three already here, saves nothing", async () => {
    await mount();
    await choose("pc");
    expect(h.calls).toEqual([]);
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("true");
  });

  it("is not shown as picked until the save has worked, and saves once", async () => {
    let release = () => {};
    h.hold = new Promise<void>((r) => (release = r));
    h.config = allOnline();
    await mount();
    await press(button(P.otherWays));
    await choose("pc");
    await choose("pc");
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("false");
    expect(row("pc")?.hasAttribute("data-on")).toBe(false);
    expect(downloadButton(FULL)).toBeUndefined();
    expect(sets()).toHaveLength(1);
    await act(async () => release());
    await flush();
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("true");
  });

  it("a save that fails says where writing still runs, and can be tried again", async () => {
    h.saveError = { code: "key_store", detail: null };
    h.config = allOnline();
    await mount();
    await press(button(P.otherWays));
    await choose("pc");
    expect(document.querySelector('[role="alert"]')?.textContent).toBe(said(P.stillAt, "OpenAI"));
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("false");
    expect(row("pc")?.hasAttribute("data-on")).toBe(false);
    expect(downloadButton(FULL)).toBeUndefined();
    h.saveError = null;
    await choose("pc");
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(where()).toEqual(HERE);
  });

  it("Decide later is not offered while writing runs elsewhere: drafts would not go in as said", async () => {
    h.config = config({ writing: online });
    await mount();
    await press(button(P.otherWays));
    expect(row("pc")).not.toBeNull();
    expect(button(P.later)).toBeUndefined();
    expect(text()).not.toContain(P.laterNote);
  });
});

describe("Missing models are downloaded from here", () => {
  const online = at("online", "openai");
  const allOnline = () => config({ writing: online, rulesheet: online, meeting_summary: online });

  it("speech missing with writing elsewhere: the speech set alone is offered", async () => {
    h.config = allOnline();
    h.cmds.modelsInfo = presence(false, { speech_present: false });
    await mount();
    expect(text()).toContain(P.speechToo);
    expect(downloadButton(SPEECH_ONLY)).toBeTruthy();
    expect(h.planned).toEqual(["speech"]);
  });

  it("speech and writing missing: speech is offered until This PC, whose set holds it, is picked", async () => {
    h.cmds.modelsInfo = presence(false, { speech_present: false });
    await mount();
    expect(downloadButton(SPEECH_ONLY)).toBeTruthy();
    await choose("pc");
    expect(downloadButton(SPEECH_ONLY)).toBeUndefined();
    expect(text()).not.toContain(P.speechToo);
    expect(downloadButton(FULL)).toBeTruthy();
  });

  it("with speech here, nothing is offered before a place is picked", async () => {
    await mount();
    // The full set is asked about, to know whether this PC can take it; nothing is offered yet.
    expect(h.planned).not.toContain("speech");
    expect(downloadButton(FULL)).toBeUndefined();
    expect(downloadButton(SPEECH_ONLY)).toBeUndefined();
    expect(text()).not.toContain(P.speechToo);
  });

  it("when a download finishes the models are checked again", async () => {
    h.cmds.modelsInfo = async () => (h.checks++, presence(false)());
    await mount();
    await choose("pc");
    const before = h.checks;
    await act(async () => h.report!({ set: "full", state: "done", reason: null, done_bytes: 8.6e9, total_bytes: 8.6e9 }));
    await flush();
    expect(h.checks).toBeGreaterThan(before);
  });
});

describe("This PC is picked for them when it can take the writing models", () => {
  const takes = { memory_enough: true, space_enough: true };

  it("enough memory and space: This PC is open with its download, and nothing is saved", async () => {
    h.enough = takes;
    await mount();
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("true");
    expect(downloadButton(FULL)).toBeTruthy();
    expect(sets()).toEqual([]);
  });

  it.each([
    ["memory", { memory_enough: false, space_enough: true }],
    ["space", { memory_enough: true, space_enough: false }],
  ] as const)("too little %s: says so, picks nothing and offers speech only", async (short, enough) => {
    h.enough = enough;
    h.cmds.modelsInfo = presence(false, { speech_present: false });
    await mount();
    expect(text()).toContain(P.tooBig[short]);
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("false");
    expect(downloadButton(SPEECH_ONLY)).toBeTruthy();
    expect(downloadButton(FULL)).toBeUndefined();
  });

  it("what they chose before the answer came stays chosen", async () => {
    let answer = () => {};
    h.holdPlan = new Promise<void>((r) => (answer = r));
    h.enough = takes;
    await mount();
    await choose("online");
    answer();
    await flush();
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("false");
  });

  it("some writing already elsewhere: nothing is picked for them", async () => {
    h.enough = takes;
    h.config = config({ rulesheet: at("online", "openai") });
    await mount();
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("false");
  });

  it("with the choices unread, This PC can't be picked, so it never looks chosen unsaved", async () => {
    h.config = null;
    await mount();
    expect((row("pc") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("The agent's step", () => {
  it("offers the agent's program, which the installer doesn't carry", async () => {
    await act(async () => root.render(<AgentStep next={() => {}} back={() => {}} />));
    await flush();
    expect(h.planned).toEqual(["agent"]);
  });

  it("says the agent is AI and can be wrong", async () => {
    await act(async () => root.render(<AgentStep next={() => {}} back={() => {}} />));
    await flush();
    expect(text()).toContain(en.agent.aiNotice);
  });

  const anthropic: AiChoice = { ...builtin, source: "online", provider: "anthropic", api: "anthropic" };
  const agentStep = async (agent: AiChoice = anthropic, hasKey = false) => {
    const c = config({ agent });
    h.config = { ...c, features: c.features.map((i) => (i.feature === "agent" ? { ...i, has_key: hasKey } : i)) };
    await act(async () => root.render(<AgentStep next={() => {}} back={() => {}} />));
    await flush();
  };
  const keyField = () => document.querySelector<HTMLInputElement>('input[type="password"]');
  const typeKey = (value: string) =>
    act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(keyField(), value);
      keyField()!.dispatchEvent(new Event("input", { bubbles: true }));
    });
  const G = en.firstrun.agent;
  const keyCalls = () => h.calls.filter((c) => c[0] === "setKey" || c[0] === "setFeature");

  it("saves a pasted key for the agent at Anthropic, and says so", async () => {
    await agentStep();
    expect(keyField()?.getAttribute("autocomplete")).toBe("off");
    expect((button(G.save) as HTMLButtonElement).disabled).toBe(true);
    await typeKey("  sk-test-not-real  ");
    await press(button(G.save));
    expect(keyCalls()).toEqual([["setKey", "agent", anthropic, "sk-test-not-real", "https://api.anthropic.com/v1"]]);
    expect(text()).toContain(G.saved);
    // Saved: no field at all, and it comes back empty once the key is removed.
    expect(keyField()).toBeNull();
    expect(text()).not.toContain("sk-test-not-real");
    await press(button(en.aiModels.removeKey));
    expect(keyField()?.value).toBe("");
  });

  it("turns an agent that was off back on, after the key is saved", async () => {
    await agentStep({ ...builtin, source: "off" });
    await typeKey("sk-test-not-real");
    await press(button(G.save));
    expect(keyCalls().map((c) => c[0])).toEqual(["setKey", "setFeature"]);
    expect((keyCalls()[1][2] as AiChoice).provider).toBe("anthropic");
    expect((keyCalls()[1][2] as AiChoice).source).toBe("online");
  });

  it("leaves an agent set to the user's own server as it is: no key field", async () => {
    await agentStep(at("local_server", "ollama"));
    expect(keyField()).toBeNull();
    expect(text()).toContain(said(G.elsewhere, "Ollama"));
  });

  // AI models can give the Anthropic choice another address; a key pasted here would be bound to it.
  it.each([
    ["with no key", false],
    ["with a key saved for it", true],
  ])("takes no Anthropic key for an address that isn't Anthropic's, %s", async (_, hasKey) => {
    await agentStep({ ...anthropic, base_url: "https://proxy.example.net/anthropic" }, hasKey);
    expect(keyField()).toBeNull();
    expect(button(G.save)).toBeUndefined();
    expect(button(en.aiModels.removeKey)).toBeUndefined();
    expect(text()).toContain(said(G.elsewhere, "https://proxy.example.net"));
    expect(text()).not.toContain(G.cost);
    expect(button(en.firstrun.nav.skip)).toBeTruthy();
  });

  it("takes a key for Anthropic's own address written out", async () => {
    await agentStep({ ...anthropic, base_url: "https://api.anthropic.com" });
    expect(keyField()).not.toBeNull();
  });

  it("asks for first before things like these, not only these", () => {
    expect(G.lede).toContain("It asks first before things like sending to people, spending money");
  });

  it("says a key saved earlier is saved, asks for none, and offers to remove it", async () => {
    await agentStep(anthropic, true);
    expect(text()).toContain(G.saved);
    expect(keyField()).toBeNull();
    expect(button(en.firstrun.nav.skip)).toBeUndefined();
    // The core answers without the key once it is removed.
    h.config = config({ agent: anthropic });
    await press(button(en.aiModels.removeKey));
    expect(h.calls.filter((c) => c[0] === "clearKey")).toEqual([["clearKey", "agent"]]);
    expect(text()).not.toContain(G.saved);
    expect(keyField()).not.toBeNull();
  });

  it("says saving turns the agent on, and who is charged", async () => {
    await agentStep();
    expect(G.keyHint).toContain("Saving the key turns the agent on.");
    expect(text()).toContain(G.keyHint);
    expect(G.cost).toContain("Anthropic charges the account");
    expect(text()).toContain(G.cost);
    expect(button(en.firstrun.nav.skip)).toBeTruthy();
  });

  it.each([
    ["on", anthropic, "fromEnv"],
    ["off", { ...builtin, source: "off" } as AiChoice, "fromEnvOff"],
  ] as const)("asks for no key when the variable already holds one, the agent %s", async (_, agent, says) => {
    h.cmds.agentKeyPresent = async () => ({ status: "ok", data: true });
    await agentStep(agent);
    expect(text()).toContain(G[says]);
    expect(G[says]).toContain("WHISPER_ANTHROPIC_API_KEY");
    expect(keyField()).toBeNull();
    expect(button(en.firstrun.nav.skip)).toBeUndefined();
  });

  it("keeps the environment variable's steps behind Other ways", async () => {
    await agentStep();
    const other = [...document.querySelectorAll("details")].find((d) => d.querySelector("summary")?.textContent === G.otherWays)!;
    expect(other.open).toBe(false);
    expect(other.textContent).toContain("WHISPER_ANTHROPIC_API_KEY");
    expect(other.contains(keyField()!)).toBe(false);
  });

  it("opens with three short sentences, and keeps the dashboard warning further down", async () => {
    await agentStep();
    expect(G.lede.match(/[.?!](\s|$)/g)).toHaveLength(3);
    expect(G.lede).not.toContain("Dashboard");
    expect(G.dashboard).toContain("Dashboard block");
    expect(G.dashboard).toContain("can't be undone");
    expect(text().indexOf(G.dashboard)).toBeGreaterThan(text().indexOf(G.lede));
  });

  it("a saved key counts on the last step too", async () => {
    const c = config({ agent: anthropic });
    h.config = { ...c, features: c.features.map((i) => (i.feature === "agent" ? { ...i, has_key: true } : i)) };
    h.cmds.agentKeyPresent = async () => ({ status: "ok", data: false });
    await act(async () => root.render(<DoneStep next={() => {}} back={() => {}} onFinish={() => {}} saving={false} saveFailed={false} />));
    await flush();
    expect(text()).toContain(en.firstrun.done.agentFound);
  });
});

describe("What runs elsewhere, and what never does", () => {
  const online = at("online", "openai");
  const allOnline = config({ writing: online, rulesheet: online, meeting_summary: online });

  it("writing done online is never called missing, and no place has to be chosen", async () => {
    h.config = allOnline;
    await mount();
    expect(document.querySelector("h1")?.textContent).not.toBe(P.title);
    expect(document.querySelector('[data-testid="fr-place-pc"]')).toBeNull();
    for (const words of [M.titleMissing, M.writingMissing]) expect(text()).not.toContain(words);
    expect(text()).toContain(said(en.dictationSettings.models.runsAt, "OpenAI"));
  });

  it("a server on this PC counts as elsewhere", async () => {
    h.config = config({ writing: at("local_server", "ollama") });
    await mount();
    expect(document.querySelector('[data-testid="fr-place-pc"]')).toBeNull();
    expect(text()).not.toContain(M.writingMissing);
    expect(text()).toContain(said(en.dictationSettings.models.runsAt, "Ollama"));
  });

  it("a missing speech model is still a fault, wherever writing runs", async () => {
    h.config = allOnline;
    h.cmds.modelsInfo = presence(false, { speech_present: false });
    await mount();
    expect(document.querySelector("h1")?.textContent).toBe(M.titleMissing);
    expect(text()).toContain(M.speechMissing);
    expect(document.querySelector('[data-testid="fr-place-pc"]')).toBeNull();
  });

  it("live words off is said, not called missing", async () => {
    h.config = config({ live_speech: { ...builtin, source: "off" } });
    h.cmds.modelsInfo = presence(true, { speech_present: false });
    await mount();
    expect(text()).toContain(en.dictationSettings.models.liveOff);
    expect(text()).not.toContain(M.speechMissing);
    expect(document.querySelector("h1")?.textContent).toBe(M.title);
  });

  it("all models here: no choice is forced, and another place for writing is one button away", async () => {
    h.cmds.modelsInfo = presence(true);
    await mount();
    expect(document.querySelector("h1")?.textContent).toBe(M.title);
    expect(document.querySelector('[data-testid="fr-place-online"]')).toBeNull();
    await press(button(P.otherWays));
    expect(document.querySelector('[data-testid="fr-place-online"]')).not.toBeNull();
  });
});

describe("The last step, with writing done elsewhere", () => {
  it("says where writing runs and calls no writing model missing", async () => {
    h.config = config({ writing: at("online", "openai"), rulesheet: at("online", "openai"), meeting_summary: at("online", "openai") });
    h.cmds.modelsInfo = presence(true, { writer_present: null });
    await act(async () => root.render(<DoneStep next={() => {}} back={() => {}} onFinish={() => {}} saving={false} saveFailed={false} />));
    await flush();
    expect(text()).toContain(said(en.firstrun.done.modelsWritingAwayBody, "OpenAI"));
    expect(text()).not.toContain(en.firstrun.done.modelsWriterMissing);
    expect(text()).not.toContain(en.firstrun.done.modelsUnknown);
  });
});

// The layout itself is measured in the browser (e2e/firstRunPlace.spec.ts); these are the rules it rests on.
describe("The footer at the smallest window", () => {
  const css = readFileSync(join(__dirname, "firstrun.css"), "utf8");

  it("never wraps its buttons; the hint wraps beside them", () => {
    expect(css).not.toMatch(/\.fr-bar \{[^}]*flex-wrap: wrap/);
    expect(css).toMatch(/\.fr-bar > \.w-btn \{ flex: none; \}/);
    expect(css).toMatch(/\.fr-hint \{[^}]*min-width: 0;/);
  });
});

describe("The setup pages in a small window", () => {
  const css = readFileSync(join(__dirname, "firstrun.css"), "utf8");

  it("keeps the footer on screen when the step list gives way, the page scrolling above it", () => {
    expect(css).toMatch(/\.fr-stage \{[^}]*min-height: 0;/);
  });

  // "Try your first dictation" sat in a narrow column beside its long button.
  it("moves a row's button below its text rather than squeeze the text", () => {
    expect(css).toMatch(/\.fr-row:has\(> button\) \{ flex-wrap: wrap; \}/);
    expect(css).toMatch(/\.fr-row:has\(> button\) \.fr-row-text \{ flex-basis: 240px; \}/);
  });

  it("gives the places and the key field the room of a tall title", () => {
    expect(css).toMatch(/@media \(max-height: 680px\)/);
    expect(css).toMatch(/\.fr-body:has\(\.fr-places\) \.fr-title h1, \.fr-body:has\(\.fr-key\) \.fr-title h1 \{ font-size: var\(--w-text-hero\); \}/);
  });
});

// The speech files arrive first, while the writing models are still coming: the page looks again once,
// and the running download stays where it is, with its Pause.
describe("Speech ready while the writing models still download", () => {
  const ready = { set: "full", state: "running", reason: null, done_bytes: 2e9, total_bytes: 8.6e9, speech_ready: true };
  const M = en.aiModels.download;
  const panel = () => document.querySelector(".fr-place-details .ai-download");
  /** Long enough for a loop of checks to show itself. */
  const settle = async () => {
    for (let i = 0; i < 12; i++) await flush();
  };
  beforeEach(() => {
    h.enough = { memory_enough: true, space_enough: true };
    // A check takes a moment, so a loop of them shows as a count and never hangs the run.
    h.cmds.modelsInfo = async () => {
      h.checks++;
      await new Promise((r) => setTimeout(r, 0));
      return presence(false)();
    };
  });
  const stays = async () => {
    const before = panel();
    const asked = h.planned.length;
    await settle();
    expect(h.planned.length).toBe(asked);
    expect(panel()).toBe(before);
    expect(text()).toContain(M.speechReady);
    await press(button(M.pause));
    expect(h.calls.filter((c) => c[0] === "pause")).toHaveLength(1);
  };

  it("checks once and keeps the panel", async () => {
    await mount();
    await settle();
    const before = panel();
    const checks = h.checks;
    h.download = ready;
    await act(async () => h.report!(ready));
    await settle();
    expect(h.checks).toBe(checks + 1);
    expect(panel()).toBe(before);
    await stays();
  });

  it("the same after another step and back, and after a restart", async () => {
    h.download = ready;
    await mount();
    await settle();
    // Speech that was in already asks for nothing: each visit checks once, its own check.
    expect(h.checks).toBe(1);
    await act(async () => root.render(<div />));
    await mount();
    await settle();
    expect(h.checks).toBe(2);
    const checks = h.checks;
    await stays();
    expect(h.checks).toBe(checks);
  });

  it("opens This PC on a running download even when the PC can't say it has room", async () => {
    h.enough = {};
    h.download = ready;
    await mount();
    await settle();
    expect(panel()).not.toBeNull();
    expect(text()).toContain(M.speechReady);
  });

  it("Check again never takes the download off the page", async () => {
    h.download = ready;
    await mount();
    await settle();
    const before = panel();
    await act(async () => button(en.firstrun.models.checkAgain)!.click());
    expect(panel()).toBe(before);
    await settle();
    expect(panel()).toBe(before);
  });
});
