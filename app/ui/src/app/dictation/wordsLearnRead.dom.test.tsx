// @vitest-environment happy-dom
// CL's UI audit (cl-ui-audit/findings.md, Planner triage; CoS owners: CL) on Dictation › Words:
// W1 (Medium): a learning read that failed left "Learn from my fixes" drawn ON and disabled, with no
// reason and no retry, though the real setting may be off. W2/W3: focus fell to the page when a
// confirm, an editor or a row went away. W4: a change to a word was said nowhere. W7: Add put focus on
// Spelling when only Heard as was wrong. Its own file, with Words.dom.test.tsx's harness, so other
// branches' tests there merge without touching these.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import type { WordRow } from "./lexicon";

const h = vi.hoisted(() => ({
  words: [] as WordRow[],
  calls: [] as [string, unknown][],
  learning: { from_drafts: true, after_paste: null as boolean | null },
  /** A command's next answer is this error. */
  fail: {} as Record<string, string>,
  /** The nth call of a command fails with "database is locked" (counts from 1). */
  failAt: {} as Record<string, number>,
  count: {} as Record<string, number>,
  nextId: 100,
  /** The page's event listeners, by event name (`@tauri-apps/api/event` is faked below). */
  listeners: [] as [string, (e: { payload: unknown }) => void][],
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: (e: { payload: unknown }) => void) => {
    const entry: [string, (e: { payload: unknown }) => void] = [name, fn];
    h.listeners.push(entry);
    return () => {
      h.listeners = h.listeners.filter((l) => l !== entry);
    };
  },
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
    h.calls.push([cmd, args]);
    h.count[cmd] = (h.count[cmd] ?? 0) + 1;
    if (h.failAt[cmd] === h.count[cmd]) throw "database is locked";
    if (h.fail[cmd]) {
      const e = h.fail[cmd];
      delete h.fail[cmd];
      throw e;
    }
    const find = () => h.words.find((w) => w.id === args.id)!;
    switch (cmd) {
      case "words_list":
        // Copies down to the lists, so a change made in the fake core never reaches the page's state.
        return h.words.map((w) => ({ ...w, heard: [...w.heard], pending: [...w.pending], off: [...w.off] }));
      case "words_add": {
        const w = word({ id: h.nextId++, text: args.text as string, heard: args.heard as string[] });
        h.words.push(w);
        return w;
      }
      case "words_update":
        Object.assign(find(), { text: args.text, heard: args.heard, pinned: args.pinned });
        return { ...find() };
      case "words_set_state":
        find().state = args.to as WordRow["state"];
        return { ...find() };
      case "words_keep": {
        const w = find();
        w.pending = w.pending.filter((p) => p !== args.heard);
        w.state = "active";
        return { ...w };
      }
      case "words_keep_all": {
        const w = find();
        w.pending = [];
        w.state = "active";
        return { ...w };
      }
      case "words_drop_pending": {
        const w = find();
        w.heard = w.heard.filter((x) => x !== args.heard);
        w.pending = w.pending.filter((x) => x !== args.heard);
        return { ...w };
      }
      case "words_switch_on": {
        const w = find();
        w.off = w.off.filter((x) => x !== args.heard);
        w.pending = w.pending.filter((x) => x !== args.heard);
        w.state = "active";
        return { ...w };
      }
      case "words_delete":
        h.words = h.words.filter((w) => w.id !== args.id);
        return null;
      case "words_learning_get":
        return { ...h.learning };
      case "words_learning_set":
        h.learning = { from_drafts: args.fromDrafts as boolean, after_paste: h.learning.after_paste };
        return { ...h.learning };
    }
    throw `command ${cmd} not found`;
  },
}));

import { Words } from "./Words";

const W = en.dictationSettings.words;

