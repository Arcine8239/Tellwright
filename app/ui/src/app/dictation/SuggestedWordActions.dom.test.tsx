// @vitest-environment happy-dom
// vc-hunt-M22 (VC's ruling A): the overlay's "Learned … Keep / Undo" is mouse-only and gone after a
// few seconds, so the Words page is the keyboard path. Every suggested word stays listed until the
// user acts; Keep and a "Never learn" per heard form are reached and worked with Tab, Enter and
// Space; "Never learn" is the overlay's Undo itself (words_undo with the same id and heard form);
// each control's name says what it does, and the result is said in a polite live region.
// The core's words_* commands are faked here (words_undo as Agent AI's core does it); nothing real runs.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import { wordsApi, type WordRow } from "./lexicon";

const h = vi.hoisted(() => ({
  words: [] as WordRow[],
  calls: [] as [string, unknown][],
  /** A command's next answer is this error. */
  fail: {} as Record<string, string>,
  /** A command waits for this before it answers (a change still running). */
  hold: {} as Record<string, Promise<void> | undefined>,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
    h.calls.push([cmd, args]);
    if (h.hold[cmd]) await h.hold[cmd];
    if (h.fail[cmd]) {
      const e = h.fail[cmd];
      delete h.fail[cmd];
      throw e;
    }
    const find = () => h.words.find((w) => w.id === args.id);
    const gone = "that word is no longer in your list";
    switch (cmd) {
      case "words_list":
        return h.words.map((w) => ({ ...w }));
      case "words_set_state": {
        const w = find();
        if (!w) throw gone;
        w.state = args.to as WordRow["state"];
        return { ...w };
      }
      case "words_keep": {
        const w = find();
        if (!w) throw gone;
        w.pending = w.pending.filter((p) => p !== args.heard);
        w.state = "active";
        return { ...w };
      }
      case "words_keep_all": {
        const w = find();
        if (!w) throw gone;
        w.pending = [];
        w.state = "active";
        return { ...w };
      }
      // Agent AI's words_undo: a suggested word with no other live heard form is removed, its heard
      // forms kept (so the same fix is never learned again); otherwise only that form goes.
      case "words_undo": {
        const w = find();
        if (!w) throw gone;
        const otherLive = w.heard.filter((x) => x !== args.heard && !w.pending.includes(x));
        if (w.state === "suggested" && otherLive.length === 0) w.state = "removed";
        else {
          w.heard = w.heard.filter((x) => x !== args.heard);
          w.pending = w.pending.filter((x) => x !== args.heard);
        }
        return { ...w };
      }
      case "words_learning_get":
        return { from_drafts: true, after_paste: null };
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
    source: "draft",
    state: "suggested",
    pinned: false,
    hits: 0,
    created: "2026-11-30T10:00:00Z",
    last_used: null,
    ...over,
  };
}
// What the overlay said: "Learned “Gemma” for “Jemma”" (id 3), and three fixes that taught Wispr (id 5).
const GEMMA = () => word({ id: 3, text: "Gemma", heard: ["Jemma"] });
const WISPR = () =>
  word({ id: 5, text: "Wispr", heard: ["whisper", "wisp her", "whispa"], pending: ["whisper", "wisp her", "whispa"] });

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
  // Nothing in use yet, so the page opens on To review (W-c): no click is needed to get there.
  h.words = [GEMMA(), WISPR()];
  h.calls = [];
  h.fail = {};
  h.hold = {};
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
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
const rowOf = (text: string) => rows().find((r) => r.querySelector("[data-testid=word-text]")?.textContent === text);
const nameOf = (el: Element | null) => el?.getAttribute("aria-label") ?? el?.textContent?.trim() ?? "";
const button = (scope: ParentNode, name: string) =>
  Array.from(scope.querySelectorAll<HTMLButtonElement>("button")).find((b) => nameOf(b) === name);
const sent = (cmd: string) => h.calls.filter(([c]) => c === cmd).map(([, a]) => a);
const said = () => host.querySelector<HTMLElement>('[role=status][aria-live=polite]');
const viewRadio = (name: string) =>
  Array.from(host.querySelectorAll<HTMLButtonElement>("[role=radio]")).find((b) => b.textContent?.trim().startsWith(name))!;

// The names the controls must have (VC condition 4).
const KEEP_GEMMA = "Keep Gemma";
const NEVER_GEMMA = "Never learn “Jemma” for Gemma";
const KEEP_ALL_WISPR = "Keep all: Wispr and 3 heard forms";
const neverWispr = (heard: string) => `Never learn “${heard}” for Wispr`;

// Keyboard only (VC condition 3). happy-dom has no focus order or key activation of its own, so
// these do what the browser does (as user-event would): Tab moves focus to the next element in the
// tab order (native controls, and anything with tabindex >= 0, not disabled), and a native button
// is activated by Enter on keydown and by Space on keyup, unless the key was handled. A control that
// isn't a focusable native button, or is out of the tab order, is not reached or not worked here.
const NATIVE = "button, input, select, textarea, a[href]";
const tabbables = () =>
  Array.from(host.querySelectorAll<HTMLElement>(`${NATIVE}, [tabindex]`)).filter((el) => {
    const attr = el.getAttribute("tabindex");
    const inOrder = attr === null ? el.matches(NATIVE) : Number(attr) >= 0;
    return inOrder && !(el as HTMLButtonElement).disabled && !el.closest("[hidden], [inert], [aria-hidden=true]");
  });
async function tab() {
  const from = document.activeElement as HTMLElement;
  const down = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
  await act(async () => {
    from.dispatchEvent(down);
  });
  if (down.defaultPrevented) return;
  const list = tabbables();
  const next = list[list.indexOf(from) + 1] ?? list[0];
  await act(async () => next.focus());
}
async function press(key: "Enter" | " ") {
  const el = document.activeElement as HTMLElement;
  await act(async () => {
    const isButton = el instanceof HTMLButtonElement && !el.disabled;
    const down = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
    el.dispatchEvent(down);
    if (key === "Enter" && isButton && !down.defaultPrevented) el.click();
    const up = new KeyboardEvent("keyup", { key, bubbles: true, cancelable: true });
    el.dispatchEvent(up);
    if (key === " " && isButton && !down.defaultPrevented && !up.defaultPrevented) el.click();
  });
  await flush();
}
/** From the search field, Tab until the control with this name has focus; fails if it never does. */
async function tabTo(name: string) {
  await act(async () => host.querySelector<HTMLInputElement>("input[type=search]")!.focus());
  for (let i = 0; i < 60 && nameOf(document.activeElement) !== name; i++) await tab();
  expect(nameOf(document.activeElement)).toBe(name);
}

test("vc-hunt-M22 (1): Never learn on a suggested word is the overlay's Undo: words_undo with the same id and heard form", async () => {
  const undo = vi.spyOn(wordsApi, "undo");
  await show();
  const never = button(rowOf("Gemma")!, NEVER_GEMMA);
  expect(never, "a Never learn for Gemma's heard form").toBeTruthy();
  await act(async () => never!.click());
  await flush();
  // The overlay's Undo sends ipc.settings.wordsUndo(l.id, l.heard): here (3, "Jemma").
  expect(undo).toHaveBeenCalledWith(3, "Jemma");
  expect(sent("words_undo")).toEqual([{ id: 3, heard: "Jemma" }]);
  // Not a new path: no state change of its own.
  expect(sent("words_set_state")).toEqual([]);
  expect(rowOf("Gemma")).toBeUndefined();
  await act(async () => viewRadio(W.views.removed).click());
  await flush();
  expect(rowOf("Gemma")).toBeTruthy();
});

test("vc-hunt-M22 (1): a word learned from several fixes has a Never learn for each heard form, as each notice had its own Undo", async () => {
  const undo = vi.spyOn(wordsApi, "undo");
  await show();
  const row = rowOf("Wispr")!;
  for (const heard of ["whisper", "wisp her", "whispa"]) expect(button(row, neverWispr(heard)), heard).toBeTruthy();
  await act(async () => button(row, neverWispr("wisp her"))!.click());
  await flush();
  expect(undo).toHaveBeenCalledWith(5, "wisp her");
  expect(sent("words_undo")).toEqual([{ id: 5, heard: "wisp her" }]);
});

test("vc-hunt-M22 (2): a suggested word stays listed, with Keep and Never learn, however long the page stays open", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "setInterval"] });
  await show();
  await act(async () => {
    vi.advanceTimersByTime(60 * 60 * 1000);
  });
  await flush();
  const row = rowOf("Gemma");
  expect(row, "Gemma still listed after an hour").toBeTruthy();
  expect(button(row!, KEEP_GEMMA)).toBeTruthy();
  expect(button(row!, NEVER_GEMMA)).toBeTruthy();
  // Nothing was changed without the user: only the list, the learning switches and whether the
  // after-typing reader is built (d261) were read.
  expect(
    h.calls
      .map(([c]) => c)
      .filter((c) => c !== "words_list" && c !== "words_learning_get" && c !== "words_after_paste_reader"),
  ).toEqual([]);
});

