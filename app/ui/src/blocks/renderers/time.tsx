import type { CSSProperties } from "react";
import { Check, Flag, Pause, Play, RotateCcw } from "lucide-react";
import { appLocale } from "../../lib/utils/appLocale";
import { Bar, Dial, More, IconButton, ToneMark, fmtTime, fmtDay, fmtShortDate, fmtRelative, useChime, type Renderer, type RendererProps } from "../parts";
import {
  clip,
  dayFraction,
  timerRemaining,
  timerToggle,
  timerReset,
  stopwatchElapsed,
  stopwatchToggle,
  stopwatchLap,
  stopwatchReset,
  countdownParts,
  pomodoroState,
  pomodoroToggle,
  formatDuration,
  formatMs,
  monthGrid,
  localDate,
  habitDays,
  habitStreak,
  remindersView,
  toggleAt,
  rowKeys,
} from "../logic";
import { Roll, Rows, usePop } from "../motion";
import { Tick } from "./lists";

function Timer({ f, hud, edit, set, now, t }: RendererProps) {
  const left = timerRemaining(f as any, now);
  const running = !!f.started_at && left > 0;
  const finished = !!f.started_at && left === 0;
  useChime(finished);
  const rang = usePop<HTMLParagraphElement>(finished);
  // A running bar is on its way to where it will be a second from now, so it glides and is never late.
  const frac = (running ? left - 1 : left) / f.seconds;
  return (
    <div className={`wb-timer ${finished ? "is-finished" : ""}`}>
      <p className="wb-timer-label">{f.label}</p>
      <div className="wb-timer-row">
        <p ref={rang} className="wb-bigtime wb-num" role="timer" aria-live={finished ? "assertive" : "off"}>
          {finished ? t("blocks.timer.done") : <Roll text={formatDuration(left)} />}
        </p>
        {edit && (
          <div className="wb-controls">
            <IconButton
              label={running ? t("blocks.timer.pause") : t("blocks.timer.start")}
              pressed={running}
              onClick={() => set?.((l: any) => timerToggle(l, Date.now()))}
            >
              {running ? <Pause size={18} fill="currentColor" strokeWidth={0} aria-hidden /> : <Play size={18} fill="currentColor" strokeWidth={0} aria-hidden />}
            </IconButton>
            {!hud && (
              <IconButton label={t("blocks.timer.reset")} onClick={() => set?.((l: any) => timerReset(l))}>
                <RotateCcw size={16} aria-hidden />
              </IconButton>
            )}
          </div>
        )}
      </div>
      <div className="wb-room">
        <Bar live={running} level={finished ? 1 : frac} />
        {!hud && <Dial level={finished ? 1 : frac} />}
      </div>
    </div>
  );
}

function Stopwatch({ f, hud, edit, set, now, t }: RendererProps) {
  const el = stopwatchElapsed(f, now);
  const running = !!f.started_at;
  const laps = (f.laps ?? []) as number[];
  const lapRows = laps.map((l, i) => ({ l, i })).reverse().slice(0, 10);
  return (
    <div className="wb-timer">
      {f.label && <p className="wb-timer-label">{f.label}</p>}
      <div className="wb-timer-row">
        <p className="wb-bigtime wb-num" role="timer">
          {/* Redrawn once a second, so tenths are shown only once it stops. */}
          <Roll text={running ? formatDuration(el / 1000) : formatMs(el)} />
        </p>
        {edit && (
          <div className="wb-controls">
            <IconButton
              label={running ? t("blocks.timer.pause") : t("blocks.timer.start")}
              pressed={running}
              onClick={() => set?.((l: any) => stopwatchToggle(l, Date.now()))}
            >
              {running ? <Pause size={18} fill="currentColor" strokeWidth={0} aria-hidden /> : <Play size={18} fill="currentColor" strokeWidth={0} aria-hidden />}
            </IconButton>
            {running && (
              <IconButton label={t("blocks.stopwatch.lap")} onClick={() => set?.((l: any) => stopwatchLap(l, Date.now()))}>
                <Flag size={16} aria-hidden />
              </IconButton>
            )}
            {!running && el > 0 && (
              <IconButton label={t("blocks.timer.reset")} onClick={() => set?.((l: any) => stopwatchReset(l))}>
                <RotateCcw size={16} aria-hidden />
              </IconButton>
            )}
          </div>
        )}
      </div>
      {/* The bar is this minute, filling once every sixty seconds; a new minute is a new bar, so it never runs back. */}
      <div className="wb-room">
        <Bar key={Math.floor(el / 60_000)} live={running} level={((el % 60_000) + (running ? 1000 : 0)) / 60_000} />
        {!hud && <Dial level={(el % 60_000) / 60_000} />}
      </div>
      {!hud && laps.length > 0 && (
        <Rows as="ol" order={lapRows.map(({ i }) => `${i}`)} className="wb-laps wb-num">
          {lapRows.map(({ l, i }) => (
            <li key={i} data-row={i}>
              <span>{t("blocks.stopwatch.lapN", { n: i + 1 })}</span>
              <span>{formatMs(l)}</span>
            </li>
          ))}
        </Rows>
      )}
    </div>
  );
}

