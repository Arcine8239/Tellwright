// @vitest-environment happy-dom
// Decision 179 (vc-hunt-M23): Whisper's own text is English only until a translation is complete, so
// About has no app language picker. The theme picker stays, and so do the picker's component, the
// saved setting and the locale files.
import { existsSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

vi.mock("@tauri-apps/api/app", () => ({ getVersion: async () => "1.0.0" }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: async () => {} }));
vi.mock("../AppLanguageSelector", () => ({ AppLanguageSelector: () => <div data-picker="app-language" /> }));
vi.mock("../ThemeSelector", () => ({ ThemeSelector: () => <div data-picker="theme" /> }));
vi.mock("../ShowWhatsNewOnUpdate", () => ({ ShowWhatsNewOnUpdate: () => null }));
vi.mock("../AppDataDirectory", () => ({ AppDataDirectory: () => null }));
vi.mock("../debug", () => ({ LogDirectory: () => null }));
vi.mock("./Licences", () => ({ Licences: () => null }));

import { AboutSettings } from "./AboutSettings";

let root: Root | null = null;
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

afterEach(async () => {
  if (root) await act(async () => root!.unmount());
  root = null;
  host?.remove();
});

test("About shows the theme picker and no app language picker", async () => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<AboutSettings />));
  expect(host.querySelector('[data-picker="theme"]')).not.toBeNull();
  expect(host.querySelector('[data-picker="app-language"]')).toBeNull();
  expect(host.textContent).not.toContain(en.appLanguage.title);
});

test("About says once who made the app", async () => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<AboutSettings />));
  const credit = en.settings.about.createdBy;
  expect(credit).toBeTruthy();
  expect(host.textContent!.split(credit)).toHaveLength(2);
});

test("the picker's component and the locale files stay", () => {
  expect(existsSync(join(__dirname, "..", "AppLanguageSelector.tsx"))).toBe(true);
  expect(existsSync(join(__dirname, "..", "..", "..", "i18n", "locales", "de", "translation.json"))).toBe(true);
});
