// @vitest-environment happy-dom
// The app downloads its own models: nothing starts without a click, the size, the free space and each
// model's licence are shown first, and every state of the download is said as it is.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import type { ModelsDownload, ModelsPlan } from "./download";

const h = vi.hoisted(() => ({
  calls: [] as unknown[][],
  plan: null as unknown,
  planError: false,
  startError: false,
  send: undefined as ((e: unknown) => void) | undefined,
  agent: undefined as ((e: { payload: unknown }) => void) | undefined,
  hold: undefined as Promise<void> | undefined,
  startHold: undefined as Promise<void> | undefined,
  opened: [] as string[],
}));

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: async (url: string) => void h.opened.push(url) }));
vi.mock("./download", async (actual) => ({
  ...(await actual<typeof import("./download")>()),
  downloadApi: {
    plan: async (set: string) => {
      h.calls.push(["plan", set]);
      await h.hold;
      if (h.planError) throw new Error("no");
      return h.plan;
    },
    start: async (set: string) => {
      h.calls.push(["start", set]);
      await h.startHold;
      if (h.startError) throw new Error("no");
    },
    pause: async () => void h.calls.push(["pause"]),
    onChanged: async (f: (e: unknown) => void) => {
      h.send = f;
      return () => {};
    },
  },
}));

vi.mock("@/bindings", () => ({
  events: {
    agent: {
      listen: async (f: (e: { payload: unknown }) => void) => {
        h.agent = f;
        return () => {};
      },
    },
  },
}));

import { DownloadModels } from "./DownloadModels";

const D = en.aiModels.download;
const GB = 1_000_000_000;
const idle: ModelsDownload = { set: null, state: "idle", reason: null, done_bytes: 0, total_bytes: 0, speech_ready: false };
const plan = (over: Partial<ModelsPlan> = {}): ModelsPlan => ({
  set: "full",
  total_bytes: 10.45 * GB,
  left_bytes: 8.6 * GB,
  need_bytes: 9 * GB,
  free_bytes: 120 * GB,
  space_enough: true,
  memory_enough: true,
  folder: "C:\\Users\\you\\Whisper-models",
  models: [
    { name: "gemma-4-e4b-q4", bytes: 5 * GB, licence: "Apache-2.0 (Gemma 4)", source_page: "https://huggingface.co/example/gemma", present: false },
    { name: "parakeet", bytes: GB, licence: "CC-BY-4.0", source_page: "https://huggingface.co/example/parakeet", present: true },
  ],
  download: idle,
  ...over,
});

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});

let root: Root;
let host: HTMLElement;
let done: number;
beforeEach(() => {
  h.calls = [];
  h.opened = [];
  h.plan = plan();
  h.planError = false;
  h.startError = false;
  h.send = undefined;
  h.agent = undefined;
  h.hold = undefined;
  h.startHold = undefined;
  done = 0;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  document.body.innerHTML = "";
});

const flush = () => act(async () => void (await new Promise((r) => setTimeout(r, 0))));
const mount = async (set: "speech" | "full" | "agent" = "full") => {
  await act(async () => root.render(<DownloadModels set={set} onDone={() => done++} />));
  await flush();
};
const text = () => document.body.textContent ?? "";
const button = (name: string) => [...document.querySelectorAll("button")].find((b) => b.textContent === name);
const press = async (el: HTMLElement | undefined) => {
  if (!el) throw new Error(`nothing to press in: ${text()}`);
  await act(async () => el.click());
  await flush();
};
const send = async (e: Partial<ModelsDownload>) => {
  await act(async () => h.send!({ ...idle, set: "full", total_bytes: 8.6 * GB, ...e }));
  await flush();
};
const fill = (s: string, values: Record<string, string>) => Object.entries(values).reduce((out, [k, v]) => out.replace(`{{${k}}}`, v), s);
const bar = () => document.querySelector('[role="progressbar"]');
const names = () => h.calls.map((c) => c[0]);

