import { useEffect, useId, useState, type CSSProperties } from "react";
import { ArrowUpRight, ChevronDown, Minus, Plus, Send, Star } from "lucide-react";
import { Md, IconButton, Bar, ToneMark, type Renderer, type RendererProps } from "../parts";
import { IconTile } from "../icons";
import { Tick } from "./lists";
import { Roll, Rows, usePop, useSlide } from "../motion";
import { fillJob, fmtNum, numSize, own, pad01, rowKeys } from "../logic";
import { fieldValueFits } from "../schema/inputs";

type Field = {
  key: string;
  label: string;
  kind: "text" | "textarea" | "number" | "date" | "select" | "checkbox";
  options?: string[];
  required?: boolean;
  placeholder?: string;
};
type Val = string | number | boolean;
const show = (v: Val | undefined) => (v === undefined || v === "" ? "–" : v === true ? "✓" : v === false ? "–" : String(v));

/**
 * Values live in local state while typing. Only fields the user changed are saved (on blur and on submit),
 * merged into the latest stored values; fields the user hasn't touched follow the stored values (CR2, CR3).
 */
function Form({ f, hud, edit, actions, t }: RendererProps) {
  const fields = f.fields as Field[];
  const stored = (f.values ?? {}) as Record<string, Val>;
  const [values, setValues] = useState<Record<string, Val>>(() => ({ ...stored }));
  const [dirty, setDirty] = useState<Set<string>>(() => new Set());
  // "sent" only once the host says the job went; "failed" when it says it didn't.
  // "notSaved": a field's value can't be stored, so it was kept out and nothing claims Saved (t9-vf-01).
  const [sent, setSent] = useState<"idle" | "sending" | "sent" | "failed" | "notSaved">("idle");
  const [missing, setMissing] = useState<string[]>([]);
  // Fields whose value the field can't hold (a five-digit year, a number that isn't finite).
  const [bad, setBad] = useState<string[]>([]);
  const id = useId();
  const storedKey = JSON.stringify(stored);
  useEffect(() => {
    // New stored values (an agent update, another window): take them for every field the user isn't editing.
    setValues((cur) => {
      const next: Record<string, Val> = { ...stored };
      for (const k of dirty) if (k in cur) next[k] = cur[k];
      return next;
    });
  }, [storedKey]); // keyed on content, not object identity
  /**
   * Saves every changed field whose value fits it; the rest stay as typed, marked, and unsaved, so one bad
   * value never drops the others (t9-vf-01). True when nothing the user typed was left unsaved.
   */
  const save = (): boolean => {
    const byKey = new Map(fields.map((x) => [x.key, x]));
    const changed = [...dirty].filter((k) => own(values, k) !== own(stored, k));
    const refused = changed.filter((k) => !fieldValueFits(byKey.get(k) ?? { kind: "text" }, own(values, k)));
    const good = changed.filter((k) => !refused.includes(k));
    setBad(refused);
    setDirty(new Set(refused));
    if (good.length) {
      const patch = Object.fromEntries(good.map((k) => [k, own(values, k)]));
      edit?.((l: any) => ({ values: { ...(l.values ?? {}), ...patch } }));
    }
    return refused.length === 0;
  };
  const setV = (k: string, v: Val) => {
    setSent("idle");
    setBad((b) => (b.includes(k) ? b.filter((x) => x !== k) : b));
    setDirty((d) => new Set(d).add(k));
    setValues((old) => ({ ...old, [k]: v }));
  };
  // #19: the exact text Submit will send, built only from the form's own fields, always on show.
  const jobText = f.submit_job ? fillJob(f.submit_job, values, fields.map((x) => x.key)) : "";
  const submit = () => {
    if (sent === "sending") return; // one send at a time
    const miss = fields.filter((x) => x.required && (own(values, x.key) === undefined || own(values, x.key) === "")).map((x) => x.key);
    setMissing(miss);
    if (miss.length) return;
    // A value that can't be stored is never claimed Saved, and never rides into a job.
    if (!save()) return setSent("notSaved");
    if (!f.submit_job) return setSent("sent");
    const result = actions.sendJob(jobText);
    if (!result) return setSent("sent");
    setSent("sending");
    void result.then((ok) => setSent(ok ? "sent" : "failed"), () => setSent("failed"));
  };
  if (hud) {
    // Pinned as a HUD a form is read-only and can never send: no <form>, no inputs (H1). The job may use
    // fields the HUD has no room for, so sending only happens on the dashboard, where every field and the
    // exact job text are on show.
    return (
      <div className="wb-form is-hud">
        <dl className="wb-kv">
          {fields.slice(0, 3).map((x) => (
            <div key={x.key}>
              <dt>{x.label}</dt>
              <dd className="wb-clamp-1">{show(own(values, x.key))}</dd>
            </div>
          ))}
        </dl>
        <p className="wb-meta">{t("blocks.form.openToFill")}</p>
      </div>
    );
  }
  return (
    <form
      className="wb-form"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      {fields.map((x) => {
        const fid = `${id}-${x.key}`;
        const v = own(values, x.key);
        const isMissing = missing.includes(x.key);
        const isBad = bad.includes(x.key);
        const invalid = isMissing || isBad;
        const errorId = `${fid}-error`;
        const common = {
          id: fid,
          name: x.key,
          disabled: !edit,
          "aria-invalid": invalid || undefined,
          "aria-describedby": invalid ? errorId : undefined,
          "aria-required": x.required || undefined,
          onBlur: () => save(),
        };
        let input: React.ReactNode;
        switch (x.kind) {
          case "textarea":
            input = <textarea {...common} rows={3} maxLength={2000} placeholder={x.placeholder} value={String(v ?? "")} onChange={(e) => setV(x.key, e.target.value)} />;
            break;
          case "select":
            input = (
              <span className="wb-select">
                <select {...common} value={String(v ?? "")} onChange={(e) => setV(x.key, e.target.value)}>
                  <option value="">{x.placeholder ?? t("blocks.form.choose")}</option>
                  {x.options?.map((o) => (
                    <option key={o} value={o}>
                      {o}
                    </option>
                  ))}
                </select>
                <ChevronDown size={18} aria-hidden />
              </span>
            );
            break;
          case "checkbox":
            input = (
              <span className="wb-form-check">
                <input {...common} type="checkbox" checked={v === true} onChange={(e) => setV(x.key, e.target.checked)} />
                <Tick on={v === true} />
              </span>
            );
            break;
          case "number": {
            // Text the browser can't read as a number yet ("-", "2e") comes back as "" with badInput: keep it as
            // NaN so it is marked, not quietly saved as a cleared field.
            const read = (e: React.FormEvent<HTMLInputElement>) => {
              const n = e.currentTarget;
              setV(x.key, n.value === "" ? (n.validity?.badInput ? NaN : "") : Number(n.value));
            };
            input = (
              <input
                {...common}
                type="number"
                inputMode="decimal"
                placeholder={x.placeholder}
                // Hand React the number itself: it compares loosely, so "2e3" or "1.0" mid-typing is left alone; and
                // never "NaN", which the box would drop with the text being typed (vc-t9vf01-M1).
                value={typeof v === "number" ? (Number.isNaN(v) ? "" : v) : String(v ?? "")}
                onChange={read}
                // onChange skips a key that leaves the value "" (a first "-"), so read every input too.
                onInput={read}
              />
            );
            break;
          }
          default:
            input = (
              <input
                {...common}
                type={x.kind === "date" ? "date" : "text"}
                maxLength={2000}
                placeholder={x.placeholder}
                value={String(v ?? "")}
                onChange={(e) => setV(x.key, e.target.value)}
              />
            );
        }
        return (
          <div key={x.key} className={`wb-field is-${x.kind} ${invalid ? "is-invalid" : ""}`}>
            <label htmlFor={fid}>
              {x.label}
              {x.required && <span aria-hidden> *</span>}
            </label>
            {input}
            {invalid && (
              <p className="wb-field-error" id={errorId}>
                {isMissing ? t("blocks.form.required") : t(`blocks.form.invalid.${x.kind === "textarea" ? "text" : x.kind}`)}
              </p>
            )}
          </div>
        );
      })}
      {f.submit_job && !hud && (
        <p className="wb-form-job">
          <span className="wb-label">{t("blocks.form.sends")}</span> <span className="wb-form-job-text" dir="auto">{jobText}</span>
        </p>
      )}
      {edit && !hud && (
        <div className="wb-form-foot">
          <button type="submit" className="wb-btn wb-btn--primary" aria-disabled={sent === "sending" || undefined}>
            {f.submit_job && <Send size={14} aria-hidden />}
            {f.submit_label ?? (f.submit_job ? t("blocks.form.send") : t("blocks.form.save"))}
          </button>
          <span className={sent === "failed" || sent === "notSaved" ? "wb-field-error" : "wb-meta"} aria-live="polite">
            {sent === "sent"
              ? f.submit_job
                ? t("blocks.form.sent")
                : t("blocks.form.saved")
              : sent === "sending"
                ? t("blocks.form.sending")
                : sent === "failed"
                  ? t("blocks.form.sendFailed")
                  : sent === "notSaved"
                    ? t("blocks.form.notSaved")
                    : ""}
          </span>
        </div>
      )}
    </form>
  );
}

