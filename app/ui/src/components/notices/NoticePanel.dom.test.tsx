// @vitest-environment happy-dom
// d217 (orchestrator, option b): after the one-time pass sends the corrections Whisper learned by
// itself back to pending, one notice says how many, with a link to Your words. The core sends only
// the count (the notice's detail); no word is ever in it.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ opened: [] as unknown[][] }));

vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-os", () => ({ platform: () => "windows" }));
vi.mock("@/app/sectionNav", () => ({
  openSection: (...args: unknown[]) => h.opened.push(args),
}));

import { NoticePanel } from "./NoticePanel";
import { useNoticeStore } from "@/stores/noticeStore";
import type { Notice } from "@/bindings";

let root: Root;
let host: HTMLDivElement;

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "en",
    resources: { en: { translation: en } },
    interpolation: { escapeValue: false },
  });
});

beforeEach(() => {
  h.opened = [];
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  useNoticeStore.setState({ notices: [], local: [], toasts: [], panelOpen: false });
});

const paused = (count: string) =>
  ({
    code: "LearnedWordsPaused",
    level: "info",
    source: "words",
    detail: count,
  }) as unknown as Notice;

const show = (notice: Notice) => {
  useNoticeStore.setState({ notices: [notice], toasts: [notice.source] });
  act(() => root.render(<NoticePanel />));
};

test("d217/d225: the notice says how many corrections were paused, in words, not as a bare number", () => {
  show(paused("3"));
  const card = host.querySelector("[data-notices]");
  expect(card?.textContent).toContain("Learned corrections paused");
  expect(card?.textContent).toContain(
    "Tellwright paused 3 corrections it had learned on its own. They won't change your words until you turn them back on in Your words.",
  );
  // The count is said once, inside the sentence, not again as a raw detail line.
  const lines = [...card!.querySelectorAll("p")].map((p) => p.textContent);
  expect(lines).not.toContain("3");
});

test("d217: one paused correction reads in the singular", () => {
  show(paused("1"));
  expect(host.textContent).toContain(
    "Tellwright paused 1 correction it had learned on its own. It won't change your words until you turn it back on in Your words.",
  );
});

test("d217: the notice's link opens Your words", () => {
  show(paused("2"));
  const link = [...host.querySelectorAll("button")].find(
    (b) => b.textContent === "Open Your words",
  );
  expect(link, "a link to Your words").toBeDefined();
  act(() => link!.click());
  expect(h.opened).toEqual([["dictation", "words"]]);
});
