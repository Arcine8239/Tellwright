// @vitest-environment happy-dom
// d197: a write to whisper.db that finally failed is never dropped in silence. The core raises one
// WriteFailed notice in its Storage slot, whose detail names each lost change on its own line,
// newest first (notices::write_failed). The main window shows it under "A change wasn't saved",
// one line per change, and it stays until the user dismisses it: unlike other errors, it never
// fades out as a toast nobody saw.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import type { Notice, NoticesChanged } from "@/bindings";

const h = vi.hoisted(() => ({
  onChanged: [] as ((e: { payload: NoticesChanged }) => void)[],
  dismissed: [] as [string, string][],
}));

vi.mock("@/bindings", () => ({
  commands: {
    dismissNotice: async (source: string, code: string) => {
      h.dismissed.push([source, code]);
    },
    getActiveNotices: async () => [],
  },
  events: {
    noticesChanged: {
      listen: async (fn: (e: { payload: NoticesChanged }) => void) => {
        h.onChanged.push(fn);
        return () => {};
      },
    },
  },
}));
vi.mock("@tauri-apps/plugin-os", () => ({ platform: () => "windows" }));

import { NoticePanel } from "./NoticePanel";
import { useNoticeStore } from "@/stores/noticeStore";

const LOST = [
  "Your word list change wasn't saved: database is locked",
  "The meeting name wasn't saved: disk I/O error",
];
const writeFailed: Notice = {
  code: "WriteFailed",
  level: "error",
  source: "storage",
  detail: LOST.join("\n"),
};
const pasteFailed: Notice = {
  code: "PasteFailed",
  level: "error",
  source: "dictation",
  detail: null,
};

let root: Root;
let host: HTMLElement;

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
  vi.useFakeTimers();
  h.onChanged = [];
  h.dismissed = [];
  useNoticeStore.setState({
    notices: [],
    local: [],
    toasts: [],
    panelOpen: false,
    initialized: false,
  });
  await useNoticeStore.getState().initialize();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root.render(<NoticePanel />));
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});

const raise = (notice: Notice, notices: Notice[] = [notice]) =>
  act(() => h.onChanged.forEach((fn) => fn({ payload: { notices, raised: notice } })));
const card = () => host.querySelector("[data-notices]");
const T = en.errors;

test("a failed write names every lost change on its own line, newest first", () => {
  raise(writeFailed);
  expect(card()?.textContent).toContain(T.writeFailedTitle);
  const lines = [...(card()?.querySelectorAll("li") ?? [])].map((li) => li.textContent);
  expect(lines).toEqual(LOST);
});

test("it stays until dismissed: no fade-out after the usual toast time", () => {
  raise(writeFailed);
  act(() => vi.advanceTimersByTime(60_000));
  expect(card()?.textContent).toContain(T.writeFailedTitle);
});

test("another error's toast still fades, and the failed write stays with it", () => {
  raise(pasteFailed);
  act(() => vi.advanceTimersByTime(60_000));
  expect(card()).toBeNull();
  raise(pasteFailed, [pasteFailed, writeFailed]);
  raise(writeFailed, [writeFailed, pasteFailed]);
  act(() => vi.advanceTimersByTime(60_000));
  expect(card()?.textContent).toContain(T.writeFailedTitle);
});

test("dismissing it tells the core, by its Storage slot", () => {
  raise(writeFailed);
  const close = card()?.querySelector<HTMLButtonElement>(`button[aria-label="${en.common.close}"]`);
  act(() => close!.click());
  expect(h.dismissed).toEqual([["storage", "WriteFailed"]]);
});
