// @vitest-environment happy-dom
// vc-hunt-M19, d173 (orchestrator): an upgrade can leave the old dictation history (history.db and
// recordings/*.wav) in Whisper's data folder. Settings' Privacy group shows a line with what is
// there and its size, and a Delete button, only while some is left; a notice says so at start. The
// Delete works like d171's: a confirm that names what goes and how much space it takes, Cancel the
// default, then deleted for good. A file that can't be deleted is named, and done is never shown
// while data remains. d191: Whisper's early builds kept the same history in
// %APPDATA%/local.whisper.app; the same line and confirm cover it, naming what goes from each place
// with the total size. The core's old_history_* commands are faked here; nothing real is deleted.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

type Old = { history_files: number; history_bytes: number; recordings: number; recording_bytes: number };
type Places = { current: Old; earlier: Old };
const NONE: Old = { history_files: 0, history_bytes: 0, recordings: 0, recording_bytes: 0 };
const at = (current: Old, earlier: Old = NONE): Places => ({ current: { ...current }, earlier: { ...earlier } });

const h = vi.hoisted(() => ({
  old: null as null | { current: object; earlier: object },
  /** What the next delete answers; null deletes everything. */
  deleted: null as null | { left: { current: object; earlier: object }; failed: string[] },
  /** A command's next answer is this error. */
  fail: {} as Record<string, string>,
  calls: [] as string[],
  opened: [] as string[],
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string) => {
    h.calls.push(cmd);
    if (h.fail[cmd]) {
      const e = h.fail[cmd];
      delete h.fail[cmd];
      throw e;
    }
    const empty = { history_files: 0, history_bytes: 0, recordings: 0, recording_bytes: 0 };
    switch (cmd) {
      case "old_history_get":
        return structuredClone(h.old ?? { current: empty, earlier: empty });
      case "old_history_delete": {
        const done = h.deleted ?? { left: { current: empty, earlier: empty }, failed: [] };
        h.old = structuredClone(done.left);
        return structuredClone(done);
      }
    }
    throw `command ${cmd} not found`;
  },
}));
vi.mock("@/app/sectionNav", () => ({ openSection: (section: string) => h.opened.push(section) }));

import { OldDictationHistory } from "./OldDictationHistory";
import { OLD_HISTORY_NOTICE, formatBytes, raiseOldHistoryNotice } from "@/app/legacyHistory";
import { useNoticeStore } from "@/stores/noticeStore";

