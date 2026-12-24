// @vitest-environment happy-dom
// The editable table's cells wrap (vc-dl-blocks-clip-M1) and still save like a one-line field.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import en from "../i18n/locales/en/translation.json";
import { Block } from "./Block";

const actions = { sendJob: vi.fn(), openUrl: vi.fn(), copyText: vi.fn(), revealFile: vi.fn() };
let el: HTMLElement;
let root: Root;
let stored: any;
const edits = vi.fn();

beforeAll(async () => {
  (globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } }, interpolation: { escapeValue: false } });
});
beforeEach(() => {
  edits.mockClear();
  stored = { columns: ["Note"], rows: [["Milk"], ["two\nlines"]] };
  el = document.body.appendChild(document.createElement("div"));
  root = createRoot(el);
  const change = (next: unknown) => {
    edits();
    stored = typeof next === "function" ? { ...stored, ...next(stored) } : next;
  };
  act(() => root.render(<Block type="notes_table" fields={stored} variant="app" actions={actions} onChange={change as never} />));
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});
const cell = (i: number) => el.querySelectorAll("textarea")[i]!;
const leave = (i: number) => act(() => void cell(i).dispatchEvent(new FocusEvent("focusout", { bubbles: true })));

it("saves what was typed, a pasted line break as a space", () => {
  cell(0).value = "Oat milk\nand eggs";
  leave(0);
  expect(stored.rows[0]).toEqual(["Oat milk and eggs"]);
});
it("leaving a cell untouched is no edit, even when its text has a line break", () => {
  leave(0);
  leave(1);
  expect(edits).not.toHaveBeenCalled();
});
it("Enter saves instead of adding a line", () => {
  const blur = vi.spyOn(cell(0), "blur");
  const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
  act(() => void cell(0).dispatchEvent(enter));
  expect(enter.defaultPrevented).toBe(true);
  expect(blur).toHaveBeenCalledOnce();
});
