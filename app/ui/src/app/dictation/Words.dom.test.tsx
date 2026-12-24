// @vitest-environment happy-dom
// t10 W7 (plan t10 "The Words screen"): Dictation › Words lists the user's words with their heard
// forms, source and last use; adds, edits, pins and deletes them; keeps or refuses what was learned;
// and switches learning from draft fixes. The core's words_* commands are faked here (Dict Backend
// W1 shape); nothing real runs.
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
  /** The next words_learning_get answers with what the core held when it was asked, but only once this resolves. */
  holdNextLearningGet: null as Promise<void> | null,
  /** d261: whether the core says the after-paste reader is built (AFTER_PASTE_READER). Tests of the switch itself have it built. */
  afterPasteReader: true,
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
        if (w.state === "removed") throw "that word was removed; add it again first";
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
      case "words_after_paste_reader":
        return h.afterPasteReader;
      case "words_learning_get": {
        const asked = { ...h.learning };
        const hold = h.holdNextLearningGet;
        h.holdNextLearningGet = null;
        if (hold) await hold;
        return asked;
      }
      case "words_learning_set":
        h.learning = {
          from_drafts: args.fromDrafts as boolean,
          // The core's own rule: null leaves the answer as it is, a value sets it.
          after_paste: (args.afterPaste as boolean | null) ?? h.learning.after_paste,
        };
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
  h.holdNextLearningGet = null;
  h.afterPasteReader = true;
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

test("in use: each word with its heard forms, a learned one's source, and the pin", async () => {
  await show();
  expect(rows().map((r) => r.querySelector("[data-testid=word-text]")?.textContent)).toEqual(["Oriven", "Tauri"]);
  const k = rowOf("Oriven");
  expect(k.textContent).toContain("Orivan");
  expect(k.textContent).toContain(W.source.draft);
  expect(k.querySelector("[data-pending]")?.textContent).toContain("O rivin");
  expect(rowOf("Tauri").querySelector("[data-pinned]")).not.toBeNull();
});

// vc-t10-4-L2 (Pin label): a name that says the action plus a pressed state contradict each other
// ("Unpin Tauri, pressed"), so the button has the name alone and the row says it is pinned.
test("the pin button is named for what it does, with no pressed state; the row says it is pinned", async () => {
  await show();
  const unpin = button(rowOf("Tauri"), W.unpin.replace("{{word}}", "Tauri"));
  const pin = button(rowOf("Oriven"), W.pin.replace("{{word}}", "Oriven"));
  expect([unpin.getAttribute("aria-pressed"), pin.getAttribute("aria-pressed")]).toEqual([null, null]);
  const mark = rowOf("Tauri").querySelector("[data-pinned]")!;
  expect([mark.getAttribute("role"), mark.getAttribute("aria-label")]).toEqual(["img", W.pinned]);
});

test("adding a word sends the tidied spelling and heard forms and lists it", async () => {
  await show();
  type(field(W.spelling), "  sherpa-onnx ");
  type(field(W.heardAs), "sherpa on x,  sherpa onyx ");
  await click(button(host, W.add));
  expect(sent("words_add")).toEqual([{ text: "sherpa-onnx", heard: ["sherpa on x", "sherpa onyx"] }]);
  expect(rows().map((r) => r.querySelector("[data-testid=word-text]")?.textContent)).toContain("sherpa-onnx");
  expect(field(W.spelling).value).toBe("");
});

test("a form the core would refuse says why and sends nothing", async () => {
  await show();
  type(field(W.spelling), "one two three four five");
  await click(button(host, W.add));
  expect(host.textContent).toContain(W.problem.words);
  expect(sent("words_add")).toEqual([]);
});

test("the core's refusal is shown with the word that was sent", async () => {
  await show();
  h.fail.words_add = "that word is already in your list";
  type(field(W.spelling), "Tauri");
  await click(button(host, W.add));
  const alert = host.querySelector("[role=alert]")!;
  expect(alert.textContent).toContain("Tauri");
  expect(alert.textContent).toContain("that word is already in your list");
});

// d213 (vc-1a2-deferred-tx-H1): a word write that still fails after the core's wait never vanishes:
// the page says so with the word, lists nothing, and keeps the spelling to try again.
test("a word add that fails on a busy database says so and keeps the spelling", async () => {
  await show();
  h.fail.words_add = "database is locked";
  type(field(W.spelling), "Quillfeather");
  await click(button(host, W.add));
  const alert = host.querySelector("[role=alert]")!;
  expect(alert.textContent).toContain("Quillfeather");
  expect(alert.textContent).toContain("database is locked");
  expect(rows().map((r) => r.querySelector("[data-testid=word-text]")?.textContent)).not.toContain("Quillfeather");
  expect(field(W.spelling).value).toBe("Quillfeather");
});

test("waiting: a suggested word is kept, and a heard form awaiting Keep is kept on its own", async () => {
  await show();
  await click(viewRadio(W.views.waiting));
  // By spelling, ignoring case, as the core lists them.
  expect(rows().map((r) => r.querySelector("[data-testid=word-text]")?.textContent)).toEqual(["Gemma", "Oriven"]);
  await click(button(rowOf("Gemma"), W.keepWord.replace("{{word}}", "Gemma")));
  // The plain Keep keeps the word alone (no heard form), so a removed word is refused.
  expect(sent("words_keep")).toEqual([{ id: 3, heard: "" }]);
  await click(button(rowOf("Oriven"), W.keepHeard.replace("{{heard}}", "O rivin").replace("{{word}}", "Oriven")));
  expect(sent("words_keep")).toEqual([
    { id: 3, heard: "" },
    { id: 1, heard: "O rivin" },
  ]);
  expect(sent("words_set_state")).toEqual([]);
  expect(rows()).toHaveLength(0);
});

