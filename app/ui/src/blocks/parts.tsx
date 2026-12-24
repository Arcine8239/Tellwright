// Small shared pieces for block renderers.
import { useEffect, useReducer, useRef, type ReactNode, type CSSProperties } from "react";
import ReactMarkdown from "react-markdown";
import type { TFunction } from "i18next";
import { Check, Info, OctagonAlert, TriangleAlert } from "lucide-react";
import type { BlockHostActions } from "./types";
import { beatOf, fmtNum, isHttpUrl, numSize, pad01 } from "./logic";
import { Roll } from "./motion";
import { appLocale } from "../lib/utils/appLocale";

export type RendererProps<F = Record<string, any>> = {
  f: F;
  hud: boolean;
  /** Merges a patch into the fields and hands them to the host. Undefined = read-only. */
  edit?: (patch: Partial<F> | ((latest: F) => Partial<F>)) => void;
  /** Replaces all fields (keys left out are removed). Undefined = read-only. */
  set?: (next: F | ((latest: F) => F)) => void;
  actions: BlockHostActions;
  now: number;
  t: TFunction;
};
export type Renderer = (p: RendererProps<any>) => ReactNode;

/** The longest wait a timer can be asked for. */
const MAX_WAIT = 2 ** 31 - 1;

/**
 * The current time, and a redraw at the next moment the block's words change (logic.ts beatOf): each second
 * while a clock runs, each minute otherwise, so relative times and "today" stay right on a dashboard left open
 * overnight (CR5). In a hidden window nothing runs but the one wake-up a clock needs to chime when it is up;
 * coming back into view draws the present at once. A fixed test clock disables all of it.
 */
export function useNow(type: string, fields: Record<string, any> | undefined, fixed?: number): number {
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    if (fixed !== undefined) return;
    let id = 0;
    const plan = () => {
      window.clearTimeout(id);
      const now = Date.now();
      const { next, must } = beatOf(type, fields ?? {}, now);
      const at = document.visibilityState === "hidden" ? must : Math.min(next, must ?? next);
      if (at !== undefined) id = window.setTimeout(tick, Math.min(MAX_WAIT, Math.max(10, at - now)));
    };
    const tick = () => {
      redraw();
      plan();
    };
    const seen = () => (document.visibilityState === "hidden" ? plan() : tick());
    plan();
    document.addEventListener("visibilitychange", seen);
    return () => {
      window.clearTimeout(id);
      document.removeEventListener("visibilitychange", seen);
    };
  }, [type, fields, fixed]);
  return fixed ?? Date.now();
}

/**
 * A soft two-note chime. A boolean rings when it turns true (a timer finishing). A string rings when it
 * changes from one string to another (a focus phase ending), not when it starts from false (resume).
 */
export function useChime(key: string | boolean) {
  const prev = useRef(key);
  useEffect(() => {
    const ring = key !== prev.current && key !== false && (typeof key === "boolean" || prev.current !== false);
    if (ring) {
      try {
        const ctx = new AudioContext();
        [660, 880].forEach((hz, i) => {
          const o = ctx.createOscillator();
          const g = ctx.createGain();
          o.frequency.value = hz;
          g.gain.setValueAtTime(0.0001, ctx.currentTime + i * 0.18);
          g.gain.exponentialRampToValueAtTime(0.12, ctx.currentTime + i * 0.18 + 0.02);
          g.gain.exponentialRampToValueAtTime(0.0001, ctx.currentTime + i * 0.18 + 0.5);
          o.connect(g).connect(ctx.destination);
          o.start(ctx.currentTime + i * 0.18);
          o.stop(ctx.currentTime + i * 0.18 + 0.55);
        });
        window.setTimeout(() => void ctx.close(), 1200);
      } catch {
        // No audio device: the visual "done" state is enough.
      }
    }
    prev.current = key;
  }, [key]);
}