function Tabs({ f, hud, actions }: RendererProps) {
  const tabs = f.tabs as { label: string; body: string }[];
  const [active, setActive] = useState(Math.min(f.active ?? 0, tabs.length - 1));
  const id = useId();
  // Switching tabs is viewing, not editing: it is not saved, so it never marks the block user-edited (CR3).
  const pick = (i: number) => setActive(i);
  const pill = useSlide<HTMLElement>(active);
  return (
    <div className="wb-tabs">
      <div
        role="tablist"
        className="wb-tablist"
        onKeyDown={(e) => {
          if (e.key === "ArrowRight") pick((active + 1) % tabs.length);
          if (e.key === "ArrowLeft") pick((active - 1 + tabs.length) % tabs.length);
        }}
      >
        {tabs.map((tab, i) => (
          <button
            key={i}
            type="button"
            role="tab"
            id={`${id}-t${i}`}
            aria-selected={i === active}
            aria-controls={`${id}-p${i}`}
            tabIndex={i === active ? 0 : -1}
            onClick={() => pick(i)}
          >
            {i === active && <i ref={pill} className="wb-tab-pill" aria-hidden />}
            <span>{tab.label}</span>
          </button>
        ))}
      </div>
      <div role="tabpanel" id={`${id}-p${active}`} aria-labelledby={`${id}-t${active}`}>
        <Md text={tabs[active]?.body ?? ""} actions={actions} className={hud ? "wb-clamp-4" : ""} />
      </div>
    </div>
  );
}

