// @vitest-environment happy-dom
// VC batch 6 M26 (dashboard part): a block's remove confirm takes focus when it opens, and gives it
// back to the Remove control that opened it when it closes.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";
import type { BlockRow } from "@/bindings";
import { DashboardView, type DashboardHandlers } from "./view";

vi.mock("@/blocks/blocks.css", () => ({}));
vi.mock("./dashboard.css", () => ({}));

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    lng: "en",
    resources: { en: { translation: en } },
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

const h: DashboardHandlers = {
  select: vi.fn(),
  retry: vi.fn(),
  edit: vi.fn(),
  setPinned: vi.fn(),
  remove: vi.fn(),
  dismiss: vi.fn(),
  refresh: vi.fn(),
  retryJob: vi.fn(),
  openAgent: vi.fn(),
  failed: vi.fn(),
  actions: { sendJob: vi.fn(), openUrl: vi.fn(), copyText: vi.fn(), revealFile: vi.fn() },
};
const block = { id: 10, tab: 1, block_type: "text", fields: { title: "Errands", body: "x" }, pinned: false, origin: "agent", user_edited: false } as unknown as BlockRow;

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

const render = () =>
  act(async () =>
    root.render(<DashboardView state={{ phase: "ready", tabs: [{ id: 1, name: "Home", position: 0 }], tab: 1, blocks: [block] }} h={h} now={0} />),
  );
const removeControl = () => el.querySelector<HTMLButtonElement>('button[aria-label="Remove Errands"]');
const byText = (text: string) =>
  [...el.querySelectorAll<HTMLButtonElement>(".dash-tools button")].find((b) => b.textContent?.trim() === text);
const settle = () => act(async () => new Promise((r) => setTimeout(r, 20)));

test("the remove confirm takes focus, and Keep gives it back to Remove", async () => {
  await render();
  const opener = removeControl()!;
  opener.focus();
  await act(async () => opener.click());
  await settle();
  const keep = byText(en.dashboard.removeNo)!;
  expect(document.activeElement).toBe(keep);
  await act(async () => keep.click());
  await settle();
  expect(document.activeElement).toBe(removeControl());
});

test("Escape closes the remove confirm and gives focus back to Remove", async () => {
  await render();
  await act(async () => removeControl()!.click());
  await settle();
  const keep = byText(en.dashboard.removeNo)!;
  await act(async () => keep.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  await settle();
  expect(byText(en.dashboard.removeNo)).toBeUndefined();
  expect(document.activeElement).toBe(removeControl());
});