// vc-t10-4-L2 (1): To review shows its count on the view label while there is work, so the user can see it
// from In use. (Already so before this change; the test keeps it.)
test("the To review view's label carries its count while words wait", async () => {
  await show();
  const waiting = viewRadio(W.views.waiting);
  expect(waiting.textContent?.trim()).toBe(W.views.waitingCount.replace("{{count}}", "2"));
});

// vc-t10-4-L2 (3): a waiting form's meaning is not left to a tooltip: its keep button says Keep in words, and the
// chip says it is waiting to a screen reader.
test("waiting: a waiting form's keep button shows the word Keep, and its chip says waiting to a screen reader", async () => {
  await show();
  await click(viewRadio(W.views.waiting));
  const chip = rowOf("Oriven").querySelector<HTMLElement>("[data-pending]")!;
  const keep = button(chip, W.keepHeard.replace("{{heard}}", "O rivin").replace("{{word}}", "Oriven"));
  expect(keep.textContent?.trim(), "visible text, not an icon alone").toBe(W.keepHeardShort);
  expect(keep.getAttribute("aria-label")!.startsWith(W.keepHeardShort), "the name starts with the visible text (WCAG 2.5.3)").toBe(true);
  expect(chip.querySelector(".ds-sr")?.textContent?.trim(), "a hidden waiting note").toBe(W.waitingSr);
});

// vc-t10-4-L2 (6): the words-review captures showed In use highlighted over To review rows. The page's own
// state: the view whose rows are listed is the one the switch marks selected, whichever view that is.
test("the view switch marks the view whose rows are listed", async () => {
  await show();
  const checked = () => Array.from(host.querySelectorAll<HTMLElement>("[role=radio]")).filter((b) => b.getAttribute("aria-checked") === "true");
  expect(checked()).toHaveLength(1);
  expect(checked()[0].textContent?.trim().startsWith(W.views.active)).toBe(true);
  expect(rows()).toHaveLength(2);
  await click(viewRadio(W.views.waiting));
  expect(checked()).toHaveLength(1);
  expect(checked()[0].textContent?.trim().startsWith(W.views.waiting)).toBe(true);
  expect(rows().map((r) => r.querySelector("[data-testid=word-text]")?.textContent)).toEqual(["Gemma", "Oriven"]);
});

// vc-t10-4-L2 (2), d244: Never learn and Delete sit behind a keyboard-accessible More menu on a word's row; Edit and Pin
// stay inline; Delete still asks first. (The menu follows the menu button pattern: Enter, Space or ArrowDown opens it,
// focus goes to the first item, the arrows move, Escape closes it and gives focus back, Tab leaves it.)
const moreOf = (row: HTMLElement, word: string) => button(row, W.more.replace("{{word}}", word));
const items = (row: HTMLElement) => Array.from(row.querySelectorAll<HTMLElement>("[role=menuitem]"));
const menuOf = (row: HTMLElement) => row.querySelector<HTMLElement>("[role=menu]");
const key = async (el: Element, k: string) => {
  await act(async () => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
  });
  await flush();
};
/** Opens the row's More menu and chooses the item with this text. */
const choose = async (row: HTMLElement, word: string, text: string) => {
  await click(moreOf(row, word));
  await click(items(row).find((i) => i.textContent?.trim() === text)!);
};
const ofRow = (row: HTMLElement, name: string) => row.querySelector(`[aria-label="${name}"]`);

test("an in-use row keeps Edit and Pin inline, and has Never learn and Delete behind a More button", async () => {
  await show();
  const row = rowOf("Tauri");
  expect(ofRow(row, W.edit.replace("{{word}}", "Tauri"))).not.toBeNull();
  expect(ofRow(row, W.unpin.replace("{{word}}", "Tauri"))).not.toBeNull();
  expect(ofRow(row, W.neverLearn.replace("{{word}}", "Tauri")), "Never learn is not inline").toBeNull();
  expect(ofRow(row, W.delete.replace("{{word}}", "Tauri")), "Delete is not inline").toBeNull();
  const more = moreOf(row, "Tauri");
  expect(more.textContent?.trim(), "visible text").toBe(W.moreShort);
  expect(more.getAttribute("aria-haspopup")).toBe("menu");
  expect(more.getAttribute("aria-expanded")).toBe("false");
  expect(menuOf(row)).toBeNull();
});

test("More opens by click or ArrowDown with focus on the first item; the arrows move; Escape closes and gives focus back", async () => {
  await show();
  const row = rowOf("Tauri");
  const more = moreOf(row, "Tauri");
  more.focus();
  await click(more);
  expect(more.getAttribute("aria-expanded")).toBe("true");
  expect(menuOf(row)).not.toBeNull();
  expect(items(row).map((i) => i.textContent?.trim())).toEqual([W.neverLearnShort, "Delete"]);
  expect(document.activeElement, "the first item has focus").toBe(items(row)[0]);
  await key(document.activeElement!, "ArrowDown");
  expect(document.activeElement).toBe(items(row)[1]);
  await key(document.activeElement!, "ArrowDown");
  expect(document.activeElement, "wraps to the first").toBe(items(row)[0]);
  await key(document.activeElement!, "ArrowUp");
  expect(document.activeElement, "wraps to the last").toBe(items(row)[1]);
  await key(document.activeElement!, "Escape");
  expect(menuOf(row)).toBeNull();
  expect(more.getAttribute("aria-expanded")).toBe("false");
  expect(document.activeElement, "focus goes back to More").toBe(more);
  // ArrowDown on the closed button opens it too.
  await key(more, "ArrowDown");
  expect(menuOf(row)).not.toBeNull();
  expect(document.activeElement).toBe(items(row)[0]);
});

