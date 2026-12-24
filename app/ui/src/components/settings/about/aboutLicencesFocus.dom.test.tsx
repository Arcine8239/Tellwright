// @vitest-environment happy-dom
// t9-vf-90 (VF vf-74): focus follows the user between About and its Licences page. Opening Licences puts
// focus on its Back button; going back puts it on About's "View licences" button, where it was; and About
// does not take focus the first time it shows.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

vi.mock("@tauri-apps/api/app", () => ({ getVersion: async () => "1.0.0" }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: async () => {} }));
vi.mock("../ThemeSelector", () => ({ ThemeSelector: () => null }));
vi.mock("../ShowWhatsNewOnUpdate", () => ({ ShowWhatsNewOnUpdate: () => null }));
vi.mock("../AppDataDirectory", () => ({ AppDataDirectory: () => null }));
vi.mock("../debug", () => ({ LogDirectory: () => null }));
vi.mock("virtual:third-party-notices", () => ({ default: "# Notices\n\nA short credit." }));

import { AboutSettings } from "./AboutSettings";

const L = en.settings.about.licences;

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

const button = (name: string) =>
  Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) => b.textContent?.trim() === name);
const click = async (b: HTMLElement) => {
  await act(async () => b.click());
};

test("Licences takes focus on its Back button, and Back returns it to View licences; the first show takes none", async () => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<AboutSettings />));
  const view = button(L.open)!;
  expect(view, "About has a View licences button").toBeTruthy();
  expect(document.activeElement, "About does not take focus when it first shows").not.toBe(view);

  view.focus();
  await click(view);
  const back = button(L.back)!;
  expect(back, "the Licences page shows its Back button").toBeTruthy();
  expect(document.activeElement, "focus moves to Back").toBe(back);

  await click(back);
  expect(button(L.back), "back on About").toBeUndefined();
  expect(document.activeElement, "focus returns to View licences").toBe(button(L.open));
});
