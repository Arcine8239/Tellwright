// @vitest-environment happy-dom
// d186 (a-H2 (b), the orchestrator's ruling): an ask ended because the user cancelled its repeating
// job reads "Schedule cancelled", never "You denied": the user denied nothing.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import type { AgentJobs, JobRow, RequestRow } from "@/bindings";
import type { JobStep } from "./jobModel";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@/bindings", () => ({
  commands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  events: { agent: { listen: async () => () => {} } },
}));

let steps: JobStep[] = [];
vi.mock("./jobsApi", () => ({
  jobSteps: async () => ({ status: "ok", data: steps }),
  jobSeen: async () => ({ status: "ok", data: null }),
  jobContinue: async () => ({ status: "ok", data: null }),
}));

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
  id: "s4-1",
  text: "Stretch break",
  status: "cancelled",
  created_at: "2026-12-04T09:00:00Z",
  due_at: null,
  late: false,
  cost_usd: 0.01,
  headline: "Stopped: you cancelled its repeating job.",
  source: "schedule",
  models: [],
  started_at: "2026-12-04T09:00:01Z",
  ended_at: "2026-12-04T09:05:00Z",
  input_tokens: 0,
  output_tokens: 0,
  seen: true,
  seen_at: "2026-12-04T09:06:00Z",
};

const ask = (answered_by: string): JobStep => ({
  seq: 1,
  at: "2026-12-04T09:00:02Z",
  kind: "approval",
  model: null,
  title: "write a note",
  input: null,
  result_summary: null,
  result_full: null,
  thinking: null,
  status: "denied",
  duration_ms: null,
  input_tokens: 0,
  output_tokens: 0,
  cost_usd: 0,
  decided: { auto: false, rule: "" },
  answered_by: answered_by as string as JobStep["answered_by"],
  answered_at: "2026-12-04T09:05:00Z",
  request_id: "ask",
});

const list = { schedules: [], jobs: [job], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 } as unknown as AgentJobs;

async function openWith(step: JobStep) {
  steps = [step];
  await act(async () =>
    root.render(
      <Jobs jobs={list} requests={[]} log={[]} failed={{}} onRetry={() => {}} renderAsk={() => null} stepTick={null} open={job.id} onOpen={() => {}} />,
    ),
  );
  await act(async () => {});
  return el.querySelector('.aj-step[data-kind="approval"] .aj-answer')?.textContent ?? "";
}

test("an ask ended by the schedule's cancel says so, not \"You denied\"", async () => {
  const line = await openWith(ask("schedule"));
  expect(line).toContain("Schedule cancelled");
  expect(line).not.toContain(en.agent.jobs.youDenied);
});

test("the user's own no still reads \"You denied\"", async () => {
  expect(await openWith(ask("user"))).toContain(en.agent.jobs.youDenied);
});

test("the stop happening now is marked, and only while the job runs", async () => {
  const lives = () => [...el.querySelectorAll("li.aj-step")].map((li) => li.hasAttribute("data-live"));
  for (const [status, want] of [["running", [false, true]], ["waiting", [false, true]], ["done", [false, false]]] as const) {
    steps = [ask("user"), { ...ask("user"), seq: 2 }];
    await act(async () =>
      root.render(
        <Jobs key={status} jobs={{ ...list, jobs: [{ ...job, status }] }} requests={[]} log={[]} failed={{}} onRetry={() => {}} renderAsk={() => null} stepTick={null} open={job.id} onOpen={() => {}} />,
      ),
    );
    await act(async () => {});
    expect(lives(), status).toEqual(want);
  }
});

// Only quiet steps fold.
const quiet = (seq: number, title: string): JobStep => ({
  ...ask("user"),
  seq,
  kind: "tool",
  status: "ok",
  title,
  decided: { auto: true, rule: "reading" },
  answered_by: null,
  answered_at: null,
  request_id: null,
});
async function showSteps(list_: JobStep[]) {
  steps = list_;
  await act(async () =>
    root.render(
      <Jobs jobs={list} requests={[]} log={[]} failed={{}} onRetry={() => {}} renderAsk={() => null} stepTick={null} open={job.id} onOpen={() => {}} />,
    ),
  );
  await act(async () => {});
  return [...el.querySelectorAll("li.aj-step")].map((li) => li.textContent ?? "");
}
const showAll = () => [...el.querySelectorAll("button")].find((b) => b.textContent === en.agent.jobs.showSteps);

test("a step that asked, waited, was refused or failed is never folded away", async () => {
  const rows = await showSteps([
    quiet(1, "quiet one"),
    { ...ask("user"), seq: 2, status: "approved", title: "approved ask" },
    { ...quiet(3, "waited call"), wait_ms: 12000 },
    { ...quiet(4, "asked call"), decided: { auto: false, rule: "" } },
    { ...quiet(5, "refused call"), status: "denied", decided: null },
    { ...quiet(6, "failed call"), status: "error" },
    { ...quiet(7, "broken run"), kind: "error" },
    quiet(8, "quiet two"),
    quiet(9, "quiet three"),
    quiet(10, "quiet four"),
  ]);
  for (const kept of ["approved ask", "waited call", "asked call", "refused call", "failed call", "broken run"])
    expect(rows.some((r) => r.includes(kept)), kept).toBe(true);
  expect(rows).toHaveLength(9);
  expect(el.textContent).not.toContain("quiet one");
  expect(showAll()).toBeDefined();
});

test("with no quiet step to hide there is no Show all steps", async () => {
  const rows = await showSteps([1, 2, 3, 4, 5].map((seq) => ({ ...ask("user"), seq })));
  expect(rows).toHaveLength(5);
  expect(showAll()).toBeUndefined();
});

test("Done and Declined are told apart by their mark, not by colour", async () => {
  const mark = async (status: string) => {
    steps = [];
    await act(async () =>
      root.render(
        <Jobs key={status} jobs={{ ...list, jobs: [{ ...job, status }] }} requests={[]} log={[]} failed={{}} onRetry={() => {}} renderAsk={() => null} stepTick={null} open={job.id} onOpen={() => {}} />,
      ),
    );
    await act(async () => {});
    return el.querySelector(".aj-detail__head .aj-status [data-mark]")?.getAttribute("data-mark");
  };
  expect(await mark("done")).toBe("tick");
  expect(await mark("declined")).toBe("line");
});

test("an ask with no rule of its own carries its step's reason to the card", async () => {
  const seen: (string | null | undefined)[] = [];
  steps = [{ ...ask("user"), status: "waiting", answered_by: null, answered_at: null, decided: { auto: false, rule: "money" } }];
  const waiting = { id: "ask", job: job.id, tool: "click", summary: "Pay", created_at: job.created_at, stale: false } as unknown as RequestRow;
  await act(async () =>
    root.render(
      <Jobs jobs={list} requests={[waiting]} log={[]} failed={{}} onRetry={() => {}} renderAsk={(a) => (seen.push(a.rule), null)} stepTick={null} open={job.id} onOpen={() => {}} />,
    ),
  );
  await act(async () => {});
  expect(seen[seen.length - 1]).toBe("money");
});