/** Markdown with no HTML and no remote images; links open through the host. */
export function Md({ text, actions, className }: { text: string; actions: BlockHostActions; className?: string }) {
  return (
    <div className={`wb-md ${className ?? ""}`}>
      <ReactMarkdown
        skipHtml
        disallowedElements={["img"]}
        components={{
          a: ({ href, children }) =>
            isHttpUrl(href) ? (
              <HostLink url={href} actions={actions}>
                {children}
              </HostLink>
            ) : (
              <span>{children}</span>
            ),
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  );
}

export function More({ n, t }: { n: number; t: TFunction }) {
  return n > 0 ? <div className="wb-more">{t("blocks.more", { count: n })}</div> : null;
}

const TONE_ICON = { info: Info, success: Check, warning: TriangleAlert, danger: OctagonAlert };

/** A tone as a shape, so it reads without colour. Neutral has none. */
export function ToneMark({ tone, size = 15 }: { tone?: string; size?: number }) {
  const I = TONE_ICON[tone as keyof typeof TONE_ICON];
  return I ? <I size={size} strokeWidth={2} aria-hidden className={`wb-mark wb-tone-${tone}`} /> : null;
}

/** A small label. A tone adds its shape before the words; the words stay ink, except danger's. */
export function Pill({ tone = "neutral", children }: { tone?: string; children: ReactNode }) {
  return (
    <span className={`wb-pill wb-tone-${tone}`}>
      <ToneMark tone={tone} size={14} />
      <span>{children}</span>
    </span>
  );
}

/** A value and its unit as one text: $2,340, 78%, 7.5 h. */
export const valText = (v: number | string, unit?: string) => {
  const s = typeof v === "number" ? fmtNum(v) : v;
  if (!unit) return s;
  if (/^[$€£¥₹]$/.test(unit)) return s.startsWith("-") ? `-${unit}${s.slice(1)}` : `${unit}${s}`;
  return /^(%|°\w?)$/.test(unit) ? `${s}${unit}` : `${s} ${unit}`;
};

/** A block's numeral: big, in the serif. A number shrinks to the width it has, never breaks, and rolls when it changes; words wrap. The unit is quieter. */
export function Numeral({ v, unit }: { v: number | string; unit?: string }) {
  const text = valText(v, unit);
  const s = typeof v === "number" ? fmtNum(Math.abs(v)) : v;
  const at = text.indexOf(s);
  const before = text.slice(0, at);
  const fits = /\d/.test(text) && text.length <= 24;
  const number = (
    <p className={`wb-stat-value wb-num is-${numSize(text)}`} style={fits ? ({ "--wb-len": text.length } as CSSProperties) : undefined}>
      {before && (/^-?$/.test(before) ? before : <span className="wb-unit">{before}</span>)}
      {fits ? <Roll text={s} /> : s}
      {at + s.length < text.length && <span className="wb-unit">{text.slice(at + s.length)}</span>}
    </p>
  );
  return fits ? <div className="wb-fit">{number}</div> : number;
}

/**
 * How much of something: a rounded bar in the block's colour, filled from the left. `live` is a clock running
 * now, so its fill glides from second to second. `ticks` are limits, cut into the bar. A label makes it a
 * progress bar by name; without one the words beside it say it.
 */
export function Bar({ level, label = "", live, thin }: { level: number; label?: string; live?: boolean; thin?: boolean }) {
  const at = `${Math.round(pad01(level) * 10_000) / 100}%`;
  return (
    <span
      className={`wb-bar${live ? " is-live" : ""}${thin ? " is-thin" : ""}${at === "0%" ? " is-empty" : at === "100%" ? " is-full" : ""}`}
      style={{ "--wb-at": at } as CSSProperties}
      role={label ? "progressbar" : undefined}
      aria-label={label || undefined}
      aria-valuemin={label ? 0 : undefined}
      aria-valuemax={label ? 100 : undefined}
      aria-valuenow={label ? Math.round(pad01(level) * 100) : undefined}
      aria-hidden={label ? undefined : true}
    >
      <i />
    </span>
  );
}

/**
 * The same amount as a Bar, round: a yellow wedge from twelve o'clock with an ink hand at its edge. It stands in a
 * `.wb-room`, which shows it only when the card is tall enough; the words and the number always say it too.
 */
export function Dial({ level, marks = [] }: { level: number; marks?: { at: number; label: string }[] }) {
  const v = pad01(level);
  const on = (at: number, r: number) => ({ x: 50 + r * Math.sin(at * 2 * Math.PI), y: 50 - r * Math.cos(at * 2 * Math.PI) });
  const tip = on(v, 48);
  return (
    <div className={`wb-dial wb-num${marks.length ? " has-marks" : ""}`} aria-hidden>
      <svg viewBox="0 0 100 100">
        <circle className="wb-dial-face" cx="50" cy="50" r="50" />
        {v > 0 && <circle className="wb-dial-wedge" cx="50" cy="50" r="25" pathLength={1} strokeDasharray={`${v} 1`} transform="rotate(-90 50 50)" />}
        {marks.map((m) => {
          const a = on(m.at, 50);
          const b = on(m.at, 57);
          return <line key={m.at} className="wb-dial-notch" x1={a.x} y1={a.y} x2={b.x} y2={b.y} />;
        })}
        <line className="wb-dial-hand" x1="50" y1="50" x2={tip.x} y2={tip.y} />
        <circle className="wb-dial-hub" cx="50" cy="50" r="4.5" />
      </svg>
      {marks.map((m) => {
        // A little outside its notch: further to the sides, where a number is wide, than above and below.
        const x = Math.sin(m.at * 2 * Math.PI);
        const y = -Math.cos(m.at * 2 * Math.PI);
        return (
          <span key={m.at} style={{ left: `calc(50% + ${(x * 57).toFixed(2)}% + ${(x * 20).toFixed(1)}px)`, top: `calc(50% + ${(y * 57).toFixed(2)}% + ${(y * 11).toFixed(1)}px)` }}>
            {m.label}
          </span>
        );
      })}
    </div>
  );
}

export function IconButton({
  label,
  onClick,
  children,
  disabled,
  pressed,
}: {
  label: string;
  onClick: () => void;
  children: ReactNode;
  disabled?: boolean;
  pressed?: boolean;
}) {
  return (
    <button
      type="button"
      className="wb-iconbtn"
      aria-label={label}
      title={label}
      onClick={onClick}
      disabled={disabled}
      aria-pressed={pressed}
    >
      {children}
    </button>
  );
}

/** A link that opens in the browser through the host. Non-http URLs render as plain text. */
export function ExtLink({
  url,
  actions,
  children,
  className,
}: {
  url?: string;
  actions: BlockHostActions;
  children: ReactNode;
  className?: string;
}) {
  if (!isHttpUrl(url)) return <span className={className}>{children}</span>;
  return (
    <HostLink url={url} actions={actions} className={`wb-link ${className ?? ""}`}>
      {children}
    </HostLink>
  );
}

/**
 * A link with no real href: only the host opens it, in the default browser. A real href would let a
 * middle-click or the WebView's "open in new window" load the page inside the app (SM3).
 */
function HostLink({ url, actions, className, children }: { url: string; actions: BlockHostActions; className?: string; children: ReactNode }) {
  return (
    <a
      role="link"
      tabIndex={0}
      className={className}
      title={url}
      data-url={url}
      onClick={(e) => {
        e.preventDefault();
        actions.openUrl(url);
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          actions.openUrl(url);
        }
      }}
    >
      {children}
    </a>
  );
}

const dtf = (o: Intl.DateTimeFormatOptions, tz?: string) => {
  try {
    return new Intl.DateTimeFormat(appLocale(), { ...o, timeZone: tz });
  } catch {
    return new Intl.DateTimeFormat(appLocale(), o);
  }
};
/** Formats a date, or returns the raw text when it isn't a real date (2026-13-45), never throwing (SM4). */
const safe = (d: Date, raw: string, f: Intl.DateTimeFormat) => (Number.isNaN(d.getTime()) ? raw : f.format(d));
export const fmtTime = (iso: string, tz?: string) => safe(new Date(iso), iso, dtf({ hour: "numeric", minute: "2-digit" }, tz));
export const fmtDay = (iso: string) => safe(new Date(iso), iso, dtf({ weekday: "short", day: "numeric", month: "short" }));
export const fmtDate = (date: string) =>
  safe(new Date(`${date}T00:00:00Z`), date, dtf({ day: "numeric", month: "short", year: "numeric", timeZone: "UTC" }));
/** The same day inside a block, where space is short: the year only when it isn't this one. */
export const fmtShortDate = (date: string, thisYear = new Date().getFullYear()) =>
  date.startsWith(`${thisYear}-`) ? safe(new Date(`${date}T00:00:00Z`), date, dtf({ day: "numeric", month: "short", timeZone: "UTC" })) : fmtDate(date);

/** "5 min ago", "in 2 h", in the app's language. */
export function fmtRelative(iso: string, now: number): string {
  const diff = (Date.parse(iso) - now) / 1000;
  if (!Number.isFinite(diff)) return iso;
  const rtf = new Intl.RelativeTimeFormat(appLocale(), { numeric: "auto", style: "short" });
  const a = Math.abs(diff);
  if (a < 60) return rtf.format(Math.round(diff), "second");
  if (a < 3600) return rtf.format(Math.round(diff / 60), "minute");
  if (a < 86400) return rtf.format(Math.round(diff / 3600), "hour");
  return rtf.format(Math.round(diff / 86400), "day");
}
