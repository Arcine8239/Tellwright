// @vitest-environment happy-dom
// d200 / d202: a portable copy's first start finds meetings in this PC's own Whisper folder. Nothing is
// moved or copied. The core raises one PortableHostMeetings warning in its Portable slot, whose detail is
// the old data folder, then the old notes folder (when there is one), one path per line. The main window
// names both folders, says they may belong to an installed Whisper, shows no meeting titles, and offers a
// button that opens the notes folder in Explorer (the core opens the folder it found: no path is passed).
// It is shown once, so it stays until dismissed.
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
  opened: [] as unknown[][],
  openResult: { status: "ok", data: null } as
    | { status: "ok"; data: null }
    | { status: "error"; error: string },
}));

vi.mock("@/bindings", () => ({
  commands: {
    dismissNotice: async (source: string, code: string) => {
      h.dismissed.push([source, code]);
    },
    getActiveNotices: async () => [],
    openPortableHostNotesDir: async (...args: unknown[]) => {
      h.opened.push(args);
      return h.openResult;
    },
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

const DATA = "C:\\Users\\sam\\AppData\\Roaming\\local.whisper.app";
const NOTES = "C:\\Users\\sam\\Documents\\Whisper";
const TEXT =
  "Earlier portable runs may have saved meetings and notes to the folders below, and some may belong " +
  "to a Tellwright installed on this PC. This copy of Tellwright keeps its own separately and leaves those " +
  "folders as they are.";
const OPEN = "Open notes folder";

const found = (detail: string): Notice => ({
  code: "PortableHostMeetings",
  level: "warning",
  source: "portable",
  detail,
});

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
  h.opened = [];
  h.openResult = { status: "ok", data: null };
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

const raise = (notice: Notice) =>
  act(() => h.onChanged.forEach((fn) => fn({ payload: { notices: [notice], raised: notice } })));
const card = () => host.querySelector("[data-notices]");
const lines = () => [...(card()?.querySelectorAll("li") ?? [])].map((li) => li.textContent);
const openButton = () =>
  [...(card()?.querySelectorAll("button") ?? [])].find((b) => b.textContent === OPEN);

test("it names both folders, each on its own labelled line, and says whose they may be", () => {
  raise(found(`${DATA}\n${NOTES}`));
  expect(card()?.textContent).toContain(en.errors.portableHostMeetingsTitle);
  expect(card()?.textContent).toContain(TEXT);
  expect(lines()).toEqual([`Data folder: ${DATA}`, `Notes folder: ${NOTES}`]);
});

test("it shows nothing else: no meeting titles, only the title, the text, the folders and the button", () => {
  raise(found(`${DATA}\n${NOTES}`));
  // The title starts with its level, said to screen readers (vc-hunt-L30).
  const title = `${en.notices.levelWarning} ${en.errors.portableHostMeetingsTitle}`;
  const expected = [title, TEXT, ...lines(), OPEN].join("");
  expect(card()?.textContent).toBe(expected);
});

test("the button opens the notes folder the core found, passing no path, and leaves the notice up", () => {
  raise(found(`${DATA}\n${NOTES}`));
  act(() => openButton()!.click());
  expect(h.opened).toEqual([[]]);
  expect(h.dismissed).toEqual([]);
  expect(card()?.textContent).toContain(en.errors.portableHostMeetingsTitle);
});

test("with no old notes folder, only the data folder is named and there is no button", () => {
  raise(found(DATA));
  expect(lines()).toEqual([`Data folder: ${DATA}`]);
  expect(openButton()).toBeUndefined();
});

test("shown once, it stays until dismissed", () => {
  raise(found(`${DATA}\n${NOTES}`));
  act(() => vi.advanceTimersByTime(60_000));
  expect(card()?.textContent).toContain(en.errors.portableHostMeetingsTitle);
});

test("dismissing it tells the core, by its Portable slot", () => {
  raise(found(`${DATA}\n${NOTES}`));
  const close = card()?.querySelector<HTMLButtonElement>(`button[aria-label="${en.common.close}"]`);
  act(() => close!.click());
  expect(h.dismissed).toEqual([["portable", "PortableHostMeetings"]]);
});

test("when the folder can't be opened, the notice says why, in the core's words", async () => {
  h.openResult = { status: "error", error: `${NOTES} isn't there anymore.` };
  raise(found(`${DATA}\n${NOTES}`));
  await act(async () => openButton()!.click());
  expect(card()?.querySelector('[role="alert"]')?.textContent).toBe(`${NOTES} isn't there anymore.`);
  expect(card()?.textContent).toContain(en.errors.portableHostMeetingsTitle);
});

// d202 condition 4: the portable notes folder takes no writes. The core raises an error in its own
// PortableNotes slot; the detail is the folder, then why. Whisper never falls back to this PC's folder.
const FOLDER = "E:\\Whisper\\Data\\docs";
const WHY = "Access is denied. (os error 5)";
const unwritable: Notice = {
  code: "PortableNotesUnwritable",
  level: "error",
  source: "portablenotes",
  detail: `${FOLDER}\n${WHY}`,
};

test("an unwritable notes folder is named with the reason, and says where to choose another", () => {
  raise(unwritable);
  expect(card()?.textContent).toContain(en.errors.portableNotesUnwritableTitle);
  expect(lines()).toEqual([`Folder: ${FOLDER}`, `Reason: ${WHY}`]);
  // The notes folder is set on Dictation's Models page, not under Settings.
  const where = `${en.sidebar.dictation} › ${en.dictationSettings.nav.models}`;
  expect(en.errors.portableNotesUnwritable).toContain(`in ${where},`);
  expect(en.errors.portableNotesUnwritable).not.toContain("Settings");
});

test("an unwritable notes folder stays until dismissed, and dismissing it tells the core", () => {
  raise(unwritable);
  act(() => vi.advanceTimersByTime(60_000));
  const close = card()?.querySelector<HTMLButtonElement>(`button[aria-label="${en.common.close}"]`);
  expect(close).toBeTruthy();
  act(() => close!.click());
  expect(h.dismissed).toEqual([["portablenotes", "PortableNotesUnwritable"]]);
});
