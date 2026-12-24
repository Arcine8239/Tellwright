import { appLocale } from "../../lib/utils/appLocale";

const dayStart = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();

/**
 * When a chat last changed, as a person says it: a time today, "yesterday", then a date (with the year
 * only when it is not this year). The app's language, never Windows'.
 */
export function whenLabel(iso: string, now: Date, t: (key: string) => string, locale: string | undefined = appLocale()): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const days = Math.round((dayStart(now) - dayStart(d)) / 86_400_000);
  if (days === 0) return new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(d);
  if (days === 1) return t("agent.chat.list.yesterday");
  const sameYear = d.getFullYear() === now.getFullYear();
  return new Intl.DateTimeFormat(locale, sameYear ? { month: "short", day: "numeric" } : { year: "numeric", month: "short", day: "numeric" }).format(d);
}
