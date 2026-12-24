import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { LANGUAGE_METADATA } from "./languages";
import {
  getLanguageDirection,
  updateDocumentDirection,
  updateDocumentLanguage,
} from "@/lib/utils/rtl";

// Auto-discover translation files using Vite's glob import
const localeModules = import.meta.glob<{ default: Record<string, unknown> }>(
  "./locales/*/translation.json",
  { eager: true },
);

// Build resources from discovered locale files
const resources: Record<string, { translation: Record<string, unknown> }> = {};
for (const [path, module] of Object.entries(localeModules)) {
  const langCode = path.match(/\.\/locales\/(.+)\/translation\.json/)?.[1];
  if (langCode) {
    resources[langCode] = { translation: module.default };
  }
}

// Build supported languages list from discovered locales + metadata
export const SUPPORTED_LANGUAGES = Object.keys(resources)
  .map((code) => {
    const meta = LANGUAGE_METADATA[code];
    if (!meta) {
      console.warn(`Missing metadata for locale "${code}" in languages.ts`);
      return { code, name: code, nativeName: code, priority: undefined };
    }
    return {
      code,
      name: meta.name,
      nativeName: meta.nativeName,
      priority: meta.priority,
    };
  })
  .sort((a, b) => {
    // Sort by priority first (lower = higher), then alphabetically
    if (a.priority !== undefined && b.priority !== undefined) {
      return a.priority - b.priority;
    }
    if (a.priority !== undefined) return -1;
    if (b.priority !== undefined) return 1;
    return a.name.localeCompare(b.name);
  });

export type SupportedLanguageCode = string;

// Check if a language code is supported
export const getSupportedLanguage = (
  langCode: string | null | undefined,
): SupportedLanguageCode | null => {
  if (!langCode) return null;

  const normalized = langCode.toLowerCase().replace(/_/g, "-");
  const subtags = normalized.split("-");
  const language = subtags[0];
  const isHant = subtags.includes("hant");
  const isHans = subtags.includes("hans");
  const isTraditionalRegion = ["tw", "hk", "mo"].some((region) =>
    subtags.includes(region),
  );

  // Try exact match first
  let supported = SUPPORTED_LANGUAGES.find(
    (lang) => lang.code.toLowerCase() === normalized,
  );
  if (!supported) {
    let fallback = language;
    if (language === "zh" && (isHant || (!isHans && isTraditionalRegion))) {
      fallback = "zh-tw";
    } else if (language === "yue") {
      // Cantonese uses Traditional Chinese unless explicitly tagged as Hans.
      fallback = isHans ? "zh" : "zh-tw";
    }
    supported = SUPPORTED_LANGUAGES.find(
      (lang) => lang.code.toLowerCase() === fallback,
    );
  }
  return supported ? supported.code : null;
};

/**
 * Decision 179: Whisper's own text is English only until a translation is complete. Every window that
 * loads this module (main, overlay, notepad, agent icon) shows English, laid out left to right, whatever
 * the saved app_language holds or the system locale says. The saved setting and the locale files stay
 * (SUPPORTED_LANGUAGES still lists them), and the language people dictate in (selected_language) is
 * neither read nor written here.
 */
export const UI_LANGUAGE = "en";

/** The page's lang and dir, for English. */
const showUiLanguage = () => {
  updateDocumentDirection(getLanguageDirection(UI_LANGUAGE));
  updateDocumentLanguage(UI_LANGUAGE);
};

// Only English is loaded, and only English is supported, so a change to any other language (a saved
// one, the system's, or a direct changeLanguage call) resolves to English (d179).
i18n.use(initReactI18next).init({
  resources: { [UI_LANGUAGE]: resources[UI_LANGUAGE] },
  lng: UI_LANGUAGE,
  fallbackLng: UI_LANGUAGE,
  supportedLngs: [UI_LANGUAGE],
  interpolation: {
    escapeValue: false, // React already escapes values
  },
  react: {
    useSuspense: false, // Disable suspense for SSR compatibility
  },
});

/**
 * Once each window starts: English, left to right (d179). A saved app_language and, with none saved,
 * the system locale no longer change it; the saved value is kept as it is.
 */
export const syncLanguageFromSettings = async () => {
  try {
    if (i18n.language !== UI_LANGUAGE) await i18n.changeLanguage(UI_LANGUAGE);
  } catch (e) {
    console.warn("Failed to set the app language:", e);
  }
  showUiLanguage();
};

// Run on init
syncLanguageFromSettings();

// Whatever language is asked for, the page stays English, left to right (d179).
i18n.on("languageChanged", () => showUiLanguage());

// Re-export RTL utilities for convenience
export { getLanguageDirection, isRTLLanguage } from "@/lib/utils/rtl";

export default i18n;