function Countdown({ f, hud, now, t }: RendererProps) {
  const p = countdownParts(f.target, now);
  const units: [number, string][] = [
    [p.d, t("blocks.countdown.days")],
    [p.h, t("blocks.countdown.hours")],
    [p.m, t("blocks.countdown.minutes")],
    [p.s, t("blocks.countdown.seconds")],
  ];
  // The largest unit left leads; the next two (one, pinned) follow small. Seconds only on the last day.
  const lead = units.findIndex(([v]) => v > 0);
  const shown = units.slice(lead, p.d > 0 ? 3 : 4).slice(0, hud ? 2 : 3);
  return (
    <div className="wb-countdown">
      <p className="wb-timer-label">{f.label}</p>
      {p.past ? (
        <p className="wb-bigtime">{t("blocks.countdown.passed")}</p>
      ) : (
        <div className="wb-countdown-units" role="timer">
          {shown.map(([v, l]) => (
            <div key={l}>
              <strong className="wb-num">
                <Roll text={`${v}`} />
              </strong>
              <span>{l}</span>
            </div>
          ))}
        </div>
      )}
      {!hud && <p className="wb-meta wb-foot">{`${fmtDay(f.target)}, ${fmtTime(f.target)}`}</p>}
    </div>
  );
}

function Reminders({ f, hud, edit, now, t }: RendererProps) {
  const items = f.items as { text: string; due: string; done: boolean }[];
  const v = remindersView(items, now);
  const { shown, more } = clip(v.due, hud ? 3 : 50);
  const keys = rowKeys(items, (r) => r.text);
  const ticked = new Set(keys.filter((_, i) => items[i]!.done));
  // A plain function, not a component made in render: a new component type each tick would remount
  // the rows every second and drop keyboard focus (CR6).
  const row = (r: (typeof v.due)[number], due: boolean) => (
    <li key={keys[r.index]} data-row={keys[r.index]} className={due ? "is-due" : ""}>
      <label>
        <input type="checkbox" checked={false} disabled={!edit} onChange={() => edit?.((l: any) => ({ items: toggleAt(l.items, r.index, "done") }))} aria-label={t("blocks.reminder.markDone", { name: r.item.text })} />
        <Tick on={false} />
        <span className="wb-check-text">
          <span className="wb-strike">{r.item.text}</span>
        </span>
      </label>
      <span className={`wb-meta wb-num wb-toned ${due ? "wb-tone-danger" : ""}`}>
        {due && <ToneMark tone="danger" size={14} />}
        {fmtRelative(r.item.due, now)}
      </span>
    </li>
  );
  return (
    <div className="wb-reminders">
      {v.due.length === 0 && <p className="wb-meta">{t("blocks.reminder.nothingDue")}</p>}
      <Rows order={shown.map((r) => keys[r.index]!)} ticked={ticked}>
        {shown.map((r) => row(r, true))}
      </Rows>
      <More n={more} t={t} />
      {v.next && (
        <>
          <p className="wb-label">{t("blocks.reminder.next")}</p>
          <Rows order={[keys[v.next.index]!]} ticked={ticked}>
            {row(v.next, false)}
          </Rows>
        </>
      )}
      {!hud && v.later > 0 && <p className="wb-meta">{t("blocks.reminder.later", { count: v.later })}</p>}
    </div>
  );
}