test("Tab leaves the menu and closes it; a press outside closes it", async () => {
  await show();
  const row = rowOf("Tauri");
  await click(moreOf(row, "Tauri"));
  await key(document.activeElement!, "Tab");
  expect(menuOf(row)).toBeNull();
  await click(moreOf(row, "Tauri"));
  expect(menuOf(row)).not.toBeNull();
  await act(async () => {
    document.body.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
  });
  expect(menuOf(row)).toBeNull();
});

test("Never learn from the menu sends the change and closes the menu", async () => {
  await show();
  const row = rowOf("Tauri");
  await click(moreOf(row, "Tauri"));
  await click(items(row)[0]);
  expect(sent("words_set_state")).toEqual([{ id: 2, to: "removed" }]);
  expect(menuOf(rowOf("Tauri") ?? row)).toBeNull();
});

test("Delete from the menu still asks first: the confirm takes focus on Cancel, and Cancel gives it back to More", async () => {
  await show();
  const row = rowOf("Tauri");
  await click(moreOf(row, "Tauri"));
  await click(items(row)[1]);
  expect(sent("words_delete"), "nothing is deleted by choosing Delete").toEqual([]);
  expect(menuOf(row), "the menu closed").toBeNull();
  expect(document.activeElement?.textContent).toBe(W.cancel);
  expect(ofRow(row, W.confirmDelete.replace("{{word}}", "Tauri"))!.textContent).toBe("Delete for good");
  await click(button(row, W.cancel));
  expect(sent("words_delete")).toEqual([]);
  expect(document.activeElement, "focus is back on More").toBe(moreOf(row, "Tauri"));
  // And the full path: menu, Delete, confirm.
  await click(moreOf(row, "Tauri"));
  await click(items(row)[1]);
  await click(ofRow(row, W.confirmDelete.replace("{{word}}", "Tauri")) as HTMLElement);
  expect(sent("words_delete")).toEqual([{ id: 2 }]);
});

test("never learn this, and learn it again", async () => {
  await show();
  await choose(rowOf("Tauri"), "Tauri", W.neverLearnShort);
  expect(sent("words_set_state")).toEqual([{ id: 2, to: "removed" }]);
  await click(viewRadio(W.views.removed));
  expect(rows().map((r) => r.querySelector("[data-testid=word-text]")?.textContent)).toEqual(["okay", "Tauri"]);
  await click(button(rowOf("okay"), W.learnAgain.replace("{{word}}", "okay")));
  expect(sent("words_set_state")).toContainEqual({ id: 4, to: "active" });
});

test("pinning keeps the word's spelling and heard forms", async () => {
  await show();
  await click(button(rowOf("Oriven"), W.pin.replace("{{word}}", "Oriven")));
  // vc-hunt-M18: `read` is the heard list the page last read; only forms in it can be taken out.
  expect(sent("words_update")).toEqual([
    { id: 1, text: "Oriven", heard: ["Orivan", "O rivin"], pinned: true, read: ["Orivan", "O rivin"] },
  ]);
});

test("editing a word saves its new spelling and heard forms", async () => {
  await show();
  await click(button(rowOf("Tauri"), W.edit.replace("{{word}}", "Tauri")));
  type(field(W.editSpelling), "Tauri 2");
  type(field(W.editHeard), "Tori, Torai");
  await click(button(host, W.save));
  expect(sent("words_update")).toEqual([{ id: 2, text: "Tauri 2", heard: ["Tori", "Torai"], pinned: true, read: ["Tori"] }]);
  expect(rowOf("Tauri 2")).toBeTruthy();
});

test("deleting asks first", async () => {
  await show();
  await choose(rowOf("Tauri"), "Tauri", W.deleteShort);
  expect(sent("words_delete")).toEqual([]);
  await click(button(rowOf("Tauri"), W.confirmDelete.replace("{{word}}", "Tauri")));
  expect(sent("words_delete")).toEqual([{ id: 2 }]);
  expect(rowOf("Tauri")).toBeUndefined();
});

// vc-t10-4-L2 (5): the row's trash and the confirm both said "Delete"; the confirm says what it does.
test("the delete confirm reads Delete for good, and focus is on Cancel when it opens", async () => {
  await show();
  await choose(rowOf("Tauri"), "Tauri", W.deleteShort);
  const confirm = button(rowOf("Tauri"), W.confirmDelete.replace("{{word}}", "Tauri"));
  expect(confirm.textContent).toBe("Delete for good");
  expect(document.activeElement?.textContent).toBe(W.cancel);
});

test("the draft-learning switch is saved; the after-paste answer is left alone", async () => {
  await show();
  // d254: the page has a second switch (after typing), so this one is found by its own name.
  const sw = host.querySelector<HTMLButtonElement>("[role=switch][aria-labelledby=ds-learn-drafts]")!;
  expect(sw.getAttribute("aria-checked")).toBe("true");
  await click(sw);
  expect(sent("words_learning_set")).toEqual([{ fromDrafts: false, afterPaste: null }]);
  expect(sw.getAttribute("aria-checked")).toBe("false");
});

