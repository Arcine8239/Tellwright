import { describe, expect, it } from "vitest";
import {
  timerRemaining,
  timerToggle,
  timerReset,
  stopwatchElapsed,
  stopwatchToggle,
  stopwatchLap,
  countdownParts,
  pomodoroState,
  pomodoroToggle,
  formatDuration,
  toggleAt,
  moveCard,
  sortRows,
  monthGrid,
  habitStreak,
  habitDays,
  linePath,
  linePathOn,
  chartXs,
  barSpan,
  barDomain,
  niceMax,
  donutArcs,
  fillJob,
  heatLevels,
  clip,
  domainOf,
  gaugeTone,
  fmtNum,
  remindersView,
  isHttpsUrl,
} from "./logic";

const T0 = Date.parse("2026-11-29T18:00:00+09:00");
const iso = (ms: number) => new Date(ms).toISOString();
type Tm = { seconds: number; started_at?: string; paused_remaining?: number };
type Sw = { elapsed_ms?: number; started_at?: string; laps?: number[] };

describe("timer", () => {
  it("not started shows full duration", () => {
    expect(timerRemaining({ seconds: 600 }, T0)).toBe(600);
  });
  it("counts down from started_at and stops at zero", () => {
    const f = { seconds: 600, started_at: iso(T0) };
    expect(timerRemaining(f, T0 + 90_000)).toBe(510);
    expect(timerRemaining(f, T0 + 900_000)).toBe(0);
  });
  it("paused shows the banked remainder", () => {
    expect(timerRemaining({ seconds: 600, paused_remaining: 42 }, T0)).toBe(42);
  });
  it("pause then resume keeps the remainder", () => {
    const paused = timerToggle<Tm>({ seconds: 600, started_at: iso(T0) }, T0 + 60_000);
    expect(paused.started_at).toBeUndefined();
    expect(paused.paused_remaining).toBe(540);
    const resumed = timerToggle(paused, T0 + 120_000);
    expect(timerRemaining(resumed, T0 + 130_000)).toBe(530);
  });
  it("reset clears run state", () => {
    expect(timerReset({ label: "x", seconds: 60, started_at: iso(T0), paused_remaining: 3 })).toEqual({
      label: "x",
      seconds: 60,
    });
  });
});

describe("stopwatch", () => {
  it("adds the running span to banked time", () => {
    expect(stopwatchElapsed({ elapsed_ms: 1000, started_at: iso(T0) }, T0 + 500)).toBe(1500);
    expect(stopwatchElapsed({ elapsed_ms: 1000 }, T0 + 500)).toBe(1000);
  });
  it("toggle banks time and lap records the split", () => {
    const run = stopwatchToggle<Sw>({ elapsed_ms: 0 }, T0);
    const stop = stopwatchToggle(run, T0 + 2000);
    expect(stop.elapsed_ms).toBe(2000);
    expect(stop.started_at).toBeUndefined();
    expect(stopwatchLap(run, T0 + 700).laps).toEqual([700]);
    expect(stopwatchLap({ ...run, laps: [700] }, T0 + 1000).laps).toEqual([700, 300]);
  });
});

describe("countdown and durations", () => {
  it("splits into days hours minutes seconds", () => {
    const target = iso(T0 + ((2 * 24 + 3) * 3600 + 4 * 60 + 5) * 1000);
    expect(countdownParts(target, T0)).toEqual({ past: false, d: 2, h: 3, m: 4, s: 5 });
  });
  it("past targets say so", () => {
    expect(countdownParts(iso(T0 - 1000), T0).past).toBe(true);
  });
  it("formats durations", () => {
    expect(formatDuration(65)).toBe("1:05");
    expect(formatDuration(3725)).toBe("1:02:05");
    expect(formatDuration(0)).toBe("0:00");
  });
});

describe("pomodoro", () => {
  const base = { focus_minutes: 25, break_minutes: 5, rounds: 4, round: 1, phase: "focus" as const };
  it("paused shows the full phase", () => {
    expect(pomodoroState(base, T0).remaining).toBe(1500);
  });
  it("rolls into break, then the next round", () => {
    const f = { ...base, started_at: iso(T0) };
    expect(pomodoroState(f, T0 + 1501_000)).toMatchObject({ phase: "break", round: 1 });
    expect(pomodoroState(f, T0 + 1801_000)).toMatchObject({ phase: "focus", round: 2 });
  });
  it("finishes after the last round", () => {
    expect(pomodoroState({ ...base, started_at: iso(T0) }, T0 + 4 * 1800_000 + 1).done).toBe(true);
  });
  it("pause keeps the time left, and resume continues from it (CR7)", () => {
    type Pomo = typeof base & { started_at?: string; paused_remaining?: number };
    const paused = pomodoroToggle<Pomo>({ ...base, started_at: iso(T0) }, T0 + 600_000); // 10 of 25 min gone
    expect(paused.started_at).toBeUndefined();
    expect(paused.paused_remaining).toBe(900);
    expect(pomodoroState(paused, T0 + 9e6).remaining).toBe(900);
    const resumed = pomodoroToggle(paused, T0 + 9e6);
    expect(resumed.paused_remaining).toBeUndefined();
    expect(pomodoroState(resumed, T0 + 9e6 + 60_000)).toMatchObject({ phase: "focus", remaining: 840 });
  });
  it("toggle pauses into the current phase", () => {
    const p = pomodoroToggle({ ...base, started_at: iso(T0) }, T0 + 1501_000);
    expect(p).toMatchObject({ phase: "break", round: 1 });
    expect(p.started_at).toBeUndefined();
  });
});

