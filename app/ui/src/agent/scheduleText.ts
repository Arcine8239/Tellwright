// t6-26: words for the agent's Scheduled tab.
// A schedule's `every` is stored by the core in one of its forms (app/core/src/agent/repeat.rs):
// a repeat (30m, 2h, 1d, 1w) or a time on days in local time (daily@07:00, weekdays@07:00,
// weekends@09:30, mon,wed,fri@18:00).

import type { TFunction } from "i18next";

type T = TFunction;

const DAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const UNIT_KEY: Record<string, string> = { m: "minutes", h: "hours", d: "days", w: "weeks" };

// Day names from Intl: 5 Jan 2026 was a Monday.
const dayName = (i: number, lang: string) =>
  new Intl.DateTimeFormat(lang, { weekday: "short", timeZone: "UTC" }).format(new Date(Date.UTC(2026, 0, 5 + i)));

const timeOf = (h: number, m: number, lang: string) =>
  new Intl.DateTimeFormat(lang, { hour: "numeric", minute: "2-digit", timeZone: "UTC" })
    .format(new Date(Date.UTC(2026, 0, 1, h, m)))
    // ICU puts a narrow no-break space before AM/PM; a plain one reads the same everywhere.
    .replace(/[\u202f\u00a0]/g, " ");

/** A schedule's repeat in words ("every 30 minutes", "Weekdays at 7:00 AM"); anything else as stored. */
export function describeEvery(every: string, t: T, lang: string): string {
  const rep = /^(\d+)([mhdw])$/.exec(every);
  if (rep) return t(`agent.every.${UNIT_KEY[rep[2]]}`, { count: Number(rep[1]) });
  const at = /^([a-z,]+)@(\d{2}):(\d{2})$/.exec(every);
  if (!at) return every;
  const time = timeOf(Number(at[2]), Number(at[3]), lang);
  const list = at[1];
  if (list === "daily" || list === "weekdays" || list === "weekends") return t(`agent.every.${list}`, { time });
  const names = list.split(",").map((d) => DAYS.indexOf(d));
  if (names.some((i) => i < 0)) return every;
  return t("agent.every.days", { days: names.map((i) => dayName(i, lang)).join(", "), time });
}

/** US dollars for the spend line: cents, or tenths of a cent under one cent so it isn't $0.00. */
export function formatUsd(usd: number, lang: string): string {
  const small = usd > 0 && usd < 0.01;
  return new Intl.NumberFormat(lang, {
    style: "currency",
    currency: "USD",
    minimumFractionDigits: small ? 3 : 2,
    maximumFractionDigits: small ? 3 : 2,
  }).format(usd);
}

/** When a schedule runs next: relative, or "due now" once its time has come (never a time ago). */
export function nextRunLabel(nextRun: string, now: number, ago: (iso: string) => string, t: T): string {
  return Date.parse(nextRun) <= now ? t("agent.scheduled.dueNow") : ago(nextRun);
}
