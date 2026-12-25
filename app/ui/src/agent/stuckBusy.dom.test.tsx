// @vitest-environment happy-dom
// vc-hunt-L27: the agent panel stuck busy. A command that throws (the generated bindings rethrow an
// Error instead of returning an error result) must never leave a control disabled for good: the
// busy flag clears and the failure is said, so the user can try again.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  impl: {} as Record<string, (...a: unknown[]) => Promise<unknown>>,
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@/bindings", () => ({
  commands: new Proxy(
    {},
    { get: (_t, name: string) => h.impl[name] ?? (async () => ({ status: "ok", data: null })) },
  ),
  events: { agent: { listen: async () => () => {} } },
}));
vi.mock("./agentKey", () => ({ useAgentKey: () => null }));
vi.mock("./jobsApi", () => ({
  jobSteps: async () => ({ status: "ok", data: [] }),
  jobSeen: async () => ({ status: "ok", data: null }),
  jobContinue: async () => ({ status: "ok", data: null }),
}));

import { AgentPanel } from "./Panel";
import { Shortcuts } from "./Shortcuts";
import { requestJob, takeParkedJob } from "./state";

const thrown = async () => {
  throw new Error("ipc down");
};
const ok = (data: unknown) => async () => ({ status: "ok", data });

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
  h.impl = {};
  takeParkedJob();
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));
const button = (text: string) =>
  [...el.querySelectorAll("button")].find((b) => b.textContent?.trim() === text) as HTMLButtonElement | undefined;
const alerts = () => [...el.querySelectorAll('[role="alert"]')].map((a) => a.textContent ?? "");
const type = (input: HTMLInputElement, value: string) => {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
};
const submit = (form: HTMLFormElement) => form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));

test("a send that throws leaves the ask box usable and says why", async () => {
  h.impl.agentState = ok({ state: "idle", badge: 0, detail: null });
  h.impl.agentJobSend = thrown;
  await act(async () => root.render(<AgentPanel />));
  await settle();
  const input = el.querySelector<HTMLInputElement>(`input[aria-label="${en.agent.ask.label}"]`)!;
  await act(async () => type(input, "summarise my notes"));
  await act(async () => submit(input.form!));
  await settle();
  const send = el.querySelector<HTMLButtonElement>(`button[aria-label="${en.agent.ask.send}"]`)!;
  expect(send.disabled).toBe(false);
  expect(alerts().some((a) => a.includes("ipc down"))).toBe(true);
});

test("an answer that throws leaves Allow and Deny usable and says why", async () => {
  const job = {
    id: "j1",
    text: "Send the weekly report",
    status: "waiting",
    created_at: "2026-12-05T09:00:00Z",
    due_at: null,
    late: false,
    cost_usd: 0.01,
    headline: null,
    source: "typed",
    models: [],
    started_at: "2026-12-05T09:00:01Z",
    ended_at: null,
    input_tokens: 0,
    output_tokens: 0,
    seen: false,
    seen_at: null,
  };
  const ask = {
    id: "toolu_1",
    job: "j1",
    tool: "mcp__whisper__add_block",
    summary: "add a block",
    created_at: "2026-12-05T09:00:02Z",
    stale: false,
    detail: null,
    element: null,
    element_unknown: false,
    page: null,
    risky: false,
    action: null,
    code: null,
    rule: null,
  };
  h.impl.agentState = ok({ state: "waiting", badge: 1, detail: null });
  h.impl.agentRequestsList = ok([ask]);
  h.impl.agentJobsList = ok({ schedules: [], jobs: [job], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 });
  h.impl.agentRequestDecide = thrown;
  requestJob("j1");
  await act(async () => root.render(<AgentPanel />));
  await settle();
  await settle();
  const allow = button(en.agent.requests.allow)!;
  expect(allow).toBeDefined();
  await act(async () => allow.click());
  await settle();
  expect(button(en.agent.requests.allow)!.disabled).toBe(false);
  expect(button(en.agent.requests.deny)!.disabled).toBe(false);
  expect(alerts().some((a) => a.includes("ipc down"))).toBe(true);
});

test("a shortcut save that throws leaves Save usable and says why", async () => {
  h.impl.agentShortcutsList = ok([{ name: "standup", steps: "open my notes" }]);
  h.impl.agentShortcutSave = thrown;
  await act(async () => root.render(<Shortcuts />));
  await settle();
  const edit = el.querySelector<HTMLButtonElement>(`button[aria-label="Edit standup"]`)!;
  await act(async () => edit.click());
  await act(async () => submit(el.querySelector("form")!));
  await settle();
  expect(button(en.agent.shortcuts.save)!.disabled).toBe(false);
  expect(alerts().some((a) => a.includes("ipc down"))).toBe(true);
});

test("a shortcut delete that throws says why", async () => {
  h.impl.agentShortcutsList = ok([{ name: "standup", steps: "open my notes" }]);
  h.impl.agentShortcutDelete = thrown;
  await act(async () => root.render(<Shortcuts />));
  await settle();
  await act(async () => el.querySelector<HTMLButtonElement>(`button[aria-label="Delete standup"]`)!.click());
  await act(async () => button(en.agent.shortcuts.delete)!.click());
  await settle();
  expect(alerts().some((a) => a.includes("ipc down"))).toBe(true);
});

test("the program's card stands below the title and its status, above everything else", async () => {
  await act(async () => root.render(<AgentPanel program={<div data-testid="program" />} />));
  await settle();
  const program = el.querySelector('[data-testid="program"]')!;
  const after = (a: Node, b: Node) => a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING;
  expect(after(el.querySelector('[data-testid="agent-status"]')!, program)).toBeTruthy();
  expect(after(program, el.querySelector('[role="tablist"]')!)).toBeTruthy();
  expect(program.closest("header")).toBeNull();
});