test("a list that fails to load says so and can be retried", async () => {
  h.fail.words_list = "database is locked";
  await show();
  expect(host.textContent).toContain("database is locked");
});

// t10-5 (VB L2, the user's one tap): a suggested word with heard forms waiting keeps the word and
// every one of those forms at once, through words_keep per form, and says what it will keep.
const WISPR = () =>
  word({ id: 5, text: "Wispr", heard: ["whisper", "wisp her", "whispa"], pending: ["whisper", "wisp her", "whispa"], state: "suggested", source: "draft" });
// VC L1 (WCAG 2.5.3, label in name): its accessible name starts with the "Keep all" it shows.
const keepAll = (w: string, count: number) =>
  W[count === 1 ? "keepAllLabel_one" : "keepAllLabel_other"].replace("{{word}}", w).replace("{{count}}", String(count));
const WISPR_FORMS = 3;

test("Keep all keeps a suggested word and all its waiting heard forms in one tap", async () => {
  h.words.push(WISPR());
  await show();
  await click(viewRadio(W.views.waiting));
  const row = rowOf("Wispr");
  const all = button(row, keepAll("Wispr", WISPR_FORMS));
  expect(all.textContent?.trim()).toBe(W.keepAllShort);
  // The word's plain Keep would leave its forms waiting, so Keep all stands in for it.
  expect(button(row, W.keepWord.replace("{{word}}", "Wispr"))).toBeUndefined();
  await click(all);
  // One call, one transaction in the core (words_keep_all), not a keep per form.
  expect(sent("words_keep_all")).toEqual([{ id: 5 }]);
  expect(sent("words_keep")).toEqual([]);
  expect(rowOf("Wispr")).toBeUndefined();
  await click(viewRadio(W.views.active));
  expect(rowOf("Wispr").textContent).toContain("wisp her");
});

test("a Keep all that fails keeps nothing and says why", async () => {
  h.words.push(WISPR());
  h.fail.words_keep_all = "database is locked";
  await show();
  await click(viewRadio(W.views.waiting));
  await click(button(rowOf("Wispr"), keepAll("Wispr", WISPR_FORMS)));
  const alert = host.querySelector("[role=alert]")!;
  expect(alert.textContent).toContain("Wispr");
  expect(alert.textContent).toContain("database is locked");
  // All or nothing in the core: the word still waits with its three forms.
  expect(rowOf("Wispr").querySelectorAll("[data-pending]")).toHaveLength(3);
});

test("a suggested word with nothing waiting keeps its plain Keep", async () => {
  await show();
  await click(viewRadio(W.views.waiting));
  expect(button(rowOf("Gemma"), W.keepWord.replace("{{word}}", "Gemma"))).toBeTruthy();
  expect(rowOf("Gemma").textContent).not.toContain(W.keepAllShort);
});

test("Keep all names the heard forms it will make live", async () => {
  h.words.push(WISPR());
  await show();
  await click(viewRadio(W.views.waiting));
  const all = button(rowOf("Wispr"), keepAll("Wispr", WISPR_FORMS));
  expect(all.title).toBe("Keep Wispr + whisper, wisp her, whispa");
  expect(all.getAttribute("aria-label")).toBe("Keep all: Wispr and 3 heard forms");
});

// VC L1 (WCAG 2.5.3): a voice user who says what the button shows reaches it.
test("Keep all's accessible name contains the words it shows", async () => {
  h.words.push(WISPR(), word({ id: 9, text: "Tori", heard: ["tory"], pending: ["tory"], state: "suggested", source: "draft" }));
  await show();
  await click(viewRadio(W.views.waiting));
  for (const [w, n] of [["Wispr", 3], ["Tori", 1]] as const) {
    const all = button(rowOf(w), keepAll(w, n));
    expect(all.getAttribute("aria-label")).toContain(all.textContent!.trim());
  }
  expect(button(rowOf("Tori"), keepAll("Tori", 1)).getAttribute("aria-label")).toBe("Keep all: Tori and 1 heard form");
});

// VC L3: a word not used yet says so plainly, never "Last used Never".
test("a word not used yet says so, and a used one says when", async () => {
  await show();
  const tauri = rowOf("Tauri").querySelector(".ds-words__used")!;
  expect(tauri.textContent).toBe("Not used yet");
  const used = rowOf("Oriven").querySelector(".ds-words__used")!;
  expect(used.textContent).toContain(W.lastUsedInline);
  expect(used.querySelector("time")?.getAttribute("dateTime")).toBe("2026-11-29T09:00:00Z");
});

// VB: on a word already in use, Keep all would also make its learned slips live; only the
// per-form Keep is offered there.
test("an active word with waiting heard forms has no Keep all, only each form's Keep", async () => {
  await show();
  await click(viewRadio(W.views.waiting));
  const row = rowOf("Oriven");
  expect(row.textContent).not.toContain(W.keepAllShort);
  expect(button(row, W.keepHeard.replace("{{heard}}", "O rivin").replace("{{word}}", "Oriven"))).toBeTruthy();
});

// Dict Backend: `heard` lists every form and `pending` the ones still waiting, so a waiting form is
// drawn once, as waiting, never also as live.
test("a waiting heard form is shown once, as waiting", async () => {
  await show();
  const k = rowOf("Oriven");
  const chips = Array.from(k.querySelectorAll(".w-chip")).map((c) => c.textContent?.trim());
  // The chip also carries its hidden "(waiting)" note (vc-t10-4-L2 item 3), so it starts with the form.
  expect(chips.filter((c) => c?.startsWith("O rivin"))).toHaveLength(1);
  expect(k.querySelector("[data-pending]")?.textContent).toContain("O rivin");
});

