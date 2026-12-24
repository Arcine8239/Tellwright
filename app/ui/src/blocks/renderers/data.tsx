import { TrendingDown, TrendingUp } from "lucide-react";
import { Bar, Dial, More, Numeral, ToneMark, fmtRelative, fmtTime, valText as val, type Renderer, type RendererProps } from "../parts";
import { IconTile } from "../icons";
import { Rows } from "../motion";
import { clip, fmtNum, gaugeMarks, gaugeTone, pad01, rowKeys } from "../logic";
import { BarChart, Donut, Heatmap, LineChart, Spark } from "./charts";

/** The change since last time: an arrow and a sign, never a colour. A change for the worse is the firmer of the two. */
function Delta({ delta, good = "up", label }: { delta?: number; good?: "up" | "down"; label?: string }) {
  if (delta === undefined || delta === 0) return null;
  const up = delta > 0;
  const I = up ? TrendingUp : TrendingDown;
  return (
    <p className={`wb-delta ${up === (good === "up") ? "" : "is-worse"}`}>
      <I size={15} strokeWidth={2.25} aria-hidden />
      <span className="wb-num">
        {up ? "+" : "−"}
        {fmtNum(Math.abs(delta))}
      </span>
      {label && <span className="wb-meta">{label}</span>}
    </p>
  );
}

const TONE_OF = { ok: "neutral", warn: "warning", bad: "danger" };

/** A bar filled to the value with the two limits under it, or a round dial when the card is tall. */
function Gauge({ f, hud, t }: RendererProps) {
  const span = f.max - f.min || 1;
  const frac = (v: number) => pad01((v - f.min) / span);
  const tone = gaugeTone(f.value, f.warn_at, f.bad_at);
  const limits = [f.warn_at, f.bad_at].filter((v): v is number => v !== undefined && v > f.min && v < f.max);
  const mark = (v: number) => ({ at: frac(v), text: val(v, f.unit) });
  const marks = gaugeMarks(limits.map(mark), [f.min, f.max].map(mark));
  return (
    <figure className={`wb-gauge is-${tone}`}>
      {f.label && <figcaption className="wb-stat-label">{f.label}</figcaption>}
      <Numeral v={f.value} unit={f.unit} />
      {tone !== "ok" && (
        <p className={`wb-toned wb-tone-${TONE_OF[tone]}`}>
          <ToneMark tone={TONE_OF[tone]} />
          {t(tone === "bad" ? "blocks.status.error" : "blocks.status.warn")}
        </p>
      )}
      <div className="wb-room wb-scale" role="meter" aria-valuenow={f.value} aria-valuemin={f.min} aria-valuemax={f.max} aria-label={f.label}>
        <Bar level={frac(f.value)} />
        {limits.length > 0 && (
          <div className="wb-scale-notches">
            {limits.map((v) => (
              <i key={v} style={{ left: `${frac(v) * 100}%` }} />
            ))}
          </div>
        )}
        {!hud && (
          <div className="wb-scale-marks wb-num" aria-hidden>
            {marks.map((m) => (
              <span key={m.at} className={m.at === 0 ? "is-start" : m.at === 1 ? "is-end" : ""} style={{ left: `${(m.at === 0 || m.at === 1 ? m.at : m.x) * 100}%` }}>
                {m.text}
              </span>
            ))}
          </div>
        )}
        {!hud && <Dial level={frac(f.value)} marks={limits.map((v) => ({ at: frac(v), label: val(v, f.unit) }))} />}
      </div>
    </figure>
  );
}

const STATE_TONE: Record<string, string> = { ok: "success", warn: "warning", error: "danger" };

