// The charts. One series wears the block's own colour; several take the design system's series order, each named
// where its line ends. Lines, bars and slices draw themselves once, on the first visit (blocks.css, data-enter).
import { useId, useState, type CSSProperties, type PointerEvent } from "react";
import { More, Numeral, fmtShortDate, valText as val, type RendererProps } from "../parts";
import {
  arcPath,
  axisTicks,
  barDomain,
  barSpan,
  chartXs,
  clip,
  donutArcs,
  extent,
  heatLevels,
  heatWeeks,
  linePath,
  linePathOn,
  localDate,
  monthMarks,
  nowIndex,
  spreadLabels,
} from "../logic";
import { appLocale } from "../../lib/utils/appLocale";

/** Fixed order, never cycled; whatever comes after the last is the quiet grey. */
const SERIES = ["s1", "s2", "s3", "s4", "s5", "s6"];
const seriesOf = (i: number, n: number) => (n === 1 ? "one" : (SERIES[i] ?? "rest"));

const at = (x: number, y: number) => ({ left: `${x}%`, top: `${y}%` }) as CSSProperties;

/** The colour under a line, fading out to the floor. */
function Fade({ id }: { id: string }) {
  return (
    <linearGradient id={id} x1={0} y1={0} x2={0} y2={1}>
      <stop offset={0} className="wb-fade-top" />
      <stop offset={1} className="wb-fade-floor" />
    </linearGradient>
  );
}
const useFade = () => `wb-fade${useId().replace(/:/g, "-")}`;

/** A tiny line with no axes; the dot is the latest value. */
export function Spark({ values }: { values: number[] }) {
  const [lo, hi] = extent(values);
  const last = values[values.length - 1];
  const fade = useFade();
  const d = linePath(values, 100, 32, lo, hi);
  return (
    <div className="wb-spark" aria-hidden>
      <svg viewBox="0 0 100 32" preserveAspectRatio="none" className="wb-draw">
        <Fade id={fade} />
        <path d={`${d} L100,32 L0,32 Z`} fill={`url(#${fade})`} className="wb-area" />
        <path d={d} className="wb-line" vectorEffect="non-scaling-stroke" />
      </svg>
      <i className="wb-end" style={at(100, 100 - ((last - lo) / (hi - lo)) * 100)} />
    </div>
  );
}

type Point = { x: string | number; y: number };

