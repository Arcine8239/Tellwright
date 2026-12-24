import type { TFunction } from "i18next";

// d205: what each AppSettings field's reset looks like to the user, for the SettingsRepaired notice
// (the core's detail is the reset field names, one per line, in field order). Planner's condition:
// a setting whose reset shows is named with its page, Debug's too, though that
// page only shows when on; a reset that turns the Debug page off says so; "Other settings" stands,
// once and last, for resets that change nothing the user sees, and for names this build doesn't know.

type Page = "general" | "debug" | "about";

type Placed =
  // A setting with its own control: its label, on its page.
  | { page: Page; label: string }
  // Debug is turned on by a key combination, not a control: its reset hides the page.
  | { debugPage: true };

const SHOWN: Record<string, Placed> = {
  // Settings › General: Sound, Dictated text and Startup.
  selected_microphone: { page: "general", label: "settings.sound.microphone.title" },
  autostart_enabled: { page: "general", label: "settings.advanced.autostart.label" },
  start_hidden: { page: "general", label: "settings.advanced.startHidden.label" },
  write_numbers_as_digits: { page: "general", label: "settings.dictatedText.writeNumbers.label" },
  show_tray_icon: { page: "general", label: "settings.advanced.showTrayIcon.label" },
  // Settings › Debug (shown when debug mode is on).
  debug_mode: { debugPage: true },
  log_level: { page: "debug", label: "settings.debug.logLevel.title" },
  // Settings › About.
  app_language: { page: "about", label: "appLanguage.title" },
  theme: { page: "about", label: "theme.title" },
  show_whats_new_on_update: { page: "about", label: "settings.about.whatsNewUpdates.label" },
};

// Every other field is "Other settings": its reset changes nothing the user sees. Keybinds and words
// live in whisper.db (bindings is never registered on Windows; custom_words is imported once, and an
// empty list imports nothing). onboarding_completed and whats_new_last_seen_version default to done and
// to this version, so setup and What's New don't come back. The rest are read by no code in this build:
// the unread dictation options (paste_method, clipboard_handling, auto_submit*, typing_tool, ...),
// and fields no page sets (the overlay's position and style, update_checks_enabled, the sound, paste delay and
// old keyboard settings, ...). A field added later comes
// through the same way until it is placed above.

const PAGE: Record<Page, string> = {
  general: "sidebar.general",
  debug: "sidebar.debug",
  about: "sidebar.about",
};

const pagePath = (t: TFunction, page: Page) => `${t("sidebar.settingsLabel")} › ${t(PAGE[page])}`;

/** The notice's lines for the reset field names: in their order, each once, "Other settings" last. */
export function settingsRepairedLines(t: TFunction, names: string[]): string[] {
  const out: string[] = [];
  let other = false;
  for (const name of names) {
    const placed = SHOWN[name];
    let line: string;
    if (!placed) {
      other = true;
      continue;
    } else if ("debugPage" in placed) {
      line = t("errors.settingsRepairedDebugOff", { page: t("sidebar.debug") });
    } else {
      line = t("errors.settingsRepairedField", { setting: t(placed.label), page: pagePath(t, placed.page) });
    }
    if (!out.includes(line)) out.push(line);
  }
  if (other) out.push(t("errors.settingsRepairedOther"));
  return out;
}