describe("Before the download", () => {
  it("says the size, the free space and where it goes, and starts nothing by itself", async () => {
    await mount();
    expect(button(fill(D.start, { size: "8.6 GB" }))).toBeTruthy();
    expect(text()).toContain(fill(D.free, { free: "120 GB" }));
    expect(text()).toContain(fill(D.folder, { folder: "C:\\Users\\you\\Whisper-models" }));
    expect(names()).toEqual(["plan"]);
  });

  it("asks for the set it was given", async () => {
    await mount("speech");
    expect(h.calls[0]).toEqual(["plan", "speech"]);
  });

  it("links the licence of each model still to be downloaded", async () => {
    await mount();
    expect(text()).toContain("Apache-2.0 (Gemma 4)");
    expect(text()).not.toContain("CC-BY-4.0");
    await press(button("gemma-4-e4b-q4"));
    expect(h.opened).toEqual(["https://huggingface.co/example/gemma"]);
    expect(names()).toEqual(["plan"]);
  });

  it("a licence with a web address is a link to it, without the address on screen", async () => {
    h.plan = plan({
      models: [{ name: "segmenter", bytes: GB, licence: "Open Model License (https://www.example.com/licence/)", source_page: "https://huggingface.co/example/segmenter", present: false }],
    });
    await mount();
    expect(text()).not.toContain("https://");
    await press(button("Open Model License"));
    expect(h.opened).toEqual(["https://www.example.com/licence/"]);
  });

  it("for the agent's program, names where it comes from and links Anthropic's terms", async () => {
    const row = { bytes: GB, licence: "https://code.claude.com/docs/en/legal-and-compliance", source_page: "https://registry.npmjs.org/example", present: false };
    h.plan = plan({ set: "agent", models: [{ ...row, name: "claude-agent-program" }, { ...row, name: "claude-agent-sdk" }] });
    await mount("agent");
    expect(text()).not.toContain("https://");
    await press(button(D.agentSource));
    await press(button(D.commercialTerms));
    await press(button(D.usagePolicy));
    expect(h.opened).toEqual([
      "https://registry.npmjs.org/example",
      "https://www.anthropic.com/legal/commercial-terms",
      "https://www.anthropic.com/legal/aup",
    ]);
    expect(names()).toEqual(["plan"]);
  });

  it("with too little space says so, and doesn't start", async () => {
    h.plan = plan({ free_bytes: 4 * GB });
    await mount();
    expect(text()).toContain(fill(D.noSpace, { need: "9 GB", free: "4 GB" }));
    expect((button(fill(D.start, { size: "8.6 GB" })) as HTMLButtonElement).disabled).toBe(true);
  });

  it("with the free space unknown, says nothing about it and can still start", async () => {
    h.plan = plan({ free_bytes: null });
    await mount();
    expect(text()).not.toContain("free");
    await press(button(fill(D.start, { size: "8.6 GB" })));
    expect(names()).toContain("start");
  });

  it("with nothing left to download shows nothing", async () => {
    h.plan = plan({ left_bytes: 0 });
    await mount();
    expect(host.textContent).toBe("");
  });

  it("a plan that can't be read is said, and can be tried again", async () => {
    h.planError = true;
    await mount();
    expect(text()).toContain(D.planFailed);
    h.planError = false;
    await press(button(D.again));
    expect(button(fill(D.start, { size: "8.6 GB" }))).toBeTruthy();
  });
});