export function LineChart({ f, hud, now }: RendererProps) {
  const series = f.series as { name: string; points: Point[] }[];
  const [hover, setHover] = useState<number>();
  const xs = chartXs(series);
  const ys = series.flatMap((s) => s.points.map((p) => p.y));
  const [lo0, hi0] = extent(ys);
  // From zero when the values already come near it; otherwise the range the values use.
  const ticks = axisTicks(lo0 >= 0 && lo0 < hi0 * 0.3 ? 0 : lo0, hi0);
  const lo = ticks[0];
  const hi = ticks[ticks.length - 1];
  const W = 300;
  const H = hud ? 48 : 140;
  const yOf = (s: { points: Point[] }, x: string | number | undefined) => s.points.find((p) => String(p.x) === String(x))?.y;
  const lastX = xs.length - 1;
  const shownX = Math.min(hover ?? lastX, lastX);
  // The total at each place, so a place with any later value rules out a weekday name as "now".
  const here = nowIndex(xs, xs.map((x) => (series.some((s) => yOf(s, x)) ? 1 : 0)), now);
  const summary = series.map((s) => `${s.name}: ${s.points.map((p) => `${p.x} ${p.y}`).join(", ")}`).join("; ");
  const px = (i: number) => (lastX > 0 ? (i / lastX) * 100 : 100);
  const py = (y: number) => 100 - ((y - lo) / (hi - lo)) * 100;
  const N = series.length;
  const single = N === 1;
  const fade = useFade();
  // Each line's name beside its end; two ends close together push their names apart.
  const ends = series.map((s, i) => ({ s, i, y: yOf(s, xs[shownX]) }));
  const labelAt = spreadLabels(ends.map((e) => py(e.y ?? e.s.points[e.s.points.length - 1]?.y ?? lo)), 13);
  const point = (e: PointerEvent<HTMLDivElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    if (r.width > 0) setHover(Math.max(0, Math.min(lastX, Math.round(((e.clientX - r.left) / r.width) * lastX))));
  };
  const readout = single ? yOf(series[0], xs[shownX]) : undefined;
  return (
    <figure className="wb-chart">
      {single && readout !== undefined && (
        <div className="wb-readout">
          <Numeral v={readout} unit={f.unit} />
          <span className="wb-meta">{xs[shownX]}</span>
        </div>
      )}
      {!single && (
        <ul className="wb-legend">
          {(hud ? series.slice(0, 3) : series).map((s, i) => {
            const y = yOf(s, xs[shownX]);
            return (
              <li key={i} className={`wb-series-${seriesOf(i, N)}`}>
                <i aria-hidden />
                <span>{s.name}</span>
                <span className="wb-num wb-strong">{y === undefined ? "–" : val(y, f.unit)}</span>
              </li>
            );
          })}
        </ul>
      )}
      <div className="wb-plot">
        {!hud && (
          <div className="wb-ticks wb-num" aria-hidden>
            {[...ticks].reverse().map((v) => (
              <span key={v}>{val(v)}</span>
            ))}
          </div>
        )}
        <div className="wb-plot-area" onPointerMove={hud ? undefined : point} onPointerLeave={hud ? undefined : () => setHover(undefined)}>
          {!hud && (
            <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" aria-hidden>
              {ticks.map((v) => {
                const y = (py(v) / 100) * H;
                return <line key={v} x1={0} x2={W} y1={y} y2={y} className={`wb-grid ${v === 0 ? "is-zero" : ""}`} />;
              })}
            </svg>
          )}
          <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={summary} className="wb-draw">
            {/* Last first, so the first series is on top. */}
            {series.map((s, i) => {
              const d = linePathOn(s.points, xs, W, H, lo, hi);
              return (
                <g key={i} className={`wb-series-${seriesOf(i, N)}`}>
                  {f.area && single && (
                    <>
                      <Fade id={fade} />
                      <path d={`${d} L${W},${H} L0,${H} Z`} fill={`url(#${fade})`} className="wb-area" />
                    </>
                  )}
                  {/* Yellow alone is too pale for a line on paper: it is drawn over an ink one. */}
                  {seriesOf(i, N) === "s2" && <path d={d} className="wb-line-under" vectorEffect="non-scaling-stroke" />}
                  <path d={d} className="wb-line" vectorEffect="non-scaling-stroke" />
                </g>
              );
            })}
          </svg>
          {hover !== undefined && <span className="wb-cross" style={{ left: `${px(shownX)}%` }} aria-hidden />}
          {!single && hover !== undefined && (
            <span className="wb-cross-x wb-num" style={{ left: `${px(shownX)}%` }} aria-hidden>
              {xs[shownX]}
            </span>
          )}
          {series.map((s, i) => {
            const y = yOf(s, xs[shownX]);
            return y === undefined ? null : (
              <i key={i} aria-hidden className={`wb-end wb-series-${seriesOf(i, N)} ${shownX === here ? "is-now" : ""}`} style={at(px(shownX), py(y))} />
            );
          })}
        </div>
        {!hud && !single && (
          <div className="wb-line-labels" aria-hidden>
            {ends.map(({ s, i, y }) => (
              <span key={i} className={`wb-series-${seriesOf(i, N)}`} style={{ top: `${labelAt[i]}%` }}>
                <i />
                <span>{s.name}</span>
                <span className="wb-num wb-strong">{y === undefined ? "–" : val(y, f.unit)}</span>
              </span>
            ))}
          </div>
        )}
      </div>
      {!hud && (
        <figcaption className="wb-chart-axis">
          <span className="wb-meta">{xs[0]}</span>
          {xs.length > 1 && <span className="wb-meta">{xs[lastX]}</span>}
        </figcaption>
      )}
    </figure>
  );
}

export function BarChart({ f, hud, now, t }: RendererProps) {
  const bars = f.bars as { label: string; value: number }[];
  // From the zero line: a negative bar hangs below it (vb-bl-chart-L1).
  const { lo, hi } = barDomain(bars.map((b) => b.value));
  const signed = lo < 0;
  const zero = { "--wb-zero": `${(-lo / (hi - lo)) * 100}%` } as CSSProperties;
  const place = (b: { value: number }) => barSpan(b.value, lo, hi);
  const here = nowIndex(bars.map((b) => b.label), bars.map((b) => b.value), now);
  const { shown, more } = clip(bars, hud ? 4 : 40);
  const kind = (b: { value: number }, i: number) => `${i === here ? "is-now" : ""} ${b.value < 0 ? "is-below" : ""}`;
  if (hud || f.horizontal || bars.length > 12) {
    return (
      <>
        <ul className={`wb-hbars ${here >= 0 ? "has-now" : ""}`}>
          {shown.map((b, i) => (
            <li key={i} className={kind(b, i)} style={{ "--i": Math.min(i, 8) } as CSSProperties}>
              <span className="wb-hbar-label" title={b.label}>
                {b.label}
              </span>
              <span className="wb-hbar-track" aria-hidden data-signed={signed || undefined} style={signed ? zero : undefined}>
                <span style={{ ...(signed && { marginLeft: `${place(b).start}%` }), width: `${place(b).size}%` }} />
              </span>
              <span className="wb-num">{val(b.value, f.unit)}</span>
            </li>
          ))}
        </ul>
        <More n={more} t={t} />
      </>
    );
  }
  return (
    <figure className={`wb-vbars ${here >= 0 ? "has-now" : ""}`} style={{ gridTemplateColumns: `repeat(${bars.length}, minmax(0, 1fr))` }}>
      {bars.map((b, i) => (
        <div key={i} className={`wb-vbar ${kind(b, i)}`} style={{ "--i": Math.min(i, 8) } as CSSProperties} title={`${b.label}: ${val(b.value, f.unit)}`}>
          <span className="wb-vbar-track" data-signed={signed || undefined} style={signed ? zero : undefined}>
            <span style={{ ...(signed && { bottom: `${place(b).start}%` }), height: `${place(b).size}%` }} />
            <span className="wb-num wb-vbar-value" style={{ "--wb-top": `${b.value < 0 ? place(b).start : place(b).start + place(b).size}%` } as CSSProperties}>
              {val(b.value, f.unit)}
            </span>
          </span>
          <span className="wb-vbar-label">{b.label}</span>
        </div>
      ))}
    </figure>
  );
}

