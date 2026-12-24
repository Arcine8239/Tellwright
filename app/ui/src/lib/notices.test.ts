// vb-snapL3-L1: the store worker's load that keeps failing has its own words. The cold start's
// (d198) speak of a dictation that ended and say the next one uses the words: false when no
// dictation ran, while the load still fails, and after a good load (the last snapshot stays).
import i18n from "i18next";
import { beforeAll, describe, expect, test, vi } from "vitest";
import en from "@/i18n/locales/en/translation.json";

vi.mock("@tauri-apps/plugin-os", () => ({ platform: () => "windows" }));

import { noticeDisplay } from "./notices";

beforeAll(async () => {
  await i18n.init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});
const t = i18n.t.bind(i18n);

describe("a snapshot load that keeps failing (vb-snapL3-L1)", () => {
  test("has its own title and words, true with or without a dictation and after a good load", () => {
    const shown = noticeDisplay("WordsLoadFailing");
    expect(shown.title).toBe("errors.wordsLoadFailingTitle");
    expect(t(shown.title)).not.toBe("errors.wordsLoadFailingTitle");
    const words = shown.explanation?.(t) ?? "";
    expect(words).not.toMatch(/that dictation ended/);
    expect(words).not.toMatch(/next dictation uses them/i);
    // After a good load the last snapshot stays; before one, the defaults.
    expect(words).toMatch(/last read/);
    expect(words).toMatch(/default mode/);
  });

  test("the cold start keeps its own words (d198)", () => {
    expect(noticeDisplay("WordsNotLoaded").explanation?.(t)).toMatch(/when that dictation ended/);
  });
});
