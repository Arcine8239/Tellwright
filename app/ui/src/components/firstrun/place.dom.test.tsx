// @vitest-environment happy-dom
// First run without the writing model: a choice of where writing runs, not a fault. Nothing is set
// before the yes, speech stays on this PC, and no model is called missing for writing done elsewhere.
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

import { DoneStep, ModelsStep } from "./screens";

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
const FETCH = "powershell -NoProfile -ExecutionPolicy Bypass -File app/ai/scripts/fetch-models.ps1";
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
      ["pc", [P.pcTitle, P.pcBody, P.pcCost]],
      ["server", [P.serverTitle, P.serverBody, P.serverCost]],
      ["online", [P.onlineTitle, P.onlineBody, P.onlineCost]],
    ] as const) {
      for (const w of words) expect(row(place)?.textContent).toContain(w);
    }
    expect(document.querySelector("code")).toBeNull();
    expect(text()).not.toContain(P.pcModel);
    expect(text()).not.toContain("published benchmarks");
    expect(text()).not.toContain(M.titleMissing);
    expect(sets()).toEqual([]);
  });

  it("This PC, picked: the two writing models and the command, which Copy puts on the clipboard", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    await mount();
    await choose("pc");
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("true");
    expect(text()).toContain(P.pcModel);
    expect(document.querySelector("code")?.textContent).toBe(FETCH);
    await press(button(en.common.copy));
    expect(writeText).toHaveBeenCalledWith(FETCH);
    expect(button(en.firstrun.agent.copied)).toBeTruthy();
  });

  it("only the picked place shows its details", async () => {
    await mount();
    await choose("pc");
    await choose("online");
    expect(row("pc")?.getAttribute("aria-expanded")).toBe("false");
    expect(document.querySelector("code")).toBeNull();
  });

  it("with speech missing too, This PC costs the whole download", async () => {
    h.cmds.modelsInfo = presence(false, { speech_present: false });
    await mount();
    expect(row("pc")?.textContent).toContain(P.pcCostAll);
    expect(row("pc")?.textContent).not.toContain(P.pcCost);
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
    expect(document.querySelector("code")?.textContent).toBe(FETCH);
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
    expect(document.querySelector("code")).toBeNull();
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
    expect(document.querySelector("code")).toBeNull();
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