function Counter({ f, edit, t }: RendererProps) {
  const target = f.target as number | undefined;
  const at = target !== undefined && f.value >= target;
  const reached = usePop<HTMLParagraphElement>(at);
  // A small whole target is counted out as a stretch of bar each; a larger one is one bar.
  const parts = target !== undefined && Number.isInteger(target) && target >= 2 && target <= 12 ? target : 1;
  return (
    <div className={`wb-counter ${at ? "is-complete" : ""}`}>
      <p className="wb-stat-label wb-toned">
        {f.label}
        {at && <ToneMark tone="success" size={15} />}
      </p>
      <div className="wb-counter-row">
        <p ref={reached} className={`wb-stat-value wb-num is-${numSize(fmtNum(f.value))}`} aria-live="polite">
          <Roll text={fmtNum(f.value)} />
          {target !== undefined && <span className="wb-unit">{` / ${fmtNum(target)}`}</span>}
        </p>
        {edit && (
          <div className="wb-controls">
            <IconButton label={t("blocks.counter.less")} onClick={() => edit((l: any) => ({ value: l.value - l.step }))}>
              <Minus size={20} aria-hidden />
            </IconButton>
            <IconButton label={t("blocks.counter.more")} onClick={() => edit((l: any) => ({ value: l.value + l.step }))}>
              <Plus size={20} aria-hidden />
            </IconButton>
          </div>
        )}
      </div>
      {f.unit && <p className="wb-meta">{f.unit}</p>}
      {target !== undefined && target > 0 && (
        <div className="wb-count-line" aria-hidden>
          {Array.from({ length: parts }, (_, i) => (
            <Bar key={i} level={pad01(parts > 1 ? f.value - i : f.value / target)} />
          ))}
        </div>
      )}
    </div>
  );
}