describe("edits", () => {
  it("toggles one item without mutating", () => {
    const items = [
      { text: "a", done: false },
      { text: "b", done: false },
    ];
    expect(toggleAt(items, 1, "done")).toEqual([
      { text: "a", done: false },
      { text: "b", done: true },
    ]);
    expect(items[1].done).toBe(false);
  });
  it("moves a kanban card between columns", () => {
    const cols = [
      { name: "A", cards: [{ title: "x" }, { title: "y" }] },
      { name: "B", cards: [] as { title: string }[] },
    ];
    const out = moveCard(cols, { col: 0, card: 0 }, { col: 1, index: 0 });
    expect(out[0].cards).toEqual([{ title: "y" }]);
    expect(out[1].cards).toEqual([{ title: "x" }]);
  });
  it("moving within a column reorders", () => {
    const cols = [{ name: "A", cards: [{ title: "x" }, { title: "y" }, { title: "z" }] }];
    expect(moveCard(cols, { col: 0, card: 0 }, { col: 0, index: 2 })[0].cards.map((c) => c.title)).toEqual([
      "y",
      "z",
      "x",
    ]);
  });
  it("fills a job template, blanking unknown keys", () => {
    expect(fillJob("Log {kind} for {minutes} min {nope}", { kind: "Run", minutes: 30 })).toBe(
      "Log Run for 30 min ",
    );
  });
  it("never reads inherited keys like constructor (L3)", () => {
    expect(fillJob("x{constructor}y", {}, ["constructor"])).toBe("xy");
    expect(fillJob("x{constructor}y", {})).toBe("xy");
  });
  it("a trailing dot doesn't sneak localhost past the host check (L-b)", () => {
    expect(isHttpsUrl("https://localhost./a.png")).toBe(false);
    expect(isHttpsUrl("https://asset.localhost./a.png")).toBe(false);
  });
  it("isHttpsUrl refuses local and IP hosts", () => {
    expect(isHttpsUrl("https://localhost/a.png")).toBe(false);
    expect(isHttpsUrl("https://10.0.0.2/a.png")).toBe(false);
    expect(isHttpsUrl("https://cdn.example.com/a.png")).toBe(true);
  });
  it("fills only declared keys, so a pre-seeded value can't slip into the job (#19)", () => {
    expect(fillJob("Log {kind} {secret}", { kind: "Run", secret: "x" }, ["kind"])).toBe("Log Run ");
  });
});

describe("table sort", () => {
  const rows = [
    { n: "b", p: 2 },
    { n: "a", p: 10 },
    { n: "c", p: null },
  ];
  it("sorts numbers numerically, nulls last both ways", () => {
    expect(sortRows(rows, { key: "p", dir: "asc" }).map((r) => r.n)).toEqual(["b", "a", "c"]);
    expect(sortRows(rows, { key: "p", dir: "desc" }).map((r) => r.n)).toEqual(["a", "b", "c"]);
  });
  it("sorts text naturally", () => {
    expect(sortRows([{ n: "item 10" }, { n: "item 2" }], { key: "n", dir: "asc" }).map((r) => r.n)).toEqual([
      "item 2",
      "item 10",
    ]);
  });
});

describe("calendar, habits and reminders", () => {
  it("builds a Monday-first month grid", () => {
    const g = monthGrid("2026-12");
    expect(g.length % 7).toBe(0);
    expect(g[0].date).toBe("2026-11-30"); // 1 Dec 2026 is a Tuesday
    expect(g.filter((c) => c.inMonth)).toHaveLength(31);
  });
  it("counts the streak ending today or yesterday", () => {
    expect(habitStreak(["2026-11-27", "2026-11-28", "2026-11-29"], "2026-11-29")).toBe(3);
    expect(habitStreak(["2026-11-27", "2026-11-28"], "2026-11-29")).toBe(2);
    expect(habitStreak(["2026-11-25"], "2026-11-29")).toBe(0);
  });
  it("lists the last n days ending today", () => {
    expect(habitDays("2026-12-01", 3)).toEqual(["2026-11-29", "2026-11-30", "2026-12-01"]);
  });
  it("buckets heat levels 0-4", () => {
    expect(heatLevels([0, 1, 2, 4])).toEqual([0, 1, 2, 4]);
    expect(heatLevels([0, 0])).toEqual([0, 0]);
  });
  it("reminders show due and overdue, plus the next one", () => {
    const items = [
      { text: "late", due: iso(T0 - 3600_000), done: false },
      { text: "done", due: iso(T0 - 7200_000), done: true },
      { text: "next", due: iso(T0 + 600_000), done: false },
      { text: "later", due: iso(T0 + 7200_000), done: false },
    ];
    const v = remindersView(items, T0);
    expect(v.due.map((r) => r.item.text)).toEqual(["late"]);
    expect(v.next?.item.text).toBe("next");
  });
});