function Pomodoro({ f, edit, set, now, t }: RendererProps) {
  const s = pomodoroState(f as any, now);
  useChime(s.running ? `${s.phase}-${s.round}` : s.done ? "done" : false); // rings as each phase ends
  // A running bar is on its way to where it will be a second from now (as in Timer).
  const left = (s.running ? s.remaining - 1 : s.remaining) / ((s.phase === "focus" ? f.focus_minutes : f.break_minutes) * 60);
  return (
    <div className={`wb-timer wb-pomo is-${s.phase}`}>
      <p className="wb-timer-label">
        {s.done ? t("blocks.pomodoro.finished") : s.phase === "focus" ? t("blocks.pomodoro.focus") : t("blocks.pomodoro.break")}
      </p>
      <div className="wb-timer-row">
        <p className="wb-bigtime wb-num" role="timer">
          <Roll text={formatDuration(s.remaining)} />
        </p>
        {edit && (
          <div className="wb-controls">
            <IconButton
              label={s.running ? t("blocks.timer.pause") : t("blocks.timer.start")}
              pressed={s.running}
              onClick={() => set?.((l: any) => pomodoroToggle(l, Date.now()))}
            >
              {s.running ? <Pause size={18} fill="currentColor" strokeWidth={0} aria-hidden /> : <Play size={18} fill="currentColor" strokeWidth={0} aria-hidden />}
            </IconButton>
          </div>
        )}
      </div>
      {/* One bar, cut into the rounds: focus fills this round's stretch, the break empties it again. */}
      <div className="wb-pomo-rounds" role="img" aria-label={t("blocks.pomodoro.round", { n: s.round, total: f.rounds })}>
        {Array.from({ length: f.rounds as number }, (_, i) => {
          const current = i + 1 === s.round && !s.done;
          const level = current ? (s.phase === "focus" ? 1 - left : left) : i + 1 < s.round || s.done ? 1 : 0;
          return <Bar key={i} live={current && s.running} level={level} />;
        })}
      </div>
    </div>
  );
}

function Clock({ f, hud, now }: RendererProps) {
  const zones = f.zones as { label: string; tz: string }[];
  const shown = hud ? zones.slice(0, 3) : zones;
  const iso = new Date(now).toISOString();
  return (
    <ul className="wb-clock">
      {shown.map((z, i) => (
        <li key={i}>
          <span>{z.label}</span>
          <strong className="wb-num">
            <Roll text={fmtTime(iso, z.tz)} />
          </strong>
          {/* The zone's day, midnight to midnight, light at noon, with a sun at the time. */}
          <span className="wb-day" aria-hidden style={{ "--wb-at": `${dayFraction(now, z.tz) * 100}%` } as CSSProperties}>
            <i />
          </span>
        </li>
      ))}
    </ul>
  );
}