describe("While it downloads", () => {
  it("starts on the click, shows how far it is, pauses and resumes", async () => {
    await mount();
    await press(button(fill(D.start, { size: "8.6 GB" })));
    expect(h.calls[h.calls.length - 1]).toEqual(["start", "full"]);
    await send({ state: "running", done_bytes: 2.15 * GB });
    expect(bar()?.getAttribute("aria-valuenow")).toBe("25");
    expect(text()).toContain(fill(D.progress, { done: "2.2 GB", total: "8.6 GB" }));
    await press(button(D.pause));
    expect(h.calls[h.calls.length - 1]).toEqual(["pause"]);
    await send({ state: "paused", done_bytes: 2.15 * GB });
    expect(text()).toContain(D.paused);
    await press(button(D.resume));
    expect(h.calls[h.calls.length - 1]).toEqual(["start", "full"]);
  });

  it("opened part way through, shows the download that is running", async () => {
    h.plan = plan({ download: { ...idle, set: "full", state: "running", done_bytes: 4.3 * GB, total_bytes: 8.6 * GB } });
    await mount();
    expect(bar()?.getAttribute("aria-valuenow")).toBe("50");
    expect(button(D.pause)).toBeTruthy();
  });

  it.each([
    ["checking", D.checking],
    ["unpacking", D.unpacking],
  ] as const)("says it is %s", async (state, words) => {
    await mount();
    await send({ state, done_bytes: 8.6 * GB });
    expect(text()).toContain(words);
    expect(button(D.pause)).toBeUndefined();
  });

  it("when done says so and tells the page once", async () => {
    await mount();
    await send({ state: "done", done_bytes: 8.6 * GB });
    await send({ state: "done", done_bytes: 8.6 * GB });
    expect(text()).toContain(D.done);
    expect(done).toBe(1);
  });

  it("the speech set being done doesn't mean the full set is here", async () => {
    await mount("full");
    await send({ set: "speech", state: "done", done_bytes: 8.6 * GB });
    expect(text()).not.toContain(D.done);
    expect(button(fill(D.start, { size: "8.6 GB" }))).toBeTruthy();
    expect(done).toBe(0);
  });

  it("tells the page once even when the page draws itself again", async () => {
    await mount();
    await send({ state: "done", done_bytes: 8.6 * GB });
    // As a page does after looking again: the same panel, a new callback.
    await act(async () => root.render(<DownloadModels set="full" onDone={() => done++} />));
    await flush();
    expect(done).toBe(1);
  });

  it.each(["no_space", "offline", "bad_file", "refused", "disk", "busy"] as const)("a failure for %s is said, and can be tried again", async (reason) => {
    await mount();
    await send({ state: "failed", reason });
    expect(document.querySelector('[role="alert"]')?.textContent).toBe(D.reason[reason]);
    await press(button(D.again));
    expect(h.calls[h.calls.length - 1]).toEqual(["start", "full"]);
  });

  it("a start the core refuses is said", async () => {
    h.startError = true;
    await mount();
    await press(button(fill(D.start, { size: "8.6 GB" })));
    expect(document.querySelector('[role="alert"]')?.textContent).toBe(D.startFailed);
  });
});

