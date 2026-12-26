// @vitest-environment happy-dom
// What the agent learned at walls: "Learned:" lines at the end of the job that saved them, with Undo,
// and a tab where the user reads, edits and deletes them.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import type { AgentJobs } from "@/bindings";

const h = vi.hoisted(() => ({ invoke: vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: unknown) => h.invoke(cmd, args) }));
vi.mock("@/bindings", () => {
  const answers: Record<string, unknown> = {
    agentState: { state: "idle", badge: 0, detail: null },
    agentKeyPresent: true,
    agentRequestsList: [],
    agentJobsList: { schedules: [], jobs: [], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 },
    agentThreadsList: [],
  };
  return {
    commands: new Proxy(
      {},
      {
        get: (_t, name: string) =>
          // The lesson calls go by name, to the invoke above.
          name.startsWith("lesson") ? undefined : async () => ({ status: "ok", data: answers[name] ?? null }),
      },
    ),
    events: { agent: { listen: async () => () => {} } },
  };
});
vi.mock("./agentKey", () => ({ useAgentKey: () => null }));

import { AgentPanel } from "./Panel";
import { Jobs } from "./Jobs";
import { ChatThread, type ChatTurn } from "./chat/ChatThread";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

const lesson = (id: number, over: Record<string, unknown> = {}) => ({
  id,
  job: "j1",
  site: "pool.example",
  shortcut: null,
  problem: "The hours page was empty",
  cause: "The hours moved under Visit",
  worked: "Open Visit, then Hours",
  created_at: "2026-12-10T10:00:00Z",
  updated_at: "2026-12-10T10:00:00Z",
  ...over,
});

let lessons: ReturnType<typeof lesson>[];
const calls = (cmd: string) => h.invoke.mock.calls.filter(([c]) => c === cmd).map(([, a]) => a);

