// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import { TaskCard } from "./TaskCard";
import { writeTicks } from "./ticks";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: async () => {} }));
const h = vi.hoisted(() => ({ marks: [] as [number, string, boolean][], fail: false }));
vi.mock("@/ipc", () => ({
  ipc: {
    meeting: {
      meetingTaskMark: (id: number, task: string, done: boolean) => {
        h.marks.push([id, task, done]);
        return Promise.resolve(h.fail ? { status: "error", error: "locked" } : { status: "ok", data: null });
      },
    },
  },
}));

// Node's own `localStorage` global (undefined without a file) hides the test window's.
const stored = new Map<string, string>();
vi.stubGlobal("localStorage", {
  getItem: (key: string) => stored.get(key) ?? null,
  setItem: (key: string, value: string) => void stored.set(key, value),
  removeItem: (key: string) => void stored.delete(key),
  clear: () => stored.clear(),
});

let root: Root;
let host: HTMLElement;
const tasks = [
  { markdown: "Mei: fix the retry", line: "Mei: fix the retry", unsure: false, marked: false },
  { markdown: "Jordan: mention the page", line: "Jordan: mention the page (owner unsure)", unsure: true, marked: false },
];
const mount = () => {
  root = createRoot(host);
  act(() => root.render(<TaskCard meeting={4} tasks={tasks} />));
};
const boxes = () => Array.from(host.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'));

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});
beforeEach(() => {
  localStorage.clear();
  h.marks = [];
  h.fail = false;
  host = document.createElement("div");
  document.body.append(host);
  mount();
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("a task's tick", () => {
  it("is written in ink through a ticked box only, and drawn only when ticked here", () => {
    const ink = () => [...host.querySelectorAll(".w-inktick")].map((svg) => svg.classList.contains("meeting-tasks__tick--still"));
    expect(ink()).toEqual([]);
    act(() => boxes()[1]!.click());
    expect(ink()).toEqual([false]);
    act(() => root.unmount());
    mount();
    expect(ink()).toEqual([true]);
  });

  it("is there again when the meeting is opened again, and keeps no words", () => {
    act(() => boxes()[1]!.click());
    act(() => root.unmount());
    mount();
    expect(boxes().map((b) => b.checked)).toEqual([false, true]);
    expect(localStorage.getItem("whisper.meeting.ticks.4")).not.toContain("Jordan");
  });

  it("leaves nothing stored once the last one is cleared", () => {
    act(() => boxes()[0]!.click());
    act(() => boxes()[0]!.click());
    expect(localStorage.getItem("whisper.meeting.ticks.4")).toBeNull();
    writeTicks(4, new Set());
  });

  it("asks the core to mark the file, and to unmark it", async () => {
    await act(async () => boxes()[1]!.click());
    await act(async () => boxes()[1]!.click());
    expect(h.marks).toEqual([
      [4, "Jordan: mention the page (owner unsure)", true],
      [4, "Jordan: mention the page (owner unsure)", false],
    ]);
  });

  it("writes a tick the file lacks when it opens", async () => {
    await act(async () => boxes()[0]!.click());
    act(() => root.unmount());
    h.marks = [];
    mount();
    await act(async () => {});
    expect(h.marks).toEqual([[4, "Mei: fix the retry", true]]);
  });

  it("says when the summary file couldn't be updated", async () => {
    h.fail = true;
    await act(async () => boxes()[0]!.click());
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(en.meetings.tasks.notWritten);
    expect(boxes()[0]!.checked).toBe(true);
  });

  it("says an unsure owner beside the task, not inside it", () => {
    const [, second] = Array.from(host.querySelectorAll("li"));
    expect(second!.querySelector(".meeting-tasks__unsure")?.textContent).toBe(en.meetings.tasks.unsure);
  });
});
