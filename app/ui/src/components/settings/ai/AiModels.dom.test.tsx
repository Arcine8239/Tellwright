// @vitest-environment happy-dom
// The AI models page: nothing goes online without a yes, and a typed key is handed to the core
// once and shown nowhere.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import type { AiChoice, AiConfig, AiFeature, AiFeatureInfo } from "./contract";

const h = vi.hoisted(() => ({
  calls: [] as unknown[][],
  testError: null as unknown,
  keyError: null as unknown,
  saveError: null as unknown,
  config: null as unknown,
  planned: [] as string[],
}));
vi.mock("./download", () => ({
  downloadApi: {
    plan: async (set: string) => {
      h.planned.push(set);
      return {
        set, total_bytes: 10.45e9, left_bytes: 1e9, need_bytes: 1e9, free_bytes: 100e9, folder: "Whisper-models",
        models: [], download: { set: null, state: "idle", reason: null, done_bytes: 0, total_bytes: 0 },
      };
    },
    start: async () => {},
    pause: async () => {},
    onChanged: async () => () => {},
  },
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => null }));
vi.mock("./api", async (actual) => {
  const real = await actual<typeof import("./api")>();
  const note =
    <T,>(name: string, result: () => T) =>
    async (...args: unknown[]) => {
      h.calls.push([name, ...args]);
      return result();
    };
  return {
    toAiError: real.toAiError,
    aiApi: {
      getConfig: async () => h.config,
      setFeature: note("setFeature", () => null),
      setWriting: note("setWriting", () => {
        if (h.saveError) throw h.saveError;
        return h.config;
      }),
      setKey: note("setKey", () => {
        if (h.keyError) throw h.keyError;
        return null;
      }),
      copyKey: note("copyKey", () => null),
      clearKey: note("clearKey", () => null),
      listModels: note("listModels", () => []),
      test: note("test", () => {
        if (h.testError) throw h.testError;
        return { ms: 12, sample: "hello" };
      }),
      onChanged: async () => () => {},
    },
  };
});

import { AiModelsSettings } from "./AiModels";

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
const info = (feature: AiFeature, choice = builtin, more: Partial<AiFeatureInfo> = {}): AiFeatureInfo => ({
  feature,
  choice,
  sources: ["builtin", "local_server", "online"],
  state: "ready",
  has_key: false,
  key_from_env: false,
  not_tested: false,
  runs_on: { local: true, name: "" },
  ...more,
});
const CONFIG: AiConfig = {
  features: [info("writing"), info("rulesheet"), info("meeting_summary")],
  providers: [
    { id: "openai", name: "OpenAI", source: "online", api: "openai", base_url: "https://api.openai.com/v1", text: true, speech: true, needs_key: true, can_list_models: true },
    { id: "other", name: "Other", source: "online", api: "openai", base_url: "https://api.other.example/v1", text: true, speech: true, needs_key: true, can_list_models: true },
    { id: "custom", name: "Custom", source: "local_server", api: "openai", base_url: "", text: true, speech: true, needs_key: false, can_list_models: true },
  ],
};
const KEY = "sk-test-not-a-real-key";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});

let root: Root;
let host: HTMLElement;
beforeEach(async () => {
  h.calls = [];
  h.testError = null;
  h.keyError = null;
  h.saveError = null;
  h.config = CONFIG;
  h.planned = [];
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root.render(<AiModelsSettings />));
});
afterEach(async () => {
  await act(async () => root.unmount());
  document.body.innerHTML = "";
});

const button = (name: string) => {
  const found = [...document.querySelectorAll("button")].find(
    // A choice with a second line under it is named by its first.
    (b) => (b.getAttribute("aria-label") ?? (b.classList.contains("w-segmented__item") ? b.firstElementChild?.textContent : null) ?? b.textContent) === name,
  );
  if (!found) throw new Error(`no button ${name}`);
  return found;
};
const click = (name: string) => act(async () => button(name).click());
const keyField = () => document.querySelector<HTMLInputElement>('input[type="password"]')!;
const type = (input: HTMLInputElement, value: string) =>
  act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
const address = () => document.querySelector<HTMLInputElement>('input[dir="ltr"]:not([type="password"]):not([list])')!;
const leaveAddress = () =>
  act(async () => {
    address().blur();
    address().dispatchEvent(new FocusEvent("focusout", { bubbles: true })); // what React's onBlur hears
  });