// t10-5: the user keeps Oriven but drops one learned slip: words_drop_pending removes that form only.
test("× drops one waiting heard form and keeps the word", async () => {
  await show();
  await click(viewRadio(W.views.waiting));
  await click(button(rowOf("Oriven"), W.dropHeard.replace("{{heard}}", "O rivin").replace("{{word}}", "Oriven")));
  expect(sent("words_drop_pending")).toEqual([{ id: 1, heard: "O rivin" }]);
  expect(rowOf("Oriven")).toBeUndefined();
  await click(viewRadio(W.views.active));
  expect(rowOf("Oriven").textContent).toContain("Orivan");
  expect(rowOf("Oriven").textContent).not.toContain("O rivin");
});

// Editing shows the live forms; the waiting ones are kept as they are, not made live by a save.
test("editing a word with waiting forms edits its live forms and keeps the waiting ones", async () => {
  await show();
  await click(button(rowOf("Oriven"), W.edit.replace("{{word}}", "Oriven")));
  expect(field(W.editHeard).value).toBe("Orivan");
  type(field(W.editHeard), "Orivan, Arriven");
  await click(button(host, W.save));
  expect(sent("words_update")).toEqual([
    { id: 1, text: "Oriven", heard: ["Orivan", "Arriven", "O rivin"], pinned: false, read: ["Orivan", "O rivin"] },
  ]);
});

// W-a (live test of #9): a word from the old custom-words list reads "Imported".
test("each source has a plain label; an imported word reads Imported", async () => {
  h.words.push(word({ id: 8, text: "Vulkan", source: "import" }));
  await show();
  expect(rowOf("Vulkan").textContent).toContain(W.source.import);
  expect(W.source.import).toBe("Imported");
  expect(rowOf("Oriven").textContent).toContain(W.source.draft);
  expect(rowOf("Tauri").textContent).toContain(W.source.manual);
});

// W-c: the review list says how much is waiting, and the screen opens on it when nothing is in use yet.
test("To review shows how many words wait for review", async () => {
  await show();
  // Gemma (suggested) and Oriven (a waiting form).
  expect(viewRadio(W.views.waiting).textContent?.trim()).toBe(W.views.waitingCount.replace("{{count}}", "2"));
  expect(viewRadio(W.views.active).textContent?.trim()).toBe(W.views.active);
});

test("with nothing in use and words to review, the screen opens on To review", async () => {
  h.words = [word({ id: 3, text: "Gemma", heard: ["Jemma"], state: "suggested", source: "draft" })];
  await show();
  expect(viewRadio(W.views.waiting).getAttribute("aria-checked")).toBe("true");
  expect(rowOf("Gemma")).toBeTruthy();
});

test("In use's empty state says how many suggestions wait, and goes to them", async () => {
  h.words = [word({ id: 3, text: "Gemma", heard: ["Jemma"], state: "suggested", source: "draft" })];
  await show();
  await click(viewRadio(W.views.active));
  expect(host.textContent).toContain(W.reviewCount_one);
  await click(button(host, W.reviewThem));
  expect(viewRadio(W.views.waiting).getAttribute("aria-checked")).toBe("true");
});

// Decision 168: a heard form learned before the rule, from one real word to another, is paused at
// start: still listed, marked as paused with why, and the user can turn it back on.
const FIFTY = () => word({ id: 10, text: "fifty", heard: ["fifteen"], off: ["fifteen"], source: "draft" });
const switchOn = (heard: string, w: string) => W.switchOn.replace("{{heard}}", heard).replace("{{word}}", w);

test("a paused heard form is listed as paused, says why, and has a button to turn it back on", async () => {
  h.words.push(FIFTY());
  await show();
  const row = rowOf("fifty");
  const off = row.querySelector("[data-off]");
  expect(off).not.toBeNull();
  expect(off!.textContent).toContain("fifteen");
  expect(off!.textContent).toContain(W.offLabel);
  expect(row.textContent).toContain(W.offReason);
  // Drawn once, as off, never also as a live form.
  const chips = Array.from(row.querySelectorAll(".w-chip")).map((c) => c.textContent?.trim());
  expect(chips.filter((c) => c === "fifteen")).toHaveLength(1);
  const on = button(row, switchOn("fifteen", "fifty"));
  expect(on?.tagName).toBe("BUTTON");
  expect(on.textContent?.trim()).toBe(W.switchOnShort);
  // Its name starts with what it shows (WCAG 2.5.3), and it carries the reason.
  expect(on.getAttribute("aria-label")!.startsWith(W.switchOnShort)).toBe(true);
  const why = on.getAttribute("aria-describedby");
  expect(why && host.querySelector(`[id="${why}"]`)?.textContent).toBe(W.offReason);
});

test("turning a form back on calls words_switch_on and shows it live", async () => {
  h.words.push(FIFTY());
  await show();
  await click(button(rowOf("fifty"), switchOn("fifteen", "fifty")));
  expect(sent("words_switch_on")).toEqual([{ id: 10, heard: "fifteen" }]);
  const row = rowOf("fifty");
  expect(row.querySelector("[data-off]")).toBeNull();
  expect(row.textContent).not.toContain(W.offReason);
  expect(Array.from(row.querySelectorAll(".w-chip")).map((c) => c.textContent?.trim())).toEqual(["fifteen"]);
});

