// @vitest-environment happy-dom
// chat-5: the Chat page. It lists the chats, opens one, sends, renames, deletes with a 30 s undo,
// retries, stops, starts a save and re-reads when a step arrives. It draws nothing itself: every
// piece is a component of its own, and every call goes through chatApi (mocked here).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";
import type { JobStep } from "../jobModel";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/bindings", () => ({
  commands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  events: { agent: { listen: async () => () => {} } },
}));
const api = vi.hoisted(() => ({
  chatSend: vi.fn(),
  threadsList: vi.fn(),
  threadGet: vi.fn(),
  threadRename: vi.fn(),
  threadDelete: vi.fn(),
  threadUndelete: vi.fn(),
  saveTable: vi.fn(),
  jobSteps: vi.fn(),
  jobStop: vi.fn(),
  jobContinue: vi.fn(),
  requestDecide: vi.fn(),
  reveal: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: api.reveal }));
vi.mock("./chatApi", () => ({
  chatSend: api.chatSend,
  threadsList: api.threadsList,
  threadGet: api.threadGet,
  threadRename: api.threadRename,
  threadDelete: api.threadDelete,
  threadUndelete: api.threadUndelete,
  saveTable: api.saveTable,
  requestDecide: api.requestDecide,
}));
vi.mock("../jobsApi", () => ({ jobSteps: api.jobSteps, jobStop: api.jobStop, jobSeen: vi.fn(), jobContinue: api.jobContinue }));

import { ChatPage, type ChatPageProps } from "./ChatPage";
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
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
  vi.useRealTimers();
});

const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const err = (error: string) => ({ status: "error" as const, error });
const thread = (id: string, title: string, over: Partial<ThreadRow> = {}): ThreadRow => ({
  id,
  title,
  created_at: "2026-12-10T09:00:00Z",
  updated_at: "2026-12-10T10:00:00Z",
  busy: false,
  waiting: false,
  messages: 1,
  ...over,
});
const T1 = thread("t1", "Laptop prices");
const T2 = thread("t2", "Trip comparison");
const view = (t: ThreadRow, jobs: [string, string][]): ThreadView => ({
  thread: t,
  messages: jobs.map(([job, status]) => ({ job, text: `ask ${job}`, status, created_at: "2026-12-10T10:00:00Z", headline: null })),
});
const answerStep = (text: string): JobStep =>
  ({ seq: 1, at: "2026-12-10T10:00:00Z", kind: "answer", model: null, title: "Final answer", input: null, result_summary: null, result_full: text, thinking: null, status: "ok", duration_ms: 1, input_tokens: 0, output_tokens: 0, cost_usd: 0, decided: null, answered_by: null, answered_at: null }) as JobStep;

function setup(threads: ThreadRow[], views: Record<string, ThreadView> = {}, steps: Record<string, JobStep[]> = {}) {
  api.threadsList.mockResolvedValue(ok(threads));
  api.threadGet.mockImplementation(async (id: string) => (views[id] ? ok(views[id]) : err("no such chat")));
  api.jobSteps.mockImplementation(async (job: string) => ok(steps[job] ?? []));
}
const props = (over: Partial<ChatPageProps> = {}): ChatPageProps => ({
  requests: [],
  renderAsk: () => null,
  stepTick: null,
  onOpenSettings: vi.fn(),
  onTurnOnWork: vi.fn(),
  now: new Date(2026, 11, 10, 15, 0, 0),
  ...over,
});
const flush = async () => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
};
const mount = async (p: Partial<ChatPageProps> = {}) => {
  await act(async () => root.render(<ChatPage {...props(p)} />));
  await flush();
};
const btn = (name: RegExp) => [...el.querySelectorAll("button")].find((b) => name.test(b.textContent || b.getAttribute("aria-label") || "")) as HTMLButtonElement | undefined;
const rows = () => [...el.querySelectorAll("[data-chat-open]")].map((n) => n.querySelector("[data-chat-title]")?.textContent);
const type = async (text: string) => {
  const box = el.querySelector("textarea")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
};
const click = async (b: HTMLElement | undefined) => {
  await act(async () => b!.click());
  await flush();
};

