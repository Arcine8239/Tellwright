// t6-26: schedule_job's `every`, the same forms the core takes (app/core/src/agent/repeat.rs; both
// are checked against test/schedule-every.json):
//   a repeat:            30m, 2h, 1d, 1w (a whole number and m, h, d or w; at least 5 minutes)
//   a time on days:      daily@07:00, weekdays@07:00, weekends@09:30, mon,wed,fri@18:00
//                        (24-hour, the user's local time; the core picks the next one, DST-safe)
// The sidecar checks `every` before the user is asked (gate precheck), and turns a common phrasing
// ("30 minutes", "every weekday at 7am") into the form, so the model asks once with the right one.

export const EVERY_FORMS =
  "every takes a repeat like 30m, 2h, 1d or 1w (at least 5m), or a time on days like daily@07:00, weekdays@07:00, weekends@09:30 or mon,wed,fri@18:00 (24-hour, the user's local time)";

const DAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] as const;
const ALL = 0b1111111;
const WEEKDAYS = 0b0011111;
const WEEKENDS = 0b1100000;
const UNIT_MINUTES: Record<string, number> = { m: 1, h: 60, d: 1440, w: 10080 };
const MIN_MINUTES = 5;
const MAX_COUNT = 10_000;

const pad = (n: number) => String(n).padStart(2, "0");

function daysMask(list: string): number | undefined {
  if (list === "daily") return ALL;
  if (list === "weekdays") return WEEKDAYS;
  if (list === "weekends") return WEEKENDS;
  let mask = 0;
  for (const d of list.split(",")) {
    const i = DAYS.indexOf(d as (typeof DAYS)[number]);
    if (i < 0 || mask & (1 << i)) return undefined;
    mask |= 1 << i;
  }
  return mask || undefined;
}

function daysName(mask: number): string {
  if (mask === ALL) return "daily";
  if (mask === WEEKDAYS) return "weekdays";
  if (mask === WEEKENDS) return "weekends";
  return DAYS.filter((_, i) => mask & (1 << i)).join(",");
}

function interval(n: number, unit: string): string | undefined {
  if (!Number.isInteger(n) || n < 1 || n > MAX_COUNT) return undefined;
  if (n * UNIT_MINUTES[unit] < MIN_MINUTES) return undefined;
  return `${n}${unit}`;
}

function clock(mask: number, h: number, m: number): string | undefined {
  if (!Number.isInteger(h) || !Number.isInteger(m) || h < 0 || h > 23 || m < 0 || m > 59) return undefined;
  return `${daysName(mask)}@${pad(h)}:${pad(m)}`;
}

const UNIT_WORD: Record<string, string> = { m: "minute", h: "hour", d: "day", w: "week" };
const DAY_SHORT = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/** A stored form in words, for the user ("every 30 minutes", "weekdays at 07:00"); else as given. */
export function describeEvery(every: string): string {
  const rep = /^(\d+)([mhdw])$/.exec(every);
  if (rep) return Number(rep[1]) === 1 ? `every ${UNIT_WORD[rep[2]]}` : `every ${rep[1]} ${UNIT_WORD[rep[2]]}s`;
  const at = /^([a-z,]+)@(\d{2}:\d{2})$/.exec(every);
  if (!at) return every;
  const [, list, time] = at;
  if (list === "daily") return `every day at ${time}`;
  if (list === "weekdays" || list === "weekends") return `${list} at ${time}`;
  const days = list.split(",").map((d) => DAY_SHORT[DAYS.indexOf(d as (typeof DAYS)[number])] ?? d);
  return `${days.join(", ")} at ${time}`;
}

/** The stored form of `every` when it is one of the forms (any case, spaces around), else undefined. */
export function canonicalEvery(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const s = raw.trim().toLowerCase();
  const rep = /^(\d{1,5})([mhdw])$/.exec(s);
  if (rep) return interval(Number(rep[1]), rep[2]);
  const at = /^([a-z,]+)@(\d{1,2}):(\d{2})$/.exec(s);
  if (!at) return undefined;
  const mask = daysMask(at[1]);
  return mask === undefined ? undefined : clock(mask, Number(at[2]), Number(at[3]));
}

const DAY_WORDS: Record<string, number> = {
  day: ALL,
  days: ALL,
  daily: ALL,
  weekday: WEEKDAYS,
  weekdays: WEEKDAYS,
  weekend: WEEKENDS,
  weekends: WEEKENDS,
};
const DAY_NAMES = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
const FILLER = new Set(["every", "each", "on", "and", "the", "a", "at", "in"]);

function dayWord(w: string): number | undefined {
  if (w in DAY_WORDS) return DAY_WORDS[w];
  const i = DAY_NAMES.findIndex((d) => w === d || w === `${d}s` || w === d.slice(0, 3));
  return i < 0 ? undefined : 1 << i;
}

// A time in the phrase: "at 7", "7am", "5:15 pm", "18:00". A bare number is a time only after "at"
// or with minutes or am/pm ("30 minutes" has none of these).
function findClock(s: string): { h: number; m: number; rest: string } | "bad" | undefined {
  for (const x of s.matchAll(/(\bat\s+)?\b(\d{1,2})(?::(\d{2}))?\s*(am|pm)?(?![\w:])/g)) {
    const [whole, at, hh, mm, ampm] = x;
    if (!at && mm === undefined && !ampm) continue;
    let h = Number(hh);
    const m = mm === undefined ? 0 : Number(mm);
    if (ampm) {
      if (h < 1 || h > 12) return "bad";
      h = (h % 12) + (ampm === "pm" ? 12 : 0);
    }
    if (h > 23 || m > 59) return "bad";
    return { h, m, rest: `${s.slice(0, x.index)} ${s.slice(x.index + whole.length)}` };
  }
  return undefined;
}

/**
 * The form a phrasing means ("30 minutes" -> 30m, "every weekday at 7am" -> weekdays@07:00), or
 * undefined when it isn't clear. A form is its own answer.
 */
export function suggestEvery(raw: unknown): string | undefined {
  const form = canonicalEvery(raw);
  if (form || typeof raw !== "string") return form;
  const s = raw.trim().toLowerCase().replace(/,/g, " ").replace(/\s+/g, " ");

  const at = findClock(s);
  if (at === "bad") return undefined;
  if (at) {
    let mask = 0;
    for (const w of at.rest.split(" ").filter(Boolean)) {
      if (FILLER.has(w)) continue;
      const d = dayWord(w);
      if (d === undefined) return undefined;
      mask |= d;
    }
    return clock(mask || ALL, at.h, at.m);
  }

  const words = s.replace(/^(every|each) /, "");
  if (/^(half an hour|half hour|half-hour)$/.test(words)) return "30m";
  const fixed: Record<string, string> = { hourly: "1h", daily: "1d", day: "1d", weekly: "1w", week: "1w", hour: "1h" };
  if (words in fixed) return fixed[words];
  const rep = /^(\d{1,5}|an?|one)\s*(m|mins?|minutes?|h|hrs?|hours?|d|days?|w|wks?|weeks?)$/.exec(words);
  if (!rep) return undefined;
  const n = /^\d/.test(rep[1]) ? Number(rep[1]) : 1;
  return interval(n, rep[2][0]);
}
