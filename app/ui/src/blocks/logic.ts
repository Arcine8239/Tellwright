// Pure logic behind the blocks: time maths, edits, sorting, chart geometry. No React, no I/O.

const ms = (iso?: string) => (iso ? Date.parse(iso) : NaN);
const nowIso = (now: number) => new Date(now).toISOString();

import { appLocale } from "../lib/utils/appLocale";

/* ---------- timer ---------- */

type TimerF = { seconds: number; started_at?: string; paused_remaining?: number };

export function timerRemaining(f: TimerF, now: number): number {
  const start = ms(f.started_at);
  if (Number.isNaN(start)) return f.paused_remaining ?? f.seconds;
  const base = f.paused_remaining ?? f.seconds;
  return Math.max(0, Math.ceil(base - (now - start) / 1000));
}

/** Start, pause or resume. A finished timer restarts from the full duration. */
export function timerToggle<T extends TimerF>(f: T, now: number): T {
  const { started_at, paused_remaining, ...rest } = f;
  if (started_at) {
    const left = timerRemaining(f, now);
    return (left === 0 ? rest : { ...rest, paused_remaining: left }) as T;
  }
  return { ...rest, ...(paused_remaining ? { paused_remaining } : {}), started_at: nowIso(now) } as T;
}

export function timerReset<T extends TimerF>(f: T): T {
  const { started_at, paused_remaining, ...rest } = f;
  return rest as T;
}

/* ---------- stopwatch ---------- */

type StopwatchF = { elapsed_ms?: number; started_at?: string; laps?: number[] };

export function stopwatchElapsed(f: StopwatchF, now: number): number {
  const start = ms(f.started_at);
  return (f.elapsed_ms ?? 0) + (Number.isNaN(start) ? 0 : Math.max(0, now - start));
}

export function stopwatchToggle<T extends StopwatchF>(f: T, now: number): T {
  const { started_at, ...rest } = f;
  if (started_at) return { ...rest, elapsed_ms: stopwatchElapsed(f, now) } as T;
  return { ...rest, elapsed_ms: f.elapsed_ms ?? 0, started_at: nowIso(now) } as T;
}

/** Records the time since the last lap (or since zero). */
export function stopwatchLap<T extends StopwatchF>(f: T, now: number): T {
  const laps = f.laps ?? [];
  const total = stopwatchElapsed(f, now);
  const prev = laps.reduce((a, b) => a + b, 0);
  return { ...f, laps: [...laps, total - prev].slice(-100) };
}

export function stopwatchReset<T extends StopwatchF>(f: T): T {
  const { started_at, laps, ...rest } = f;
  return { ...rest, elapsed_ms: 0 } as T;
}

/* ---------- countdown, durations ---------- */

export function countdownParts(target: string, now: number) {
  const diff = Math.floor((ms(target) - now) / 1000);
  const past = !(diff > 0);
  const t = Math.max(0, diff);
  return { past, d: Math.floor(t / 86400), h: Math.floor((t % 86400) / 3600), m: Math.floor((t % 3600) / 60), s: t % 60 };
}