function word(over: Partial<WordRow>): WordRow {
  return {
    id: 1,
    text: "Oriven",
    heard: [],
    pending: [],
    off: [],
    kind: "replacement",
    source: "manual",
    state: "active",
    pinned: false,
    hits: 0,
    created: "2026-11-30T10:00:00Z",
    last_used: null,
    ...over,
  };
}

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
  });
});
beforeEach(() => {
  h.words = [
    word({ id: 1, text: "Oriven", heard: ["Orivan", "O rivin"], pending: ["O rivin"], source: "draft", last_used: "2026-11-29T09:00:00Z" }),
    word({ id: 2, text: "Tauri", heard: ["Tori"], pinned: true }),
    word({ id: 3, text: "Gemma", heard: ["Jemma"], state: "suggested", source: "draft" }),
    word({ id: 4, text: "okay", state: "removed" }),
  ];
  h.calls = [];
  h.fail = {};
  h.failAt = {};
  h.count = {};
  h.listeners = [];
  h.learning = { from_drafts: true, after_paste: null };
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const flush = async () => {
  for (let i = 0; i < 5; i++) await act(async () => {});
};
async function show() {
  root = createRoot(host);
  await act(async () => root!.render(<Words />));
  await flush();
}
const rows = () => Array.from(host.querySelectorAll<HTMLElement>("[data-testid=word-row]"));
const rowOf = (text: string) => rows().find((r) => r.querySelector("[data-testid=word-text]")?.textContent === text)!;
const button = (scope: ParentNode, name: string) =>
  Array.from(scope.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.getAttribute("aria-label") === name || b.textContent?.trim() === name,
  )!;
const click = async (b: HTMLElement) => {
  await act(async () => b.click());
  await flush();
};
function type(el: HTMLInputElement, value: string) {
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  act(() => {
    set.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const field = (label: string) =>
  Array.from(host.querySelectorAll<HTMLInputElement>("input")).find(
    (i) => host.querySelector(`label[for="${i.id}"]`)?.textContent?.includes(label) || i.getAttribute("aria-label") === label,
  )!;
/** A view's radio, by its name (its label may end with a count). */
const viewRadio = (name: string) =>
  Array.from(host.querySelectorAll<HTMLButtonElement>("[role=radio]")).find((b) => b.textContent?.trim().startsWith(name))!;
const sent = (cmd: string) => h.calls.filter(([c]) => c === cmd).map(([, a]) => a);

const learn = () => host.querySelector<HTMLElement>(".ds-words-learn")!;
const esc = async (el: Element) => {
  await act(async () => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  await flush();
};
const said = () => host.querySelector<HTMLElement>("[data-testid=words-said]")!;
const named = (key: string, word: string) => key.replace("{{word}}", word);
/** vc-t10-4-L2 (2), d244: Never learn and Delete sit behind the row's More menu. */
const more = (word: string) => button(rowOf(word), named(W.more, word));
const choose = async (word: string, text: string) => {
  await click(more(word));
  await click(Array.from(rowOf(word).querySelectorAll<HTMLElement>("[role=menuitem]")).find((i) => i.textContent?.trim() === text)!);
};

test("cl-audit-W1: a learning read that fails never draws the switch; it says why, and Try again reads it again", async () => {
  // The real setting is off: a switch drawn ON before the read answered would say the opposite.
  h.learning = { from_drafts: false, after_paste: null };
  h.fail.words_learning_get = "database is locked";
  await show();
  expect(learn().querySelector("[role=switch]")).toBeNull();
  const alert = learn().querySelector("[role=alert]");
  expect(alert?.textContent).toContain(W.learningReadFailed.replace("{{error}}", "database is locked"));
  await click(button(learn(), en.dictationSettings.retry));
  expect(sent("words_learning_get")).toHaveLength(2);
  expect(learn().querySelector("[role=alert]")).toBeNull();
  expect(learn().querySelector("[role=switch]")?.getAttribute("aria-checked")).toBe("false");
});

test("cl-audit-W2: Delete puts focus on Cancel; Esc cancels and focus goes back to the word's More button", async () => {
  await show();
  more("Tauri").focus();
  await choose("Tauri", W.deleteShort);
  expect(document.activeElement).toBe(button(rowOf("Tauri"), W.cancel));
  await esc(document.activeElement!);
  expect(button(rowOf("Tauri"), named(W.confirmDelete, "Tauri"))).toBeUndefined();
  expect(sent("words_delete")).toEqual([]);
  expect(document.activeElement).toBe(more("Tauri"));
});

test("cl-audit-W2: a row that leaves the view hands focus to the table, not the page", async () => {
  await show();
  more("Tauri").focus();
  await choose("Tauri", W.neverLearnShort);
  expect(rowOf("Tauri")).toBeUndefined();
  expect(document.activeElement).toBe(host.querySelector("table.ds-words"));
});

test("cl-audit-W3: Esc closes the editor and focus goes back to Edit; Save does the same", async () => {
  await show();
  await click(button(rowOf("Tauri"), named(W.edit, "Tauri")));
  await esc(host.querySelector("[data-editing] input")!);
  expect(host.querySelector("[data-editing]")).toBeNull();
  expect(document.activeElement).toBe(button(rowOf("Tauri"), named(W.edit, "Tauri")));
  await click(button(rowOf("Tauri"), named(W.edit, "Tauri")));
  type(host.querySelector<HTMLInputElement>("[data-editing] input")!, "Tauri app");
  await click(button(host.querySelector("[data-editing]")!, W.save));
  expect(host.querySelector("[data-editing]")).toBeNull();
  expect(document.activeElement).toBe(button(rowOf("Tauri app"), named(W.edit, "Tauri app")));
});

test("cl-audit-W4: a change to a word is said in a status line; no match is a status too", async () => {
  await show();
  expect(said().getAttribute("role")).toBe("status");
  await click(viewRadio(W.views.waiting));
  await click(button(rowOf("Gemma"), named(W.keepWord, "Gemma")));
  expect(rowOf("Gemma")).toBeUndefined();
  // A suggested word's Keep is said once, by its own answer (vc-hunt-M22), in the one line.
  expect(said().textContent).toBe(named(W.keptSaid, "Gemma"));
  expect(Array.from(host.querySelectorAll("[role=status]")).filter((s) => s.textContent?.includes("Gemma"))).toHaveLength(1);
  type(field(W.search), "zzz");
  await flush();
  const none = Array.from(host.querySelectorAll("p")).find((p) => p.textContent === W.noMatch.replace("{{query}}", "zzz"));
  expect(none?.getAttribute("role")).toBe("status");
});

test("cl-audit-W7: Add with only Heard as wrong puts focus on Heard as", async () => {
  await show();
  type(field(W.spelling), "Ollama");
  type(field(W.heardAs), "Ollama");
  await click(button(host, W.add));
  expect(sent("words_add")).toEqual([]);
  expect(document.activeElement).toBe(field(W.heardAs));
});

test("cl-audit-W5: waiting forms' hint is text on the page, not only a tooltip", async () => {
  await show();
  expect(host.querySelector("[data-testid=pending-hint]")?.textContent).toBe(W.pendingHint);
});

test("vb-w1-L1: a suggested word's answer clears the line another change left", async () => {
  await show();
  await choose("Tauri", W.neverLearnShort);
  expect(said().textContent).toBe(named(W.said.neverLearn, "Tauri"));
  await click(viewRadio(W.views.waiting));
  h.fail.words_keep = "database is locked";
  await click(button(rowOf("Gemma"), named(W.keepWord, "Gemma")));
  expect(host.textContent).toContain("database is locked");
  expect(said().textContent).toBe("");
});

test("vb-w1-L1: a change that fails leaves no earlier success in the status line", async () => {
  await show();
  await choose("Tauri", W.neverLearnShort);
  expect(said().textContent).toBe(named(W.said.neverLearn, "Tauri"));
  h.fail.words_set_state = "database is locked";
  await choose("Oriven", W.neverLearnShort);
  expect(host.textContent).toContain("database is locked");
  expect(said().textContent).toBe("");
});