describe("opening", () => {
  it("lists the chats, opens the newest, and shows its messages and answer", async () => {
    setup([T1, T2], { t1: view(T1, [["j1", "done"]]) }, { j1: [answerStep("Here is the comparison.")] });
    await mount();
    expect(rows()).toEqual(["Laptop prices", "Trip comparison"]);
    expect(api.threadGet).toHaveBeenCalledWith("t1");
    expect(el.querySelector("h1")?.textContent).toBe("Laptop prices");
    expect(el.textContent).toContain("ask j1");
    expect(el.textContent).toContain("Here is the comparison.");
  });

  it("clicking another chat opens it", async () => {
    setup([T1, T2], { t1: view(T1, [["j1", "done"]]), t2: view(T2, [["j2", "done"]]) });
    await mount();
    await click(el.querySelectorAll<HTMLElement>("[data-chat-open]")[1]);
    expect(api.threadGet).toHaveBeenLastCalledWith("t2");
    expect(el.querySelector("h1")?.textContent).toBe("Trip comparison");
  });

  it("a failed list is an alert with Try again that reads it again", async () => {
    api.threadsList.mockResolvedValueOnce(err("chat isn't built yet"));
    await mount();
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("Couldn't load your chats.");
    api.threadsList.mockResolvedValueOnce(ok([T1]));
    api.threadGet.mockResolvedValue(ok(view(T1, [])));
    api.jobSteps.mockResolvedValue(ok([]));
    await click(btn(/^Try again$/));
    expect(rows()).toEqual(["Laptop prices"]);
  });

  it("no chats: the empty state, and the composer starts the first one", async () => {
    setup([]);
    await mount();
    expect(el.textContent).toContain("Talk to the agent here");
    api.chatSend.mockResolvedValue(ok({ thread: "t9", job: "j9" }));
    api.threadsList.mockResolvedValue(ok([thread("t9", "Hello")]));
    api.threadGet.mockResolvedValue(ok(view(thread("t9", "Hello"), [["j9", "running"]])));
    await type("hello");
    await click(btn(/^Send$/));
    expect(api.chatSend).toHaveBeenCalledWith(null, "hello");
    expect(el.querySelector("h1")?.textContent).toBe("Hello");
  });
});

describe("sending", () => {
  it("sends into the open chat, clears the box, and reads the chat again", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    await mount();
    api.chatSend.mockResolvedValue(ok({ thread: "t1", job: "j2" }));
    await type("and the cheapest?");
    await click(btn(/^Send$/));
    expect(api.chatSend).toHaveBeenCalledWith("t1", "and the cheapest?");
    expect(el.querySelector("textarea")!.value).toBe("");
    expect(api.threadGet.mock.calls.length).toBeGreaterThan(1);
  });

  it("a send that fails keeps the message and says so", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    await mount();
    api.chatSend.mockResolvedValue(err("sidecar is off"));
    await type("keep me");
    await click(btn(/^Send$/));
    expect(el.querySelector("textarea")!.value).toBe("keep me");
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("Couldn't send that. Your message is still here.");
  });

  it("while a job of the chat runs, Send is Stop and Stop stops that job", async () => {
    const busy = thread("t1", "Laptop prices", { busy: true });
    setup([busy], { t1: view(busy, [["j1", "done"], ["j2", "running"]]) });
    api.jobStop.mockResolvedValue(ok(null));
    await mount();
    expect(btn(/^Send$/)).toBeUndefined();
    await click(btn(/^Stop$/));
    expect(api.jobStop).toHaveBeenCalledWith("j2");
  });

  it("the command bar's ask starts a new chat once, and is ignored while New chat is off", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    for (const [blocked, title] of [[undefined, en.agent.chat.page.newTitle], ["workOff", "Laptop prices"]] as const) {
      const taken = vi.fn();
      await act(async () => root.render(<ChatPage key={String(blocked)} {...props({ blocked })} />));
      await flush();
      await act(async () => root.render(<ChatPage key={String(blocked)} {...props({ blocked, newChat: true, onNewChatTaken: taken })} />));
      await flush();
      expect(el.querySelector("h1")?.textContent, String(blocked)).toBe(title);
      expect(taken).toHaveBeenCalledTimes(1);
    }
  });

  it("New chat clears the thread and the next send starts a new chat", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    await mount();
    await click(btn(/^New chat$/));
    expect(el.textContent).toContain("Ask for something");
    api.chatSend.mockResolvedValue(ok({ thread: "t5", job: "j5" }));
    api.threadsList.mockResolvedValue(ok([thread("t5", "Fresh"), T1]));
    api.threadGet.mockResolvedValue(ok(view(thread("t5", "Fresh"), [["j5", "running"]])));
    await type("start over");
    await click(btn(/^Send$/));
    expect(api.chatSend).toHaveBeenLastCalledWith(null, "start over");
  });
});