const O = en.settings.privacy.oldHistory;
/** 512 KB of database and 1 MB of recordings: 1.5 MB in all. */
const SOME: Old = { history_files: 2, history_bytes: 524_288, recordings: 3, recording_bytes: 1_048_576 };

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
beforeEach(() => {
  h.old = null;
  h.deleted = null;
  h.fail = {};
  h.calls = [];
  h.opened = [];
  useNoticeStore.setState({ local: [], toasts: [], panelOpen: false });
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const flush = () => act(async () => {
  await new Promise((r) => setTimeout(r, 0));
});
/** The dialog focuses its first control on the next animation frame. */
const frame = () => act(async () => {
  await new Promise((r) => requestAnimationFrame(() => r(null)));
});
const render = async () => {
  root = createRoot(host);
  await act(async () => root!.render(<OldDictationHistory grouped />));
  await flush();
};
const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]');
const button = (within: ParentNode, text: string) =>
  Array.from(within.querySelectorAll("button")).find((b) => b.textContent?.trim() === text) ?? null;
const click = async (el: HTMLElement | null) => {
  expect(el).not.toBeNull();
  await act(async () => el!.click());
  await flush();
};
const openConfirm = async () => {
  await click(button(host, O.delete));
  await frame();
  expect(dialog()).not.toBeNull();
};
const bound = () => i18n.t.bind(i18n);

test("sizes read in bytes, KB, MB and GB", () => {
  expect(formatBytes(512)).toBe("512 bytes");
  expect(formatBytes(1_572_864)).toBe("1.5 MB");
  expect(formatBytes(3 * 1024 ** 3)).toBe("3.0 GB");
});

test("no old history in either place: no Settings line and no notice", async () => {
  h.old = at(NONE, NONE);
  await render();
  expect(h.calls).toContain("old_history_get");
  expect(host.innerHTML).toBe("");
  expect(button(document.body, O.delete)).toBeNull();
  await raiseOldHistoryNotice(bound());
  expect(useNoticeStore.getState().local).toEqual([]);
});

test("the line says what is there and how much space it takes", async () => {
  h.old = at(SOME);
  await render();
  expect(host.textContent).toContain(O.label);
  expect(host.textContent).toContain("the history database and 3 recordings");
  expect(host.textContent).toContain("1.5 MB");
  expect(button(host, O.delete)).not.toBeNull();
  expect(h.calls).not.toContain("old_history_delete");
});

test("d191, only the current folder: the line and the confirm read exactly as before", async () => {
  h.old = at(SOME);
  await render();
  expect(host.textContent).toContain(
    "Earlier versions of Tellwright kept the history database and 3 recordings on this PC (1.5 MB).",
  );
  expect(host.textContent).not.toContain("local.whisper.app");
  await openConfirm();
  expect(dialog()!.textContent).toContain(
    "This deletes the history database and 3 recordings (1.5 MB) for good.",
  );
  expect(dialog()!.textContent).not.toContain("local.whisper.app");
});

test("d191, only the earlier builds' folder: the line and the confirm name it", async () => {
  h.old = at(NONE, { history_files: 1, history_bytes: 2048, recordings: 2, recording_bytes: 1024 });
  await render();
  expect(host.textContent).toContain(O.label);
  expect(host.textContent).toContain(
    "the history database and 2 recordings in the earlier app folder (%APPDATA%/local.whisper.app)",
  );
  expect(host.textContent).toContain("3.0 KB");
  await openConfirm();
  expect(dialog()!.textContent).toContain(
    "the history database and 2 recordings in the earlier app folder (%APPDATA%/local.whisper.app)",
  );
  expect(dialog()!.textContent).toContain("3.0 KB");
});

test("d191, both places: the confirm names what goes from each, with the total size", async () => {
  // 1.5 MB here and 0.5 MB in the earlier folder: 2.0 MB in all.
  h.old = at(SOME, { history_files: 1, history_bytes: 524_288, recordings: 0, recording_bytes: 0 });
  await render();
  await openConfirm();
  const text = dialog()!.textContent;
  expect(text).toContain("the history database and 3 recordings in the Whisper data folder");
  expect(text).toContain("the history database in the earlier app folder (%APPDATA%/local.whisper.app)");
  expect(text).toContain("2.0 MB");

  await click(button(dialog()!, O.confirm));
  expect(h.calls.filter((c) => c === "old_history_delete")).toHaveLength(1);
  expect(dialog()).toBeNull();
  expect(host.innerHTML).toBe("");
});

test("Delete asks first, names what goes and its size; Cancel is the default and deletes nothing", async () => {
  h.old = at(SOME);
  await render();
  await openConfirm();
  const d = dialog()!;
  expect(d.textContent).toContain(O.confirmTitle);
  expect(d.textContent).toContain("the history database and 3 recordings");
  expect(d.textContent).toContain("1.5 MB");
  expect(document.activeElement).toBe(button(d, O.cancel));

  await click(button(d, O.cancel));
  expect(dialog()).toBeNull();
  expect(h.calls).not.toContain("old_history_delete");
  expect(host.textContent).toContain(O.label);

  // Escape is a cancel too.
  await openConfirm();
  await act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  await flush();
  expect(dialog()).toBeNull();
  expect(h.calls).not.toContain("old_history_delete");
});

test("confirming deletes it for good: the line and the notice go", async () => {
  h.old = at(SOME);
  await raiseOldHistoryNotice(bound());
  expect(useNoticeStore.getState().local.map((n) => n.id)).toEqual([OLD_HISTORY_NOTICE]);
  await render();
  await openConfirm();
  await click(button(dialog()!, O.confirm));

  expect(h.calls.filter((c) => c === "old_history_delete")).toHaveLength(1);
  expect(dialog()).toBeNull();
  expect(host.innerHTML).toBe("");
  const local = useNoticeStore.getState().local;
  expect(local.some((n) => n.id === OLD_HISTORY_NOTICE)).toBe(false);
  expect(local.some((n) => n.title === O.deleted)).toBe(true);
});

test("a file that can't be deleted is named, and done is never shown while data remains", async () => {
  h.old = at(SOME);
  h.deleted = {
    left: at({ history_files: 0, history_bytes: 0, recordings: 1, recording_bytes: 2048 }),
    failed: ["recordings/b.wav"],
  };
  await render();
  await openConfirm();
  await click(button(dialog()!, O.confirm));

  const alert = dialog()?.querySelector('[role="alert"]');
  expect(alert?.textContent).toContain(O.failed);
  expect(alert?.textContent).toContain("recordings/b.wav");
  expect(host.textContent).toContain(O.label);
  expect(host.textContent).toContain("1 recording");
  expect(host.textContent).toContain("2.0 KB");
  expect(useNoticeStore.getState().local.some((n) => n.title === O.deleted)).toBe(false);
});

test("d191: a file in the earlier builds' folder that can't be deleted is named in the alert", async () => {
  h.old = at(SOME, { history_files: 1, history_bytes: 100, recordings: 1, recording_bytes: 10 });
  h.deleted = {
    left: at(NONE, { history_files: 0, history_bytes: 0, recordings: 1, recording_bytes: 10 }),
    failed: ["%APPDATA%/local.whisper.app/recordings/c.wav"],
  };
  await render();
  await openConfirm();
  await click(button(dialog()!, O.confirm));

  const alert = dialog()?.querySelector('[role="alert"]');
  expect(alert?.textContent).toContain(O.failed);
  expect(alert?.textContent).toContain("%APPDATA%/local.whisper.app/recordings/c.wav");
  expect(host.textContent).toContain(O.label);
  expect(host.textContent).toContain("1 recording in the earlier app folder");
  expect(useNoticeStore.getState().local.some((n) => n.title === O.deleted)).toBe(false);
});

test("an error from the core is shown, and nothing is said to be deleted", async () => {
  h.old = at(SOME);
  h.fail.old_history_delete = "the data folder is busy";
  await render();
  await openConfirm();
  await click(button(dialog()!, O.confirm));

  expect(dialog()?.querySelector('[role="alert"]')?.textContent).toContain("the data folder is busy");
  expect(host.textContent).toContain(O.label);
  expect(useNoticeStore.getState().local.some((n) => n.title === O.deleted)).toBe(false);
});

test("the notice shows only when old history exists, and opens General settings", async () => {
  h.old = at({ history_files: 1, history_bytes: 2048, recordings: 0, recording_bytes: 0 });
  await raiseOldHistoryNotice(bound());
  const [notice] = useNoticeStore.getState().local;
  expect(notice.id).toBe(OLD_HISTORY_NOTICE);
  expect(notice.level).toBe("info");
  expect(notice.kept).toBe(true);
  expect(notice.title).toBe(O.noticeTitle);
  expect(notice.detail).toContain("the history database");
  expect(notice.detail).toContain("2.0 KB");
  notice.action!.onClick();
  expect(h.opened).toEqual(["general"]);
});

test("d191: old history only in the earlier builds' folder raises the notice too", async () => {
  h.old = at(NONE, { history_files: 0, history_bytes: 0, recordings: 1, recording_bytes: 4096 });
  await raiseOldHistoryNotice(bound());
  const [notice] = useNoticeStore.getState().local;
  expect(notice?.id).toBe(OLD_HISTORY_NOTICE);
  expect(notice?.detail).toContain("1 recording in the earlier app folder");
  expect(notice?.detail).toContain("4.0 KB");
});