// One download runs at a time, and every panel hears every report.
describe("With more than one download", () => {
  const start = () => button(fill(D.start, { size: "8.6 GB" })) as HTMLButtonElement | undefined;

  it("a report about the agent's program doesn't move a models panel", async () => {
    await mount();
    await send({ set: "agent", state: "running", done_bytes: GB });
    expect(bar()).toBeNull();
    expect(start()).toBeTruthy();
  });

  it("the speech download is part of the full one, so the full panel shows it", async () => {
    await mount("full");
    await send({ set: "speech", state: "running", done_bytes: 4.3 * GB });
    expect(bar()?.getAttribute("aria-valuenow")).toBe("50");
  });

  it("the full set being done means the speech set is here", async () => {
    await mount("speech");
    await send({ set: "full", state: "done", done_bytes: 8.6 * GB });
    expect(text()).toContain(D.done);
  });

  it("started behind another download, it says it is waiting until its turn", async () => {
    await mount();
    await send({ set: "agent", state: "running", done_bytes: GB });
    await press(start());
    expect(text()).toContain(D.waiting);
    expect(start()?.disabled ?? true).toBe(true);
    await send({ set: "full", state: "running", done_bytes: 0 });
    expect(text()).not.toContain(D.waiting);
    expect(bar()).not.toBeNull();
  });

  it("a pause on the other one drops what was waiting, so it can be asked for again", async () => {
    await mount();
    await send({ set: "agent", state: "running", done_bytes: GB });
    await press(start());
    await send({ set: "agent", state: "paused", done_bytes: GB });
    expect(text()).not.toContain(D.waiting);
    expect(text()).toContain(D.dropped);
    expect(start()?.disabled).toBe(false);
  });

  // Every click is answered at once, whatever the other download is doing.
  const download = () => [...document.querySelectorAll("button")].find((b) => b.textContent?.startsWith("Download "));
  it.each([
    ["running", { state: "running" }, D.waiting],
    ["checking", { state: "checking" }, D.waiting],
    ["unpacking", { state: "unpacking" }, D.waiting],
    ["waiting to try again", { state: "failed", reason: "offline" }, D.waiting],
    ["paused", { state: "paused" }, D.startingPaused],
    ["stopped by a failure", { state: "failed", reason: "disk" }, D.starting],
    ["done", { state: "done" }, D.starting],
  ] as const)("with the other download %s, a click is answered at once", async (_, other, says) => {
    await mount("agent");
    await send({ set: "full", ...other });
    await press(download());
    expect(text()).toContain(says);
    expect(download()?.disabled).toBe(true);
    // Its own turn replaces the answer.
    await send({ set: "agent", state: "running" });
    expect(text()).not.toContain(says);
  });

  it("answers before the core has, with no other download at all", async () => {
    let go = () => {};
    h.startHold = new Promise<void>((r) => (go = r));
    await mount("agent");
    await press(download());
    expect(text()).toContain(D.starting);
    await act(async () => go());
  });

  it("a refused start takes the answer back", async () => {
    h.startError = true;
    await mount("agent");
    await press(download());
    expect(text()).not.toContain(D.starting);
    expect(text()).toContain(D.startFailed);
  });

  it("the agent's program says what it is, and is done in its own words", async () => {
    await mount("agent");
    expect(h.calls[0]).toEqual(["plan", "agent"]);
    expect(text()).toContain(fill(D.agent, { size: "8.6 GB" }));
    expect(text()).not.toContain(D.licences);
    await send({ set: "agent", state: "done", done_bytes: 8.6 * GB });
    expect(text()).toContain(D.doneAgent);
    expect(text()).not.toContain(D.done);
  });
});

// The full set fetches the speech files first, and the download goes on whatever the user does.
describe("While the full set is coming", () => {
  it("says it carries on in the background", async () => {
    await mount();
    await send({ state: "running", done_bytes: GB });
    expect(text()).toContain(D.background);
    expect(text()).not.toContain(D.speechReady);
  });

  it("says when dictation works, and has the page look again then and at the end", async () => {
    await mount();
    await send({ state: "running", done_bytes: 2 * GB, speech_ready: true });
    await send({ state: "running", done_bytes: 3 * GB, speech_ready: true });
    expect(text()).toContain(D.speechReady);
    expect(done).toBe(1);
    await send({ state: "done", done_bytes: 8.6 * GB, speech_ready: true });
    expect(done).toBe(2);
  });
});

