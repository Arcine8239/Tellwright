// @vitest-environment happy-dom
// chat-5: the thread. Your message, then the agent's answer as the page's own words and tables, the
// steps behind it one fold away (the job's own StepRow, not a copy), and every ask it is waiting on
// once, in place, through the page's renderAsk (never a second card). Failed and over-long chats say
// so with a way forward.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";
import type { JobStep } from "../jobModel";
import { buildTurns, type ThreadView } from "./chatModel";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/bindings", () => ({
  commands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  events: { agent: { listen: async () => () => {} } },
}));

import { ChatThread, type ChatThreadProps, type ChatTurn } from "./ChatThread";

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
  title: `Step ${seq}`,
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
const turn = (over: Partial<ChatTurn> = {}): ChatTurn => ({
  id: "t1",
  user: "Compare the three laptops",
  at: "2026-12-10T10:00:00Z",
  state: "done",
  answer: "Here is the comparison.",
  steps: [step(1), step(2), step(3)],
  asks: [],
  ...over,
});
const ASK = { id: "ask-1" } as unknown as ChatTurn["asks"][number];
const fns = () => ({
  renderAsk: vi.fn((a: { id: string }) => <li key={a.id} data-ask={a.id}>{`ask card ${a.id}`}</li>),
  onRetry: vi.fn(),
  onNew: vi.fn(),
  onSaveCsv: vi.fn(),
  onSaveNote: vi.fn(),
});
type F = ReturnType<typeof fns>;
const show = (turns: ChatTurn[], f: F, props: Partial<ChatThreadProps> = {}) =>
  act(() => root.render(<ChatThread title="Laptop prices" turns={turns} {...(f as unknown as Omit<ChatThreadProps, "title" | "turns">)} {...props} />));
const btn = (name: RegExp) => [...el.querySelectorAll("button")].find((b) => name.test(b.textContent || b.getAttribute("aria-label") || "")) as HTMLButtonElement | undefined;

describe("the thread", () => {
  it("marks the step happening now, and only while the agent works", () => {
    const lives = () => [...el.querySelectorAll("li.aj-step")].map((li) => li.hasAttribute("data-live"));
    for (const [state, want] of [["working", [false, false, true]], ["waiting", [false, false, true]], ["done", [false, false, false]]] as const) {
      show([turn({ state })], fns());
      if (!el.querySelector("li.aj-step")) act(() => btn(/step/i)!.click());
      expect(lives(), state).toEqual(want);
    }
  });

  it("its title is the page's heading and can take focus", () => {
    show([turn()], fns());
    const h = el.querySelector("h1")!;
    expect(h.textContent).toBe("Laptop prices");
    expect(h.tabIndex).toBe(-1);
  });

  it("your message and the answer, each named for assistive tech, in order", () => {
    show([turn()], fns());
    const arts = [...el.querySelectorAll("article")];
    expect(arts.map((a) => a.getAttribute("aria-label"))).toEqual(["You", "Agent"]);
    expect(arts[0].textContent).toContain("Compare the three laptops");
    expect(arts[1].textContent).toContain("Here is the comparison.");
  });

  it("your words keep their line breaks and read in their own direction", () => {
    show([turn({ user: "line one\nline two" })], fns());
    const u = el.querySelector('article[aria-label="You"] [data-message]')!;
    expect(u.getAttribute("dir")).toBe("auto");
    expect(u.textContent).toBe("line one\nline two");
  });

  it("a table in the answer is a ChatTable and the words around it stay words", () => {
    const md = "Prices below.\n\n| Laptop | Price |\n| --- | --- |\n| A | 899 |\n| B | 1,099 |\n\nB costs more.";
    show([turn({ answer: md })], fns());
    expect(el.querySelectorAll("table")).toHaveLength(1);
    expect(el.textContent).toContain("Prices below.");
    expect(el.textContent).toContain("B costs more.");
    expect(el.querySelector('[role="region"]')?.getAttribute("aria-label")).toBe("Table: Laptop, 2 rows");
  });

  it("Save as CSV and Save as note hand the page which turn and which table", () => {
    const f = fns();
    const md = "| A | B |\n| --- | --- |\n| 1 | 2 |\n\ntext\n\n| C | D |\n| --- | --- |\n| 3 | 4 |";
    show([turn({ answer: md })], f);
    const csv = [...el.querySelectorAll("button")].filter((b) => /Save as CSV/.test(b.textContent ?? ""));
    expect(csv).toHaveLength(2);
    act(() => csv[1].click());
    expect(f.onSaveCsv).toHaveBeenCalledWith("t1", 1, undefined);
    const note = [...el.querySelectorAll("button")].filter((b) => /Save as note/.test(b.textContent ?? ""));
    act(() => note[0].click());
    expect(f.onSaveNote).toHaveBeenCalledWith("t1", 0, undefined);
  });

  it("a sorted table hands the page its row order with the turn and table", () => {
    const f = fns();
    show([turn({ answer: "| A | B |\n| --- | --- |\n| 2 | x |\n| 1 | y |" })], f);
    act(() => (el.querySelector("th button") as HTMLButtonElement).click());
    const csv = [...el.querySelectorAll("button")].find((b) => /Save as CSV/.test(b.textContent ?? ""))!;
    act(() => csv.click());
    expect(f.onSaveCsv).toHaveBeenCalledWith("t1", 0, [1, 0]);
  });
});