export const dataRenderers: Record<string, Renderer> = {
  stat: ({ f, hud }) => (
    <div className="wb-stat">
      <p className="wb-stat-label">{f.label}</p>
      <Numeral v={f.value} unit={f.unit} />
      <Delta delta={f.delta} good={f.good} label={hud ? undefined : f.delta_label} />
      {f.trend?.length > 1 && <Spark values={f.trend} />}
    </div>
  ),

  stat_group: ({ f, hud }) => (
    <div className="wb-statrow">
      {(f.stats as any[]).slice(0, hud ? 3 : 6).map((s, i) => (
        <div key={i} className="wb-stat">
          <p className="wb-stat-label">{s.label}</p>
          <Numeral v={s.value} unit={s.unit} />
          {!hud && <Delta delta={s.delta} good={s.good} />}
        </div>
      ))}
    </div>
  ),

  line_chart: LineChart,
  bar_chart: BarChart,
  donut_chart: Donut,

  sparkline: ({ f }) => (
    <div className="wb-stat">
      {f.label && <p className="wb-stat-label">{f.label}</p>}
      <Numeral v={f.value_label ?? (f.values as number[])[f.values.length - 1]} />
      <Spark values={f.values} />
    </div>
  ),

  progress: ({ f, hud, t }) => {
    const { shown, more } = clip(f.items as { label: string; value: number; max: number; unit?: string }[], hud ? 3 : 20);
    return (
      <>
        <ul className="wb-progress">
          {shown.map((it, i) => {
            const level = pad01(it.value / it.max);
            return (
              <li key={i}>
                <div className="wb-progress-head">
                  <span>{it.label}</span>
                  {level >= 1 && <ToneMark tone="success" />}
                  <span className="wb-num wb-meta">
                    {hud ? `${Math.round(level * 100)}%` : t("blocks.progress.of", { value: val(it.value, it.unit), max: val(it.max, it.unit) })}
                  </span>
                </div>
                <Bar level={level} label={it.label} />
              </li>
            );
          })}
        </ul>
        <More n={more} t={t} />
      </>
    );
  },

  gauge: Gauge,
  heatmap: Heatmap,

  status_list: ({ f, hud, now, t }) => {
    const items = f.items as { label: string; state: string; detail?: string; updated_at?: string }[];
    const { shown, more } = clip(items, hud ? 4 : 50);
    const keys = rowKeys(shown, (it) => it.label);
    return (
      <>
        <Rows order={keys} className="wb-status wb-rows">
          {shown.map((it, i) => (
            <li key={keys[i]} data-row={keys[i]} className={`is-${it.state}`}>
              <span className="wb-status-mark">
                {STATE_TONE[it.state] ? <ToneMark tone={STATE_TONE[it.state]} size={16} /> : <i aria-hidden />}
              </span>
              <div className="wb-pair">
                <div className="wb-rich-main">
                  <p>{it.label}</p>
                  {!hud && it.updated_at && <p className="wb-meta">{fmtRelative(it.updated_at, now)}</p>}
                </div>
                <span className="wb-status-words">{it.detail ?? t(`blocks.status.${it.state}`)}</span>
              </div>
            </li>
          ))}
        </Rows>
        <More n={more} t={t} />
      </>
    );
  },

  activity_feed: ({ f, hud, now, t }) => {
    const entries = [...(f.entries as any[])].sort((a, b) => Date.parse(b.at) - Date.parse(a.at));
    const { shown, more } = clip(entries, hud ? 3 : 200);
    const keys = rowKeys(shown, (e) => `${e.at} ${e.text}`);
    return (
      <>
        <Rows as="ol" order={keys} className="wb-feed">
          {shown.map((e, i) => (
            <li key={keys[i]} data-row={keys[i]}>
              <span className="wb-feed-icon" aria-hidden>
                {e.icon ? <IconTile name={e.icon} /> : <i />}
              </span>
              <p>
                {e.actor && <strong>{e.actor} </strong>}
                {e.text}
              </p>
              <time dateTime={e.at} className="wb-meta wb-num" title={fmtTime(e.at)}>
                {fmtRelative(e.at, now)}
              </time>
            </li>
          ))}
        </Rows>
        <More n={more} t={t} />
      </>
    );
  },

  log: ({ f, hud, t }) => {
    const lines = f.lines as { at?: string; level?: string; text: string }[];
    const shown = hud ? lines.slice(-4) : lines;
    return (
      <>
        {hud && <More n={lines.length - shown.length} t={t} />}
        <pre className={`wb-log ${f.wrap ? "is-wrap" : ""}`}>
          {shown.map((l, i) => (
            <div key={i} className={`wb-log-line is-${l.level ?? "info"}`}>
              {l.at && <span className="wb-meta">{fmtTime(l.at)} </span>}
              {l.level && l.level !== "info" && <span className="wb-log-level">{l.level.toUpperCase()} </span>}
              {l.text}
            </div>
          ))}
        </pre>
      </>
    );
  },
};
