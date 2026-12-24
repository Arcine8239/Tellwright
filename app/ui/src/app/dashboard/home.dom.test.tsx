// @vitest-environment happy-dom
// Home's top: real keys, real waiting chats, and a row that only opens its chat.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  read: undefined as unknown,
  settings: {} as Record<string, unknown>,
  binds: [] as { action: string; binding: string }[],
  openChat: vi.fn(),
  openJob: vi.fn(),
}));
vi.mock("@/agent/actions", () => ({ openChat: h.openChat, openJob: h.openJob }));
vi.mock("@/agent/quickData", () => ({ useQuick: () => [h.read, () => {}] }));
vi.mock("@/ipc", () => ({ ipc: { settings: { getKeybinds: async () => ({ status: "ok", data: h.binds }) } } }));
vi.mock("@/hooks/useSettings", () => ({ useSettings: () => ({ getSetting: (k: string) => h.settings[k] }) }));

import { HomeTop, needsOf, partOfDay } from "./home";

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
  h.openChat.mockReset();
  h.openJob.mockReset();
  // The old field still holds a key nothing registers: Home must not say it.
  h.settings = { bindings: { transcribe: { current_binding: "ctrl+space" } } };
  h.binds = [{ action: "dictation", binding: "ctrl+alt+d" }];
  h.read = {
    running: [{ job: "j1", thread: "t1", title: "Send the table", step: null, waiting: true }],
    recent: [
      { thread: "t1", title: "Send the table", status: "needs_you", at: "2026-12-24T10:00:00Z" },
      { thread: "t2", title: "Order the cable", status: "needs_you", at: "2026-12-24T09:00:00Z" },
      { thread: "t3", title: "Book list", status: "done", at: "2026-12-24T08:00:00Z" },
    ],
    waiting: 2,
  };
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});
const show = () => act(async () => root.render(<HomeTop now={new Date(2026, 11, 24, 19, 0).getTime()} />));
const rows = () => [...el.querySelectorAll<HTMLButtonElement>("button.w-row")];

describe("Home's top", () => {
  it("greets by the hour", async () => {
    expect([3, 4, 11, 12, 17, 18].map(partOfDay)).toEqual(["evening", "morning", "morning", "afternoon", "afternoon", "evening"]);
    await show();
    expect(el.querySelector("h1")!.textContent).toBe("Good evening");
  });

  it("lists each waiting chat once, and a row only opens it", async () => {
    expect(needsOf(h.read as never).map((n) => n.thread)).toEqual(["t1", "t2"]);
    await show();
    expect(el.textContent).toContain("2 things need you.");
    expect(rows()).toHaveLength(2);
    act(() => rows()[1].click());
    expect(h.openChat).toHaveBeenCalledWith("t2");
    expect(el.textContent).not.toMatch(/Allow|Approve/);
  });

  // Dictation is a toggle: one press starts it, the next ends it, so Home never says to hold.
  it("says the user's own keys, pressed: the registered ones, not the old setting's", async () => {
    await show();
    expect(el.textContent).toContain("Press the keys. Say it.");
    expect(el.querySelector(".home-keys .w-kbd-group")!.getAttribute("aria-label")).toBe("Ctrl plus Alt plus D");
    expect(el.textContent).not.toContain("Space");
    expect(el.textContent).not.toMatch(/hold/i);
  });

  it("guesses nothing before the reads answer", async () => {
    h.read = undefined;
    h.binds = [];
    await show();
    expect(el.querySelector(".w-lede")).toBeNull();
    // The banner says its sentence; no key stands in it until the core has said which.
    expect(el.textContent).toContain("Press the keys. Say it.");
    expect(el.querySelector(".w-kbd-group")).toBeNull();
    expect(rows()).toHaveLength(0);
  });
});