describe("rename and delete", () => {
  it("rename goes to the core and the new title shows", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    api.threadRename.mockResolvedValue(ok(null));
    await mount();
    api.threadsList.mockResolvedValue(ok([thread("t1", "Cheap laptops")]));
    await act(async () => btn(/^Rename Laptop prices$/)!.click());
    const input = el.querySelector<HTMLInputElement>("input[data-chat-rename]")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "Cheap laptops");
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    await flush();
    expect(api.threadRename).toHaveBeenCalledWith("t1", "Cheap laptops");
    expect(rows()).toEqual(["Cheap laptops"]);
  });

  it("delete takes the chat off the list at once and offers Undo for 30 s", async () => {
    setup([T1, T2], { t1: view(T1, [["j1", "done"]]), t2: view(T2, [["j2", "done"]]) });
    api.threadDelete.mockResolvedValue(ok(null));
    await mount();
    await click(btn(/^Delete Laptop prices$/));
    expect(api.threadDelete).toHaveBeenCalledWith("t1");
    expect(rows()).toEqual(["Trip comparison"]);
    expect(el.querySelector("h1")?.textContent).toBe("Trip comparison");
    const toast = el.querySelector('[role="status"].w-toast')!;
    expect(toast.textContent).toContain("Chat deleted.");
    await act(async () => void vi.advanceTimersByTime(29_000));
    expect(el.querySelector(".w-toast")).not.toBeNull();
    await act(async () => void vi.advanceTimersByTime(2_000));
    expect(el.querySelector(".w-toast")).toBeNull();
    expect(api.threadUndelete).not.toHaveBeenCalled();
  });

  it("Undo brings it back through the core", async () => {
    setup([T1, T2], { t1: view(T1, [["j1", "done"]]), t2: view(T2, [["j2", "done"]]) });
    api.threadDelete.mockResolvedValue(ok(null));
    api.threadUndelete.mockResolvedValue(ok(null));
    await mount();
    await click(btn(/^Delete Laptop prices$/));
    api.threadsList.mockResolvedValue(ok([T1, T2]));
    await click(btn(/^Undo$/));
    expect(api.threadUndelete).toHaveBeenCalledWith("t1");
    expect(rows()).toEqual(["Laptop prices", "Trip comparison"]);
  });

  it("a delete the core refuses puts the chat back and says so", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    api.threadDelete.mockResolvedValue(err("busy"));
    await mount();
    await click(btn(/^Delete Laptop prices$/));
    expect(rows()).toEqual(["Laptop prices"]);
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("Couldn't delete that chat.");
  });
});

