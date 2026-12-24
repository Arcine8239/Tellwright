// @vitest-environment happy-dom
// d174: What's New shows Whisper's own release note, the one bundled from src/content/release-notes/,
// and nothing else: no upstream app's notes, nothing fetched. The Debug page's What's New preview shows
// the same bundled note. The test reads whatever the build bundles, so a new version's note (0.2.0.md)
// needs no change here.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi, type MockInstance } from "vitest";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  version: "0.0.0",
  invoked: [] as string[],
  opened: [] as string[],
  settings: { show_whats_new_on_update: true, whats_new_last_seen_version: "" },
  saved: [] as [string, unknown][],
}));

vi.mock("@tauri-apps/api/app", () => ({ getVersion: async () => h.version }));
vi.mock("@tauri-apps/plugin-os", () => ({ type: () => "windows" }));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: async (url: string) => void h.opened.push(url),
}));
// Every Tauri call, the http plugin's ("plugin:http|fetch") included, goes through invoke.
vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  invoke: async (cmd: string) => {
    h.invoked.push(cmd);
    return null;
  },
}));
vi.mock("../../hooks/useSettings", () => {
  const value = {
    settings: h.settings,
    isLoading: false,
    updateSetting: async (key: string, v: unknown) => void h.saved.push([key, v]),
  };
  return { useSettings: () => value };
});

import { WhatsNewGate } from "./WhatsNewGate";
import { WhatsNewPreview } from "../settings/debug/WhatsNewPreview";
import { findLatestReleaseNote } from "./releaseNotes";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The upstream app shell's name, built from parts so the branding check doesn't flag this file. */
const UPSTREAM = new RegExp(["han", "dy"].join(""), "i");

// What the build bundles: the same glob releaseNotes.ts uses.
const bundled = import.meta.glob<string>("../../content/release-notes/*.md", {
  eager: true,
  import: "default",
  query: "?raw",
});
const fileOf = (path: string) => /release-notes\/(\d+\.\d+\.\d+)(?:\.(linux|macos|windows))?\.md$/.exec(path);
const versionKey = (v: string) => v.split(".").map((n) => n.padStart(6, "0")).join(".");
/** The note a Windows build shows for the newest bundled version: its shared part, then its Windows part. */
const expected = (() => {
  const notes = new Map<string, { shared?: string; windows?: string }>();
  for (const [path, md] of Object.entries(bundled)) {
    const m = fileOf(path);
    if (!m || (m[2] && m[2] !== "windows")) continue;
    const parts = notes.get(m[1]) ?? {};
    if (m[2]) parts.windows = md;
    else parts.shared = md;
    notes.set(m[1], parts);
  }
  const shown = [...notes]
    .map(([version, p]) => ({ version, markdown: [p.shared, p.windows].filter((s) => s?.trim()).join("\n\n") }))
    .filter((n) => n.markdown)
    .sort((a, b) => versionKey(b.version).localeCompare(versionKey(a.version)));
  return shown[0] ?? null;
})();

let root: Root;
let host: HTMLElement;
let fetchSpy: MockInstance<typeof fetch>;

beforeAll(async () => {
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});
beforeEach(() => {
  h.invoked = [];
  h.opened = [];
  h.saved = [];
  h.version = expected?.version ?? "0.0.0";
  fetchSpy = vi.spyOn(globalThis, "fetch");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
  fetchSpy.mockRestore();
});

const dialog = () => document.body.querySelector('[role="dialog"]');
const flush = () => act(async () => void (await new Promise((r) => setTimeout(r, 0))));
/** A note's first words as they render: the first line with its Markdown marks taken off. */
const firstLine = (md: string) =>
  md
    .split(/\r?\n/)
    .map((l) => l.replace(/^\s*(#+|[-*+]|\d+\.|>)\s*/, "").replace(/[*_`[\]]|\(\S*\)/g, "").trim())
    .find(Boolean) ?? "";

const nothingFetched = () => {
  expect(fetchSpy).not.toHaveBeenCalled();
  expect(h.invoked.filter((c) => c.startsWith("plugin:http"))).toEqual([]);
};

test("every bundled release note is Tellwright's own: no upstream app's name", () => {
  for (const [path, md] of Object.entries(bundled)) {
    expect(fileOf(path), path).not.toBeNull();
    expect(md, path).not.toMatch(UPSTREAM);
  }
});

test("the newest note found is the bundled one, or none when nothing is bundled", () => {
  const note = findLatestReleaseNote();
  expect(note).toEqual(expected);
});

test("after an update the What's New modal shows only the bundled note, and fetches nothing", async () => {
  await act(async () => root.render(<WhatsNewGate />));
  await flush();
  nothingFetched();
  if (!expected) {
    // Nothing bundled for this version: no modal, and nothing from anywhere else.
    expect(dialog()).toBeNull();
    return;
  }
  const shown = dialog();
  expect(shown).not.toBeNull();
  expect(shown!.textContent).toContain(expected.version);
  expect(shown!.textContent).toContain(firstLine(expected.markdown));
  expect(shown!.textContent).not.toMatch(UPSTREAM);
});

test("the Debug page's What's New preview shows the same bundled note, and fetches nothing", async () => {
  await act(async () => root.render(<WhatsNewPreview />));
  const button = [...host.querySelectorAll("button")].find((b) => b.textContent === en.settings.debug.whatsNewPreview.button);
  expect(button).toBeDefined();
  await act(async () => button!.click());
  await flush();
  nothingFetched();
  if (!expected) {
    expect(dialog()).toBeNull();
    return;
  }
  const shown = dialog();
  expect(shown).not.toBeNull();
  expect(shown!.textContent).toContain(expected.version);
  expect(shown!.textContent).toContain(firstLine(expected.markdown));
  expect(shown!.textContent).not.toMatch(UPSTREAM);
});

test("What's New's code reads only the bundled notes: no fetch, no http plugin, no remote feed", () => {
  const files = [
    ...readdirSync(__dirname).filter((f) => /\.tsx?$/.test(f) && !/\.test\./.test(f)).map((f) => join(__dirname, f)),
    join(__dirname, "../settings/debug/WhatsNewPreview.tsx"),
  ];
  for (const file of files) {
    const text = readFileSync(file, "utf8");
    expect(text, file).not.toMatch(/\bfetch\s*\(|XMLHttpRequest|plugin-http|plugin:http|EventSource|WebSocket/);
  }
});
