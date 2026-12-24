// @vitest-environment happy-dom
// vc-hunt-L30, the rest: what is shown only by colour, or only on screen, is also said in words.
// A notice's level (error, warning or note) was only its icon's colour; the volume slider read 0.5
// while it showed 50%; an open job's page had no h1. (The flagged transcript line is in
// app/meetings/MeetingView.dom.test.tsx.)
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ settings: {} as Record<string, unknown> }));

vi.mock("@tauri-apps/plugin-os", () => ({ type: () => "windows", platform: () => "windows" }));
vi.mock("@/hooks/useSettings", () => ({
  useSettings: () => ({
    getSetting: (k: string) => h.settings[k],
    updateSetting: async () => {},
    resetSetting: async () => {},
    isUpdating: () => false,
  }),
}));
vi.mock("@/stores/noticeStore", () => ({ useNoticeStore: () => ({}) }));
vi.mock("@/lib/notices", () => ({ noticeDisplay: () => ({ title: "" }) }));

import { NoticeRow } from "./notices/NoticePanel";
import { VolumeSlider } from "./settings/VolumeSlider";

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
  h.settings = {};
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const render = async (el: React.ReactElement) => {
  root = createRoot(host);
  await act(async () => root!.render(el));
};

describe("a notice says its level in words (vc-hunt-L30 a)", () => {
  const cases = [
    ["error", en.notices.levelError],
    ["warning", en.notices.levelWarning],
    ["info", en.notices.levelInfo],
  ] as const;
  for (const [level, words] of cases) {
    it(`a ${level} notice's title starts with "${words}", for screen readers only`, async () => {
      await render(<NoticeRow level={level} title="Something happened" onDismiss={() => {}} />);
      const title = host.querySelector("p")!;
      expect(title.textContent).toBe(`${words} Something happened`);
      const cue = title.querySelector(".sr-only");
      expect(cue?.textContent?.trim()).toBe(words);
    });
  }
  it("the three levels have their own words", () => {
    const words = cases.map(([, w]) => w);
    expect(words.every((w) => typeof w === "string" && w.length > 0)).toBe(true);
    expect(new Set(words).size).toBe(3);
  });
});

describe("the volume slider reads what it shows (vc-hunt-L30 c)", () => {
  it("says 50% for a volume of 0.5", async () => {
    h.settings = { audio_feedback_volume: 0.5 };
    await render(<VolumeSlider />);
    const slider = host.querySelector<HTMLInputElement>('input[type="range"]')!;
    expect(slider.getAttribute("aria-valuetext")).toBe("50%");
  });
  it("follows the value: 0.25 is 25%", async () => {
    h.settings = { audio_feedback_volume: 0.25 };
    await render(<VolumeSlider />);
    const slider = host.querySelector<HTMLInputElement>('input[type="range"]')!;
    expect(slider.getAttribute("aria-valuetext")).toBe("25%");
  });
});

describe("an open job's page has an h1, its title (vc-hunt-L30 d)", () => {
  it("the job detail's title is the page's h1, with the same id and class", () => {
    const src = readFileSync(resolve(__dirname, "../agent/Jobs.tsx"), "utf8");
    expect(src).toMatch(/<h1 id="aj-title" ref=\{heading\} tabIndex=\{-1\} className="aj-detail__title" dir="auto">/);
    expect(src).not.toMatch(/<h2 id="aj-title"/);
    expect(src).toMatch(/\{job\.text\}\s*<\/h1>/);
  });
});