describe("the keyboard route to Undo (the toast never takes focus)", () => {
  const ctrlZ = async (target: Element) => {
    await act(async () => void target.dispatchEvent(new KeyboardEvent("keydown", { key: "z", ctrlKey: true, bubbles: true })));
    await flush();
  };
  it("Ctrl+Z from the list brings the deleted chat back while the Undo is up", async () => {
    setup([T1, T2], { t1: view(T1, [["j1", "done"]]), t2: view(T2, [["j2", "done"]]) });
    api.threadDelete.mockResolvedValue(ok(null));
    api.threadUndelete.mockResolvedValue(ok(null));
    await mount();
    await click(btn(/^Delete Laptop prices$/));
    api.threadsList.mockResolvedValue(ok([T1, T2]));
    await ctrlZ(el.querySelector("[data-chat-open]")!);
    expect(api.threadUndelete).toHaveBeenCalledWith("t1");
    expect(el.textContent).not.toContain("Chat deleted.");
  });
  it("in the message box Ctrl+Z stays the box's own undo", async () => {
    setup([T1, T2], { t1: view(T1, [["j1", "done"]]), t2: view(T2, [["j2", "done"]]) });
    api.threadDelete.mockResolvedValue(ok(null));
    await mount();
    await click(btn(/^Delete Laptop prices$/));
    await ctrlZ(el.querySelector("textarea")!);
    expect(api.threadUndelete).not.toHaveBeenCalled();
  });
  it("with no Undo up, Ctrl+Z does nothing, and the toast says the key", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    await mount();
    await ctrlZ(el.querySelector("[data-chat-open]")!);
    expect(api.threadUndelete).not.toHaveBeenCalled();
    api.threadDelete.mockResolvedValue(ok(null));
    await click(btn(/^Delete Laptop prices$/));
    expect(el.querySelector(".w-toast")?.textContent).toContain("Ctrl+Z");
  });
});

describe("turns", () => {
  it("Try again on a failed turn sends that message again", async () => {
    const v = view(T1, [["j1", "error"]]);
    v.messages[0].headline = "The page did not load.";
    setup([T1], { t1: v });
    await mount();
    api.chatSend.mockResolvedValue(ok({ thread: "t1", job: "j2" }));
    await click(el.querySelector<HTMLElement>('[data-state="failed"] .th-failed button') ?? undefined);
    expect(api.chatSend).toHaveBeenCalledWith("t1", "ask j1");
  });

  it("a table's Save as CSV starts the save for that job and table; a cancelled dialog does nothing more", async () => {
    const md = "| A | B |\n| --- | --- |\n| 1 | 2 |";
    setup([T1], { t1: view(T1, [["j1", "done"]]) }, { j1: [answerStep(md)] });
    api.saveTable.mockResolvedValue(ok({ request: null }));
    await mount();
    await click(btn(/Save as CSV/));
    expect(api.saveTable).toHaveBeenCalledWith("j1", 0, "csv", undefined);
    expect(el.querySelector('[role="alert"]')).toBeNull();
  });

  it("a sorted table's Save sends the row order to the core", async () => {
    const md = "| A | B |\n| --- | --- |\n| 2 | x |\n| 1 | y |";
    setup([T1], { t1: view(T1, [["j1", "done"]]) }, { j1: [answerStep(md)] });
    api.saveTable.mockResolvedValue(ok({ request: null }));
    await mount();
    await click(el.querySelector<HTMLElement>("th button") ?? undefined);
    await click(btn(/Save as CSV/));
    expect(api.saveTable).toHaveBeenCalledWith("j1", 0, "csv", [1, 0]);
  });

  it("a save that cannot start says so in words", async () => {
    const md = "| A | B |\n| --- | --- |\n| 1 | 2 |";
    setup([T1], { t1: view(T1, [["j1", "done"]]) }, { j1: [answerStep(md)] });
    api.saveTable.mockResolvedValue(err("no such table"));
    await mount();
    await click(btn(/Save as note/));
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("Couldn't start the save.");
  });

  it("a Step event of a job in this chat reads the chat and that job's steps again", async () => {
    setup([T1], { t1: view(T1, [["j1", "running"]]) }, { j1: [] });
    await act(async () => root.render(<ChatPage {...props()} />));
    await flush();
    const calls = api.jobSteps.mock.calls.length;
    api.jobSteps.mockResolvedValue(ok([answerStep("Done now.")]));
    await act(async () => root.render(<ChatPage {...props({ stepTick: { job: "j1", n: 1 } })} />));
    await flush();
    expect(api.jobSteps.mock.calls.length).toBeGreaterThan(calls);
    expect(el.textContent).toContain("Done now.");
  });

  it("a step of another chat's job changes nothing", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    await mount();
    const calls = api.threadGet.mock.calls.length;
    await act(async () => root.render(<ChatPage {...props({ stepTick: { job: "other", n: 1 } })} />));
    await flush();
    expect(api.threadGet.mock.calls.length).toBe(calls);
  });
});