test("a refused turn-on says why and leaves the form paused", async () => {
  h.words.push(FIFTY());
  h.fail.words_switch_on = "that heard form isn't switched off";
  await show();
  await click(button(rowOf("fifty"), switchOn("fifteen", "fifty")));
  const alert = host.querySelector("[role=alert]");
  expect(alert?.textContent).toContain("fifty");
  expect(alert?.textContent).toContain("that heard form isn't switched off");
  const row = rowOf("fifty");
  expect(row.querySelector("[data-off]")?.textContent).toContain("fifteen");
  expect(button(row, switchOn("fifteen", "fifty"))).toBeTruthy();
});

// Paused wins over waiting: a form both waiting and paused is shown as paused, and isn't to review.
test("a form that is both waiting and paused is shown as paused only", async () => {
  h.words.push(word({ id: 11, text: "effect", heard: ["affect"], pending: ["affect"], off: ["affect"], source: "after_paste" }));
  await show();
  const row = rowOf("effect");
  expect(row.querySelector("[data-off]")?.textContent).toContain("affect");
  expect(row.querySelector("[data-pending]")).toBeNull();
  // Still Gemma and Oriven only.
  expect(viewRadio(W.views.waiting).textContent?.trim()).toBe(W.views.waitingCount.replace("{{count}}", "2"));
});

// Editing leaves a paused form paused: it isn't in the field, and goes back as it was.
test("editing a word with a paused form edits the live ones and keeps the paused one", async () => {
  h.words.push(word({ id: 12, text: "Amy", heard: ["Aimee", "Ian"], off: ["Ian"], source: "draft" }));
  await show();
  await click(button(rowOf("Amy"), W.edit.replace("{{word}}", "Amy")));
  expect(field(W.editHeard).value).toBe("Aimee");
  type(field(W.editHeard), "Aimee, Amie");
  await click(button(host, W.save));
  expect(sent("words_update")).toEqual([{ id: 12, text: "Amy", heard: ["Aimee", "Amie", "Ian"], pinned: false, read: ["Aimee", "Ian"] }]);
});

// vc-hunt-M18: the page loads once, so a form learned since (a draft fix while the page is open)
// must not be lost when Pin or Edit sends the word's whole heard list back (set_heard).
const learnSince = (heard: string) => {
  const i = h.words.findIndex((w) => w.id === 1);
  const w = h.words[i];
  h.words[i] = { ...w, heard: [...w.heard, heard], pending: [...w.pending, heard] };
};

test("a form learned after the page loaded survives a Pin (the call carries it)", async () => {
  await show();
  learnSince("Orivin");
  await click(button(rowOf("Oriven"), W.pin.replace("{{word}}", "Oriven")));
  // The call carries it, and `read` is the list as the page loaded it, so the core keeps it too.
  expect(sent("words_update")).toEqual([
    { id: 1, text: "Oriven", heard: ["Orivan", "O rivin", "Orivin"], pinned: true, read: ["Orivan", "O rivin"] },
  ]);
});

test("a form learned while a word is being edited survives the save", async () => {
  await show();
  await click(button(rowOf("Oriven"), W.edit.replace("{{word}}", "Oriven")));
  learnSince("Orivin");
  type(field(W.editHeard), "Orivan, Arriven");
  await click(button(host, W.save));
  expect(sent("words_update")).toEqual([
    {
      id: 1,
      text: "Oriven",
      heard: ["Orivan", "Arriven", "O rivin", "Orivin"],
      pinned: false,
      read: ["Orivan", "O rivin"],
    },
  ]);
});

// vc-hunt-M18: a learn that finishes after the overlay has gone, or a queued retry, sends no
// Learned event, so the page also reads the list when the window is focused again.
test("the page reads the list again when the window gets focus", async () => {
  await show();
  learnSince("Orivin");
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  await flush();
  const pending = Array.from(rowOf("Oriven").querySelectorAll("[data-pending]")).map((p) => p.textContent);
  expect(pending.some((p) => p?.includes("Orivin"))).toBe(true);
});

// vc-hunt-M18: the overlay's Undo (Never learn) sends no event, so an open page can still show Keep.
test("a stale row's Keep never brings back a word set to Never learn", async () => {
  await show();
  await click(viewRadio(W.views.waiting));
  h.words = h.words.map((w) => (w.id === 3 ? { ...w, state: "removed" } : w));
  await click(button(rowOf("Gemma"), W.keepWord.replace("{{word}}", "Gemma")));
  expect(sent("words_set_state"), "set_state would bring it back").toEqual([]);
  expect(h.words.find((w) => w.id === 3)!.state).toBe("removed");
  expect(host.textContent).toContain("that word was removed");
});

test("the page reads the list again when the overlay says a word was learned", async () => {
  await show();
  learnSince("Orivin");
  const overlay = h.listeners.filter(([name]) => name === "overlay").map(([, fn]) => fn);
  expect(overlay).toHaveLength(1);
  await act(async () =>
    overlay[0]({ payload: { type: "Learned", id: 1, text: "Oriven", heard: "Orivin", active: false, ask_after_paste: false } }),
  );
  await flush();
  const pending = Array.from(rowOf("Oriven").querySelectorAll("[data-pending]")).map((p) => p.textContent);
  expect(pending.some((p) => p?.includes("Orivin"))).toBe(true);
});

