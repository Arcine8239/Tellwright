// @vitest-environment happy-dom
// CL's overlay audit at 98aa3755 (Planner triage, CoS owners: Dict FE).
// cl-audit-OV1 (Medium): a failed Accept swaps the draft card for the error card, and its Copy gave the
// raw take (state.done), so the user's typed fixes were lost. After a failed Accept the card offers
// "Copy the draft": the text Accept was inserting, fixes and all. A core error keeps "Copy what was heard".
// cl-audit-OV2 (Low): a Keep/Undo/learning answer that fails shows plain words, never the core's raw error.
// cl-audit-OV3 (Low): a long mode name clips itself, never the pill's Enter/Esc hints.
import { act } from "react";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const RAW = "insert_failed: SendInput returned 0 (os error 5)";
const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  copied: [] as string[],
  /** Command names that answer with an error. */
  failing: new Set<string>(),
  wordsFail: false,
  copyFails: false,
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
      get: (_t, name: string) => async () =>
        h.failing.has(name)
          ? { status: "error", error: "insert_failed: SendInput returned 0 (os error 5)" }
          : { status: "ok", data: null },
    },
  ),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: (text: string) => {
    if (h.copyFails) return Promise.reject(new Error("clipboard busy"));
    h.copied.push(text);
    return Promise.resolve();
  },
}));
vi.mock("@/ipc", () => {
  const answer = (data: unknown) => () =>
    Promise.resolve(
      h.wordsFail
        ? { status: "error", error: "db_locked: database is locked (code 5) at words.rs:812" }
        : { status: "ok", data },
    );
  return {
    ipc: {
      settings: {
        getKeybinds: () => Promise.resolve({ status: "ok", data: [] }),
        wordsKeep: answer({ id: 7 }),
        wordsUndo: answer({ id: 7 }),
        wordsLearningGet: answer({ from_drafts: true, after_paste: null }),
        wordsLearningSet: answer({ from_drafts: true, after_paste: true }),
      },
    },
  };
});

import Overlay from "./Overlay";

const O = en.overlay as Record<string, unknown>;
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
  h.copied = [];
  h.failing = new Set();
  h.wordsFail = false;
  h.copyFails = false;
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
const HEARD = "hi orivan the tori build is green";
const DRAFT = "Hi Orivan, the Tori build is green.";
const FIXED = "Hi Oriven, the Tauri build is green.";
const draftDone = () =>
  fire(
    { type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } },
    { type: "Live", done: HEARD, partial: "" },
    { type: "DraftChunk", text: DRAFT },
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
const button = (text: unknown) =>
  Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) => b.textContent?.trim() === text) ?? null;
const accept = async () => {
  await act(async () => button(O.accept)!.click());
  await flush();
};

test("OV1: a failed Accept of a fixed draft offers Copy the draft, and it copies the fixed text", async () => {
  h.failing.add("acceptDraftEdited");
  await draftDone();
  typeInto(box(), FIXED);
  await accept();
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  const copy = host.querySelector<HTMLButtonElement>('[data-testid="overlay-copy"]');
  expect(copy?.textContent?.trim()).toBe(O.copyDraft);
  await act(async () => copy!.click());
  expect(h.copied).toEqual([FIXED]);
});

test("OV1: a failed Accept of the draft as written copies the draft, not the words heard", async () => {
  h.failing.add("acceptDraft");
  await draftDone();
  await accept();
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(button(O.copyHeard)).toBeNull();
  await act(async () => host.querySelector<HTMLButtonElement>('[data-testid="overlay-copy"]')!.click());
  expect(h.copied).toEqual([DRAFT]);
});

test("OV1: a core error with no draft still offers Copy what was heard", async () => {
  fire(
    { type: "Show", placement: "centered" },
    { type: "Live", done: HEARD, partial: "" },
    { type: "Error", message: "model_failed: the server is down" },
  );
  const copy = host.querySelector<HTMLButtonElement>('[data-testid="overlay-copy"]');
  expect(copy?.textContent?.trim()).toBe(O.copyHeard);
  await act(async () => copy!.click());
  expect(h.copied).toEqual([HEARD]);
});

test("OV2: a Keep that fails says so in plain words, without the core's error text", async () => {
  h.wordsFail = true;
  fire(
    { type: "Show", placement: "centered" },
    { type: "Learned", id: 7, text: "Oriven", heard: "Orivan", active: false, ask_after_paste: false },
  );
  await act(async () => button(O.learnedKeep)!.click());
  await flush();
  const alert = host.querySelector(".wo-learned__failed");
  expect(alert?.textContent).toBe(O.learnedFailed);
  expect(alert?.textContent).not.toContain("db_locked");
  expect(alert?.textContent).not.toContain("words.rs");
  expect(String(O.learnedFailed)).not.toContain("{{");
});

test("OV3: the style name clips itself and keeps its full name; the hints never shrink and the place is never cut", () => {
  const mode = "a very long custom mode name for weekly status emails to the whole team";
  fire({ type: "Show", placement: "centered" }, { type: "Mode", label: mode });
  const wrap = host.querySelector<HTMLElement>('[data-testid="overlay-mode"]');
  expect(wrap?.classList.contains("wo-mode")).toBe(true);
  expect(wrap?.getAttribute("title")).toBe(`A${mode.slice(1)}`);
  const css = readFileSync(resolve(__dirname, "Overlay.css"), "utf8").replace(/\r\n/g, "\n");
  const rule = (sel: string) => css.match(new RegExp(`(^|\\n)${sel.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} \\{([^}]*)\\}`))?.[2] ?? "";
  expect(rule(".wo-hint")).toMatch(/flex: none;/);
  expect(rule(".wo-mode")).toMatch(/min-width: 0;/);
  expect(rule(".wo-mode")).toMatch(/overflow: hidden;/);
  expect(rule(".wo-where")).not.toMatch(/ellipsis|nowrap|overflow: hidden/);
  expect(rule(".wo-capsule .wo-pill")).toMatch(/flex-wrap: wrap;/);
});

test("OV3: the finished draft names its style in full on its top line, not in the foot", async () => {
  const mode = "a very long custom mode name for weekly status emails to the whole team";
  await draftDone();
  fire({ type: "Mode", label: mode });
  expect(host.querySelector(".wo-pill .wo-mode")).toBeNull();
  expect(host.querySelector(".wo-head")?.textContent).toContain(`A${mode.slice(1)}`);
});

test("OV1 with vb-dfcard-L1: when copying the draft fails, the card shows the fixed text to copy by hand", async () => {
  h.failing.add("acceptDraftEdited");
  h.copyFails = true;
  await draftDone();
  typeInto(box(), FIXED);
  await accept();
  await act(async () => host.querySelector<HTMLButtonElement>('[data-testid="overlay-copy"]')!.click());
  await flush();
  expect(host.querySelector<HTMLTextAreaElement>('[data-testid="overlay-error-heard"]')?.value).toBe(FIXED);
});
