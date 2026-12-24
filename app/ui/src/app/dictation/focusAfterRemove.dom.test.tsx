// @vitest-environment happy-dom
// vb-t6-46-focus-L1 (split from t6-vf-46): focus is not left on a button that has just left the page.
//  - Apps: after Remove then "Confirm remove", focus goes to the Remove button now in that row's place
//    (the next rule, or the one before when the last went), or to the add-rule field when none is left.
//    If the save fails, focus is back on that rule's Remove button, with the error shown.
//  - Modes' comment bank: the same for Delete then Confirm, ending on the bank's heading when none is left.
//  - Two failed calls keep what the user has: a failed set_rulesheet keeps the typed text and says why;
//    a failed delete_comment says "Couldn't delete the comment" and keeps the comment.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

type Rule = { exe: string; title_contains: string; mode: string; priority: number };

const h = vi.hoisted(() => ({
  rules: [] as { exe: string; title_contains: string; mode: string; priority: number }[],
  comments: [] as { id: number; text: string; draft: string; at: string }[],
  sheet: "rules",
  failSetTable: null as string | null,
  failDelete: null as string | null,
  failSetSheet: null as string | null,
  calls: [] as [string, unknown][],
}));

const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const err = (error: string) => ({ status: "error" as const, error });

vi.mock("@/ipc", () => ({
  ipc: {
    settings: {
      getModeTable: async () => ok(h.rules.map((r) => ({ ...r }))),
      setModeTable: async (rows: Rule[]) => {
        h.calls.push(["setModeTable", rows]);
        if (h.failSetTable) return err(h.failSetTable);
        h.rules = rows.map((r) => ({ ...r }));
        return ok(null);
      },
      getComments: async () => ok(h.comments.map((c) => ({ ...c }))),
      deleteComment: async (_mode: string, id: number) => {
        h.calls.push(["deleteComment", id]);
        if (h.failDelete) return err(h.failDelete);
        h.comments = h.comments.filter((c) => c.id !== id);
        return ok(null);
      },
      getRulesheet: async () => ok(h.sheet),
      setRulesheet: async (_mode: string, text: string) => {
        h.calls.push(["setRulesheet", text]);
        if (h.failSetSheet) return err(h.failSetSheet);
        h.sheet = text;
        return ok(null);
      },
    },
  },
}));

import { Apps } from "./Apps";
import { Modes } from "./Modes";
import { Rulesheet } from "./Rulesheet";

const A = en.dictationSettings.apps;
const C = en.dictationSettings.comments;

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
  h.rules = [
    { exe: "chrome.exe", title_contains: "", mode: "email", priority: 3 },
    { exe: "code.exe", title_contains: "", mode: "basic", priority: 2 },
    { exe: "slack.exe", title_contains: "", mode: "chill message", priority: 1 },
  ];
  h.comments = [
    { id: 1, text: "first", draft: "d1", at: "2026-12-01T10:00:00Z" },
    { id: 2, text: "second", draft: "d2", at: "2026-12-02T10:00:00Z" },
    { id: 3, text: "third", draft: "d3", at: "2026-12-03T10:00:00Z" },
  ];
  h.sheet = "rules";
  h.failSetTable = h.failDelete = h.failSetSheet = null;
  h.calls = [];
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const flush = async () => {
  for (let i = 0; i < 6; i++) await act(async () => {});
};
async function show(ui: React.ReactElement) {
  root = createRoot(host);
  await act(async () => root!.render(ui));
  await flush();
}
const named = (key: string, vars: Record<string, string>) =>
  Object.entries(vars).reduce((s, [k, v]) => s.replace(`{{${k}}}`, v), key);
const byName = (name: string) =>
  Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) => b.getAttribute("aria-label") === name || b.textContent?.trim() === name);
const click = async (b: HTMLElement | undefined) => {
  expect(b, "the button is there").toBeTruthy();
  await act(async () => b!.click());
  await flush();
};
const removeOf = (app: string) => byName(named(A.removeRow, { app }));
const confirmOf = (app: string) => byName(named(A.confirmRemoveRow, { app }));

const modes = { load: { state: "ready" as const, data: ["email"] }, reload: () => {}, set: () => {} };

test("Apps: after Confirm remove, focus is on the Remove button that took the row's place", async () => {
  await show(<Apps modes={["email", "basic", "chill message"]} />);
  await click(removeOf("code.exe"));
  await click(confirmOf("code.exe"));
  expect(removeOf("code.exe"), "the rule is gone").toBeUndefined();
  expect(document.activeElement, "focus moves to the next rule's Remove").toBe(removeOf("slack.exe"));
});