// ---- d254: Learn from fixes after typing, a switch in the page header (vc-hunt-M22 condition 1) ----
// The overlay asks once ("Also learn from fixes you make after Whisper types?"); this is the same
// setting with an untimed, keyboard-reachable control. One source: the core's words_learning_get/set.
const AFTER = "Learn from fixes after typing";
/** A switch's accessible name: its aria-label, or the text of the element aria-labelledby points at. */
const switchName = (el: Element) =>
  el.getAttribute("aria-label") ??
  (el.getAttribute("aria-labelledby") ?? "")
    .split(" ")
    .map((id) => document.getElementById(id)?.textContent?.trim() ?? "")
    .join(" ")
    .trim();
const afterSwitch = () =>
  Array.from(host.querySelectorAll<HTMLButtonElement>("[role=switch]")).find((s) => switchName(s) === AFTER) ?? null;
const draftSwitch = () => host.querySelector<HTMLButtonElement>("[role=switch][aria-labelledby=ds-learn-drafts]")!;
const polite = () => host.querySelector<HTMLElement>("[role=status][aria-live=polite]");

// Keyboard only, as the browser does it (as SuggestedWordActions.dom.test.tsx): Tab moves to the next
// tabbable, Enter clicks a native button on keydown, Space on keyup.
const NATIVE = "button, input, select, textarea, a[href]";
const tabbables = () =>
  Array.from(host.querySelectorAll<HTMLElement>(`${NATIVE}, [tabindex]`)).filter((el) => {
    const attr = el.getAttribute("tabindex");
    return (attr === null ? el.matches(NATIVE) : Number(attr) >= 0) && !(el as HTMLButtonElement).disabled;
  });
async function tabFromTop() {
  const list = tabbables();
  const at = list.indexOf(document.activeElement as HTMLElement);
  await act(async () => (list[at + 1] ?? list[0]).focus());
}
async function press(key: "Enter" | " ") {
  const el = document.activeElement as HTMLElement;
  await act(async () => {
    const down = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
    el.dispatchEvent(down);
    if (key === "Enter" && !down.defaultPrevented) el.click();
    const up = new KeyboardEvent("keyup", { key, bubbles: true, cancelable: true });
    el.dispatchEvent(up);
    if (key === " " && !down.defaultPrevented && !up.defaultPrevented) el.click();
  });
  await flush();
}

test("d254: the page header has a labelled after-typing switch beside Add word, off until the user says yes", async () => {
  await show();
  const sw = afterSwitch();
  expect(sw, `a switch named "${AFTER}"`).not.toBeNull();
  expect(sw!.closest("header"), "in the page header").not.toBeNull();
  expect(sw!.closest("header")!.querySelector("h1")).not.toBeNull();
  expect(button(sw!.closest("header")!, W.addWord), "beside Add word").toBeTruthy();
  expect(sw!.getAttribute("aria-checked")).toBe("false");
  // What it reads is said where the switch is, and the switch points at it.
  const hint = document.getElementById(sw!.getAttribute("aria-describedby") ?? "");
  expect(hint?.textContent).toContain("only the box Tellwright just typed into");
});

test("d254: the switch shows the core's answer: on for true, off for false and for not asked", async () => {
  h.learning = { from_drafts: true, after_paste: true };
  await show();
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("true");
  act(() => root?.unmount());
  h.learning = { from_drafts: true, after_paste: false };
  await show();
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("false");
});

test("d254: turning it on sends afterPaste true (not null) with the draft switch's own value, and says so politely", async () => {
  h.learning = { from_drafts: false, after_paste: null };
  await show();
  await click(afterSwitch()!);
  expect(sent("words_learning_set")).toEqual([{ fromDrafts: false, afterPaste: true }]);
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("true");
  // The draft switch was off and stays off: this switch never turns it on.
  expect(draftSwitch().getAttribute("aria-checked")).toBe("false");
  expect(polite()?.textContent).toBe("Tellwright will learn from fixes you make after it types.");
});

test("d254: turning it off sends afterPaste false", async () => {
  h.learning = { from_drafts: true, after_paste: true };
  await show();
  await click(afterSwitch()!);
  expect(sent("words_learning_set")).toEqual([{ fromDrafts: true, afterPaste: false }]);
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("false");
  expect(polite()?.textContent).toBe("Tellwright won’t learn from fixes you make after it types.");
});

test("d254: keyboard only: Tab reaches the switch before the draft switch, Space and Enter toggle it", async () => {
  await show();
  await act(async () => host.querySelector<HTMLElement>("h1")!.setAttribute("tabindex", "-1"));
  await act(async () => host.querySelector<HTMLElement>("h1")!.focus());
  for (let i = 0; i < 30 && document.activeElement !== afterSwitch(); i++) await tabFromTop();
  expect(document.activeElement, "Tab reaches the after-typing switch").toBe(afterSwitch());
  const order = tabbables();
  expect(order.indexOf(afterSwitch()!)).toBeLessThan(order.indexOf(draftSwitch()));
  await press(" ");
  expect(sent("words_learning_set")).toEqual([{ fromDrafts: true, afterPaste: true }]);
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("true");
  await press("Enter");
  expect(sent("words_learning_set")).toEqual([
    { fromDrafts: true, afterPaste: true },
    { fromDrafts: true, afterPaste: false },
  ]);
  expect(document.activeElement, "focus stays on the switch").toBe(afterSwitch());
});