export const inputRenderers: Record<string, Renderer> = {
  form: Form,

  toggles: ({ f, hud, edit }) => {
    const items = f.items as { label: string; on: boolean; note?: string }[];
    const keys = rowKeys(items, (it) => it.label);
    return (
      <Rows order={(hud ? keys.slice(0, 4) : keys)} className="wb-toggles wb-rows">
        {(hud ? items.slice(0, 4) : items).map((it, i) => (
          <li key={keys[i]} data-row={keys[i]}>
            <div className="wb-rich-main">
              <p>{it.label}</p>
              {!hud && it.note && <p className="wb-meta">{it.note}</p>}
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={it.on}
              aria-label={it.label}
              className="wb-switch"
              disabled={!edit}
              onClick={() => edit?.((l: any) => ({ items: (l.items as typeof items).map((x, j) => (j === i ? { ...x, on: !x.on } : x)) }))}
            >
              <span />
            </button>
          </li>
        ))}
      </Rows>
    );
  },

  slider: ({ f, edit }) => {
    const [v, setV] = useState<number>(f.value);
    const id = useId();
    useEffect(() => setV(f.value), [f.value]); // follow stored changes

    return (
      <div className="wb-slider">
        <div className="wb-progress-head">
          <label htmlFor={id}>{f.label}</label>
          <output htmlFor={id} className="wb-num wb-slider-value">
            {fmtNum(v)}
            {f.unit ? ` ${f.unit}` : ""}
          </output>
        </div>
        <input
          id={id}
          type="range"
          min={f.min}
          max={f.max}
          step={f.step}
          value={v}
          disabled={!edit}
          style={{ "--wb-fill": `${pad01((v - f.min) / (f.max - f.min || 1)) * 100}%` } as CSSProperties}
          onChange={(e) => setV(Number(e.target.value))}
          onPointerUp={() => v !== f.value && edit?.({ value: v })}
          onKeyUp={() => v !== f.value && edit?.({ value: v })}
        />
        <div className="wb-slider-ends wb-meta wb-num" aria-hidden>
          <span>{fmtNum(f.min)}</span>
          <span>{fmtNum(f.max)}</span>
        </div>
      </div>
    );
  },

  counter: (props) => <Counter {...props} />,

  rating: ({ f, hud, edit, t }) => (
    <div className="wb-rating">
      <p className="wb-stat-label">{f.label}</p>
      <div className="wb-stars" role="radiogroup" aria-label={f.label}>
        {[1, 2, 3, 4, 5].map((n) => (
          <button
            key={n}
            type="button"
            role="radio"
            aria-checked={f.value === n}
            aria-label={t("blocks.rating.stars", { count: n })}
            className={n <= f.value ? "is-on" : ""}
            disabled={!edit}
            onClick={() => edit?.({ value: f.value === n ? 0 : n })}
          >
            <Star size={hud ? 20 : 28} strokeWidth={1.75} aria-hidden />
          </button>
        ))}
      </div>
      {!hud && f.note && <p className="wb-meta">{f.note}</p>}
    </div>
  ),

  actions: ({ f, hud, actions }) => (
    <div className="wb-actions">
      {(f.buttons as { label: string; icon?: string; job: string }[]).slice(0, hud ? 3 : 12).map((b, i) => (
        // The exact job text is on the button, so the user sees what a click asks the agent to do (#14).
        <button key={i} type="button" className="wb-action" onClick={() => actions.sendJob(b.job)}>
          <IconTile name={b.icon ?? "sparkles"} />
          <span className="wb-action-label">
            {b.label}
            <ArrowUpRight size={18} aria-hidden className="wb-action-go" />
          </span>
          {/* The whole job on the dashboard; the HUD clamps to one line and keeps it in the tooltip (L2). */}
          <span className={`wb-action-job${hud ? " wb-clamp-1" : ""}`} dir="auto" title={hud ? b.job : undefined}>
            {b.job}
          </span>
        </button>
      ))}
    </div>
  ),

  tabs: Tabs,

  accordion: ({ f, hud, actions, t }) => {
    const sections = f.sections as { title: string; body: string; open?: boolean }[];
    if (hud) return <p className="wb-meta">{t("blocks.accordion.sections", { count: sections.length })}</p>;
    return (
      <div className="wb-accordion">
        {sections.map((s, i) => (
          <details key={i} open={s.open}>
            <summary>
              <span>{s.title}</span>
              <ChevronDown size={18} aria-hidden className="wb-chevron" />
            </summary>
            <Md text={s.body} actions={actions} />
          </details>
        ))}
      </div>
    );
  },
};