// The core sets a program that fails its check aside and reports the agent in error: an open panel reads
// again, so the Download button is there.
describe("The agent's program gone from under an open panel", () => {
  const badCheck = "The agent's program didn't pass its check. Download it again";
  const agentPlan = (left: number, download: ModelsDownload = idle) => plan({ set: "agent", left_bytes: left, download });
  const agentSays = async (state: string, detail: string | null = null) => {
    await act(async () => h.agent!({ payload: { type: "State", state, badge: 0, detail } }));
    await flush();
  };
  const download = () => button(fill(D.start, { size: "300 MB" }));

  it("offers the download again when the agent goes into error, and starts nothing by itself", async () => {
    h.plan = agentPlan(0);
    await mount("agent");
    expect(download()).toBeUndefined();
    h.plan = agentPlan(0.3 * GB);
    await agentSays("error", badCheck);
    expect(download()).toBeTruthy();
    expect(names()).toEqual(["plan", "plan"]);
  });

  it("a download finished earlier no longer counts, and the next one is told to the page again", async () => {
    h.plan = agentPlan(0.3 * GB);
    await mount("agent");
    await send({ set: "agent", state: "done", done_bytes: 0.3 * GB });
    expect(text()).toContain(D.doneAgent);
    expect(done).toBe(1);
    h.plan = agentPlan(0.3 * GB, { ...idle, set: "agent", state: "done" });
    await agentSays("error", badCheck);
    expect(text()).not.toContain(D.doneAgent);
    await press(download());
    await send({ set: "agent", state: "running", done_bytes: 0.1 * GB });
    await send({ set: "agent", state: "done", done_bytes: 0.3 * GB });
    expect(text()).toContain(D.doneAgent);
    expect(done).toBe(2);
  });

  it("an error with the program still here changes nothing", async () => {
    h.plan = agentPlan(0.3 * GB);
    await mount("agent");
    await send({ set: "agent", state: "done", done_bytes: 0.3 * GB });
    h.plan = agentPlan(0);
    await agentSays("error", "something else");
    await mount("agent"); // the page draws itself again
    expect(text()).toContain(D.doneAgent);
    expect(done).toBe(1);
  });

  it("keeps what is shown while it reads again, and when the read fails", async () => {
    h.plan = agentPlan(0.3 * GB);
    await mount("agent");
    let release = () => {};
    h.hold = new Promise<void>((r) => (release = r));
    await agentSays("error", badCheck);
    expect(download()).toBeTruthy();
    h.planError = true;
    await act(async () => release());
    await flush();
    expect(download()).toBeTruthy();
    expect(text()).not.toContain(D.planFailed);
  });

  it("other agent states don't ask again, and a models panel doesn't follow the agent", async () => {
    h.plan = agentPlan(0);
    await mount("agent");
    for (const state of ["off", "idle", "busy", "waiting"]) await agentSays(state);
    await act(async () => h.agent!({ payload: { type: "Log" } }));
    expect(names()).toEqual(["plan"]);
    h.agent = undefined;
    await mount("full");
    expect(h.agent).toBeUndefined();
  });
});

describe("As a card", () => {
  const card = () => document.querySelector(".ai-card");
  const show = async (set: "full" | "agent", onNeeded?: (needed: boolean) => void) => {
    await act(async () =>
      root.render(<DownloadModels set={set} onDone={() => done++} card={{ title: "Its own title" }} onNeeded={onNeeded} />),
    );
    await flush();
  };

  it("has its title, and keeps its button and its error inside", async () => {
    await show("full");
    expect(card()?.querySelector("h2")?.textContent).toBe("Its own title");
    expect(card()?.contains(button(fill(D.start, { size: "8.6 GB" }))!)).toBe(true);
    await send({ state: "failed", reason: "offline" });
    expect(card()?.querySelector('[role="alert"]')?.textContent).toBe(D.reason.offline);
    expect(card()?.contains(button(D.again)!)).toBe(true);
  });

  it("is not drawn when there is nothing to fetch", async () => {
    h.plan = plan({ left_bytes: 0 });
    await show("full");
    expect(card()).toBeNull();
  });

  it("says the agent's size and source first, the small print under the button", async () => {
    await show("agent");
    const body = text();
    const at = (s: string) => body.indexOf(s);
    const press = at(fill(D.start, { size: "8.6 GB" }));
    expect(at(fill(D.agent, { size: "8.6 GB" }))).toBeLessThan(press);
    for (const small of [fill(D.free, { free: "120 GB" }), D.agentSource, D.commercialTerms, D.usagePolicy])
      expect(at(small)).toBeGreaterThan(press);
  });

  it("tells whoever shows it whether the program is still needed", async () => {
    const needed: boolean[] = [];
    await show("agent", (n) => needed.push(n));
    expect(needed[needed.length - 1]).toBe(true);
    await send({ set: "agent", state: "done", done_bytes: 8.6 * GB });
    expect(needed[needed.length - 1]).toBe(false);
  });
});