describe("what blocks it", () => {
  it("no key and work mode off reach the list and the composer", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    await mount({ blocked: "noKey" });
    expect(btn(/^New chat$/)!.disabled).toBe(true);
    expect(el.querySelector("textarea")!.disabled).toBe(true);
  });

  it("a chat with 40 messages says a new one answers better", async () => {
    const long = thread("t1", "Long one", { messages: 40 });
    setup([long], { t1: view(long, [["j1", "done"]]) });
    await mount();
    expect(el.textContent).toContain("This chat is getting long.");
  });
});

const SAVE = {
  id: "s1",
  job: "j1",
  tool: "save_table",
  action: "save_csv",
  save: { kind: "csv", path: "C:/Users/me/Desktop/laptops.csv", rows: 3, columns: 2, bytes: 120, guarded_cells: 1, replaces: false },
} as unknown as ChatPageProps["requests"][number];

describe("a Save card in the chat", () => {
  const chat = () => setup([T1], { t1: view(T1, [["j1", "done"]]) });
  it("is drawn as the Save card, never as the page's generic card", async () => {
    chat();
    const renderAsk = vi.fn(() => null);
    await mount({ requests: [SAVE], renderAsk });
    expect(el.querySelector(".cs-path")?.textContent).toBe("C:/Users/me/Desktop/laptops.csv");
    expect(renderAsk).not.toHaveBeenCalled();
  });
  it("a card core marks as synced says the file will be uploaded", async () => {
    chat();
    const request = SAVE as unknown as { save: object };
    await mount({ requests: [{ ...SAVE, save: { ...request.save, synced: true } } as unknown as typeof SAVE] });
    expect(el.textContent).toContain("This folder syncs to the cloud, so the file will be uploaded.");
  });
  it("Save file is the user's one decision, and the card then says where it was saved, until Done", async () => {
    chat();
    api.requestDecide.mockResolvedValue(ok(null));
    await mount({ requests: [SAVE] });
    await click(btn(/^Save file$/));
    expect(api.requestDecide).toHaveBeenCalledWith("s1", true);
    await mount({ requests: [] });
    expect(el.textContent).toContain("Saved to");
    await click(btn(/^Done$/));
    expect(el.querySelector(".cs")).toBeNull();
  });
  const saved = async () => {
    chat();
    api.requestDecide.mockResolvedValue(ok(null));
    await mount({ requests: [SAVE] });
    await click(btn(/^Save file$/));
    await mount({ requests: [] });
  };
  it("Show in folder opens the folder on the file core wrote", async () => {
    api.reveal.mockResolvedValue(undefined);
    await saved();
    expect(api.reveal).not.toHaveBeenCalled();
    await click(btn(/^Show in folder$/));
    expect(api.reveal).toHaveBeenCalledExactlyOnceWith("C:/Users/me/Desktop/laptops.csv");
  });
  // A note card's path is the note's name (core's free_note_name), not a file: nothing to show.
  it("a saved note has no Show in folder", async () => {
    chat();
    api.requestDecide.mockResolvedValue(ok(null));
    const { save } = SAVE as unknown as { save: object };
    const note = { ...SAVE, action: "save_note", save: { ...save, kind: "note", path: "Saved table 1" } } as unknown as typeof SAVE;
    await mount({ requests: [note] });
    await click(btn(/^Save note$/));
    await mount({ requests: [] });
    expect(el.textContent).toContain("Saved to");
    expect(btn(/Show in folder/)).toBeUndefined();
  });
  it("a file that can't be shown is said on the page", async () => {
    api.reveal.mockRejectedValue("not found");
    await saved();
    await click(btn(/^Show in folder$/));
    expect(el.textContent).toContain(en.agent.chat.page.revealFailed);
  });
  it("a write that fails is said on the card", async () => {
    chat();
    api.requestDecide.mockResolvedValue(err("The file wasn't saved: access denied"));
    await mount({ requests: [SAVE] });
    await click(btn(/^Save file$/));
    await mount({ requests: [] });
    expect(el.textContent).toContain("The file wasn't saved: access denied");
    expect(el.textContent).not.toContain("Saved to");
  });
  it("a failed card never sends the yes again: the core has already answered that request", async () => {
    chat();
    api.requestDecide.mockResolvedValue(err("The file wasn't saved: access denied"));
    await mount({ requests: [SAVE] });
    await click(btn(/^Save file$/));
    await mount({ requests: [] });
    expect(btn(/^Try again$/)).toBeUndefined();
    expect(btn(/^Save file$/)).toBeUndefined();
    await click(btn(/^Close$/));
    expect(el.querySelector(".cs")).toBeNull();
    expect(api.requestDecide).toHaveBeenCalledTimes(1);
  });
  it("Cancel says no and the card goes", async () => {
    chat();
    api.requestDecide.mockResolvedValue(ok(null));
    await mount({ requests: [SAVE] });
    await click(btn(/^Cancel$/));
    expect(api.requestDecide).toHaveBeenCalledWith("s1", false);
    await mount({ requests: [] });
    expect(el.querySelector(".cs")).toBeNull();
  });
});

