// @vitest-environment happy-dom
// d205: a damaged settings file is repaired key by key at load. When that reset at least one setting,
// the core raises one SettingsRepaired warning in its Settings slot; its detail is the reset AppSettings
// field names, one per line, in field order (never a value). The main window says what happened and
// lists what went back to its default, each with the page it is on (Planner's condition):
// - every field whose reset the user can see is named with its page, Debug's too;
// - a reset that turns a page or a group off says so (Debug);
// - "Other settings" stands, once and last, for every field whose reset changes nothing the user sees
//   (keybinds and words live in whisper.db, and the rest is read by nothing), and for any name this
//   build doesn't know.
// It stays until dismissed (d197), and reuses d200's detail lines.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import type { Notice, NoticesChanged } from "@/bindings";

const h = vi.hoisted(() => ({
  onChanged: [] as ((e: { payload: NoticesChanged }) => void)[],
  dismissed: [] as [string, string][],
}));

vi.mock("@/bindings", () => ({
  commands: {
    dismissNotice: async (source: string, code: string) => {
      h.dismissed.push([source, code]);
    },
    getActiveNotices: async () => [],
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

// Every AppSettings field, read from the bindings, so a field added later must be placed by a person.
// happy-dom gives import.meta.url no file scheme, so the path is from __dirname.
const bindings = readFileSync(resolve(__dirname, "../../../../core/bindings/bindings.ts"), "utf8");
const OPEN = "export type AppSettings = {";
const start = bindings.indexOf(OPEN) + OPEN.length;
let typeBody = bindings.slice(start, bindings.indexOf("\nexport ", start)).replace(/\/\*[\s\S]*?\*\//g, "");
// Nested object types' own keys aren't fields.
for (let prev = ""; prev !== typeBody; ) {
  prev = typeBody;
  typeBody = typeBody.replace(/\{[^{}]*\}/g, "");
}
const FIELDS = [...typeBody.matchAll(/(?:^|[;\n])\s*([a-z_0-9]+)\??:/g)].map((m) => m[1]);

const GENERAL = "Settings › General";
const DEBUG = "Settings › Debug";
const ABOUT = "Settings › About";
const OTHER = "Other settings";
const TEXT =
  "Tellwright's settings file was damaged. It kept every setting it could read, and these went back to their defaults:";

const repaired = (...names: string[]): Notice => ({
  code: "SettingsRepaired",
  level: "warning",
  source: "settings",
  detail: names.join("\n"),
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
  useNoticeStore.setState({ notices: [], local: [], toasts: [], panelOpen: false, initialized: false });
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

describe("d205: the settings-repaired notice names what was reset, with its page", () => {
  it("it says what happened, then lists each reset setting with the page it is on", () => {
    raise(repaired("selected_microphone", "theme"));
    expect(card()?.textContent).toContain(en.errors.settingsRepairedTitle);
    expect(card()?.textContent).toContain(TEXT);
    expect(lines()).toEqual([`Microphone, in ${GENERAL}`, `Application theme, in ${ABOUT}`]);
  });

  it("General, Advanced and About settings are named by their own labels", () => {
    raise(repaired("autostart_enabled", "start_hidden", "show_whats_new_on_update", "app_language", "show_tray_icon"));
    expect(lines()).toEqual([
      `Start Tellwright with Windows, in ${GENERAL}`,
      `Start hidden, in ${GENERAL}`,
      `Show what's new, in ${ABOUT}`,
      `Application language, in ${ABOUT}`,
      `Show tray icon, in ${GENERAL}`,
    ]);
  });

  it("the Debug page's settings are named with their page, though it only shows when on", () => {
    raise(repaired("log_level"));
    expect(lines()).toEqual([`Log level, in ${DEBUG}`]);
  });

  it("a reset that turns a page off says so", () => {
    raise(repaired("debug_mode"));
    expect(lines()).toEqual(["Debug page: now off, so it is hidden"]);
  });

  it("a reset of a setting with no control any more is one of 'Other settings'", () => {
    raise(
      repaired(
        "audio_feedback",
        "audio_feedback_volume",
        "selected_output_device",
        "experimental_enabled",
        "keyboard_implementation",
        "sound_theme",
        "paste_delay_ms",
        "paste_delay_after_ms",
        "reliable_paste",
        "extra_recording_buffer_ms",
      ),
    );
    expect(lines()).toEqual([OTHER]);
  });

  it("settings whose reset changes nothing you see, and names this build doesn't know, are one 'Other settings', last", () => {
    raise(repaired("bindings", "selected_microphone", "custom_words", "a_field_from_a_later_version", "onboarding_completed"));
    expect(lines()).toEqual([`Microphone, in ${GENERAL}`, OTHER]);
  });

  it("only unseen settings: the list is just 'Other settings'", () => {
    raise(repaired("settings_schema_version", "update_checks_enabled", "whats_new_last_seen_version"));
    expect(lines()).toEqual([OTHER]);
  });

  it("every AppSettings field is placed: none is shown as its raw name", () => {
    // The read got the whole type: 47 fields since the Post-processing screens went, from its first to its end.
    expect(FIELDS.length).toBeGreaterThan(45);
    expect(FIELDS[0]).toBe("settings_schema_version");
    for (const f of ["selected_microphone", "show_tray_icon", "log_level", "theme", "extra_recording_buffer_ms"]) expect(FIELDS).toContain(f);
    raise(repaired(...FIELDS));
    const shown = lines();
    expect(shown.filter((l) => FIELDS.includes(l ?? ""))).toEqual([]);
    expect(shown.filter((l) => l === OTHER)).toHaveLength(1);
    expect(shown[shown.length - 1]).toBe(OTHER);
    // Each page's own settings are there (first and last of each).
    for (const l of [`Microphone, in ${GENERAL}`, `Show tray icon, in ${GENERAL}`, `Log level, in ${DEBUG}`, `Application theme, in ${ABOUT}`]) {
      expect(shown).toContain(l);
    }
  });

  it("a single reset setting is still a list", () => {
    raise(repaired("theme"));
    expect(lines()).toEqual([`Application theme, in ${ABOUT}`]);
  });

  it("it stays until dismissed, and dismissing it tells the core by its Settings slot", () => {
    raise(repaired("theme"));
    act(() => vi.advanceTimersByTime(60_000));
    expect(card()?.textContent).toContain(en.errors.settingsRepairedTitle);
    const close = card()?.querySelector<HTMLButtonElement>(`button[aria-label="${en.common.close}"]`);
    act(() => close!.click());
    expect(h.dismissed).toEqual([["settings", "SettingsRepaired"]]);
  });
});
