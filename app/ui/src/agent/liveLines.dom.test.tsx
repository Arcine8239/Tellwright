// @vitest-environment happy-dom
// The agent's own line for each step: what it is doing and why, seen live on the job's page and in a
// working chat turn, and never folded away. A step that failed says so.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import type { AgentJobs, JobRow } from "@/bindings";
import type { JobStep } from "./jobModel";
import type { ChatTurn } from "./chat/ChatThread";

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

import { Jobs, StepRow } from "./Jobs";
import { ChatThread } from "./chat/ChatThread";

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

const step = (seq: number, over: Partial<JobStep> = {}): JobStep => ({
  seq,
  at: "2026-12-10T10:00:00Z",
  kind: "tool",
  model: null,
  title: `Tool step ${seq}`,
  input: null,
  result_summary: null,
  result_full: null,
  thinking: null,
  status: "ok",
  duration_ms: 100,
  input_tokens: 0,
  output_tokens: 0,
  cost_usd: 0,
  decided: null,
  answered_by: null,
  answered_at: null,
  ...over,
});
const line = (seq: number, words: string) => step(seq, { kind: "text", title: words, result_full: words, duration_ms: null });

// Eight steps: the agent says a line before each thing it does, and one thing fails.
const JOB_STEPS = [
  line(1, "First I will open the timetable page."),
  step(2),
  line(3, "Now I will look for the Sunday hours."),
  step(4, { status: "error", result_summary: "The button is gone from the page." }),
  line(5, "The button moved, so I will try the menu."),
  step(6),
  step(7),
  step(8),
];

const job: JobRow = {
  ...({ can_reply: false } as { can_reply: boolean }),
  id: "j1",
  text: "Find the pool hours",
  status: "running",
  created_at: "2026-12-10T10:00:00Z",
  due_at: null,
  late: false,
  cost_usd: 0.02,
  headline: null,
  source: "voice",
  models: [],
  started_at: "2026-12-10T10:00:01Z",
  ended_at: null,
  input_tokens: 0,
  output_tokens: 0,
  seen: false,
  seen_at: null,
};

async function openJobPage(of: JobStep[], over: Partial<JobRow> = {}) {
  steps = of;
  const jobs: AgentJobs = { jobs: [{ ...job, ...over }], schedules: [] } as unknown as AgentJobs;
  await act(async () =>
    root.render(
      <Jobs
        jobs={jobs}
        requests={[]}
        log={[]}
        failed={{}}
        onRetry={() => {}}
        renderAsk={() => null}
        stepTick={null}
        open="j1"
        onOpen={() => {}}
      />,
    ),
  );
}
const timeline = () => el.querySelector('[data-testid="job-steps"]')!.textContent!;
const result = () => el.querySelector('[data-testid="job-result"]')!.textContent!;

describe("The job's page", () => {
  it("never folds the agent's own lines away, only older quiet tool steps", async () => {
    await openJobPage(JOB_STEPS);
    for (const words of ["open the timetable page", "look for the Sunday hours", "try the menu"]) expect(timeline()).toContain(words);
    expect(timeline()).not.toContain("Tool step 2");
    // The failed step stays, with its cause.
    expect(timeline()).toContain("The button is gone from the page.");
  });

  it("says the latest line at the top while the job runs", async () => {
    await openJobPage(JOB_STEPS);
    expect(result()).toContain("The button moved, so I will try the menu.");
    expect(result()).not.toContain("look for the Sunday hours");
  });

  it("shows no line at the top before the agent has said one", async () => {
    await openJobPage([step(1)]);
    expect(el.querySelector(".aj-now")).toBeNull();
  });

  it("leaves a finished job's top to its answer", async () => {
    await openJobPage(JOB_STEPS, { status: "done", headline: "The pool opens at 9.", ended_at: "2026-12-10T10:05:00Z" });
    expect(result()).toContain("The pool opens at 9.");
    expect(result()).not.toContain("try the menu");
  });

  it("names a failed step for a screen reader, not only by its colour and mark", () => {
    act(() => root.render(<StepRow step={step(4, { status: "error" })} all={false} />));
    expect(el.querySelector(`[aria-label="${en.agent.jobs.didNotWork}"]`)).not.toBeNull();
  });
});

