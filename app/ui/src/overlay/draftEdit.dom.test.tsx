// @vitest-environment happy-dom
// t10 W5 (plan t10 "How it learns", A): the finished draft can be fixed by typing. Enter inserts the
// fixed text through accept_draft_edited (the core learns the swapped words); an unedited draft goes
// through accept_draft as before. Afterwards each word learned shows "Learned … Keep / Undo".
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  commands: [] as string[],
  /** Every generated command called, with its arguments. */
  invoked: [] as [string, unknown[]][],
  /** Commands that answer with an error (cl-read-dH2-L2). */
  failing: new Set<string>(),
}));

vi.mock("./events", () => ({
  events: {
    overlay: {
      listen: (cb: (e: { payload: unknown }) => void) => {
        h.fire = cb;
        return Promise.resolve(() => {});
      },
    },
  },
  overlayCommands: new Proxy(
    {},
    {
      get: (_t, name: string) => async (...args: unknown[]) => {
        h.commands.push(name);
        h.invoked.push([name, args]);
        return h.failing.has(name) ? { status: "error", error: "the Enter hook is gone" } : { status: "ok", data: null };
      },
    },
  ),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));
vi.mock("@/ipc", () => {
  const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
  const record =
    (name: string, data: unknown) =>
    (...args: unknown[]) => {
      h.invoked.push([name, args]);
      return ok(data);
    };
  return {
    ipc: {
      settings: {
        getKeybinds: () => ok([]),
        wordsKeep: record("wordsKeep", { id: 7 }),
        wordsUndo: record("wordsUndo", { id: 7 }),
        wordsLearningGet: record("wordsLearningGet", { from_drafts: true, after_paste: null }),
        wordsLearningSet: record("wordsLearningSet", { from_drafts: true, after_paste: true }),
      },
    },
  };
});

import Overlay from "./Overlay";

const O = en.overlay;
let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
beforeEach(async () => {
  h.failing.clear();
  h.commands = [];
  h.invoked = [];
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<Overlay />));
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const flush = async () => {
  for (let i = 0; i < 5; i++) await act(async () => {});
};
const fire = (...payloads: unknown[]) =>
  act(() => {
    for (const payload of payloads) h.fire!({ payload });
  });
const draftDone = () =>
  fire(
    { type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } },
    { type: "DraftChunk", text: "Hi Orivan, the Tori build is green." },
    { type: "DraftDone", missing: [] },
  );
const box = () => host.querySelector<HTMLTextAreaElement>("textarea[data-testid=overlay-draft]")!;
function typeInto(el: HTMLTextAreaElement, value: string) {
  const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
  act(() => {
    el.focus();
    set.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const key = async (el: HTMLElement, k: string, shift = false) => {
  await act(async () => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: k, shiftKey: shift, bubbles: true, cancelable: true }));
  });
  await flush();
};
const byText = (text: string) =>
  Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) => b.textContent?.trim() === text)!;
const invoked = (cmd: string) => h.invoked.filter(([c]) => c === cmd).map(([, a]) => a);

test("the finished draft is a text box; typing in it hands the keys to the overlay first", async () => {
  await draftDone();
  expect(box().value).toBe("Hi Orivan, the Tori build is green.");
  typeInto(box(), "Hi Oriven, the Tori build is green.");
  await flush();
  expect(invoked("startDraftEdit")).toHaveLength(1);
  typeInto(box(), "Hi Oriven, the Tauri build is green.");
  await flush();
  expect(invoked("startDraftEdit")).toHaveLength(1);
});

test("Enter inserts the fixed draft through accept_draft_edited", async () => {
  await draftDone();
  typeInto(box(), "Hi Oriven, the Tori build is green.");
  await key(box(), "Enter");
  expect(invoked("acceptDraftEdited")).toEqual([["Hi Oriven, the Tori build is green."]]);
  expect(h.commands).not.toContain("acceptDraft");
});

test("Shift+Enter is a new line, not an insert", async () => {
  await draftDone();
  typeInto(box(), "Hi Oriven,");
  await key(box(), "Enter", true);
  expect(invoked("acceptDraftEdited")).toEqual([]);
  expect(h.commands).not.toContain("acceptDraft");
});

