// @vitest-environment happy-dom
// chat-7: the Agent page's Chat tab. It is first in the row, Jobs stays the tab the page opens on, and
// the page hands the chat what it already holds: the approvals, the step ticks, and why it can't send.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  impl: {} as Record<string, (...a: unknown[]) => Promise<unknown>>,
  agent: null as null | ((e: { payload: Record<string, unknown> }) => void),
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@/bindings", () => ({
  commands: new Proxy(
    {},
    { get: (_t, name: string) => h.impl[name] ?? (async () => ({ status: "ok", data: null })) },
  ),
  events: {
    agent: {
      listen: async (fn: (e: { payload: Record<string, unknown> }) => void) => {
        h.agent = fn;
        return () => {};
      },
    },
  },
}));
vi.mock("./agentKey", () => ({ useAgentKey: () => null }));
vi.mock("./jobsApi", () => ({
  jobSteps: async () => ({ status: "ok", data: [] }),
  jobSeen: async () => ({ status: "ok", data: null }),
  jobStop: async () => ({ status: "ok", data: null }),
  jobContinue: async () => ({ status: "ok", data: null }),
}));

import { AgentPanel } from "./Panel";
import { takeParkedJob } from "./state";

const ok = (data: unknown) => async () => ({ status: "ok" as const, data });
const THREAD = {
  id: "t1",
  title: "Laptop prices",
  created_at: "2026-12-10T09:00:00Z",
  updated_at: "2026-12-10T10:00:00Z",
  busy: true,
  waiting: false,
  messages: 1,
};
const VIEW = {
  thread: THREAD,
  messages: [{ job: "j1", text: "Compare the laptops", status: "running", created_at: "2026-12-10T10:00:00Z", headline: null }],
};
const ASK = {
  id: "r1",
  job: "j1",
  tool: "browser_click",
  summary: "Click Buy",
  created_at: "2026-12-10T10:00:01Z",
  stale: false,
  detail: null,
  element: null,
  element_unknown: false,
  page: null,
  risky: false,
  action: null,
  code: null,
  rule: null,
  save: null,
};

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
let threadReads: number;
beforeEach(() => {
  takeParkedJob();
  h.agent = null;
  threadReads = 0;
  h.impl = {
    agentState: ok({ state: "idle", badge: 0, detail: null }),
    agentKeyPresent: ok(true),
    agentRequestsList: ok([]),
    agentJobsList: ok({ schedules: [], jobs: [], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 }),
    agentThreadsList: vi.fn(ok([THREAD])),
    agentThreadGet: async () => {
      threadReads += 1;
      return { status: "ok", data: VIEW };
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

const settle = () => act(async () => new Promise((r) => setTimeout(r, 20)));
const open = async () => {
  await act(async () => root.render(<AgentPanel />));
  await settle();
};
const tabs = () => [...el.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
const tab = (name: string) => tabs().find((b) => b.textContent === name)!;
const goTo = async (name: string) => {
  await act(async () => tab(name).click());
  await settle();
};
const btn = (name: RegExp) => [...el.querySelectorAll<HTMLButtonElement>("button")].find((b) => name.test(b.textContent || ""));
const emit = async (payload: Record<string, unknown>) => {
  await act(async () => h.agent!({ payload }));
  await settle();
};

describe("the Chat tab", () => {
  it("is first in the row, and the page still opens on Jobs without reading any chat", async () => {
    await open();
    expect(tabs().map((b) => b.textContent)).toEqual(["Chat", "Jobs", "Scheduled", "Shortcuts", "Lessons"]);
    expect(tab("Jobs").getAttribute("aria-selected")).toBe("true");
    expect(el.querySelector(".chat")).toBeNull();
    expect(h.impl.agentThreadsList).not.toHaveBeenCalled();
  });

  it("opens the chat, whose composer is the only box to type in", async () => {
    await open();
    expect(el.querySelector(".agent-ask")).not.toBeNull();
    await goTo("Chat");
    expect(el.querySelector('[role="tabpanel"] .chat')).not.toBeNull();
    expect(el.textContent).toContain("Compare the laptops");
    expect(el.querySelector(".agent-ask")).toBeNull();
    await goTo("Jobs");
    expect(el.querySelector(".agent-ask")).not.toBeNull();
  });

  it("is one left arrow from Jobs", async () => {
    await open();
    await act(async () => {
      tab("Jobs").focus();
      tab("Jobs").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }));
    });
    await settle();
    expect(tab("Chat").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tab("Chat"));
  });

  it("draws an approval inside the message that asked for it, as the page's own card", async () => {
    h.impl.agentRequestsList = ok([ASK]);
    await open();
    await goTo("Chat");
    const card = el.querySelector('.chat [data-testid="request-r1"]');
    expect(card).not.toBeNull();
    expect([...card!.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Deny", "Allow"]);
  });

  it("reads the chat again at a step of its job, and again when the job ends", async () => {
    await open();
    await goTo("Chat");
    const before = threadReads;
    await emit({ type: "Step", job: "j1", seq: 1 });
    expect(threadReads).toBe(before + 1);
    // The job's end sends Log and State, no Step: without this the chat stays "Working".
    await emit({ type: "Log", job: "j1", text: "Done." });
    expect(threadReads).toBe(before + 2);
  });

  it("with no API key: nothing can be sent, and it says what to do", async () => {
    h.impl.agentKeyPresent = ok(false);
    await open();
    await goTo("Chat");
    expect(btn(/^New chat$/)!.disabled).toBe(true);
    expect(el.querySelector<HTMLTextAreaElement>(".chat textarea")!.disabled).toBe(true);
    expect(el.textContent).toContain("Set WHISPER_ANTHROPIC_API_KEY, then restart Tellwright.");
    expect(btn(/Open settings/)).toBeUndefined();
  });

  it("with work mode off: Turn on turns it on, and a refusal says why", async () => {
    h.impl.agentState = ok({ state: "off", badge: 0, detail: null });
    const set = vi.fn(async () => ({ status: "error" as const, error: "no microphone" }));
    h.impl.workModeSet = set;
    await open();
    await goTo("Chat");
    const turnOn = [...el.querySelectorAll<HTMLButtonElement>(".chat button")].find((b) => b.textContent === "Turn on")!;
    await act(async () => turnOn.click());
    await settle();
    expect(set).toHaveBeenCalledWith(true);
    expect(el.querySelector('[role="tabpanel"] [role="alert"]')?.textContent).toContain("no microphone");
  });
});