test("vc-hunt-M22 (3): Tab reaches Keep, then Never learn, on a suggested row; Space keeps it", async () => {
  await show();
  await tabTo(KEEP_GEMMA);
  await tab();
  expect(nameOf(document.activeElement)).toBe(NEVER_GEMMA);
  await tabTo(KEEP_GEMMA);
  await press(" ");
  expect(sent("words_keep")).toEqual([{ id: 3, heard: "" }]);
  expect(sent("words_undo")).toEqual([]);
});

test("vc-hunt-M22 (3): Tab reaches Never learn and Enter does it", async () => {
  await show();
  await tabTo(NEVER_GEMMA);
  await press("Enter");
  expect(sent("words_undo")).toEqual([{ id: 3, heard: "Jemma" }]);
  expect(sent("words_set_state")).toEqual([]);
});

test("vc-hunt-M22 (3): Keep all works with Enter, and a heard form's Never learn with Space", async () => {
  await show();
  await tabTo(neverWispr("whispa"));
  await press(" ");
  expect(sent("words_undo")).toEqual([{ id: 5, heard: "whispa" }]);
  h.words = [GEMMA(), WISPR()];
  h.calls = [];
  act(() => root?.unmount());
  await show();
  await tabTo(KEEP_ALL_WISPR);
  await press("Enter");
  expect(sent("words_keep_all")).toEqual([{ id: 5 }]);
});