function Calendar({ f, hud, now, t }: RendererProps) {
  const events = f.events as { date: string; title: string; time?: string; tone?: string }[];
  const today = localDate(now);
  if (hud) {
    const upcoming = events.filter((e) => e.date >= today).sort((a, b) => a.date.localeCompare(b.date));
    const { shown, more } = clip(upcoming, 3);
    return (
      <>
        <ul className="wb-agenda-hud">
          {shown.map((e, i) => (
            <li key={i}>
              <span className="wb-meta wb-num">{fmtShortDate(e.date)}</span>
              <span>{e.title}</span>
            </li>
          ))}
        </ul>
        {upcoming.length === 0 && <p className="wb-meta">{t("blocks.calendar.nothingAhead")}</p>}
        <More n={more} t={t} />
      </>
    );
  }
  const inMonth = events.filter((e) => e.date.startsWith(f.month)).sort((a, b) => a.date.localeCompare(b.date));
  const byDate = new Map<string, typeof events>();
  for (const e of events) byDate.set(e.date, [...(byDate.get(e.date) ?? []), e]);
  const grid = monthGrid(f.month);
  const monthName = new Intl.DateTimeFormat(appLocale(), { month: "long", year: "numeric", timeZone: "UTC" }).format(
    new Date(`${f.month}-01T00:00:00Z`),
  );
  const weekdays = grid.slice(0, 7).map((c) =>
    new Intl.DateTimeFormat(appLocale(), { weekday: "narrow", timeZone: "UTC" }).format(new Date(`${c.date}T00:00:00Z`)),
  );
  return (
    <div className="wb-cal">
      <p className="wb-cal-month">{monthName}</p>
      <div className="wb-cal-grid" role="grid" aria-label={monthName}>
        {weekdays.map((w, i) => (
          <span key={`w${i}`} className="wb-cal-wd" aria-hidden>
            {w}
          </span>
        ))}
        {grid.map((c) => {
          const evs = byDate.get(c.date) ?? [];
          return (
            <div
              key={c.date}
              role="gridcell"
              className={`wb-cal-day ${c.inMonth ? "" : "is-out"} ${c.date === today ? "is-today" : ""}`}
              aria-label={`${fmtShortDate(c.date)}${evs.length ? `: ${evs.map((e) => e.title).join(", ")}` : ""}`}
            >
              <span className="wb-num">{Number(c.date.slice(8))}</span>
              {evs.slice(0, 2).map((e, i) => (
                <span key={i} className={`wb-cal-ev wb-tone-${e.tone ?? "neutral"}`} title={e.title}>
                  <ToneMark tone={e.tone} size={13} />
                  <span>
                    {e.time ? `${e.time} ` : ""}
                    {e.title}
                  </span>
                </span>
              ))}
              {evs.length > 2 && <span className="wb-meta">{t("blocks.moreShort", { count: evs.length - 2 })}</span>}
            </div>
          );
        })}
      </div>
      {/* In a narrow cell the days keep only a mark, and the events are listed here instead (blocks.css). */}
      <ul className="wb-cal-list">
        {inMonth.slice(0, 8).map((e, i) => (
          <li key={i}>
            <span className="wb-meta wb-num">{Number(e.date.slice(8))}</span>
            <ToneMark tone={e.tone} size={14} />
            <span>
              {e.time ? `${e.time} ` : ""}
              {e.title}
            </span>
          </li>
        ))}
        {inMonth.length > 8 && (
          <li>
            <More n={inMonth.length - 8} t={t} />
          </li>
        )}
      </ul>
    </div>
  );
}