describe("charts", () => {
  it("niceMax rounds up to a readable top", () => {
    expect(niceMax(87)).toBe(100);
    expect(niceMax(151)).toBe(200);
    expect(niceMax(0)).toBe(1);
    expect(niceMax(4)).toBe(5);
  });
  it("linePath maps values into the box", () => {
    expect(linePath([0, 10], 100, 50, 0, 10)).toBe("M0,50 L100,0");
    expect(linePath([5], 100, 50, 0, 10)).toBe("M0,25 L100,25");
  });
  it("donut arcs cover the circle", () => {
    const arcs = donutArcs([1, 1, 2]);
    expect(arcs[0].start).toBe(0);
    expect(arcs[2].end).toBeCloseTo(1);
    expect(donutArcs([0, 0]).every((a) => a.end === 0)).toBe(true);
  });
  it("gauge tone follows thresholds", () => {
    expect(gaugeTone(50, 75, 90)).toBe("ok");
    expect(gaugeTone(80, 75, 90)).toBe("warn");
    expect(gaugeTone(95, 75, 90)).toBe("bad");
    expect(gaugeTone(95)).toBe("ok");
  });
});

describe("helpers", () => {
  it("clip keeps n and counts the rest", () => {
    expect(clip([1, 2, 3, 4], 2)).toEqual({ shown: [1, 2], more: 2 });
    expect(clip([1], 2)).toEqual({ shown: [1], more: 0 });
  });
  it("domainOf strips www and handles bad urls", () => {
    expect(domainOf("https://www.youtube.com/watch?v=1")).toBe("youtube.com");
    expect(domainOf("not a url")).toBe("");
  });
  it("fmtNum groups thousands and trims decimals", () => {
    expect(fmtNum(8412)).toBe("8,412");
    expect(fmtNum(7.5)).toBe("7.5");
    expect(fmtNum(1 / 3)).toBe("0.33");
  });
});

describe("isHttpsUrl", () => {
  it("accepts https only", () => {
    expect(isHttpsUrl("https://example.com/a.png")).toBe(true);
    expect(isHttpsUrl("http://example.com/a.png")).toBe(false);
    expect(isHttpsUrl("data:image/png;base64,xx")).toBe(false);
    expect(isHttpsUrl("//example.com/a.png")).toBe(false);
    expect(isHttpsUrl(undefined)).toBe(false);
  });
});

describe("vb-bl-chart-L1: chart places", () => {
  const p = (x: string, y: number) => ({ x, y });
  it("chartXs lists every x once, in order of first appearance", () => {
    expect(chartXs([{ points: [p("a", 1), p("b", 1)] }, { points: [p("b", 1), p("c", 1)] }])).toEqual(["a", "b", "c"]);
    expect(chartXs([{ points: [] }])).toEqual([]);
  });
  it("linePathOn is linePath when the series has every x, and a flat line for one x", () => {
    const pts = [p("a", 0), p("b", 10)];
    expect(linePathOn(pts, ["a", "b"], 100, 50, 0, 10)).toBe(linePath([0, 10], 100, 50, 0, 10));
    expect(linePathOn([p("a", 5)], ["a"], 100, 50, 0, 10)).toBe(linePath([5], 100, 50, 0, 10));
  });
  it("linePathOn puts a series that starts later where its x is, and a lone point as a dot", () => {
    expect(linePathOn([p("b", 0), p("c", 10)], ["a", "b", "c"], 100, 50, 0, 10)).toBe("M50,50 L100,0");
    expect(linePathOn([p("b", 10)], ["a", "b", "c"], 100, 50, 0, 10)).toBe("M50,0 L50,0");
  });
  it("barDomain and barSpan: the old track without a negative bar, a zero line with one", () => {
    expect(barDomain([3, 87])).toEqual({ lo: 0, hi: 100 });
    expect(barSpan(25, 0, 100)).toEqual({ start: 0, size: 25 });
    expect(barDomain([-5, 10])).toEqual({ lo: -5, hi: 10 });
    expect(barSpan(-5, -5, 10)).toEqual({ start: 0, size: (5 / 15) * 100 });
    expect(barSpan(10, -5, 10)).toEqual({ start: (5 / 15) * 100, size: (10 / 15) * 100 });
    expect(barDomain([-3, -7])).toEqual({ lo: -10, hi: 0 });
    expect(barDomain([0, 0])).toEqual({ lo: 0, hi: 1 });
  });
});
