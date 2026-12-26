// @vitest-environment happy-dom
// Daylight quick select: the running task, recent chats and four actions. It never approves (d233).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import "@/i18n";
import { Quick } from "./Quick";
import type { QuickRead } from "./quickData";

const invoke = vi.fn();
const emit = vi.fn(() => Promise.resolve());
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));
vi.mock("@tauri-apps/api/event", () => ({ emit: (...a: unknown[]) => emit(...(a as [])), listen: () => Promise.resolve(() => {}) }));

const READ: QuickRead = {
  running: [
    { job: "j2", thread: "t2", title: "Compare three monitors", step: "Reading prices", waiting: false },
    { job: "j1", thread: "t1", title: "Book list for physics", step: null, waiting: false },
  ],
  recent: [
    { thread: "t3", title: "Email the table to Sam", status: "needs_you", at: "2026-12-24T14:00:00Z" },
    { thread: "t4", title: "Tea", status: "failed", at: "2026-12-24T13:00:00Z" },
  ],
  waiting: 1,
};

let el: HTMLDivElement;
let root: Root;
const calls: string[] = [];
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  calls.length = 0;
  invoke.mockReset();
  emit.mockClear();
  el = document.body.appendChild(document.createElement("div"));
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const show = async (read: QuickRead | null, onClose = vi.fn()) => {
  invoke.mockImplementation(async (cmd: string) => {
    calls.push(cmd);
    if (cmd !== "agent_quick_read") return null;
    if (!read) throw new Error("no core");
    // A new object each time, as over IPC: React skips an update that hands it the same one.
    return structuredClone(read);
  });
  await act(async () => root.render(<Quick tick={0} onClose={onClose} onDone={() => {}} onStopped={() => {}} />));
  return onClose;
};
const button = (name: RegExp) =>
  [...el.querySelectorAll("button")].find((b) => name.test(b.getAttribute("aria-label") ?? b.textContent ?? ""));
const click = (b: HTMLElement | undefined) => act(async () => b!.click());
const sent = () => emit.mock.calls.map((c) => [...(c as unknown[])]);

test("shows the newest task, its live step, how many more, and the recent chats with their status", async () => {
  await show(READ);
  expect(el.textContent).toContain("Compare three monitors");
  expect(el.textContent).toContain("Reading prices");
  expect(el.textContent).toContain("1 more");
  expect(el.textContent).not.toContain("Book list for physics");
  expect(button(/Email the table to Sam/)!.textContent).toContain("Needs your yes");
  expect(button(/Tea/)!.textContent).toContain("Didn’t work");
});

test("nothing in it approves, allows or sends: needs-your-yes only opens the chat", async () => {
  await show(READ);
  expect([...el.querySelectorAll("button")].filter((b) => /approve|allow|^yes$|send|continue/i.test(b.textContent ?? ""))).toEqual([]);
  await click(button(/Email the table to Sam/));
  expect(sent()).toContainEqual(["agent-open-panel", { chat: true, thread: "t3" }]);
  expect(calls.filter((c) => /decide|continue/.test(c))).toEqual([]);
});

test("opening never puts the focus on Talk: the dialog holds it until the read is in", async () => {
  let answer!: (r: QuickRead) => void;
  invoke.mockImplementation((cmd: string) => (cmd === "agent_quick_read" ? new Promise<QuickRead>((done) => (answer = done)) : null));
  await act(async () => root.render(<Quick tick={0} onClose={() => {}} onDone={() => {}} onStopped={() => {}} />));
  const dialog = el.querySelector('[role="dialog"]');
  expect(document.activeElement).toBe(dialog);
  await act(async () => answer({ running: [], recent: [], waiting: 0 }));
  expect(document.activeElement).toBe(button(/^Open chat$/));
});

test("after a failed read the focus is on a control that opens no microphone", async () => {
  await show(null);
  expect(document.activeElement).toBe(button(/^Open chat$/));
});

test("Stop leaves the focus inside, not on the next task's Stop", async () => {
  await show(READ);
  act(() => button(/^Stop$/)!.focus());
  await click(button(/^Stop$/));
  await act(async () => {}); // the read after the stop lands
  expect(document.activeElement).toBe(button(/^Open chat$/));
});

test("Stop stops that one job", async () => {
  await show(READ);
  await click(button(/^Stop$/));
  expect(invoke).toHaveBeenCalledWith("agent_job_stop", { job: "j2" });
});

test("Talk asks for the microphone only on the click", async () => {
  await show(READ);
  expect(sent().filter((c) => c[0] === "agent-talk")).toEqual([]);
  await click(button(/Talk to the agent/));
  expect(sent().filter((c) => c[0] === "agent-talk")).toHaveLength(1);
});

test("with nothing running it says so and offers the one-line box", async () => {
  await show({ running: [], recent: [], waiting: 0 });
  expect(el.textContent).toContain("Nothing running");
  expect(el.querySelector("input")!.getAttribute("aria-label")).toBe("Ask for anything");
});

test("a failed read still leaves the four actions", async () => {
  await show(null);
  for (const name of [/Talk to the agent/, /New note/, /Start a timer/, /Start meeting notes/]) expect(button(name), String(name)).toBeDefined();
  expect(el.textContent).not.toContain("Nothing running");
});

test("arrows, Home and End move between its controls; Escape leaves the timer page, then closes", async () => {
  const onClose = await show(READ);
  const press = (key: string) =>
    act(() => void document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true })));
  const all = [...el.querySelectorAll<HTMLElement>("button")];
  act(() => all[0].focus());
  press("ArrowDown");
  expect(document.activeElement).toBe(all[1]);
  press("ArrowUp");
  press("ArrowUp");
  expect(document.activeElement).toBe(all[all.length - 1]);
  press("Home");
  expect(document.activeElement).toBe(all[0]);
  await click(button(/Start a timer/));
  expect(button(/^5 minutes$/)).toBeDefined();
  press("Escape");
  expect(button(/^5 minutes$/)).toBeUndefined();
  expect(onClose).not.toHaveBeenCalled();
  press("Escape");
  expect(onClose).toHaveBeenCalledWith(true);
});

test("a last step that failed says so beside the agent's line", async () => {
  const [now] = READ.running;
  await show({ ...READ, running: [{ ...now, step: "The page is gone, so I will search for it.", step_failed: true }] });
  expect(el.textContent).toContain("The last step didn’t work");
  expect(el.textContent).toContain("The page is gone, so I will search for it.");
});

test("a last step that worked says nothing about failing", async () => {
  await show(READ);
  expect(el.textContent).not.toContain("The last step didn’t work");
});