test("vc-hunt-M22 (4): each control's name says what it does, per heard form, and holds the words it shows", async () => {
  await show();
  const gemma = rowOf("Gemma")!;
  expect(button(gemma, KEEP_GEMMA)).toBeTruthy();
  const never = button(gemma, NEVER_GEMMA)!;
  expect(never, NEVER_GEMMA).toBeTruthy();
  expect(never.getAttribute("aria-label")).toContain(never.textContent!.trim());
  const wispr = rowOf("Wispr")!;
  expect(button(wispr, KEEP_ALL_WISPR)).toBeTruthy();
  for (const heard of ["whisper", "wisp her", "whispa"]) {
    const b = button(wispr, neverWispr(heard))!;
    expect(b, heard).toBeTruthy();
    // Several forms: each button shows which one it is (WCAG 2.5.3: the name holds what it shows).
    expect(b.textContent?.trim()).toBe(`Never learn “${heard}”`);
    expect(b.getAttribute("aria-label")).toContain(b.textContent!.trim());
  }
});

test("vc-hunt-M22 (4): what Never learn and Keep did is said in a polite live region", async () => {
  h.words = [GEMMA(), WISPR(), word({ id: 6, text: "Ollama", heard: ["oh llama", "o lama"], pending: ["o lama"] })];
  await show();
  const live = said();
  expect(live, "a polite live region on the page").not.toBeNull();
  await tabTo(NEVER_GEMMA);
  await press("Enter");
  expect(said()!.textContent).toBe("Tellwright won’t learn Gemma again. It’s under Never learn.");
  // A word with another live heard form keeps it: only that form went, and it says so.
  await tabTo("Never learn “o lama” for Ollama");
  await press("Enter");
  expect(said()!.textContent).toBe("Removed “o lama” from Ollama.");
  expect(rowOf("Ollama"), "Ollama still waits for review").toBeTruthy();
  await tabTo(KEEP_ALL_WISPR);
  await press("Enter");
  expect(said()!.textContent).toBe("Kept Wispr. Tellwright uses it from now on.");
  // The region is the same element throughout, so each change is announced.
  expect(said()).toBe(live);
});