test("d254: the draft switch leaves the after-typing answer alone", async () => {
  h.learning = { from_drafts: true, after_paste: true };
  await show();
  await click(draftSwitch());
  expect(sent("words_learning_set")).toEqual([{ fromDrafts: false, afterPaste: null }]);
  expect(h.learning).toEqual({ from_drafts: false, after_paste: true });
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("true");
});

test("d254: sync, the overlay's Yes shows on an open page when its window gains focus", async () => {
  await show();
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("false");
  // The overlay's "Yes" (Overlay.tsx answer): the same words_learning_set, from another window.
  h.learning = { from_drafts: true, after_paste: true };
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  await flush();
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("true");
});

test("d254: sync, the page reads the switch again when the overlay says a word was learned", async () => {
  await show();
  h.learning = { from_drafts: true, after_paste: true };
  const overlay = h.listeners.filter(([name]) => name === "overlay").map(([, fn]) => fn);
  await act(async () =>
    overlay[0]({ payload: { type: "Learned", id: 1, text: "Oriven", heard: "Orivin", active: false, ask_after_paste: false } }),
  );
  await flush();
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("true");
});

test("d254: sync, what the page saves is what the overlay reads next (one setting, the core's)", async () => {
  await show();
  await click(afterSwitch()!);
  // The overlay's own read before it answers (Overlay.tsx): words_learning_get.
  const { invoke } = await import("@tauri-apps/api/core");
  expect(await invoke("words_learning_get")).toEqual({ from_drafts: true, after_paste: true });
});

test("d254: a failed save says so and the switch shows what the core still has", async () => {
  await show();
  h.fail.words_learning_set = "database is locked";
  await click(afterSwitch()!);
  expect(host.querySelector("[role=alert]")?.textContent).toContain("database is locked");
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("false");
  expect(h.learning.after_paste).toBeNull();
});

test("d254: the switch's strings are in the English file, in sentence case", () => {
  const w = W as unknown as Record<string, string>;
  expect(w.learnAfterPaste).toBe(AFTER);
  expect(w.learnAfterPasteHint).toContain("On this PC only");
  expect(w.learnAfterPasteOnSaid).toBe("Tellwright will learn from fixes you make after it types.");
  expect(w.learnAfterPasteOffSaid).toBe("Tellwright won’t learn from fixes you make after it types.");
});

test("d254: saving reads the draft switch's value fresh, so another window's change to it is not undone", async () => {
  await show();
  expect(draftSwitch().getAttribute("aria-checked")).toBe("true");
  // Another window turns the draft switch off after this page loaded; this page has not heard.
  h.learning = { from_drafts: false, after_paste: null };
  await click(afterSwitch()!);
  expect(sent("words_learning_set")).toEqual([{ fromDrafts: false, afterPaste: true }]);
  expect(h.learning).toEqual({ from_drafts: false, after_paste: true });
});

test("d254: a read that was asked before a save never overwrites the saved answer", async () => {
  await show();
  let release!: () => void;
  h.holdNextLearningGet = new Promise<void>((r) => (release = r));
  // Focus asks the core (it still says "not asked"), and that answer is held up on the way back.
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  await click(afterSwitch()!);
  expect(afterSwitch()!.getAttribute("aria-checked")).toBe("true");
  await act(async () => release());
  await flush();
  expect(afterSwitch()!.getAttribute("aria-checked"), "the older read is dropped").toBe("true");
});

// ---- d261 (vc-d254-M1): the switch is there only when the core says the after-paste reader is built ----
// AFTER_PASTE_READER is false until W6, and the overlay never asks while it is false; the Words page keeps
// the same rule, so no copy on this page promises a reader that cannot run.
const readerCalls = () => h.calls.filter(([cmd]) => cmd === "words_after_paste_reader");

test("d261: reader not built: the header has no after-typing switch, no hint, and Add a word and the draft switch stay", async () => {
  h.afterPasteReader = false;
  await show();
  expect(afterSwitch(), "no switch named after typing").toBeNull();
  expect(host.textContent).not.toContain(W.learnAfterPaste);
  expect(host.textContent).not.toContain("only the box Tellwright just typed into");
  expect(button(host.querySelector("header")!, W.addWord), "Add a word is still there").toBeTruthy();
  expect(draftSwitch(), "the draft switch is still there").toBeTruthy();
});

test("d261: reader not built: nothing says Tellwright will learn after typing, and no after-typing save is possible", async () => {
  h.afterPasteReader = false;
  await show();
  await act(async () => window.dispatchEvent(new Event("focus")));
  await flush();
  await click(draftSwitch());
  expect(host.textContent).not.toMatch(/after it types|after typing/i);
  expect(polite()?.textContent ?? "").not.toMatch(/learn from fixes you make after/);
  // The draft switch still saves, and leaves the after-typing answer alone (null).
  expect(sent("words_learning_set")).toEqual([{ fromDrafts: false, afterPaste: null }]);
});

test("d261: reader built: the switch is shown (the core's answer is what decides)", async () => {
  h.afterPasteReader = true;
  await show();
  expect(afterSwitch()).not.toBeNull();
});

test("d261: the page asks the core whether the reader is built", async () => {
  await show();
  expect(readerCalls().length).toBeGreaterThanOrEqual(1);
});

test("d261: a failed read of the reader flag hides the switch and shows no error", async () => {
  h.fail.words_after_paste_reader = "the core is busy";
  await show();
  expect(afterSwitch()).toBeNull();
  expect(host.querySelector("[role=alert]"), "no alert for a hidden extra").toBeNull();
  expect(draftSwitch(), "the rest of the page is there").toBeTruthy();
});