test("with no text box the card says so, and Accept reads Copy", async () => {
  await fire({ type: "Show", placement: "centered" }, { type: "DraftChunk", text: "Hi." }, { type: "DraftDone", missing: [] });
  expect(host.querySelector(".wo-nobox")?.textContent).toBe(en.overlay.noTextBox);
  const names = [...host.querySelectorAll("button")].map((b) => b.textContent);
  expect(names).toContain(en.overlay.copy);
  expect(names).not.toContain(en.overlay.accept);
});

test("an unedited draft is accepted as before; Accept sends the fixed text when there is one", async () => {
  await draftDone();
  await act(async () => byText(O.accept).click());
  await flush();
  expect(h.commands).toContain("acceptDraft");
  expect(invoked("acceptDraftEdited")).toEqual([]);

  typeInto(box(), "Hi Oriven.");
  await act(async () => byText(O.accept).click());
  await flush();
  expect(invoked("acceptDraftEdited")).toEqual([["Hi Oriven."]]);
});

test("a learned word offers Keep and Undo, for that heard form", async () => {
  await fire(
    { type: "Show", placement: "centered" },
    { type: "Inserted", via: "pasted" },
    { type: "Learned", id: 7, text: "Oriven", heard: "Orivan", active: false, ask_after_paste: false },
  );
  const notice = host.querySelector("[data-testid=overlay-learned]")!;
  expect(notice.textContent).toContain("Oriven");
  await act(async () => byText(O.learnedKeep).click());
  await flush();
  expect(invoked("wordsKeep")).toEqual([[7, "Orivan"]]);
  expect(notice.textContent).toContain(O.learnedKept);
  expect(byText(O.learnedUndo)).toBeUndefined();
});

test("a word already in use (the second identical fix) offers only Undo", async () => {
  await fire(
    { type: "Show", placement: "centered" },
    { type: "Learned", id: 7, text: "Oriven", heard: "Orivan", active: true, ask_after_paste: false },
  );
  expect(byText(O.learnedKeep)).toBeUndefined();
  await act(async () => byText(O.learnedUndo).click());
  await flush();
  expect(invoked("wordsUndo")).toEqual([[7, "Orivan"]]);
});

test("the one-time after-paste question keeps the draft switch as it is", async () => {
  await fire(
    { type: "Show", placement: "centered" },
    { type: "Learned", id: 7, text: "Oriven", heard: "Orivan", active: false, ask_after_paste: true },
  );
  expect(host.textContent).toContain(O.afterPasteAsk);
  await act(async () => byText(O.afterPasteYes).click());
  await flush();
  expect(invoked("wordsLearningSet")).toEqual([[true, true]]);
  expect(host.textContent).not.toContain(O.afterPasteAsk);
});

// vb-hunt-d-M3: the clipboard fallback's "press Ctrl+V" stays on the card and in the status line when
// the insert also taught a word, instead of being replaced by "Learned X".
const LEARNED = { type: "Learned", id: 7, text: "Oriven", heard: "Orivan", active: false, ask_after_paste: false };
const learnedCard = () => host.querySelector("[data-testid=overlay-learned]")?.textContent ?? "";
const status = () => host.querySelector("[role=status]")?.textContent ?? "";

test("a clipboard insert that taught a word still says to press Ctrl+V, on the card and aloud (vb-hunt-d-M3)", async () => {
  await fire({ type: "Show", placement: "centered" }, { type: "Inserted", via: "clipboard" }, LEARNED);
  expect(learnedCard()).toContain("Oriven");
  expect(learnedCard()).toContain(O.copiedPaste);
  expect(status()).toContain(O.copiedPaste);
  expect(status()).toContain("Oriven");
});

test("a part-typed insert that taught a word still says the full text is copied (vb-hunt-d-M3)", async () => {
  await fire({ type: "Show", placement: "centered" }, { type: "Inserted", via: "partly_typed" }, LEARNED);
  expect(learnedCard()).toContain(O.partlyTypedStatus);
  expect(status()).toContain(O.partlyTypedStatus);
});