const RING = 41;
/** Half the gap between two slices, as a fraction of the ring. */
const GAP = 0.007;

export function Donut({ f, hud }: RendererProps) {
  const slices = f.slices as { label: string; value: number }[];
  const N = slices.length;
  const [hi, setHi] = useState<number>();
  const arcs = donutArcs(slices.map((s) => s.value));
  const total = slices.reduce((a, s) => a + s.value, 0);
  const share = (v: number) => (total > 0 ? `${Math.round((v / total) * 100)}%` : "0%");
  const only = slices.filter((s) => s.value > 0).length === 1;
  const on = (i: number) => ({ onPointerEnter: () => setHi(i), onPointerLeave: () => setHi(undefined) });
  const dim = (i: number) => (hi !== undefined && hi !== i ? "is-dim" : "");
  return (
    <figure className="wb-donut">
      <div className="wb-donut-ring">
        <svg viewBox="0 0 100 100" role="img" aria-label={slices.map((s) => `${s.label} ${s.value}`).join(", ")}>
          {total === 0 && <circle cx={50} cy={50} r={RING} className="wb-donut-track" />}
          {arcs.map((a, i) => {
            if (a.end <= a.start) return null;
            const gap = only ? 0 : Math.min(GAP, (a.end - a.start) / 3);
            return (
              <path
                key={i}
                d={arcPath(50, 50, RING, a.start + gap, a.end - gap)}
                pathLength={1}
                className={`wb-donut-arc wb-series-${seriesOf(i, N)} ${dim(i)}`}
                {...on(i)}
              />
            );
          })}
        </svg>
        <p className="wb-donut-center">
          <span className="wb-num">{hi === undefined ? (f.center_label ?? val(total, f.unit)) : share(slices[hi].value)}</span>
        </p>
      </div>
      {!hud && (
        <ul className="wb-legend wb-legend--col">
          {slices.map((s, i) => (
            <li key={i} className={`wb-series-${seriesOf(i, N)} ${dim(i)}`} {...on(i)}>
              <i aria-hidden />
              <span>{s.label}</span>
              <span className="wb-num wb-meta">{val(s.value, f.unit)}</span>
              <span className="wb-num">{share(s.value)}</span>
            </li>
          ))}
        </ul>
      )}
    </figure>
  );
}

export function Heatmap({ f, hud, now }: RendererProps) {
  const entries = f.days as { date: string; value: number }[];
  const map = new Map(entries.map((d) => [d.date, d.value]));
  const today = localDate(now);
  const days = heatWeeks(today, hud ? 12 : 26);
  const values = days.map((d) => map.get(d) ?? 0);
  const levels = heatLevels(values);
  const [hover, setHover] = useState<string>();
  const shown = hover ?? today;
  const month = new Intl.DateTimeFormat(appLocale(), { month: "short", timeZone: "UTC" });
  return (
    <div className="wb-heatmap">
      <div
        className="wb-heat wb-draw"
        role="img"
        aria-label={entries.map((d) => `${d.date}: ${d.value}`).join(", ")}
        onPointerOver={(e) => setHover((e.target as HTMLElement).dataset.date)}
        onPointerLeave={() => setHover(undefined)}
      >
        {monthMarks(days).map((m) => (
          <span key={m.month} className="wb-heat-month" style={{ gridColumn: m.col + 1 }}>
            {month.format(new Date(`${m.month}-01T00:00:00Z`))}
          </span>
        ))}
        {days.map((d, i) => (
          <span
            key={d}
            data-date={d}
            title={hud ? `${fmtShortDate(d)}: ${val(map.get(d) ?? 0, f.unit)}` : undefined}
            className={`wb-heat-cell l${levels[i]} ${d === today ? "is-now" : ""}`}
            style={{ gridColumn: Math.floor(i / 7) + 1, gridRow: (i % 7) + 2 }}
          />
        ))}
      </div>
      {!hud && (
        <div className="wb-heat-foot">
          <span className="wb-meta">{fmtShortDate(shown)}</span>
          <span className="wb-num wb-strong">{val(map.get(shown) ?? 0, f.unit)}</span>
          <span className="wb-heat-scale wb-meta wb-num" aria-hidden>
            0
            {[0, 1, 2, 3, 4].map((l) => (
              <i key={l} className={`wb-heat-cell l${l}`} />
            ))}
            {val(Math.max(0, ...values), f.unit)}
          </span>
        </div>
      )}
    </div>
  );
}
