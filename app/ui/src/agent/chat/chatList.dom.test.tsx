// @vitest-environment happy-dom
// chat-5: the sessions list. New chat, open, rename in place (F2), delete (Delete; the page shows the
// 30 s undo), roving focus so the list is one tab stop, a search only once there are many chats, and
// every empty and error state in words. It lists; the page owns what the buttons do.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";
import { ChatList, type ChatListProps, type ChatSummary } from "./ChatList";
import { whenLabel } from "./chatWhen";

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

const NOW = new Date(2026, 11, 10, 15, 0, 0);
const at = (d: number, h: number, m: number) => new Date(2026, 11, d, h, m, 0).toISOString();
const chat = (id: string, title: string, over: Partial<ChatSummary> = {}): ChatSummary => ({
  id,
  title,
  messages: 3,
  updatedAt: at(10, 10, 42),
  state: "idle",
  ...over,
});
const CHATS = [chat("a", "Trip comparison", { state: "needs" }), chat("b", "Laptop prices", { state: "working", messages: 5 }), chat("c", "Email to Sam", { messages: 1, updatedAt: at(9, 9, 5) })];

const handlers = () => ({
  onOpen: vi.fn(),
  onNew: vi.fn(),
  onRename: vi.fn(),
  onDelete: vi.fn(),
  onRetry: vi.fn(),
  onOpenSettings: vi.fn(),
  onTurnOnWork: vi.fn(),
});
type H = ReturnType<typeof handlers>;
const show = (chats: ChatSummary[], h: H, props: Partial<ChatListProps> = {}) =>
  act(() => root.render(<ChatList chats={chats} now={NOW} {...h} {...props} />));
const rowBtns = () => [...el.querySelectorAll<HTMLButtonElement>("[data-chat-open]")];
const btn = (name: RegExp) => [...el.querySelectorAll("button")].find((b) => name.test(b.textContent || b.getAttribute("aria-label") || "")) as HTMLButtonElement | undefined;
const key = (target: Element, k: string) => act(() => void target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true })));

describe("the list", () => {
  it("is a labelled nav with a heading, a New chat button and one row per chat", () => {
    const h = handlers();
    show(CHATS, h);
    expect(el.querySelector("nav")?.getAttribute("aria-label")).toBe("Chats");
    expect(el.querySelector("h2")?.textContent).toBe("Chat");
    expect(rowBtns().map((b) => b.querySelector("[data-chat-title]")?.textContent)).toEqual(["Trip comparison", "Laptop prices", "Email to Sam"]);
  });

  it("each row says how many messages and when; a state chip only when it needs you or works", () => {
    show(CHATS, handlers());
    const rows = rowBtns();
    expect(rows[0].textContent).toContain("3 messages");
    expect(rows[0].textContent).toContain("Needs you");
    expect(rows[1].textContent).toContain("Working");
    expect(rows[2].textContent).toContain("1 message");
    expect(rows[2].textContent).not.toContain("1 messages");
    expect(rows[2].textContent).toContain("yesterday");
    expect(rows[2].textContent).not.toMatch(/Needs you|Working/);
  });

  it("opens a chat on click and marks the open one", () => {
    const h = handlers();
    show(CHATS, h, { selectedId: "b" });
    act(() => rowBtns()[1].click());
    expect(h.onOpen).toHaveBeenCalledWith("b");
    expect(rowBtns()[1].getAttribute("aria-current")).toBe("true");
    expect(rowBtns()[0].getAttribute("aria-current")).toBeNull();
  });

  it("New chat asks the page for one", () => {
    const h = handlers();
    show(CHATS, h);
    act(() => btn(/^New chat$/)!.click());
    expect(h.onNew).toHaveBeenCalledTimes(1);
  });
});

