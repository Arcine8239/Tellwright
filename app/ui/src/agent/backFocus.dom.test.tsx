// @vitest-environment happy-dom
// VC batch 6 M26 (job part): back from a job's view, focus goes to that job's row in the list, never
// to the page's body.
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
import { requestJob, takeParkedJob } from "./state";

const ok = (data: unknown) => async () => ({ status: "ok", data });
const job = (id: string, text: string) => ({
  id,
  text,
  status: "done",
  created_at: "2026-12-05T09:00:00Z",
  due_at: null,
  late: false,
  cost_usd: 0.01,
  headline: "Done.",
  source: "typed",
  models: [],
  started_at: "2026-12-05T09:00:01Z",
  ended_at: "2026-12-05T09:01:00Z",
  input_tokens: 0,
  output_tokens: 0,
  seen: true,
  seen_at: "2026-12-05T09:02:00Z",
});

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
  takeParkedJob();
  h.impl = {
    agentState: ok({ state: "idle", badge: 0, detail: null }),
    agentRequestsList: ok([]),
    agentJobsList: ok({
      schedules: [],
      jobs: [job("j1", "Tidy my notes"), job("j2", "Check the timetable")],
      spent_usd: 0,
      missed: [],
      spent_today_usd: 0,
      spend_cap_usd: 5,
    }),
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

test("back from a job's view focuses that job's row", async () => {
  await act(async () => root.render(<AgentPanel />));
  await settle();
  const row = el.querySelector<HTMLButtonElement>('[data-testid="job-row-j2"]')!;
  row.focus();
  await act(async () => row.click());
  await settle();
  expect(el.querySelector('[data-testid="job-detail"]')).not.toBeNull();
  await act(async () => el.querySelector<HTMLButtonElement>(".aj-back")!.click());
  await settle();
  expect(el.querySelector('[data-testid="job-detail"]')).toBeNull();
  expect(document.activeElement).toBe(el.querySelector('[data-testid="job-row-j2"]'));
});

test("back from a job opened from a notice focuses its row too", async () => {
  requestJob("j1");
  await act(async () => root.render(<AgentPanel />));
  await settle();
  expect(el.querySelector('[data-testid="job-detail"]')).not.toBeNull();
  await act(async () => el.querySelector<HTMLButtonElement>(".aj-back")!.click());
  await settle();
  expect(document.activeElement).toBe(el.querySelector('[data-testid="job-row-j1"]'));
});