let root: Root;
let el: HTMLDivElement;
beforeEach(() => {
  lessons = [lesson(1), lesson(2, { job: "j9", worked: "Ask for the table by name", site: null, shortcut: "club" })];
  h.invoke.mockReset().mockImplementation(async (cmd, args) => {
    if (cmd === "lessons_list") return structuredClone(lessons);
    if (cmd === "agent_job_steps") return [];
    if (cmd === "lesson_delete") lessons = lessons.filter((l) => l.id !== (args as { id: number }).id);
    return null;
  });
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const settle = () => act(async () => new Promise((r) => setTimeout(r, 20)));
const buttons = () => [...el.querySelectorAll<HTMLButtonElement>("button")];
const named = (name: string) => buttons().find((b) => (b.getAttribute("aria-label") ?? b.textContent) === name)!;
const click = async (b: HTMLElement) => {
  await act(async () => b.click());
  await settle();
};
const alert = () => el.querySelector('[role="alert"]')?.textContent;

const job = (over: Record<string, unknown> = {}) => ({
  id: "j1",
  text: "Find the pool hours",
  status: "done",
  created_at: "2026-12-10T10:00:00Z",
  due_at: null,
  late: false,
  cost_usd: 0.02,
  headline: "The pool opens at 9.",
  source: "typed",
  models: [],
  started_at: "2026-12-10T10:00:01Z",
  ended_at: "2026-12-10T10:01:00Z",
  input_tokens: 0,
  output_tokens: 0,
  seen: true,
  seen_at: "2026-12-10T10:02:00Z",
  ...over,
});
async function jobPage(over: Record<string, unknown> = {}) {
  await act(async () =>
    root.render(
      <Jobs
        jobs={{ jobs: [job(over)], schedules: [] } as unknown as AgentJobs}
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
  await settle();
}
const learned = () => el.querySelector(".aj-learned");

describe("Learned lines at the end of a job's page", () => {
  it("are this job's lessons only, after its steps", async () => {
    await jobPage();
    expect(learned()!.textContent).toContain("Learned: Open Visit, then Hours");
    expect(learned()!.textContent).toContain("The hours page was empty");
    expect(learned()!.textContent).toContain("The hours moved under Visit");
    expect(learned()!.textContent).not.toContain("Ask for the table by name");
    expect(el.querySelector('[data-testid="job-detail"]')!.lastElementChild).toBe(learned());
  });

  it("are not there when the job learned nothing, or the core can't say", async () => {
    lessons = [];
    await jobPage();
    expect(learned()).toBeNull();
    h.invoke.mockRejectedValue("no such command");
    await jobPage({ status: "error" });
    expect(learned()).toBeNull();
  });

  it("show one saved while the job ran", async () => {
    lessons = [];
    await jobPage({ status: "running", headline: null });
    expect(learned()).toBeNull();
    lessons = [lesson(1)];
    await jobPage();
    expect(learned()!.textContent).toContain("Open Visit, then Hours");
  });

  it("Undo deletes that lesson and says so", async () => {
    await jobPage();
    await click(named("Undo: Open Visit, then Hours"));
    expect(calls("lesson_delete")).toEqual([{ id: 1 }]);
    expect(learned()!.textContent).not.toContain("Open Visit, then Hours");
    expect(learned()!.querySelector('[role="status"]')!.textContent).toBe(en.agent.lessons.removed);
  });

  it("an Undo that fails keeps the line and says why", async () => {
    h.invoke.mockImplementation(async (cmd) => {
      if (cmd === "lessons_list") return structuredClone(lessons);
      if (cmd === "lesson_delete") return Promise.reject("the database is busy");
      return cmd === "agent_job_steps" ? [] : null;
    });
    await jobPage();
    await click(named("Undo: Open Visit, then Hours"));
    expect(learned()!.textContent).toContain("Open Visit, then Hours");
    expect(alert()).toContain("the database is busy");
  });

  it("shows no hidden or direction controls", async () => {
    lessons = [lesson(1, { worked: "Open\u202E Visit\u200B" })];
    await jobPage();
    expect(learned()!.textContent).toContain("Open Visit");
    expect(learned()!.textContent).not.toMatch(/[\u202E\u200B]/);
  });
});

async function lessonsTab() {
  await act(async () => root.render(<AgentPanel />));
  await settle();
  await click(el.querySelector<HTMLButtonElement>("#agent-tab-lessons")!);
}
const type = (field: string, words: string) => {
  const label = [...el.querySelectorAll("label")].find((l) => l.querySelector(".agent-field__label")?.textContent === field)!;
  const input = label.querySelector("input")!;
  return act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, words);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
};
const rows = () => [...el.querySelectorAll(".agent-lesson")];

describe("The Lessons tab", () => {
  it("lists every lesson with what went wrong, the cause, what worked and what it is about", async () => {
    await lessonsTab();
    expect(rows()).toHaveLength(2);
    for (const words of ["pool.example", "The hours page was empty", "The hours moved under Visit", "Open Visit, then Hours"])
      expect(rows()[0].textContent).toContain(words);
    expect(rows()[1].textContent).toContain("Shortcut: club");
  });

  it("says when nothing has been learned", async () => {
    lessons = [];
    await lessonsTab();
    expect(el.textContent).toContain(en.agent.lessons.emptyTitle);
  });

  it("a list that can't be read says so, never that it is empty", async () => {
    h.invoke.mockRejectedValue("no such command");
    await lessonsTab();
    expect(el.textContent).toContain(en.agent.lessons.loadFailed);
    expect(el.textContent).not.toContain(en.agent.lessons.emptyTitle);
  });

  it("saves an edit with the empty fields as none, and reads the list again", async () => {
    await lessonsTab();
    await click(named("Edit: Open Visit, then Hours"));
    await type("What worked", "  Open Visit, then Opening hours  ");
    await type("Site", " ");
    await click(named("Save"));
    expect(calls("lesson_update")).toEqual([
      {
        id: 1,
        lesson: {
          site: null,
          shortcut: null,
          problem: "The hours page was empty",
          cause: "The hours moved under Visit",
          worked: "Open Visit, then Opening hours",
        },
      },
    ]);
    expect(el.querySelector(".agent-lessons form")).toBeNull();
    expect(calls("lessons_list").length).toBeGreaterThan(1);
  });

  it("won't save an empty field, or one over 200 characters", async () => {
    await lessonsTab();
    await click(named("Edit: Open Visit, then Hours"));
    await type("Cause", "  ");
    expect(named("Save").disabled).toBe(true);
    await type("Cause", "é".repeat(201));
    expect(named("Save").disabled).toBe(true);
    expect(el.textContent).toContain("At most 200 characters");
    await type("Cause", "é".repeat(200));
    expect(named("Save").disabled).toBe(false);
  });

  it("deletes only after a second yes", async () => {
    await lessonsTab();
    await click(named("Delete: Open Visit, then Hours"));
    expect(calls("lesson_delete")).toEqual([]);
    await click(named("Delete"));
    expect(calls("lesson_delete")).toEqual([{ id: 1 }]);
    expect(rows()).toHaveLength(1);
  });

  it("a delete that fails says why", async () => {
    h.invoke.mockImplementation(async (cmd) => {
      if (cmd === "lessons_list") return structuredClone(lessons);
      if (cmd === "lesson_delete") return Promise.reject("the database is busy");
      return null;
    });
    await lessonsTab();
    await click(named("Delete: Open Visit, then Hours"));
    await click(named("Delete"));
    expect(alert()).toContain("the database is busy");
    expect(rows()).toHaveLength(2);
  });
});

// vb-a12 (FE-4): the core keeps direction overrides out of lines only; on screen every field of a
// lesson is its own isolate, so no field can reorder the words beside it.
describe("Each field of a lesson is isolated", () => {
  const FIELDS = {
    site: "\u05D0\u05EA\u05E8.example",
    shortcut: "\u05DE\u05D5\u05E2\u05D3\u05D5\u05DF 9",
    problem: "Page 2 was \u202Eempty",
    cause: "\u05E9\u05DC\u05D5\u05DD 12:30!",
    worked: "Open \u2067Visit (1)\u2069",
  };
  const CLEAN = Object.values(FIELDS).map((v) => v.replace(/[\u202E\u2067\u2069]/g, ""));
  const isolates = (within: Element) => [...within.querySelectorAll("bdi")].map((b) => b.textContent);

  it("on the job's page", async () => {
    lessons = [lesson(1, FIELDS)];
    await jobPage();
    for (const words of CLEAN.slice(2)) expect(isolates(learned()!)).toContain(words);
    expect(learned()!.textContent).not.toMatch(/[\u202E\u2067\u2069]/);
  });

  it("on the Lessons tab, the site and shortcut too", async () => {
    lessons = [lesson(1, FIELDS)];
    await lessonsTab();
    for (const words of CLEAN) expect(isolates(rows()[0])).toContain(words);
    expect(rows()[0].textContent).not.toMatch(/[\u202E\u2067\u2069]/);
  });
});

// VC (FE-4): a job asked for in the chat ends with its lines there too, and a lesson that was already
// gone leaves the page when the user tries to remove it.
const chatTurn = (id: string, over: Partial<ChatTurn> = {}): ChatTurn => ({
  id,
  user: "Find the pool hours",
  at: "2026-12-10T10:00:00Z",
  state: "done",
  answer: "It opens at 9.",
  steps: [],
  asks: [],
  ...over,
});
async function chat(turns: ChatTurn[]) {
  await act(async () => root.render(<ChatThread title="Pool" turns={turns} renderAsk={() => null} onRetry={() => {}} />));
  await settle();
}
const answers = () => [...el.querySelectorAll(".th-agent")];

describe("Learned lines in the chat", () => {
  it("end the answer whose job saved them, with one read for the whole chat", async () => {
    await chat([chatTurn("j1"), chatTurn("j9"), chatTurn("j5")]);
    const lines = answers().map((a) => a.querySelector(".aj-learned"));
    expect(lines[0]!.textContent).toContain("Open Visit, then Hours");
    expect(lines[0]!.textContent).not.toContain("Ask for the table by name");
    expect(lines[1]!.textContent).toContain("Ask for the table by name");
    expect(lines[2]).toBeNull();
    expect(answers()[0].lastElementChild).toBe(lines[0]);
    expect(calls("lessons_list")).toHaveLength(1);
  });

  it("appear when the job ends", async () => {
    lessons = [];
    await chat([chatTurn("j1", { state: "working", answer: undefined })]);
    lessons = [lesson(1)];
    await chat([chatTurn("j1")]);
    expect(el.querySelector(".aj-learned")!.textContent).toContain("Open Visit, then Hours");
  });

  it("Undo removes that lesson and leaves the other answer's", async () => {
    await chat([chatTurn("j1"), chatTurn("j9")]);
    await click(named("Undo: Open Visit, then Hours"));
    expect(calls("lesson_delete")).toEqual([{ id: 1 }]);
    expect(answers()[0].textContent).not.toContain("Open Visit, then Hours");
    expect(answers()[0].textContent).toContain(en.agent.lessons.removed);
    expect(answers()[1].textContent).toContain("Ask for the table by name");
  });
});

describe("A lesson that is already gone", () => {
  const gone = () =>
    h.invoke.mockImplementation(async (cmd, args) => {
      if (cmd === "lessons_list") return structuredClone(lessons);
      if (cmd === "lesson_delete") {
        lessons = lessons.filter((l) => l.id !== (args as { id: number }).id);
        return Promise.reject("that lesson is gone");
      }
      return cmd === "agent_job_steps" ? [] : null;
    });

  it("leaves the job's page on Undo, and the page says why", async () => {
    gone();
    await jobPage();
    await click(named("Undo: Open Visit, then Hours"));
    expect(learned()!.textContent).not.toContain("Open Visit, then Hours");
    expect(alert()).toContain("that lesson is gone");
  });

  it("leaves the Lessons tab on Delete, and the tab says why", async () => {
    gone();
    await lessonsTab();
    await click(named("Delete: Open Visit, then Hours"));
    await click(named("Delete"));
    expect(rows()).toHaveLength(1);
    expect(alert()).toContain("that lesson is gone");
  });
});
