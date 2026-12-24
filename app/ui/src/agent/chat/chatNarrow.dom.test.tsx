// @vitest-environment happy-dom
// cl-read18-M2: the chat list and the thread take turns (Daylight: at every width), so the control the user
// pressed to get to the other one is hidden with its pane. Focus goes to the pane that shows, never to the
// page body.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/bindings", () => ({
  commands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  events: { agent: { listen: async () => () => {} } },
}));
const api = vi.hoisted(() => ({ threadsList: vi.fn(), threadGet: vi.fn(), threadDelete: vi.fn(), threadUndelete: vi.fn(), jobSteps: vi.fn() }));
vi.mock("./chatApi", () => ({
  chatSend: vi.fn(),
  threadsList: api.threadsList,
  threadGet: api.threadGet,
  threadRename: vi.fn(),
  threadDelete: api.threadDelete,
  threadUndelete: api.threadUndelete,
  saveTable: vi.fn(),
  requestDecide: vi.fn(),
}));
vi.mock("../jobsApi", () => ({ jobSteps: api.jobSteps, jobStop: vi.fn(), jobSeen: vi.fn(), jobContinue: vi.fn() }));

import { ChatPage } from "./ChatPage";
import type { ThreadRow, ThreadView } from "./chatModel";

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
  vi.useFakeTimers();
  for (const f of Object.values(api)) f.mockReset();
  api.jobSteps.mockResolvedValue({ status: "ok", data: [] });
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const thread = (id: string, title: string): ThreadRow => ({
  id,
  title,
  created_at: "2026-12-10T09:00:00Z",
  updated_at: "2026-12-10T10:00:00Z",
  busy: false,
  waiting: false,
  messages: 1,
});
const T1 = thread("t1", "Laptop prices");
const T2 = thread("t2", "Trip comparison");
const read = (t: ThreadRow) => ({ status: "ok" as const, data: { thread: t, messages: [] } as ThreadView });
const flush = async () => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
};
const mount = async (threads: ThreadRow[] = [T1, T2]) => {
  api.threadsList.mockResolvedValue({ status: "ok", data: threads });
  api.threadGet.mockImplementation(async (id: string) => read(id === "t2" ? T2 : T1));
  await act(async () =>
    root.render(<ChatPage requests={[]} renderAsk={() => null} stepTick={null} onOpenSettings={vi.fn()} onTurnOnWork={vi.fn()} now={new Date(2026, 11, 10, 15, 0, 0)} />),
  );
  await flush();
};
const row = (id: string) => el.querySelector<HTMLElement>(`[data-chat-id="${id}"]`)!;
const button = (name: RegExp) => [...el.querySelectorAll("button")].find((b) => name.test(b.textContent ?? ""))!;
const heading = () => el.querySelector<HTMLElement>("#chat-thread-title")!;
// The user's press: the control takes focus, then is clicked.
const press = async (b: HTMLElement) => {
  await act(async () => {
    b.focus();
    b.click();
  });
  await flush();
};
// The thread's way back to the list ("Chats").
const backToList = () => press(el.querySelector<HTMLElement>(".chat-back")!);

describe("the list and the thread take turns", () => {
  it("opening a chat moves focus to its heading, with its own title on it", async () => {
    await mount();
    await backToList();
    let answer!: () => void;
    api.threadGet.mockImplementation(() => new Promise((done) => (answer = () => done(read(T2)))));
    await press(row("t2"));
    // Not yet: the heading still carries the chat that was open before.
    expect(document.activeElement).not.toBe(heading());
    await act(async () => answer());
    await flush();
    expect(document.activeElement).toBe(heading());
    expect(heading().textContent).toBe("Trip comparison");
  });

  it("going back to the list puts focus on the open chat's row", async () => {
    await mount();
    await backToList();
    expect(document.activeElement).toBe(row("t1"));
  });

  it("with no chats, going back puts focus on New chat", async () => {
    await mount([]);
    await backToList();
    expect(document.activeElement).toBe(button(/New chat/));
  });

  it("a chat brought back by Undo is the row focus returns to, not the one last focused", async () => {
    await mount();
    await backToList();
    api.threadDelete.mockResolvedValue({ status: "ok", data: null });
    api.threadUndelete.mockResolvedValue({ status: "ok", data: null });
    api.threadsList.mockResolvedValue({ status: "ok", data: [T2] });
    await act(async () => void row("t1").dispatchEvent(new KeyboardEvent("keydown", { key: "Delete", bubbles: true })));
    await flush();
    api.threadsList.mockResolvedValue({ status: "ok", data: [T1, T2] });
    await press(button(/Undo/));
    expect(document.activeElement).toBe(heading());
    await backToList();
    expect(document.activeElement).toBe(row("t1"));
  });

  it("New chat moves focus to the new chat's heading", async () => {
    await mount();
    await backToList();
    await press(button(/New chat/));
    expect(document.activeElement).toBe(heading());
    expect(heading().textContent).toBe("New chat");
  });

  it("a user who has moved on while the chat is read is left where they are", async () => {
    await mount();
    await backToList();
    let answer!: () => void;
    api.threadGet.mockImplementation(() => new Promise((done) => (answer = () => done(read(T2)))));
    await press(row("t2"));
    const box = el.querySelector("textarea")!;
    box.focus();
    await act(async () => answer());
    await flush();
    expect(document.activeElement).toBe(box);
  });

  it("chat.css shows one of the two at any width", () => {
    const css = readFileSync(join(process.cwd(), "src/agent/chat/chat.css"), "utf8").replace(/\r\n/g, "\n");
    expect(css).toContain('\n.chat[data-pane="thread"] .chat-list,\n.chat[data-pane="list"] .chat-main {\n  display: none;');
  });
});
