// @vitest-environment happy-dom
// Decision 179 (vc-hunt-M23): Whisper's own text is English only until a translation is complete.
// Any saved app language, and the system locale when nothing is saved, gives English laid out left to
// right. The saved setting and the locale files stay, and the language people dictate in is untouched.
// Every window (main, overlay, notepad, agent icon) loads this same module, so it holds in each.
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  settings: { app_language: "de", selected_language: "de" } as Record<string, unknown>,
  system: "en-US",
  calls: [] as string[],
}));

vi.mock("@/bindings", () => ({
  commands: new Proxy(
    {},
    {
      get: (_target, name) =>
        typeof name !== "string"
          ? undefined
          : async () => {
              h.calls.push(name);
              return name === "getAppSettings"
                ? { status: "ok", data: { ...h.settings } }
                : { status: "ok", data: null };
            },
    },
  ),
}));
vi.mock("@tauri-apps/plugin-os", () => ({ locale: async () => h.system }));

import i18n, { SUPPORTED_LANGUAGES, syncLanguageFromSettings } from "@/i18n";
import { getLanguageDirection, initializeRTL } from "@/lib/utils/rtl";

const html = () => document.documentElement;
const settle = () => new Promise((r) => setTimeout(r, 0));

beforeAll(async () => {
  await settle();
});

beforeEach(() => {
  h.calls.length = 0;
  h.system = "en-US";
  // Something no rule would write, so each test sees the startup set the page itself.
  html().setAttribute("lang", "xx");
  html().setAttribute("dir", "rtl");
});

const expectEnglish = () => {
  expect(i18n.language).toBe("en");
  expect(i18n.t("firstrun.mic.title")).toBe(en.firstrun.mic.title);
  expect(html().getAttribute("lang")).toBe("en");
  expect(html().getAttribute("dir")).toBe("ltr");
};

describe("App language (decision 179)", () => {
  it("a saved app language of German gives English, lang en, left to right", async () => {
    h.settings = { app_language: "de", selected_language: "de" };
    await syncLanguageFromSettings();
    await settle();
    expectEnglish();
  });

  it("a saved app language of Arabic gives English, laid out left to right", async () => {
    h.settings = { app_language: "ar", selected_language: "ar" };
    await syncLanguageFromSettings();
    await settle();
    expectEnglish();
  });

  it("with nothing saved, an Arabic system locale still gives English, left to right", async () => {
    h.settings = { app_language: null, selected_language: "auto" };
    h.system = "ar-SA";
    await syncLanguageFromSettings();
    await settle();
    expectEnglish();
  });

  it("a change to another language still gives English, and App's direction follows", async () => {
    await i18n.changeLanguage("ar");
    await settle();
    expectEnglish();
    expect(getLanguageDirection(i18n.language)).toBe("ltr");
    html().setAttribute("dir", "rtl");
    initializeRTL(i18n.language);
    expect(html().getAttribute("dir")).toBe("ltr");
    expect(html().getAttribute("lang")).toBe("en");
  });

  it("the dictation language is untouched: nothing is saved, and selected_language keeps its value", async () => {
    h.settings = { app_language: "ar", selected_language: "de" };
    await syncLanguageFromSettings();
    await settle();
    expectEnglish();
    // Reads only: no setting is written, so the saved dictation language is still used as before.
    expect(h.calls.filter((c) => !/^get/.test(c))).toEqual([]);
    expect(h.settings.selected_language).toBe("de");
  });

  it("the locale files and the saved setting's languages stay", () => {
    const codes = SUPPORTED_LANGUAGES.map((l) => l.code);
    expect(codes).toEqual(expect.arrayContaining(["en", "de", "ar"]));
    for (const code of ["de", "ar"]) expect(existsSync(join(__dirname, "locales", code, "translation.json"))).toBe(true);
  });

  it("every window loads this startup and starts in English, left to right", () => {
    const ui = join(__dirname, "..", "..");
    const windows: [string, string][] = [
      ["index.html", "src/main.tsx"],
      ["overlay.html", "src/overlay/main.tsx"],
      ["agent-icon.html", "src/agent-icon/main.tsx"],
      ["src/notepad/index.html", "src/notepad/main.tsx"],
    ];
    for (const [page, entry] of windows) {
      expect(readFileSync(join(ui, page), "utf8")).toMatch(/<html lang="en" dir="ltr">/);
      expect(readFileSync(join(ui, entry), "utf8")).toMatch(/import "(@\/i18n|\.\/i18n)";/);
    }
  });
});