test("Apps: removing the last rule in the list puts focus on the one before it", async () => {
  await show(<Apps modes={["email", "basic", "chill message"]} />);
  await click(removeOf("slack.exe"));
  await click(confirmOf("slack.exe"));
  expect(document.activeElement).toBe(removeOf("code.exe"));
});

test("Apps: removing the only rule puts focus on the add-rule field, not on the page", async () => {
  h.rules = [h.rules[0]];
  await show(<Apps modes={["email"]} />);
  await click(removeOf("chrome.exe"));
  await click(confirmOf("chrome.exe"));
  expect(host.querySelector("table")).toBeNull();
  expect(document.activeElement?.tagName).toBe("INPUT");
  expect(host.contains(document.activeElement)).toBe(true);
});

test("Apps: a failed save puts focus back on that rule's Remove and says why", async () => {
  await show(<Apps modes={["email", "basic", "chill message"]} />);
  h.failSetTable = "disk full";
  await click(removeOf("code.exe"));
  await click(confirmOf("code.exe"));
  expect(host.querySelector("[role=alert]")?.textContent).toContain("disk full");
  expect(removeOf("code.exe"), "the rule is still listed").toBeTruthy();
  expect(document.activeElement).toBe(removeOf("code.exe"));
});

test("Comment bank: after Confirm delete, focus is on the Delete that took the comment's place", async () => {
  await show(<Modes modes={modes} mode="email" onPick={() => {}} onOpenRulesheet={() => {}} />);
  const del = (text: string) => {
    const li = Array.from(host.querySelectorAll("li.ds-comment")).find((l) => l.querySelector("q")?.textContent === text)!;
    return Array.from(li.querySelectorAll("button")).find((b) => b.textContent?.trim() === C.delete);
  };
  await click(del("second"));
  await click(byName(C.confirmDelete));
  expect(host.querySelector("li.ds-comment q")?.textContent).toBe("first");
  expect(Array.from(host.querySelectorAll("li.ds-comment q")).map((q) => q.textContent)).toEqual(["first", "third"]);
  expect(document.activeElement, "focus moves to the next comment's Delete").toBe(del("third"));
  // The last one: focus goes to the one before; the only one left: to the bank's heading.
  await click(del("third"));
  await click(byName(C.confirmDelete));
  expect(document.activeElement).toBe(del("first"));
  await click(del("first"));
  await click(byName(C.confirmDelete));
  expect(host.querySelector("li.ds-comment")).toBeNull();
  expect(document.activeElement).toBe(host.querySelector("h2#bank-email"));
});

test("Comment bank: a failed delete says so, keeps the comment, and keeps focus on its Delete", async () => {
  await show(<Modes modes={modes} mode="email" onPick={() => {}} onOpenRulesheet={() => {}} />);
  h.failDelete = "database is locked";
  const li = () => Array.from(host.querySelectorAll("li.ds-comment")).find((l) => l.querySelector("q")?.textContent === "second")!;
  await click(Array.from(li().querySelectorAll("button")).find((b) => b.textContent?.trim() === C.delete));
  await click(byName(C.confirmDelete));
  expect(host.querySelector("[role=alert]")?.textContent).toBe(named(C.deleteFailed, { error: "database is locked" }));
  expect(li(), "the comment is still listed").toBeTruthy();
  expect(document.activeElement).toBe(Array.from(li().querySelectorAll("button")).find((b) => b.textContent?.trim() === C.delete));
});

test("Rulesheet: a failed save keeps the typed text and says why", async () => {
  await show(<Rulesheet modes={modes} mode="email" onPick={() => {}} />);
  const area = () => host.querySelector<HTMLTextAreaElement>("textarea")!;
  const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
  await act(async () => {
    set.call(area(), "rules, edited");
    area().dispatchEvent(new Event("input", { bubbles: true }));
  });
  h.failSetSheet = "disk full";
  await click(byName(en.dictationSettings.rulesheet.save));
  expect(h.calls.filter(([c]) => c === "setRulesheet")).toEqual([["setRulesheet", "rules, edited"]]);
  expect(area().value, "the typed text is kept").toBe("rules, edited");
  expect(host.textContent).toContain(named(en.dictationSettings.saveFailed, { error: "disk full" }));
  expect(host.textContent, "no 'saved' for a save that failed").not.toContain(en.dictationSettings.saved);
});