/** 65 -> "1:05", 3725 -> "1:02:05". */
export function formatDuration(totalSeconds: number): string {
  const t = Math.max(0, Math.floor(totalSeconds));
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const s = String(t % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

export const formatMs = (v: number) => {
  const tenths = Math.floor((v % 1000) / 100);
  return `${formatDuration(v / 1000)}.${tenths}`;
};

/* ---------- pomodoro ---------- */

type PomoF = {
  focus_minutes: number;
  break_minutes: number;
  rounds: number;
  round: number;
  phase: "focus" | "break";
  started_at?: string;
  paused_remaining?: number;
};

/** Where the focus cycle is now; a running cycle rolls through phases on its own. */
export function pomodoroState(f: PomoF, now: number) {
  const len = (p: "focus" | "break") => (p === "focus" ? f.focus_minutes : f.break_minutes) * 60;
  let { phase, round } = f;
  const start = ms(f.started_at);
  if (Number.isNaN(start)) {
    const left = Math.min(f.paused_remaining ?? len(phase), len(phase));
    return { phase, round, remaining: left, running: false, done: false };
  }
  let elapsed = Math.max(0, (now - start) / 1000);
  while (elapsed >= len(phase)) {
    elapsed -= len(phase);
    if (phase === "focus") phase = "break";
    else if (round >= f.rounds) return { phase, round, remaining: 0, running: false, done: true };
    else {
      phase = "focus";
      round += 1;
    }
  }
  return { phase, round, remaining: Math.ceil(len(phase) - elapsed), running: true, done: false };
}

/** Pause banks the time left in the current phase; play continues from it. A finished cycle starts over. */
export function pomodoroToggle<T extends PomoF>(f: T, now: number): T {
  const { started_at, paused_remaining, ...rest } = f;
  const len = (f.phase === "focus" ? f.focus_minutes : f.break_minutes) * 60;
  if (!started_at) {
    const left = Math.min(paused_remaining ?? len, len);
    return { ...rest, started_at: new Date(now - (len - left) * 1000).toISOString() } as T;
  }
  const s = pomodoroState(f, now);
  if (s.done) return { ...rest, phase: "focus", round: 1 } as T;
  return { ...rest, phase: s.phase, round: s.round, paused_remaining: s.remaining } as T;
}

/* ---------- edits ---------- */

export function toggleAt<T extends object>(items: T[], i: number, key: keyof T): T[] {
  return items.map((it, j) => (j === i ? { ...it, [key]: !it[key] } : it));
}

export function setAt<T>(items: T[], i: number, value: T): T[] {
  return items.map((it, j) => (j === i ? value : it));
}

export function moveCard<C, T extends { cards: C[] }>(
  cols: T[],
  from: { col: number; card: number },
  to: { col: number; index: number },
): T[] {
  const card = cols[from.col]?.cards[from.card];
  if (card === undefined || !cols[to.col]) return cols;
  const out = cols.map((c) => ({ ...c, cards: [...c.cards] }));
  out[from.col].cards.splice(from.card, 1);
  const dest = out[to.col].cards;
  dest.splice(Math.min(Math.max(0, to.index), dest.length), 0, card);
  return out;
}

/** Fills {key} placeholders. With `allowed`, keys outside it fill as blank (#19: no hidden inputs). */
export function fillJob(template: string, values: Record<string, unknown>, allowed?: readonly string[]): string {
  return template.replace(/\{([a-z][a-z0-9_]*)\}/g, (_m, k: string) =>
    (allowed && !allowed.includes(k)) || !Object.prototype.hasOwnProperty.call(values, k) || values[k] === undefined || values[k] === null
      ? ""
      : String(values[k]),
  );
}

/* ---------- table ---------- */

type Cell = string | number | boolean | null | undefined;

export function sortRows<R extends Record<string, Cell>>(
  rows: R[],
  sort?: { key: string; dir: "asc" | "desc" },
): R[] {
  if (!sort) return rows;
  const sign = sort.dir === "asc" ? 1 : -1;
  const collator = new Intl.Collator(appLocale(), { numeric: true, sensitivity: "base" });
  return [...rows].sort((a, b) => {
    const x = a[sort.key];
    const y = b[sort.key];
    const xe = x === null || x === undefined || x === "";
    const ye = y === null || y === undefined || y === "";
    if (xe || ye) return xe === ye ? 0 : xe ? 1 : -1;
    if (typeof x === "number" && typeof y === "number") return (x - y) * sign;
    return collator.compare(String(x), String(y)) * sign;
  });
}

/* ---------- dates ---------- */

const pad = (n: number) => String(n).padStart(2, "0");
const ymd = (d: Date) => `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`;
const utc = (date: string) => new Date(`${date}T00:00:00Z`);
export const addDays = (date: string, n: number) => ymd(new Date(utc(date).getTime() + n * 86400_000));

/** Today's date in the user's local time zone. */
export function localDate(now: number): string {
  const d = new Date(now);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** Monday-first weeks covering the month. */
export function monthGrid(month: string): { date: string; inMonth: boolean }[] {
  const first = utc(`${month}-01`);
  const lead = (first.getUTCDay() + 6) % 7;
  const start = ymd(new Date(first.getTime() - lead * 86400_000));
  const nextMonth = new Date(Date.UTC(first.getUTCFullYear(), first.getUTCMonth() + 1, 1));
  const daysIn = Math.round((nextMonth.getTime() - first.getTime()) / 86400_000);
  const cells = Math.ceil((lead + daysIn) / 7) * 7;
  return Array.from({ length: cells }, (_, i) => {
    const date = addDays(start, i);
    return { date, inMonth: date.startsWith(month) };
  });
}

/** The last n dates ending today, oldest first. */
export const habitDays = (today: string, n: number) =>
  Array.from({ length: n }, (_, i) => addDays(today, i - n + 1));

/** Consecutive days done, ending today (or yesterday, if today isn't done yet). */
export function habitStreak(days: string[], today: string): number {
  const set = new Set(days);
  let d = set.has(today) ? today : addDays(today, -1);
  let n = 0;
  while (set.has(d)) {
    n += 1;
    d = addDays(d, -1);
  }
  return n;
}

type Reminder = { text: string; due: string; done?: boolean };
/** Due or overdue (not done), plus the next upcoming one. Indexes point into the original list. */
export function remindersView<R extends Reminder>(items: R[], now: number) {
  const open = items.map((item, index) => ({ item, index })).filter((r) => !r.item.done);
  const due = open.filter((r) => ms(r.item.due) <= now).sort((a, b) => ms(a.item.due) - ms(b.item.due));
  const upcoming = open.filter((r) => ms(r.item.due) > now).sort((a, b) => ms(a.item.due) - ms(b.item.due));
  return { due, next: upcoming[0], later: Math.max(0, upcoming.length - 1) };
}

/* ---------- charts ---------- */

/** Rounds up to 1, 2, 2.5 or 5 times a power of ten. */
export function niceMax(v: number): number {
  if (!(v > 0)) return 1;
  const p = 10 ** Math.floor(Math.log10(v));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= v) return m * p;
  return 10 * p;
}

/** SVG path through values, x spread evenly across w, y scaled between lo (bottom) and hi (top). */
export function linePath(values: number[], w: number, h: number, lo: number, hi: number): string {
  if (values.length === 0) return "";
  const span = hi - lo || 1;
  const y = (v: number) => +(h - ((v - lo) / span) * h).toFixed(2);
  const pts = values.length === 1 ? [values[0], values[0]] : values;
  const step = w / (pts.length - 1);
  return pts.map((v, i) => `${i === 0 ? "M" : "L"}${+(i * step).toFixed(2)},${y(v)}`).join(" ");
}

/** Every x of every series, each once, in order of first appearance: the places the lines are drawn on. */
export function chartXs(series: { points: { x: string | number }[] }[]): (string | number)[] {
  const seen = new Set<string>();
  const xs: (string | number)[] = [];
  for (const s of series)
    for (const p of s.points) {
      const key = String(p.x);
      if (seen.has(key)) continue;
      seen.add(key);
      xs.push(p.x);
    }
  return xs;
}

/**
 * Like linePath, but each point sits at its own x's place among `xs`, so series that skip or start at
 * other xs line up. One x in all is a flat line across, as one value is in linePath.
 */
export function linePathOn(points: { x: string | number; y: number }[], xs: (string | number)[], w: number, h: number, lo: number, hi: number): string {
  if (points.length === 0) return "";
  const span = hi - lo || 1;
  const y = (v: number) => +(h - ((v - lo) / span) * h).toFixed(2);
  if (xs.length <= 1) return `M0,${y(points[0].y)} L${w},${y(points[0].y)}`;
  const place = new Map(xs.map((x, i) => [String(x), i]));
  const step = w / (xs.length - 1);
  const at = (p: { x: string | number; y: number }) => `${+((place.get(String(p.x)) ?? 0) * step).toFixed(2)},${y(p.y)}`;
  // A lone point is a zero-length line: the round cap draws it as a dot.
  const pts = points.length === 1 ? [points[0], points[0]] : points;
  return pts.map((p, i) => `${i === 0 ? "M" : "L"}${at(p)}`).join(" ");
}

/**
 * A bar's place along its track, in percent: from the zero line, up or down. The track runs from `lo`
 * (zero or below) to `hi` (zero or above); with no negative bar, `lo` is 0 and this is value / hi.
 */
export function barSpan(value: number, lo: number, hi: number): { start: number; size: number } {
  const span = hi - lo || 1;
  return { start: ((Math.min(0, value) - lo) / span) * 100, size: (Math.abs(value) / span) * 100 };
}

/** The track's ends for these bars: a readable top, and a readable bottom only when a bar is negative. */
export function barDomain(values: number[]): { lo: number; hi: number } {
  const most = Math.max(0, ...values);
  const least = Math.min(0, ...values);
  const lo = least < 0 ? -niceMax(-least) : 0;
  const hi = most > 0 ? niceMax(most) : lo < 0 ? 0 : 1;
  return { lo, hi };
}

export function extent(values: number[]): [number, number] {
  if (values.length === 0) return [0, 1];
  const lo = Math.min(...values);
  const hi = Math.max(...values);
  return lo === hi ? [lo - 1, hi + 1] : [lo, hi];
}

/** Each slice's start and end as fractions of the circle. */
export function donutArcs(values: number[]): { start: number; end: number }[] {
  const total = values.reduce((a, b) => a + Math.max(0, b), 0);
  let at = 0;
  return values.map((v) => {
    const start = at;
    at += total > 0 ? Math.max(0, v) / total : 0;
    return { start, end: at };
  });
}

/** Point on a circle for a fraction of a turn, starting at 12 o'clock. */
export function polar(cx: number, cy: number, r: number, frac: number) {
  const a = frac * 2 * Math.PI - Math.PI / 2;
  return { x: +(cx + r * Math.cos(a)).toFixed(3), y: +(cy + r * Math.sin(a)).toFixed(3) };
}

export function arcPath(cx: number, cy: number, r: number, start: number, end: number): string {
  if (end - start >= 0.9999) end = start + 0.9999;
  const a = polar(cx, cy, r, start);
  const b = polar(cx, cy, r, end);
  return `M${a.x},${a.y} A${r},${r} 0 ${end - start > 0.5 ? 1 : 0} 1 ${b.x},${b.y}`;
}

/** 0-4 intensity buckets relative to the largest value. */
export function heatLevels(values: number[]): number[] {
  const max = Math.max(0, ...values);
  return values.map((v) => (max <= 0 || v <= 0 ? 0 : Math.max(1, Math.ceil((v / max) * 4))));
}

export function gaugeTone(value: number, warnAt?: number, badAt?: number): "ok" | "warn" | "bad" {
  if (badAt !== undefined && value >= badAt) return "bad";
  if (warnAt !== undefined && value >= warnAt) return "warn";
  return "ok";
}

/**
 * Where the numbers under a gauge go, as fractions of its width: the limits always, each end if it still has room.
 * No two overlap in the narrowest card, about `room` characters wide; close ones step apart.
 */
export function gaugeMarks(limits: { at: number; text: string }[], ends: { at: number; text: string }[], room = 28) {
  const half = (m: { text: string }) => (m.text.length + 1.7) / room / 2;
  const fit = (marks: { at: number; text: string }[]) => {
    const out = [...marks].sort((a, b) => a.at - b.at).map((m) => ({ ...m, x: Math.min(1 - half(m), Math.max(half(m), m.at)) }));
    for (let i = 1; i < out.length; i++) out[i]!.x = Math.max(out[i]!.x, out[i - 1]!.x + half(out[i - 1]!) + half(out[i]!));
    let edge = 1;
    for (const m of [...out].reverse()) {
      m.x = Math.min(m.x, edge - half(m));
      edge = m.x - half(m);
    }
    const near = out.every((m) => ends.includes(marks.find((x) => x.at === m.at)!) || Math.abs(m.x - m.at) <= Math.max(0.08, half(m)));
    return { out, ok: edge > -0.001 && near };
  };
  let kept = limits;
  for (const e of ends) if (fit([...kept, e]).ok) kept = [...kept, e];
  return fit(kept).out;
}

/* ---------- charts: what is now, clean ticks, places along a line ---------- */

const fold = (s: string) => s.trim().toLocaleLowerCase().replace(/\.$/, "");

/** The weekday and month names of this moment, short and long, in the app's language and in English. */
function nowNames(now: number): Set<string> {
  const out = new Set<string>();
  for (const locale of [appLocale(), "en"])
    for (const width of ["short", "long"] as const) {
      out.add(fold(new Intl.DateTimeFormat(locale, { weekday: width }).format(now)));
      out.add(fold(new Intl.DateTimeFormat(locale, { month: width }).format(now)));
    }
  return out;
}

const EXACT_NOW = new Set(["today", "now"]);
const isExactNow = (label: string, now: number) => {
  const today = localDate(now);
  return EXACT_NOW.has(label) || label === today || label === today.slice(0, 7);
};

/** A chart label that names this moment: today's date, this month, today's weekday, "today", "now". */
export function isNowLabel(label: string | number, now: number): boolean {
  if (typeof label !== "string") return false;
  const l = fold(label);
  return l !== "" && (isExactNow(l, now) || nowNames(now).has(l));
}

/**
 * The one mark that is "now" (the full-strength bar in a chart), or -1. A weekday or month name
 * comes round again, so it counts only while nothing after it has a value: last week's chart marks nothing.
 */
export function nowIndex(labels: (string | number)[], values: number[], now: number): number {
  const i = labels.reduce<number>((at, l, j) => (isNowLabel(l, now) ? j : at), -1);
  if (i < 0 || isExactNow(fold(String(labels[i])), now)) return i;
  return values.slice(i + 1).some((v) => v !== 0) ? -1 : i;
}

/** Two to five clean axis numbers (steps of 1, 2 or 5 times a power of ten) that hold every value. */
export function axisTicks(lo: number, hi: number): number[] {
  if (!(hi > lo)) return axisTicks(lo - 1, lo + 1);
  let p = 10 ** Math.floor(Math.log10((hi - lo) / 4));
  for (;;) {
    for (const m of [1, 2, 5]) {
      const step = m * p;
      const from = Math.floor(lo / step + 1e-9);
      const to = Math.ceil(hi / step - 1e-9);
      if (to - from <= 4) return Array.from({ length: to - from + 1 }, (_, i) => +((from + i) * step).toPrecision(12));
    }
    p *= 10;
  }
}

/** Whole weeks, Monday first, ending today: the last one stops at today. */
export function heatWeeks(today: string, weeks: number): string[] {
  const lead = (utc(today).getUTCDay() + 6) % 7;
  return habitDays(today, (weeks - 1) * 7 + lead + 1);
}

/** The week columns a new month starts in, for the labels over the activity grid. */
export function monthMarks(days: string[]): { col: number; month: string }[] {
  const out: { col: number; month: string }[] = [];
  days.forEach((d, i) => {
    const col = Math.floor(i / 7);
    if (d.endsWith("-01") && !(out.length && col - out[out.length - 1].col <= 2)) out.push({ col, month: d.slice(0, 7) });
  });
  return out;
}

/** A clock time in any script's digits: 8:30, 8.30, 10 am, 8時. */
const CLOCK = /\p{Nd}{1,2}\s*(?:[:.٫]\p{Nd}{2}|[ap]\.?m\b|[時시點点])/iu;
/** A cell that never wraps: a few words, or a weekday or date with its time. It goes by length and a time's shape, not
 *  by day names, so it holds in any language; at 26 characters it still fits the narrowest card. A sentence wraps. */
export const keepsWhole = (text: string): boolean => {
  const t = text.trim();
  return t.length <= 16 || (t.length <= 26 && CLOCK.test(t));
};

/** How a table column shares the card's width. "tight" (dates, times, amounts, yes or no) never wraps; a number is the
 *  width in ch that a middling column asks for before the long one gets more than its least; "long" gives way first. */
export type ColumnFit = "tight" | "long" | number;
/** `texts`: what the column's cells show. `mark`: it draws a sign or a bar, not words. */
export function columnFits(columns: { texts: string[]; mark?: boolean }[]): ColumnFit[] {
  const longest = columns.map((c) => (c.mark || c.texts.every(keepsWhole) ? 0 : Math.max(0, ...c.texts.map((s) => s.trim().length))));
  const most = Math.max(0, ...longest);
  return longest.map((n) => (n === 0 ? "tight" : n <= 40 && n < most * 0.6 ? Math.ceil(n * 0.8) : "long"));
}

/** Text in the pieces it may break between beyond its spaces: a long address parts after a slash, a dot and the like.
 *  All else stays in one piece: a <wbr> breaks a line even where wrapping is off, so there is none between words. */
export function breakPieces(text: string): string[] {
  const out = [""];
  for (const run of text.split(/(\s+)/)) {
    const address = run.length > 24 && /[/\\]/.test(run);
    const [first = "", ...rest] = address ? run.split(/(?<=[/\\?&=._])(?![/\\])/) : [run];
    out[out.length - 1] += first;
    out.push(...rest);
  }
  return out.filter(Boolean);
}

/** A fraction held between 0 and 1; anything that isn't a number is 0. */
export const pad01 = (v: number) => (v > 0 ? Math.min(1, v) : 0);

/** A low-to-high range's place on a shared scale, in percent. A range of one value keeps a visible mark. */
export function rangeSpan(lo: number, hi: number, min: number, max: number): { start: number; size: number } {
  const span = max - min;
  if (!(span > 0)) return { start: 0, size: 100 };
  const size = Math.max(4, ((hi - lo) / span) * 100);
  return { start: Math.min(100 - size, ((lo - min) / span) * 100), size };
}

/** Label places (percent from the top) moved apart until each has `gap`, in the same order and inside 0 to 100. */
export function spreadLabels(at: readonly number[], gap: number): number[] {
  const order = at.map((y, i) => ({ y, i })).sort((a, b) => a.y - b.y || a.i - b.i);
  const step = Math.min(gap, order.length > 1 ? 100 / (order.length - 1) : gap);
  for (let k = 1; k < order.length; k++) order[k]!.y = Math.max(order[k]!.y, order[k - 1]!.y + step);
  for (let k = order.length - 1, max = 100; k >= 0; k--, max -= step) order[k]!.y = Math.min(order[k]!.y, max);
  const out = new Array<number>(at.length);
  for (const o of order) out[o.i] = o.y;
  return out;
}

/** How much of the day has gone in a time zone, 0 to 1. A zone this PC doesn't know is midnight. */
export function dayFraction(now: number, tz: string): number {
  try {
    const part = new Intl.DateTimeFormat("en-GB", { timeZone: tz, hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(now);
    const [h, m] = part.split(":").map(Number);
    return (h * 60 + m) / 1440;
  } catch {
    return 0;
  }
}

/** Which numeral step a value takes, by how long it is, so a big number never outgrows its cell. */
export const numSize = (text: string): "xl" | "l" | "m" => (text.length <= 8 ? "xl" : text.length <= 14 ? "l" : "m");

/* ---------- when a block has to be drawn again ---------- */

const MINUTE = 60_000;
/** From `at` to just past the next whole step of `every`, counted from `from`. */
const nextStep = (at: number, from: number, every: number) => at + every - ((((at - from) % every) + every) % every) + 5;

/**
 * The next moment a block's words change, and the one moment it must not miss even in a hidden window: a
 * clock running out (it chimes). A clock that stands still, or a page of notes, waits for the next minute.
 */
export function beatOf(type: string, f: Record<string, any>, now: number): { next: number; must?: number } {
  const minute = nextStep(now, 0, MINUTE);
  const start = ms(f.started_at);
  switch (type) {
    case "timer": {
      const left = timerRemaining(f as TimerF, now);
      if (Number.isNaN(start) || left === 0) return { next: minute };
      const next = nextStep(now, start, 1000);
      return { next, must: next + (left - 1) * 1000 };
    }
    case "pomodoro": {
      const s = pomodoroState(f as PomoF, now);
      if (!s.running) return { next: minute };
      const next = nextStep(now, start, 1000);
      return { next, must: next + (s.remaining - 1) * 1000 };
    }
    case "stopwatch":
      return { next: Number.isNaN(start) ? minute : nextStep(now, start - (f.elapsed_ms ?? 0), 1000) };
    case "countdown": {
      const target = ms(f.target);
      if (!(target > now)) return { next: minute };
      return { next: nextStep(now, target, target - now < 86400_000 ? 1000 : MINUTE) };
    }
    case "reminder": {
      const due = ((f.items ?? []) as Reminder[]).filter((i) => !i.done).map((i) => ms(i.due)).filter((d) => d > now);
      return { next: Math.min(minute, ...due.map((d) => d + 5)) };
    }
    default:
      return { next: minute };
  }
}

/* ---------- what moves: digits and rows ---------- */

/** Each character of the new text, with the one it takes the place of; lined up from the right, as numbers are. */
export function rollCells(from: string, to: string): { now: string; was?: string }[] {
  const a = [...from];
  const b = [...to];
  const shift = b.length - a.length;
  return b.map((c, i) => (a[i - shift] === c ? { now: c } : { now: c, was: a[i - shift] ?? "" }));
}

/** Whether a number went up: its digits roll up from below, and down from above when it fell. */
export function rollsUp(from: string, to: string): boolean {
  const n = (s: string) => Number(s.replace(/[^\d.-]/g, "")) || 0;
  return n(to) >= n(from);
}

/** A steady key for each row, from its own words (rows have no id): the same words twice are told apart by count. */
export function rowKeys<T>(items: T[], name: (item: T) => string): string[] {
  const seen = new Map<string, number>();
  return items.map((it) => {
    const n = name(it);
    const k = seen.get(n) ?? 0;
    seen.set(n, k + 1);
    return `${n}#${k}`;
  });
}

/* ---------- helpers ---------- */

export function clip<T>(items: T[], n: number): { shown: T[]; more: number } {
  return { shown: items.slice(0, n), more: Math.max(0, items.length - n) };
}

export function domainOf(url: string): string {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return "";
  }
}

export const isHttpUrl = (u: unknown): u is string => typeof u === "string" && /^https?:\/\//i.test(u);
/** A real calendar day as YYYY-MM-DD: 2026-02-30 is refused, not rolled over to March (L-a). */
export function isRealDate(v: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(v)) return false;
  const d = new Date(`${v}T00:00:00Z`);
  return !Number.isNaN(d.getTime()) && d.toISOString().slice(0, 10) === v;
}

/** Own keys only, so a field named "constructor" never reads Object.prototype (L-c). */
export function own<T>(o: Record<string, T> | undefined, k: string): T | undefined {
  return o && Object.prototype.hasOwnProperty.call(o, k) ? o[k] : undefined;
}

/** A host on the public web: not localhost, *.localhost (Tauri's asset host) or an IP literal. */
export function isPublicHost(url: string): boolean {
  let host: string;
  try {
    host = new URL(url).hostname.toLowerCase().replace(/\.+$/, ""); // "localhost." is localhost (L-b)
  } catch {
    return false;
  }
  if (host === "localhost" || host.endsWith(".localhost")) return false;
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(host) || host.startsWith("[")) return false;
  return host.includes(".");
}
/** Images and anything else that loads on render: https, on a public host. */
export const isHttpsUrl = (u: unknown): u is string => typeof u === "string" && /^https:\/\//i.test(u) && isPublicHost(u);

export function fmtNum(n: number, locale = appLocale()): string {
  return new Intl.NumberFormat(locale, { maximumFractionDigits: 2 }).format(n);
}

export function fmtBytes(b: number): string {
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let v = b;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${i === 0 ? v : v.toFixed(1)} ${u[i]}`;
}