describe("keyboard", () => {
  it("the list is one tab stop: only one row takes Tab, the others are reached with the arrows", () => {
    show(CHATS, handlers());
    expect(rowBtns().map((b) => b.tabIndex)).toEqual([0, -1, -1]);
  });

  it("Down, Up, End and Home move focus between rows", () => {
    show(CHATS, handlers());
    const rows = rowBtns();
    act(() => rows[0].focus());
    key(rows[0], "ArrowDown");
    expect(document.activeElement).toBe(rows[1]);
    key(rows[1], "End");
    expect(document.activeElement).toBe(rows[2]);
    key(rows[2], "ArrowUp");
    expect(document.activeElement).toBe(rows[1]);
    key(rows[1], "Home");
    expect(document.activeElement).toBe(rows[0]);
    expect(rows.map((b) => b.tabIndex)).toEqual([0, -1, -1]);
  });

  it("F2 renames in place: Enter saves, and focus returns to the row", () => {
    const h = handlers();
    show(CHATS, h);
    const row = rowBtns()[1];
    act(() => row.focus());
    key(row, "F2");
    const input = el.querySelector<HTMLInputElement>('input[data-chat-rename]')!;
    expect(input.value).toBe("Laptop prices");
    expect(input.getAttribute("aria-label")).toBe("Rename Laptop prices");
    act(() => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(input, "Laptops under 1000");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    key(input, "Enter");
    expect(h.onRename).toHaveBeenCalledWith("b", "Laptops under 1000");
    expect(el.querySelector("input[data-chat-rename]")).toBeNull();
    expect(document.activeElement).toBe(rowBtns()[1]);
  });

  it("Esc cancels a rename and an empty name keeps the old one", () => {
    const h = handlers();
    show(CHATS, h);
    const row = rowBtns()[0];
    act(() => row.focus());
    key(row, "F2");
    key(el.querySelector("input[data-chat-rename]")!, "Escape");
    expect(h.onRename).not.toHaveBeenCalled();
    expect(el.querySelector("input[data-chat-rename]")).toBeNull();
    key(rowBtns()[0], "F2");
    const input = el.querySelector<HTMLInputElement>("input[data-chat-rename]")!;
    act(() => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(input, "   ");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    key(input, "Enter");
    expect(h.onRename).not.toHaveBeenCalled();
  });

  it("Delete asks the page to delete, and focus goes to the next row once it is gone", () => {
    const h = handlers();
    show(CHATS, h);
    const row = rowBtns()[0];
    act(() => row.focus());
    key(row, "Delete");
    expect(h.onDelete).toHaveBeenCalledWith("a");
    show(CHATS.slice(1), h);
    expect(document.activeElement).toBe(rowBtns()[0]);
    expect(rowBtns()[0].textContent).toContain("Laptop prices");
  });

  it("deleting the last row sends focus to New chat", () => {
    const h = handlers();
    show([CHATS[0]], h);
    const row = rowBtns()[0];
    act(() => row.focus());
    key(row, "Delete");
    show([], h);
    expect(document.activeElement).toBe(btn(/^New chat$/));
  });

  it("each row names its keys to assistive tech", () => {
    show(CHATS, handlers());
    expect(rowBtns()[0].getAttribute("aria-keyshortcuts")).toBe("F2 Delete");
  });
});

describe("row buttons", () => {
  it("Rename and Delete are buttons too, named for the chat, for the mouse and for switch users", () => {
    const h = handlers();
    show(CHATS, h);
    act(() => btn(/^Rename Trip comparison$/)!.click());
    expect(el.querySelector("input[data-chat-rename]")).toBeTruthy();
    key(el.querySelector("input[data-chat-rename]")!, "Escape");
    act(() => btn(/^Delete Email to Sam$/)!.click());
    expect(h.onDelete).toHaveBeenCalledWith("c");
  });

  it("a chat with a running job says Stop and delete", () => {
    show(CHATS, handlers());
    expect(btn(/^Stop and delete Laptop prices$/)).toBeTruthy();
    expect(btn(/^Delete Laptop prices$/)).toBeUndefined();
  });
});

describe("search", () => {
  const many = Array.from({ length: 9 }, (_, i) => chat(`n${i}`, i === 4 ? "Quarterly report" : `Chat ${i}`));
  it("appears only above eight chats and filters by title, ignoring case", () => {
    show(CHATS, handlers());
    expect(el.querySelector('input[type="search"]')).toBeNull();
    show(many, handlers());
    const s = el.querySelector<HTMLInputElement>('input[type="search"]')!;
    expect(s.getAttribute("aria-label")).toBe("Search chats");
    act(() => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(s, "QUARTER");
      s.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(rowBtns()).toHaveLength(1);
  });

  it("no match says so, with what was typed", () => {
    show(many, handlers());
    const s = el.querySelector<HTMLInputElement>('input[type="search"]')!;
    act(() => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(s, "zzz");
      s.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(el.textContent).toContain("No chats match “zzz”.");
  });
});

describe("empty, loading and error", () => {
  it("no chats yet: says what the chat is, and New chat is there", () => {
    const h = handlers();
    show([], h);
    expect(el.textContent).toContain("Talk to the agent here");
    expect(el.textContent).toContain("Each message is a normal job");
    act(() => btn(/^New chat$/)!.click());
    expect(h.onNew).toHaveBeenCalledTimes(1);
  });

  it("no API key: New chat is off and the reason has a way forward", () => {
    const h = handlers();
    show([], h, { blocked: "noKey" });
    expect(btn(/^New chat$/)!.disabled).toBe(true);
    act(() => btn(/Open settings/)!.click());
    expect(h.onOpenSettings).toHaveBeenCalledTimes(1);
  });

  it("no API key and no settings page: the reason stands without a button, with chats and without", () => {
    const h = handlers();
    show([], h, { blocked: "noKey", onOpenSettings: undefined });
    expect(el.textContent).toContain("Set WHISPER_ANTHROPIC_API_KEY, then restart Tellwright.");
    expect(btn(/Open settings/)).toBeUndefined();
    show(CHATS, h, { blocked: "noKey", onOpenSettings: undefined });
    expect(el.textContent).toContain("Set WHISPER_ANTHROPIC_API_KEY, then restart Tellwright.");
    expect(btn(/Open settings/)).toBeUndefined();
  });

  it("work mode off: says so and offers to turn it on; old chats still open", () => {
    const h = handlers();
    show(CHATS, h, { blocked: "workOff" });
    expect(el.textContent).toContain("Work mode is off.");
    act(() => btn(/^Turn on$/)!.click());
    expect(h.onTurnOnWork).toHaveBeenCalledTimes(1);
    expect(rowBtns()).toHaveLength(3);
    expect(btn(/^New chat$/)!.disabled).toBe(true);
  });

  it("a failed load is an alert with Try again", () => {
    const h = handlers();
    show([], h, { error: true });
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("Couldn't load your chats.");
    act(() => btn(/^Try again$/)!.click());
    expect(h.onRetry).toHaveBeenCalledTimes(1);
  });

  it("loading shows placeholders, not an empty state", () => {
    show([], handlers(), { loading: true });
    expect(el.querySelector('[aria-busy="true"]')).toBeTruthy();
    expect(el.textContent).not.toContain("Talk to the agent here");
  });
});

describe("whenLabel", () => {
  const t = (k: string) => i18n.t(k);
  it("a time today, yesterday, then a date", () => {
    expect(whenLabel(at(10, 10, 42), NOW, t)).toMatch(/10:42/);
    expect(whenLabel(at(9, 23, 59), NOW, t)).toBe("yesterday");
    expect(whenLabel(at(2, 8, 0), NOW, t)).toMatch(/Dec/);
    expect(whenLabel(new Date(2025, 5, 3, 8, 0).toISOString(), NOW, t)).toMatch(/2025/);
  });
});