test("vc-hunt-M22 (4): a word that's gone says so in the polite region, not as an alert", async () => {
  h.fail.words_undo = "that word is no longer in your list";
  await show();
  await tabTo(NEVER_GEMMA);
  await press("Enter");
  expect(said()!.textContent).toBe("Couldn't change “Gemma”: that word is no longer in your list");
  expect(host.querySelector("[role=alert]")).toBeNull();
});

// The coordinator's focus pair for condition 3: a keyboard user's focus never drops to the page body,
// neither while a change runs nor when the answered row leaves To review.
const TORI = () => word({ id: 9, text: "Tori", heard: ["tory"] });
const OLLAMA = () => word({ id: 6, text: "Ollama", heard: ["oh llama", "o lama"], pending: ["o lama"] });
const focused = () => document.activeElement as HTMLElement | null;

test("vc-hunt-M22 (3) focus: Never learn on one of several heard forms keeps focus in that row, on its next control", async () => {
  h.words = [OLLAMA()];
  await show();
  await tabTo("Never learn “o lama” for Ollama");
  await press("Enter");
  expect(sent("words_undo")).toEqual([{ id: 6, heard: "o lama" }]);
  const row = rowOf("Ollama")!;
  expect(focused(), "not the page body").not.toBe(document.body);
  expect(row.contains(focused()), "focus is still in Ollama's row").toBe(true);
  // The form's own button is gone; the control after it in the row has focus.
  expect(nameOf(focused())).toBe("Edit Ollama");
});

test("vc-hunt-M22 (3) focus: after Keep on the first of two suggested rows, focus is on the second row's Keep", async () => {
  h.words = [GEMMA(), TORI()];
  await show();
  await tabTo(KEEP_GEMMA);
  await press(" ");
  expect(sent("words_keep")).toEqual([{ id: 3, heard: "" }]);
  expect(rowOf("Gemma")).toBeUndefined();
  expect(nameOf(focused())).toBe("Keep Tori");
});

test("vc-hunt-M22 (3) focus: after Never learn on the last row, focus is on the row before it", async () => {
  h.words = [GEMMA(), TORI()];
  await show();
  await tabTo("Never learn “tory” for Tori");
  await press("Enter");
  expect(rowOf("Tori")).toBeUndefined();
  expect(nameOf(focused())).toBe(KEEP_GEMMA);
});

test("vc-hunt-M22 (3) focus: when the last suggested row goes, focus is on the To review section, never the body", async () => {
  h.words = [GEMMA()];
  await show();
  await tabTo(NEVER_GEMMA);
  await press("Enter");
  expect(rows()).toHaveLength(0);
  expect(focused(), "not the page body").not.toBe(document.body);
  const section = host.querySelector<HTMLElement>(".ds-words-card")!;
  expect(focused()).toBe(section);
  expect(section.getAttribute("tabindex")).toBe("-1");
  expect(section.textContent).toContain(W.empty.waiting);
});

test("vc-hunt-M22 (3) focus: while a change runs, the focused button keeps focus and is aria-disabled; a second Enter sends nothing", async () => {
  let release!: () => void;
  h.hold.words_undo = new Promise<void>((r) => {
    release = r;
  });
  await show();
  await tabTo(NEVER_GEMMA);
  await press("Enter");
  expect(sent("words_undo")).toHaveLength(1);
  expect(nameOf(focused()), "still on the button that was pressed").toBe(NEVER_GEMMA);
  expect(focused()!.getAttribute("aria-disabled")).toBe("true");
  await press("Enter");
  expect(sent("words_undo"), "a second Enter while it runs sends nothing").toHaveLength(1);
  await act(async () => release());
  await flush();
  expect(rowOf("Gemma")).toBeUndefined();
});