describe("A chat turn", () => {
  const turn = (over: Partial<ChatTurn> = {}): ChatTurn => ({
    id: "j1",
    user: "Find the pool hours",
    at: "2026-12-10T10:00:00Z",
    state: "working",
    answer: undefined,
    steps: JOB_STEPS,
    asks: [],
    ...over,
  });
  const show = (of: ChatTurn) =>
    act(() => root.render(<ChatThread title="Pool hours" turns={[of]} renderAsk={() => null} onRetry={() => {}} />));

  it("shows the latest line while the agent works, with the steps still folded", () => {
    show(turn());
    expect(el.querySelector(".aj-timeline")).toBeNull();
    expect(el.textContent).toContain("The button moved, so I will try the menu.");
    expect(el.textContent).not.toContain("look for the Sunday hours");
  });

  it("drops it once the turn is over", () => {
    show(turn({ state: "done", answer: "The pool opens at 9." }));
    expect(el.textContent).not.toContain("try the menu");
  });
});

// What the widget says from the core's row, the job's page and a chat turn say from the steps.
describe("A failed step, seen live", () => {
  const SAID = "I will open the price list.";
  const failedStep = (seq: number, over: Partial<JobStep> = {}) => step(seq, { status: "error", ...over });
  const marked = () => el.textContent!.includes(en.agent.quick.stepFailed);

  it("says so on the job's page, under the line it was said for", async () => {
    await openJobPage([line(1, SAID), step(2), failedStep(3)]);
    expect(result()).toContain(SAID);
    expect(result()).toContain(en.agent.quick.stepFailed);
    // The line was said before the step: above it, it would read as what comes next.
    expect(result().indexOf(SAID)).toBeLessThan(result().indexOf(en.agent.quick.stepFailed));
  });

  it("drops the mark once something else has worked", async () => {
    await openJobPage([line(1, SAID), failedStep(2), step(3)]);
    expect(marked()).toBe(false);
  });

  it("keeps it through a change of model and the agent's reason", async () => {
    await openJobPage([
      line(1, SAID),
      failedStep(2),
      step(3, { kind: "route", title: "Switched to Sonnet: a step failed" }),
      line(4, "The list has moved, so I will search the site."),
    ]);
    expect(result()).toContain(en.agent.quick.stepFailed);
    expect(result()).toContain("so I will search the site.");
    // Said after the step: the reason follows the mark.
    expect(result().indexOf(en.agent.quick.stepFailed)).toBeLessThan(result().indexOf("so I will search the site."));
  });

  it("does not call the user's no a step that didn't work", async () => {
    await openJobPage([line(1, SAID), failedStep(2, { result_summary: "The user said no to this. Don't try it again." })]);
    expect(marked()).toBe(false);
  });

  it("leaves a finished job without the mark", async () => {
    await openJobPage([line(1, SAID), failedStep(2)], { status: "done", headline: "Here are the prices." });
    expect(marked()).toBe(false);
  });

  it("says so in a working chat turn, with the steps folded", () => {
    const turn: ChatTurn = {
      id: "j1",
      user: "Find the price list",
      at: "2026-12-10T10:00:00Z",
      state: "working",
      answer: undefined,
      steps: [line(1, SAID), failedStep(2)],
      asks: [],
    };
    act(() => root.render(<ChatThread title="Prices" turns={[turn]} renderAsk={() => null} onRetry={() => {}} />));
    expect(el.querySelector(".aj-timeline")).toBeNull();
    expect(marked()).toBe(true);
  });
});

describe("A notice from the app while a job runs", () => {
  const notice = (seq: number, title: string) => step(seq, { title, status: "info" });
  const now = () => el.querySelector(".aj-now")?.textContent ?? "";

  it("is the line when the agent has said nothing yet", async () => {
    await openJobPage([notice(1, "Opening BrowserOS")]);
    expect(now()).toBe("Opening BrowserOS");
  });

  it("takes the place of words the agent said before it", async () => {
    await openJobPage([line(1, "I could not find it."), notice(2, "Not finished: looking further")]);
    expect(now()).toBe("Not finished: looking further");
  });

  it("gives way to the agent's next line, and to its next step", async () => {
    await openJobPage([notice(1, "Not finished: looking further"), line(2, "Checking the site's search next.")]);
    expect(now()).toBe("Checking the site's search next.");
    act(() => root.unmount());
    root = createRoot(el);
    await openJobPage([line(1, "I will open the shop."), notice(2, "Opening BrowserOS"), step(3)]);
    expect(now()).toBe("I will open the shop.");
  });
});