test("a pasted insert that taught a word says nothing about pasting (vb-hunt-d-M3)", async () => {
  await fire({ type: "Show", placement: "centered" }, { type: "Inserted", via: "pasted" }, LEARNED);
  expect(learnedCard()).toContain("Oriven");
  expect(learnedCard()).not.toContain(O.copiedPaste);
  expect(status()).not.toContain(O.copiedPaste);
});

test("backing out of an unchanged draft gives the keys back; a fixed one keeps them", async () => {
  await draftDone();
  act(() => box().focus());
  await flush();
  expect(invoked("startDraftEdit")).toHaveLength(1);
  act(() => box().blur());
  await flush();
  expect(invoked("endDraftEdit")).toHaveLength(1);

  typeInto(box(), "Hi Oriven.");
  await flush();
  expect(invoked("startDraftEdit")).toHaveLength(2);
  act(() => box().blur());
  await flush();
  expect(invoked("endDraftEdit")).toHaveLength(1);
});

// vc-t10-4-M1: Esc while fixing the draft leaves the fix, never the dictation. It puts the draft back
// as the model wrote it and gives the keys back (end_draft_edit); only a second Esc discards (through
// the core since vb-d192-M1: overlay_esc, which cancels a short take and asks first on a long one).
test("Esc in the draft undoes the fix and keeps the dictation; a second Esc discards", async () => {
  await draftDone();
  typeInto(box(), "Hi Oriven, the Tori build is green.");
  await key(box(), "Escape");
  expect(h.commands).not.toContain("cancel");
  expect(invoked("endDraftEdit")).toHaveLength(1);
  expect(box().value).toBe("Hi Orivan, the Tori build is green.");
  expect(document.activeElement).not.toBe(box());

  // The fix is over, so Esc is the take's again: the core decides (overlay_esc, vb-d192-M1).
  await key(document.body, "Escape");
  expect(h.commands).toContain("overlayEsc");
  expect(h.commands).not.toContain("cancel");
});

// cl-read-dH2-L2: a failed hand-off is not swallowed: the error card says so, with the core's reason.
test("a failed start of the edit is shown, and the next keystroke asks again", async () => {
  h.failing.add("startDraftEdit");
  await draftDone();
  typeInto(box(), "Hi Oriven, the Tori build is green.");
  await flush();
  expect(invoked("startDraftEdit")).toHaveLength(1);
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("the Enter hook is gone");
  // The core still has the keys with the app: the overlay is not editing (vb-enter-L1).
  await key(document.body, "Escape");
  expect(host.querySelector('[role="alert"]')).toBeNull();
  typeInto(box(), "Hi Oriven, the Tori build is red.");
  await flush();
  expect(invoked("startDraftEdit")).toHaveLength(2);
});

test("a failed end of the edit is shown, and coming back to the box asks again", async () => {
  await draftDone();
  act(() => box().focus());
  await flush();
  expect(host.querySelector('[role="alert"]')).toBeNull();
  h.failing.add("endDraftEdit");
  act(() => box().blur());
  await flush();
  expect(invoked("endDraftEdit")).toHaveLength(1);
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("the Enter hook is gone");
  // The card took the box's place; the box that comes back is a fresh one that is not editing, so
  // coming back to it hands the keys over again (harmless: the core has them already) and backing
  // out ends the edit again (vb-enter-L1).
  await key(document.body, "Escape");
  expect(host.querySelector('[role="alert"]')).toBeNull();
  act(() => box().focus());
  await flush();
  expect(invoked("startDraftEdit")).toHaveLength(2);
  act(() => box().blur());
  await flush();
  expect(invoked("endDraftEdit")).toHaveLength(2);
});

// A hand-off that works says nothing: it must not clear the error of a failed Accept shown just before.
test("a working hand-off never clears another command's error", async () => {
  h.failing.add("acceptDraftEdited");
  await draftDone();
  typeInto(box(), "Hi Oriven, the Tori build is green.");
  await key(box(), "Enter");
  await flush();
  expect(invoked("startDraftEdit")).toHaveLength(1);
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("the Enter hook is gone");
});
