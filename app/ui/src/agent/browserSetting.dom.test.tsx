// @vitest-environment happy-dom
// "Open BrowserOS with work mode": a switch on the Scheduled tab, beside the scheduled-jobs one. It is
// there only when the core says BrowserOS is installed.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  invoke: {} as Record<string, (args?: Record<string, unknown>) => Promise<unknown>>,
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args?: Record<string, unknown>) => (h.invoke[cmd] ? h.invoke[cmd](args) : null),
}));
vi.mock("@/bindings", () => {
  const answers: Record<string, unknown> = {
    agentState: { state: "idle", badge: 0, detail: null },
    agentKeyPresent: true,
    agentRequestsList: [],
    agentJobsList: { schedules: [], jobs: [], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 },
    agentThreadsList: [],
    agentWakeGet: true,
  };
  return {
    commands: new Proxy({}, { get: (_t, name: string) => async () => ({ status: "ok", data: answers[name] ?? null }) }),
    events: { agent: { listen: async () => () => {} } },
  };
});
vi.mock("./agentKey", () => ({ useAgentKey: () => null }));

import { AgentPanel } from "./Panel";

const LABEL = "Open BrowserOS with work mode";
const WAKE = en.agent.wake.setting;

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
const set = vi.fn<(args?: Record<string, unknown>) => Promise<unknown>>();
beforeEach(() => {
  set.mockReset().mockResolvedValue(null);
  h.invoke = {
    agent_browser_installed: async () => true,
    agent_browser_with_work_mode_get: async () => true,
    agent_browser_with_work_mode_set: set,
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
async function openScheduled() {
  await act(async () => root.render(<AgentPanel />));
  await settle();
  const tab = [...el.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((b) => b.textContent === "Scheduled")!;
  await act(async () => tab.click());
  await settle();
}
const named = (label: string) =>
  [...el.querySelectorAll<HTMLButtonElement>('[role="switch"]')].find(
    (s) => document.getElementById(s.getAttribute("aria-labelledby") ?? "")?.textContent === label,
  );
const click = async (s: HTMLButtonElement) => {
  await act(async () => s.click());
  await settle();
};

describe("Open BrowserOS with work mode", () => {
  it("is a switch beside the scheduled-jobs one, showing what is saved", async () => {
    await openScheduled();
    expect(named(WAKE)).toBeDefined();
    expect(named(LABEL)?.getAttribute("aria-checked")).toBe("true");
  });

  it("is not there when BrowserOS isn't installed", async () => {
    h.invoke.agent_browser_installed = async () => false;
    await openScheduled();
    expect(named(WAKE)).toBeDefined();
    expect(named(LABEL)).toBeUndefined();
  });

  it("is not there while the core can't say", async () => {
    h.invoke.agent_browser_with_work_mode_get = async () => Promise.reject(new Error("no such command"));
    await openScheduled();
    expect(named(LABEL)).toBeUndefined();
  });

  it("saves the new value", async () => {
    await openScheduled();
    await click(named(LABEL)!);
    expect(set.mock.calls).toEqual([[{ on: false }]]);
    expect(named(LABEL)!.getAttribute("aria-checked")).toBe("false");
  });

  it("a save that fails puts the switch back and says why", async () => {
    set.mockRejectedValue("the settings file is read only");
    await openScheduled();
    await click(named(LABEL)!);
    expect(named(LABEL)!.getAttribute("aria-checked")).toBe("true");
    expect(el.querySelector('[role="alert"]')!.textContent).toContain("the settings file is read only");
  });
});