/** Types a whole address and leaves the box. */
/** A named provider's address opens only when asked. */
const openAddress = async () => {
  if ([...document.querySelectorAll("button")].some((b) => b.textContent === A.changeAddress)) await click(A.changeAddress);
  await act(async () => address().focus());
};
const typeAddress = async (value: string) => {
  await openAddress();
  await type(address(), value);
  await leaveAddress();
};
const openWritingOnline = async () => {
  await click(A.changeNamed.replace("{{feature}}", A.feature.writing.name));
  await click(A.source.online);
  await type(keyField(), KEY);
};

describe("AI models page", () => {
  it.each([
    ["nothing", null],
    ["a list", []],
    ["no providers", { features: [] }],
    ["half a feature", { features: [{ feature: "writing" }], providers: [] }],
  ])("a config that is %s shows loading and Try again, never a crash", async (_, config) => {
    h.config = config;
    await act(async () => root.unmount());
    root = createRoot(host);
    await act(async () => root.render(<AiModelsSettings />));
    expect(document.querySelector('[role="status"]')?.textContent).toContain(en.dictationSettings.loading);
    expect(document.body.textContent).toContain(A.tryAgain);
    expect(document.querySelectorAll('[data-testid^="ai-row-"]')).toHaveLength(0);
  });

  it("says under Your server and Online what each one covers", async () => {
    await click(A.changeNamed.replace("{{feature}}", A.feature.writing.name));
    for (const source of ["local_server", "online"] as const)
      expect(button(A.source[source]).textContent).toContain(A.sourceHint[source]);
  });

  it("lists what the core reports, all on this PC", () => {
    const rows = [...document.querySelectorAll('[data-testid^="ai-row-"]')];
    expect(rows).toHaveLength(3);
    for (const row of rows) expect(row.textContent).toContain(A.onPc);
  });

  it("saves nothing online, and keeps no key, until the user says yes", async () => {
    await openWritingOnline();
    await click(A.save);
    expect(h.calls).toEqual([]);
    expect(document.body.textContent).toContain("to OpenAI (https://api.openai.com)");
    await click(A.consentYes.replace("{{name}}", "OpenAI"));
    expect(h.calls.map((c) => c[0])).toEqual(["setKey", "setFeature"]);
    expect(h.calls[0][3]).toBe(KEY);
    expect(h.calls[0][4]).toBe("https://api.openai.com/v1"); // typedFor
    expect(h.calls[1][3]).toBe(true);
    expect(JSON.stringify(h.calls[1])).not.toContain(KEY);
  });

  it("over plain http saves the yes before the key is used", async () => {
    await click(A.changeNamed.replace("{{feature}}", A.feature.writing.name));
    await click(A.source.local_server);
    await typeAddress("http://192.168.1.4:8000/v1");
    await type(keyField(), KEY);
    await click(A.test);
    expect(h.calls).toEqual([]);
    expect(document.body.textContent).toContain(A.unencrypted);
    await click(A.saveAndTest);
    expect(h.calls.map((c) => c[0])).toEqual(["setKey", "setFeature", "test"]);
    expect(h.calls[1][3]).toBe(true);
  });

  it("clears the key once the core has it, and shows it nowhere", async () => {
    await openWritingOnline();
    await click(A.test);
    expect(h.calls.map((c) => c[0])).toEqual(["setKey", "test"]);
    expect(keyField().value).toBe("");
    expect(document.body.innerHTML).not.toContain(KEY);
    expect(document.body.textContent).toContain(A.keySaved);
    expect(document.body.textContent).toContain("hello");
  });

  // K1c: a typed key belongs to one feature and origin. Typed for A, nothing of it reaches B.
  const nothingOfTheKeyWent = () => {
    expect(h.calls.map((c) => c[0])).not.toContain("setKey");
    expect(JSON.stringify(h.calls)).not.toContain(KEY);
  };

  it("folds a named provider's address away, under the model, until asked", async () => {
    await click(A.changeNamed.replace("{{feature}}", A.feature.writing.name));
    await click(A.source.online);
    expect(address()).toBeNull();
    const change = button(A.changeAddress);
    const model = document.querySelector("input[list]")!;
    expect(model.compareDocumentPosition(change) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await click(A.changeAddress);
    expect(model.compareDocumentPosition(address()) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await click(A.source.local_server);
    expect(address().readOnly).toBe(false);
    expect(document.querySelector('[role="alert"]')).toBeNull();
    await typeAddress("not an address");
    expect(document.body.textContent).toContain(A.addressProblem.invalid);
  });

  it("a key typed for one provider is not sent or stored for the next one", async () => {
    await openWritingOnline();
    await click(A.provider);
    await act(async () =>
      [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) => o.textContent === "Other")!.click(),
    );
    expect(keyField().value).toBe("");
    await click(A.test);
    await click(A.save);
    await click(A.consentYes.replace("{{name}}", "Other"));
    expect(h.calls.map((c) => c[0])).toEqual(["test", "setFeature"]);
    nothingOfTheKeyWent();
  });

  it.each([
    ["one character of the address", "http://localhost:8000/v1", "http://localhost:8001/v1"],
    ["https for http", "https://localhost:8000/v1", "http://localhost:8000/v1"],
  ])("a key typed for a custom server is dropped on changing %s", async (_what, from, to) => {
    await click(A.changeNamed.replace("{{feature}}", A.feature.writing.name));
    await click(A.source.local_server);
    await typeAddress(from);
    await type(keyField(), KEY);
    await typeAddress(to);
    expect(keyField().value).toBe("");
    await click(A.test);
    await click(A.save);
    expect(h.calls.map((c) => c[0])).toEqual(["test", "setFeature"]);
    nothingOfTheKeyWent();
  });

  it("keeps a typed key while the address stays on the same origin", async () => {
    await openWritingOnline();
    await typeAddress("https://api.openai.com/v2");
    expect(keyField().value).toBe(KEY);
  });

  it("sends the address shown while the key was typed, not the one at saving time", async () => {
    await openWritingOnline();
    await typeAddress("https://api.openai.com/v2");
    await click(A.test);
    const [, , choice, , typedFor] = h.calls[0] as [string, string, AiChoice, string, string];
    expect(choice.base_url).toBe("https://api.openai.com/v2");
    expect(typedFor).toBe("https://api.openai.com/v1");
  });

  it("asks for the key again, in an empty box, when the core refuses it", async () => {
    await openWritingOnline();
    h.keyError = { code: "bad_key", detail: "it was typed for another address; type it again" };
    await click(A.test);
    expect(h.calls.map((c) => c[0])).toEqual(["setKey"]);
    expect(keyField().value).toBe("");
    expect(document.querySelector('[role="alert"]')!.textContent).toBe(A.retypeKey);
    expect(document.body.innerHTML).not.toContain(KEY);
  });

  it("tries and saves nothing while the address is being typed", async () => {
    await openWritingOnline();
    await openAddress();
    await type(address(), "https://api.openai.com/v2");
    for (const name of [A.test, A.loadModels, A.save]) expect(button(name).disabled).toBe(true);
    await leaveAddress();
    for (const name of [A.test, A.loadModels, A.save]) expect(button(name).disabled).toBe(false);
  });

  it("empties the key box for another feature, and when the window is hidden", async () => {
    await openWritingOnline();
    await click(A.cancel);
    await click(A.changeNamed.replace("{{feature}}", A.feature.rulesheet.name));
    await click(A.source.online);
    expect(keyField().value).toBe("");
    await type(keyField(), KEY);
    Object.defineProperty(document, "hidden", { configurable: true, value: true });
    await act(async () => void document.dispatchEvent(new Event("visibilitychange")));
    delete (document as { hidden?: boolean }).hidden;
    expect(keyField().value).toBe("");
  });

  it("says why a test failed, and drops an error that isn't the contract's", async () => {
    await openWritingOnline();
    h.testError = { code: "bad_key", detail: null };
    await click(A.test);
    expect(document.body.textContent).toContain(A.error.bad_key);
    h.testError = `invalid args key: ${KEY}`;
    await click(A.test);
    expect(document.body.textContent).toContain(A.error.bad_reply);
    expect(document.body.innerHTML).not.toContain(KEY);
  });
});

describe("Speech on the AI models page", () => {
  it("runs on this PC only: no server or online choice, whatever the core offers", async () => {
    h.config = { ...CONFIG, features: [info("final_speech"), info("meeting_speech"), info("live_speech", builtin, { sources: ["builtin", "off"] })] };
    await act(async () => root.unmount());
    root = createRoot(host);
    await act(async () => root.render(<AiModelsSettings />));
    for (const f of ["final_speech", "meeting_speech"] as const) {
      expect(document.querySelector(`[aria-label="${A.changeNamed.replace("{{feature}}", A.feature[f].name)}"]`), f).toBeNull();
    }
    await click(A.changeNamed.replace("{{feature}}", A.feature.live_speech.name));
    const dialog = document.querySelector('[role="dialog"]')!;
    expect([...dialog.querySelectorAll(".w-segmented__item")].map((b) => b.textContent)).toEqual([A.on, A.source.off]);
  });
});

// Writing's choice for the other two writing features: all three or none, so it can't stop halfway.
describe("Use for all", () => {
  const online: AiChoice = { ...builtin, source: "online", provider: "openai", model: "some-model" };
  beforeEach(async () => {
    const away = info("writing", online, { has_key: true, runs_on: { local: false, name: "OpenAI" } });
    h.config = { ...CONFIG, features: [away, info("rulesheet"), info("meeting_summary")] };
    await act(async () => root.unmount());
    root = createRoot(host);
    await act(async () => root.render(<AiModelsSettings />));
    await click(A.useForAll);
  });

  it("saves them with one call, carrying the yes the dialog asked for", async () => {
    await click(A.useForAllYes);
    expect(h.calls).toEqual([["setWriting", online, true]]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("a save that fails says nothing was changed, and can be tried again", async () => {
    h.saveError = { code: "key_store", detail: null };
    await click(A.useForAllYes);
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(A.nothingChanged);
    h.saveError = null;
    await click(A.useForAllYes);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });
});

describe("A built-in model that isn't here yet", () => {
  const missing = { state: "not_available" as const };
  const show = async (features: AiFeatureInfo[]) => {
    h.config = { ...CONFIG, features };
    await act(async () => root.render(<AiModelsSettings key="again" />));
    await act(async () => void (await new Promise((r) => setTimeout(r, 0))));
  };

  it("a writing model missing offers the full set", async () => {
    await show([info("writing", builtin, missing), info("final_speech", builtin, missing)]);
    expect(h.planned).toEqual(["full"]);
    expect(document.body.textContent).toContain(en.aiModels.download.start.replace("{{size}}", "1 GB"));
  });

  it("only speech missing offers the speech set", async () => {
    await show([info("writing"), info("meeting_speech", builtin, missing)]);
    expect(h.planned).toEqual(["speech"]);
  });

  it("writing that runs elsewhere doesn't ask for the writing models", async () => {
    const elsewhere = { ...builtin, source: "online" as const, provider: "openai", model: "m" };
    await show([info("writing", elsewhere, missing), info("final_speech", builtin, missing)]);
    expect(h.planned).toEqual(["speech"]);
  });

  it("a model file of your own that is gone isn't something to download", async () => {
    await show([info("writing", { ...builtin, gguf_path: "D:\\mine.gguf" }, missing)]);
    expect(h.planned).toEqual([]);
  });

  it("with everything here nothing is asked", async () => {
    await show(CONFIG.features);
    expect(h.planned).toEqual([]);
  });

  it("with an agent in use, its program is offered too", async () => {
    await show([info("writing"), info("agent", { ...builtin, source: "online", provider: "openai" })]);
    expect(h.planned).toEqual(["agent"]);
  });

  it("with the agent off, its program isn't asked about", async () => {
    await show([info("writing"), info("agent", { ...builtin, source: "off" as const })]);
    expect(h.planned).toEqual([]);
  });
});

describe("The agent on a server or model that isn't Anthropic's", () => {
  it("says Anthropic doesn't support it", async () => {
    // happy-dom looks the model box's list up with an unescaped selector, which React's ids break.
    const list = vi.spyOn(HTMLInputElement.prototype, "list", "get").mockReturnValue(null);
    const own = { ...builtin, source: "local_server" as const, provider: "custom", base_url: "http://127.0.0.1:9/v1" };
    h.config = { ...CONFIG, features: [info("agent", own, { sources: ["local_server", "online"] })] };
    await act(async () => root.render(<AiModelsSettings key="agent" />));
    await act(async () => void (await new Promise((r) => setTimeout(r, 0))));
    await click(A.changeNamed.replace("{{feature}}", A.feature.agent.name));
    expect(document.body.textContent).toContain(A.notTested);
    expect(A.notTested).toContain("Anthropic doesn't support it");
    list.mockRestore();
  });
});

describe("The two downloads", () => {
  it("stand apart, each a card with its own title", async () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    h.config = { ...CONFIG, features: [info("writing", builtin, { state: "not_available" }), info("agent")] };
    await act(async () => root.render(<AiModelsSettings />));
    await act(async () => void (await new Promise((r) => setTimeout(r, 0))));
    expect([...host.querySelectorAll(".ai-card h2")].map((e) => e.textContent)).toEqual([
      A.download.titleModels,
      A.download.titleAgent,
    ]);
    act(() => root.unmount());
    host.remove();
  });
});
