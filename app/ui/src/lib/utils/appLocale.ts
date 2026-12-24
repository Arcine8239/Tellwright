import i18n from "i18next";

/**
 * The one locale rule for dates, numbers and sort order (vc-hunt-L32): the app's language, never
 * Windows'. Undefined only before the app's language is set.
 */
export const appLocale = (): string | undefined => i18n.language || undefined;
