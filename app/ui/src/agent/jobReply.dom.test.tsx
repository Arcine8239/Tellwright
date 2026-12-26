// @vitest-environment happy-dom
// A reply box on an ended job's page: "try the other one", "keep going". The words go to the core,
// which makes the next job; the page then opens that one.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import type { AgentJobs } from "@/bindings";
import { MAX_JOB_CHARS } from "./jobLimit";

const h = vi.hoisted(() => ({ invoke: vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: unknown) => h.invoke(cmd, args) }));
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

const sent = () => h.invoke.mock.calls.filter(([cmd]) => cmd === "agent_job_reply").map(([, args]) => args);
const NEXT = { thread: "t9", job: "j2" };

let root: Root;
let el: HTMLDivElement;
const onOpen = vi.fn();
const onRetry = vi.fn();
beforeEach(() => {
  h.invoke.mockReset().mockImplementation(async (cmd) => (cmd === "agent_job_reply" ? NEXT : cmd === "agent_job_steps" ? [] : null));
  onOpen.mockReset();
  onRetry.mockReset();
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const job = (id: string, over: Record<string, unknown> = {}) => ({
  id,
  text: "Find the pool hours",
  status: "error",
  created_at: "2026-12-10T10:00:00Z",
  due_at: null,
  late: false,
  cost_usd: 0.02,
  headline: "I could not open the page.",
  source: "voice",
  models: [],
  started_at: "2026-12-10T10:00:01Z",
  ended_at: "2026-12-10T10:01:00Z",
  input_tokens: 0,
  output_tokens: 0,
  seen: true,
  seen_at: "2026-12-10T10:02:00Z",
  can_reply: true,
  ...over,
});

const page = (rows: ReturnType<typeof job>[], open: string | null = "j1") =>
  act(async () =>
    root.render(
      <Jobs
        jobs={{ jobs: rows, schedules: [] } as unknown as AgentJobs}
        requests={[]}
        log={[]}
        failed={{}}
        onRetry={onRetry}
        renderAsk={() => null}
        stepTick={null}
        open={open}
        onOpen={onOpen}
      />,
    ),
  );

const box = () => el.querySelector<HTMLTextAreaElement>(`textarea[aria-label="${en.agent.jobs.reply.label}"]`);
const send = () => [...el.querySelectorAll("button")].find((b) => b.textContent === en.agent.chat.composer.send)!;
const type = (words: string) =>
  act(() => {
    const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    set.call(box(), words);
    box()!.dispatchEvent(new Event("input", { bubbles: true }));
  });
const press = (init: KeyboardEventInit) =>
  act(async () => {
    box()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...init }));
  });
const click = () => act(async () => send().click());

describe("The reply box on a job's page", () => {
  it.each(["done", "error", "cancelled", "declined"])("is there on a %s job that can be answered", async (status) => {
    await page([job("j1", { status })]);
    expect(box()).not.toBeNull();
  });

  it("is not there when the core says the job can't be answered", async () => {
    await page([job("j1", { can_reply: false })]);
    expect(box()).toBeNull();
  });

  it("is not there while the job is still going", async () => {
    await page([job("j1", { status: "running", headline: null, ended_at: null })]);
    expect(box()).toBeNull();
  });

  it("sends the words once, and empties the box", async () => {
    await page([job("j1")]);
    await type("  try the other address  ");
    await click();
    expect(sent()).toEqual([{ job: "j1", text: "try the other address" }]);
    expect(box()!.value).toBe("");
    expect(el.textContent).toContain(en.agent.jobs.reply.sent);
  });

  it("opens the new job once the list has it", async () => {
    await page([job("j1")]);
    await type("keep going");
    await click();
    expect(onRetry).toHaveBeenCalledWith("jobs");
    expect(onOpen).not.toHaveBeenCalled();
    await page([job("j2", { status: "running", headline: null }), job("j1")]);
    expect(onOpen).toHaveBeenCalledWith("j2");
  });

  it("does not pull the user back if they left the page first", async () => {
    await page([job("j1"), job("j3")]);
    await type("keep going");
    await click();
    await page([job("j1"), job("j3")], "j3");
    await page([job("j2", { status: "running" }), job("j1"), job("j3")], "j3");
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("Enter sends; Shift+Enter and an input method's Enter do not", async () => {
    await page([job("j1")]);
    await type("keep going");
    await press({ shiftKey: true });
    await press({ isComposing: true });
    expect(sent()).toEqual([]);
    await press({});
    expect(sent()).toHaveLength(1);
  });

  it("sends nothing while the box is empty", async () => {
    await page([job("j1")]);
    await type("   ");
    expect(send().disabled).toBe(true);
    await press({});
    expect(sent()).toEqual([]);
  });

  it("refuses a message over the job limit and says by how much", async () => {
    await page([job("j1")]);
    await type("a".repeat(MAX_JOB_CHARS + 2));
    expect(send().disabled).toBe(true);
    expect(el.textContent).toContain("Too long by 2 characters.");
    await press({});
    expect(sent()).toEqual([]);
  });

  it("can't be sent twice while the first is on its way", async () => {
    h.invoke.mockImplementation((cmd) => (cmd === "agent_job_reply" ? new Promise(() => {}) : Promise.resolve([])));
    await page([job("j1")]);
    await type("keep going");
    await click();
    await click();
    await press({});
    expect(sent()).toHaveLength(1);
  });

  it("a refused send keeps the words and says why", async () => {
    h.invoke.mockImplementation((cmd) =>
      cmd === "agent_job_reply" ? Promise.reject("That chat is still working on your last message.") : Promise.resolve([]),
    );
    await page([job("j1")]);
    await type("keep going");
    await click();
    expect(box()!.value).toBe("keep going");
    expect(el.querySelector('[role="alert"]')!.textContent).toBe(en.agent.chat.page.busy);
    expect(onRetry).not.toHaveBeenCalledWith("jobs");
  });
});