describe("the steps behind an answer", () => {
  it("one fold, closed, says how many; opening it shows the job's own step rows", () => {
    show([turn()], fns());
    const fold = btn(/Show every step \(3\)/)!;
    expect(fold.getAttribute("aria-expanded")).toBe("false");
    expect(el.querySelectorAll(".aj-step")).toHaveLength(0);
    act(() => fold.click());
    expect(btn(/Hide every step/)!.getAttribute("aria-expanded")).toBe("true");
    expect(el.querySelectorAll(".aj-step")).toHaveLength(3);
  });

  it("a turn with no steps has no fold", () => {
    show([turn({ steps: [] })], fns());
    expect(btn(/every step/i)).toBeUndefined();
  });
});

describe("waiting on you", () => {
  it("an ask is drawn once, by the page's renderAsk, inside the step it belongs to, and that fold is open", () => {
    const f = fns();
    const waiting = step(2, { kind: "approval", status: "waiting", request_id: "ask-1" });
    show([turn({ state: "waiting", answer: undefined, steps: [step(1), waiting], asks: [ASK] })], f);
    expect(el.querySelectorAll('[data-ask="ask-1"]')).toHaveLength(1);
    expect(f.renderAsk).toHaveBeenCalled();
    expect(el.querySelector(".aj-timeline")).toBeTruthy();
  });

  it("an ask with no step to sit at goes to a Waiting for you section, never hidden", () => {
    const f = fns();
    show([turn({ state: "waiting", answer: undefined, steps: [], asks: [ASK] })], f);
    expect(el.querySelectorAll('[data-ask="ask-1"]')).toHaveLength(1);
    expect(el.querySelector('section[aria-label="Waiting for you"]')).toBeTruthy();
  });

  it("the thread says in a status that it needs you, and when it is working", () => {
    show([turn({ state: "waiting", answer: undefined, asks: [ASK], steps: [] })], fns());
    expect(el.querySelector('[role="status"][data-thread-status]')?.textContent).toBe("Needs you");
    show([turn({ state: "working", answer: undefined, steps: [] })], fns());
    expect(el.querySelector('[role="status"][data-thread-status]')?.textContent).toBe("Working…");
    show([turn()], fns());
    expect(el.querySelector('[role="status"][data-thread-status]')?.textContent).toBe("");
  });

  it("while working there is a progress line, not an empty answer", () => {
    show([turn({ state: "working", answer: undefined, steps: [step(1)] })], fns());
    expect(el.querySelector('article[aria-label="Agent"]')?.textContent).toContain("Working on it");
    expect(el.querySelector('[role="status"][aria-label]')).toBeTruthy();
  });
});

describe("when it did not work", () => {
  it("failed: says why in an alert and Try again runs this turn again", () => {
    const f = fns();
    show([turn({ state: "failed", answer: undefined, error: "The page did not load." })], f);
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("The page did not load.");
    act(() => btn(/^Try again$/)!.click());
    expect(f.onRetry).toHaveBeenCalledWith("t1");
  });

  // A failed job as the page builds it: its answer step, and the core's headline as the reason.
  const ended = (words: string, headline: string) =>
    buildTurns(
      { thread: {}, messages: [{ job: "t1", text: "Book the court", status: "error", created_at: "2026-12-10T10:00:00Z", headline }] } as unknown as ThreadView,
      { t1: [step(1, { kind: "answer", result_full: words })] },
      [],
    );
  const times = (words: string) => el.textContent!.split(words).length - 1;

  it("failed: a stuck job's words appear once, with the failed state and Try again", () => {
    const f = fns();
    show(ended("I could not book it: the form is closed.", "I could not book it: the form is closed."), f);
    expect(times("I could not book it: the form is closed.")).toBe(1);
    expect(el.querySelector('article[data-state="failed"] [role="alert"]')?.textContent).toContain(en.agent.chat.thread.failedFallback);
    act(() => btn(/^Try again$/)!.click());
    expect(f.onRetry).toHaveBeenCalledWith("t1");
  });

  it("failed: a reason that differs from the answer is said under it", () => {
    show(ended("Half of the list.", "This job stopped at a spending limit."), fns());
    expect(times("Half of the list.")).toBe(1);
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("This job stopped at a spending limit.");
  });

  it("stopped: says so, and keeps what it had", () => {
    show([turn({ state: "stopped", answer: "Half of it." })], fns());
    expect(el.textContent).toContain("Stopped by you.");
    expect(el.textContent).toContain("Half of it.");
  });
});

describe("empty and long", () => {
  it("no turns yet: says what to do", () => {
    show([], fns());
    expect(el.textContent).toContain("Ask for something");
  });

  it("a very long chat says answers get better in a new one, with the button", () => {
    const f = fns();
    show([turn()], f, { ceiling: true });
    expect(el.textContent).toContain("This chat is getting long.");
    act(() => btn(/^New chat$/)!.click());
    expect(f.onNew).toHaveBeenCalledTimes(1);
  });
});

describe("a reply paused at its spending limit", () => {
  it("says so and offers Continue and Stop for that turn", () => {
    const f = fns();
    const onContinue = vi.fn();
    const onStop = vi.fn();
    show([turn({ id: "j9", state: "waiting", paused: true, answer: undefined, steps: [] })], f, { onContinue, onStop });
    expect(el.textContent).toContain("This reply is paused at its spending limit.");
    act(() => btn(/^Continue$/)!.click());
    act(() => btn(/^Stop$/)!.click());
    expect(onContinue).toHaveBeenCalledWith("j9");
    expect(onStop).toHaveBeenCalledWith("j9");
  });
  it("a turn that waits on an ask, not on money, has neither", () => {
    show([turn({ state: "waiting", answer: undefined, steps: [] })], fns(), { onContinue: vi.fn(), onStop: vi.fn() });
    expect(btn(/^Continue$/)).toBeUndefined();
    expect(el.textContent).not.toContain("spending limit");
  });
});
