// The settings pages and the names of what each one holds, for the settings search and the command bar.
// A new setting adds its title key here.
import type { SidebarSection } from "@/components/Sidebar";

export const SETTINGS_PAGES = ["general", "aimodels", "debug", "about"] as const;
export type SettingsPage = (typeof SETTINGS_PAGES)[number];

export const isSettingsPage = (s: SidebarSection): s is SettingsPage => (SETTINGS_PAGES as readonly string[]).includes(s);

/** A page's old name, which a search still finds it by: Advanced's one switch is in General. */
export const FORMER_NAMES: Partial<Record<SettingsPage, string>> = { general: "sidebar.advanced" };

export const SETTING_NAMES: Record<SettingsPage, readonly string[]> = {
  general: [
    "settings.sound.title",
    "settings.sound.microphone.title",
    "settings.dictatedText.title",
    "settings.dictatedText.writeNumbers.label",
    "settings.startup.title",
    "settings.advanced.autostart.label",
    "settings.advanced.startHidden.label",
    "settings.advanced.showTrayIcon.label",
    "settings.privacy.title",
    "settings.privacy.keepDictations.label",
    "settings.privacy.oldHistory.label",
  ],
  aimodels: [
    "aiModels.feature.live_speech.name",
    "aiModels.feature.final_speech.name",
    "aiModels.feature.writing.name",
    "aiModels.feature.rulesheet.name",
    "aiModels.feature.meeting_speech.name",
    "aiModels.feature.meeting_summary.name",
    "aiModels.feature.agent.name",
  ],
  debug: [
    "settings.debug.logLevel.title",
    "settings.debug.whatsNewPreview.title",
    "settings.debug.keyboardDiagnostic.title",
    "settings.debug.liveLogs.title",
  ],
  about: [
    "theme.title",
    "settings.about.version.title",
    "settings.about.whatsNewUpdates.label",
    "settings.about.appDataDirectory.title",
    "settings.debug.logDirectory.title",
    "settings.about.sourceCode.title",
    "settings.about.supportDevelopment.title",
    "settings.about.licences.title",
  ],
};