describe("the spending limit and a busy chat", () => {
  it("Continue and Stop answer for the paused job", async () => {
    setup([T1], { t1: view(T1, [["j1", "ceiling"]]) });
    api.jobContinue.mockResolvedValue(ok(null));
    api.jobStop.mockResolvedValue(ok(null));
    await mount();
    await click(btn(/^Continue$/));
    expect(api.jobContinue).toHaveBeenCalledWith("j1", true);
    const stops = [...el.querySelectorAll("button")].filter((b) => b.textContent === "Stop");
    await click(stops[0]);
    expect(api.jobStop).toHaveBeenCalledWith("j1");
  });
  it("the core's busy refusal is said in words and the message is kept", async () => {
    setup([T1], { t1: view(T1, [["j1", "done"]]) });
    api.chatSend.mockResolvedValue(err("That chat is still working on your last message."));
    await mount();
    await type("and the fourth one?");
    await click(btn(/^Send$/));
    expect(el.querySelector(".chat-notice")?.textContent).toBe("That chat is still working on your last message.");
    expect(el.querySelector("textarea")!.value).toBe("and the fourth one?");
  });
  it("a chat that waits says so in the list although it is not open", async () => {
    setup([T1, thread("t2", "Trip comparison", { busy: true, waiting: true })], { t1: view(T1, [["j1", "done"]]) });
    await mount();
    expect(el.querySelector(".cl")?.textContent).toContain("Needs you");
  });
});

describe("asked for from the icon: the card that waits gets the focus", () => {
  const waiting = thread("t2", "Trip comparison", { busy: true, waiting: true });
  const openT2 = async (status: string, requests: ChatPageProps["requests"] = []) => {
    setup([T1, waiting], { t1: view(T1, []), t2: view(waiting, [["j2", status]]) });
    await mount({ requests });
    await mount({ requests, openThread: "t2" });
    await flush();
  };

  it("the spending limit's Continue: the card is focused, not its button", async () => {
    await openT2("ceiling");
    expect(document.activeElement).toBe(el.querySelector(".th-paused"));
  });

  it("a user who has pressed something first keeps the focus when the card turns up", async () => {
    let answer!: () => void;
    setup([T1, waiting], { t1: view(T1, []) });
    await mount();
    api.threadGet.mockImplementation(() => new Promise((done) => (answer = () => done(ok(view(waiting, [["j2", "ceiling"]]))))));
    await mount({ openThread: "t2" });
    const box = el.querySelector("textarea")!;
    await act(async () => {
      box.focus();
      box.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true }));
    });
    await act(async () => answer());
    await flush();
    expect(document.activeElement).toBe(box);
  });
});