function Agenda({ f, hud, now, t }: RendererProps) {
  const evs = [...(f.events as any[])]
    .filter((e) => Date.parse(e.end ?? e.start) >= now - 3600_000 || hud === false)
    .sort((a, b) => Date.parse(a.start) - Date.parse(b.start));
  const upcoming = evs.filter((e) => Date.parse(e.end ?? e.start) >= now);
  const list = hud ? upcoming : evs;
  const { shown, more } = clip(list, hud ? 3 : 200);
  if (list.length === 0) return <p className="wb-meta">{t("blocks.calendar.nothingAhead")}</p>;
  const groups: { day: string; items: any[] }[] = [];
  for (const e of shown) {
    const day = fmtDay(e.start);
    if (groups[groups.length - 1]?.day !== day) groups.push({ day, items: [] });
    groups[groups.length - 1].items.push(e);
  }
  return (
    <div className="wb-agenda">
      {groups.map((g) => (
        <section key={g.day}>
          <h4 className="wb-label">{g.day}</h4>
          <ul>
            {g.items.map((e, i) => {
              const past = Date.parse(e.end ?? e.start) < now;
              const on = !past && !e.all_day && !!e.end && Date.parse(e.start) <= now;
              return (
                <li key={i} className={past ? "is-past" : on ? "is-now" : ""} aria-current={on ? "time" : undefined}>
                  <span className="wb-num wb-agenda-time">
                    {e.all_day ? t("blocks.agenda.allDay") : fmtTime(e.start)}
                  </span>
                  <div>
                    <p>{e.title}</p>
                    {!hud && (e.location || e.note) && <p className="wb-meta">{[e.location, e.note].filter(Boolean).join(" · ")}</p>}
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      ))}
      <More n={more} t={t} />
    </div>
  );
}

function Timeline({ f, hud, t }: RendererProps) {
  const items = f.items as { date: string; title: string; note?: string; done?: boolean }[];
  const firstOpen = items.findIndex((i) => !i.done);
  const list = hud ? items.slice(Math.max(0, firstOpen), Math.max(0, firstOpen) + 3) : items;
  return (
    <>
      <ol className="wb-timeline">
        {list.map((it, i) => (
          <li key={i} className={it.done ? "is-done" : it === items[firstOpen] ? "is-current" : ""}>
            <span className="wb-stop" aria-hidden>
              <Check size={12} strokeWidth={3.5} />
            </span>
            <span className="wb-meta wb-num">{/^\d{4}-\d{2}-\d{2}$/.test(it.date) ? fmtShortDate(it.date) : it.date}</span>
            <p>{it.title}</p>
            {!hud && it.note && <p className="wb-meta">{it.note}</p>}
          </li>
        ))}
      </ol>
      {hud && <More n={items.length - list.length - Math.max(0, firstOpen)} t={t} />}
    </>
  );
}

function Habits({ f, hud, edit, now, t }: RendererProps) {
  const today = localDate(now);
  const days = habitDays(today, hud ? 7 : f.range_days);
  const habits = f.habits as { name: string; days: string[] }[];
  const toggleToday = (i: number) =>
    edit?.((l: any) => {
      const latest = l.habits as { name: string; days: string[] }[];
      if (!latest[i]) return {};
      const set = new Set(latest[i].days);
      if (set.has(today)) set.delete(today);
      else set.add(today);
      return { habits: latest.map((x, j) => (j === i ? { ...x, days: [...set].sort().slice(-400) } : x)) };
    });
  return (
    <ul className="wb-habits">
      {habits.map((h, i) => {
        const done = new Set(h.days);
        const streak = habitStreak(h.days, today);
        return (
          <li key={i}>
            <div className="wb-habit-head">
              <span>{h.name}</span>
              <span className="wb-meta wb-num">{t("blocks.habit.streak", { count: streak })}</span>
            </div>
            <div className="wb-habit-days">
              {days.map((d) =>
                d === today && edit ? (
                  <button
                    key={d}
                    type="button"
                    className={`wb-dot is-today ${done.has(d) ? "is-on" : ""}`}
                    aria-pressed={done.has(d)}
                    aria-label={t("blocks.habit.today", { name: h.name })}
                    onClick={() => toggleToday(i)}
                  >
                    <Check size={14} strokeWidth={3} aria-hidden />
                  </button>
                ) : (
                  <span key={d} className={`wb-dot ${done.has(d) ? "is-on" : ""} ${d === today ? "is-today" : ""}`} title={fmtShortDate(d)} />
                ),
              )}
            </div>
          </li>
        );
      })}
    </ul>
  );
}

export const timeRenderers: Record<string, Renderer> = {
  timer: Timer,
  stopwatch: Stopwatch,
  countdown: Countdown,
  reminder: Reminders,
  pomodoro: Pomodoro,
  clock: Clock,
  calendar: Calendar,
  agenda: Agenda,
  timeline: Timeline,
  habit_tracker: Habits,
};
