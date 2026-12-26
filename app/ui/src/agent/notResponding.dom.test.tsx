// @vitest-environment happy-dom
// d195: a job the sidecar has said nothing about for 3 minutes reads "Not responding", in the list
// and in its view, and its view offers Stop, which the core enforces (agent_job_stop).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import type { AgentJobs, JobRow } from "@/bindings";

const h = vi.hoisted(() => ({ invoked: [] as [string, unknown][] }));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string, args: unknown) => {
    h.invoked.push([command, args]);
    return null;
  },
}));
vi.mock("@/bindings", () => ({
  commands: {},
  events: { agent: { listen: async () => () => {} } },
}));
vi.mock("./agentKey", () => ({ useAgentKey: () => null }));

import { Jobs } from "./Jobs";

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
  h.invoked = [];
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const job: JobRow = {
  ...({ can_reply: false } as { can_reply: boolean }),
  id: "j9",
  text: "Compare three flights",
  status: "not_responding",
  created_at: "2026-12-05T09:00:00Z",
  due_at: null,
  late: false,
  cost_usd: 0.02,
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
const list = { schedules: [], jobs: [job], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 } as unknown as AgentJobs;
const render = (open: string | null) =>
  act(async () =>
    root.render(
      <Jobs jobs={list} requests={[]} log={[]} failed={{}} onRetry={() => {}} renderAsk={() => null} stepTick={null} open={open} onOpen={() => {}} />,
    ),
  );
const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));

test("a job that isn't responding says so in the list", async () => {
  await render(null);
  expect(el.querySelector('[data-testid="job-row-j9"]')?.textContent).toContain("Not responding");
});

test("its view says Not responding and offers Stop, which asks the core to stop it", async () => {
  await render("j9");
  await settle();
  const detail = el.querySelector('[data-testid="job-detail"]')!;
  expect(detail.textContent).toContain("Not responding");
  const stop = [...detail.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Stop");
  expect(stop).toBeDefined();
  await act(async () => stop!.click());
  await settle();
  expect(h.invoked).toContainEqual(["agent_job_stop", { job: "j9" }]);
});
