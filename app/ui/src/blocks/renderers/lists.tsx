import { useState } from "react";
import { InkTick } from "../../design/primitives";
import { Check, ChevronLeft, ChevronRight, Copy, Plus } from "lucide-react";
import { Bar, More, Pill, IconButton, ExtLink, ToneMark, fmtShortDate, type Renderer, type RendererProps } from "../parts";
import { IconTile } from "../icons";
import { Rows, usePop } from "../motion";
import { clip, toggleAt, moveCard, fmtNum, pad01, rowKeys } from "../logic";

type ChecklistItem = { text: string; done: boolean; due?: string };
type Card = { title: string; note?: string; tags?: string[]; due?: string };
type Column = { name: string; cards: Card[] };

/** The box beside a checkbox, with the ink tick while it is on. Drawn once, when it is ticked: never for one that
 *  was ticked before the block came up. */
export function Tick({ on }: { on: boolean }) {
  const [dry, setDry] = useState(on);
  if (dry && !on) setDry(false);
  return (
    <span className={`wb-check${dry ? " is-dry" : ""}`} aria-hidden>
      {on && <InkTick />}
    </span>
  );
}

function AddRow({ placeholder, onAdd }: { placeholder: string; onAdd: (text: string) => void }) {
  const [v, setV] = useState("");
  const submit = () => {
    if (v.trim()) onAdd(v.trim());
    setV("");
  };
  return (
    <form
      className="wb-addrow"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <span className="wb-addrow-mark" aria-hidden>
        <Plus size={14} strokeWidth={2.5} />
      </span>
      <input value={v} placeholder={placeholder} aria-label={placeholder} onChange={(e) => setV(e.target.value)} maxLength={300} />
    </form>
  );
}

function Checklist({ f, hud, edit, t }: RendererProps) {
  const items = f.items as ChecklistItem[];
  const done = items.filter((i) => i.done).length;
  const indexed = items.map((item, index) => ({ item, index }));
  const visible = hud || f.hide_done ? indexed.filter((x) => !x.item.done) : indexed;
  const { shown, more } = clip(visible, hud ? 4 : 200);
  const keys = rowKeys(items, (it) => it.text);
  const order = shown.map((x) => keys[x.index]!);
  const ticked = new Set(keys.filter((_, i) => items[i]!.done));
  const all = usePop<HTMLParagraphElement>(items.length > 0 && done === items.length);
  return (
    <div className="wb-checklist">
      {items.length === 0 ? (
        <p className="wb-empty">{t("blocks.empty.checklist")}</p>
      ) : (
        <div className="wb-tally">
          <p ref={all} className="wb-meta wb-num" aria-live="polite">
            {t("blocks.checklist.progress", { done, total: items.length })}
          </p>
          <Bar level={done / items.length} />
        </div>
      )}
      <Rows order={order} ticked={ticked}>
        {shown.map(({ item, index }) => (
          <li key={keys[index]} data-row={keys[index]} className={item.done ? "is-done" : ""}>
            <label>
              <input
                type="checkbox"
                checked={item.done}
                disabled={!edit}
                onChange={() => edit?.((l: any) => ({ items: toggleAt(l.items, index, "done") }))}
              />
              <Tick on={item.done} />
              <span className="wb-check-text">
                <span className="wb-strike">{item.text}</span>
              </span>
            </label>
            {item.due && !hud && <span className="wb-meta">{fmtShortDate(item.due)}</span>}
          </li>
        ))}
      </Rows>
      <More n={more} t={t} />
      {hud && visible.length === 0 && <p className="wb-meta">{t("blocks.checklist.allDone")}</p>}
      {!hud && edit && (
        <AddRow
          placeholder={t("blocks.checklist.add")}
          onAdd={(text) => edit((l: any) => ({ items: [...l.items, { text, done: false }] }))}
        />
      )}
    </div>
  );
}

function Kanban({ f, hud, edit, t }: RendererProps) {
  const cols = f.columns as Column[];
  if (hud) {
    return (
      <ul className="wb-kanban-hud">
        {cols.map((c, i) => (
          <li key={i}>
            <span>{c.name}</span>
            <strong className="wb-num">{c.cards.length}</strong>
          </li>
        ))}
      </ul>
    );
  }
  const move = (from: { col: number; card: number }, toCol: number, index?: number) =>
    edit?.((l: any) => {
      const latest = l.columns as Column[];
      if (!latest[toCol]) return {};
      return { columns: moveCard(latest, from, { col: toCol, index: index ?? latest[toCol].cards.length }) };
    });
  // One key per card across the whole board, so a card that changes column is seen to go there.
  const keys = rowKeys(cols.flatMap((c) => c.cards), (c) => c.title);
  const first = cols.map((_, i) => cols.slice(0, i).reduce((n, c) => n + c.cards.length, 0));
  return (
    <Rows as="div" order={cols.map((c, i) => [i, ...keys.slice(first[i], first[i]! + c.cards.length)].join("|"))} className="wb-kanban" style={{ gridTemplateColumns: `repeat(${cols.length}, minmax(184px, 1fr))` }}>
      {cols.map((c, ci) => (
        <section
          key={ci}
          className="wb-kanban-col"
          aria-label={c.name}
        >
          <h4>
            {c.name} <span className="wb-meta wb-num">{c.cards.length}</span>
          </h4>
          <ul>
            {c.cards.map((card, ki) => (
              <li
                key={keys[first[ci]! + ki]}
                data-row={keys[first[ci]! + ki]}
                className="wb-kanban-card"
              >
                <p className="wb-kanban-title">{card.title}</p>
                {card.note && <p className="wb-meta">{card.note}</p>}
                {(card.tags?.length || card.due) && (
                  <div className="wb-tags">
                    {card.tags?.map((tag) => <Pill key={tag}>{tag}</Pill>)}
                    {card.due && <span className="wb-meta">{fmtShortDate(card.due)}</span>}
                  </div>
                )}
                {edit && (
                  <div className="wb-kanban-move">
                    <IconButton
                      label={t("blocks.kanban.moveTo", { name: cols[ci - 1]?.name ?? "" })}
                      disabled={ci === 0}
                      onClick={() => move({ col: ci, card: ki }, ci - 1)}
                    >
                      <ChevronLeft size={16} aria-hidden />
                    </IconButton>
                    <IconButton
                      label={t("blocks.kanban.moveTo", { name: cols[ci + 1]?.name ?? "" })}
                      disabled={ci === cols.length - 1}
                      onClick={() => move({ col: ci, card: ki }, ci + 1)}
                    >
                      <ChevronRight size={16} aria-hidden />
                    </IconButton>
                  </div>
                )}
              </li>
            ))}
          </ul>
          {c.cards.length === 0 && <p className="wb-meta wb-kanban-empty">{t("blocks.kanban.emptyColumn")}</p>}
        </section>
      ))}
    </Rows>
  );
}

export const listRenderers: Record<string, Renderer> = {
  list: ({ f, hud, t }) => {
    const { shown, more } = clip(f.items as string[], hud ? 5 : 200);
    const keys = rowKeys(shown, (x) => x);
    return (
      <>
        <Rows as={f.ordered ? "ol" : "ul"} order={keys} className="wb-list">
          {shown.map((x, i) => (
            <li key={keys[i]} data-row={keys[i]}>
              {x}
            </li>
          ))}
        </Rows>
        <More n={more} t={t} />
      </>
    );
  },

  checklist: Checklist,
  kanban: Kanban,

  key_value: ({ f, hud, actions, t }) => {
    const { shown, more } = clip(f.items as { key: string; value: string; copyable?: boolean }[], hud ? 4 : 60);
    return (
      <>
        <dl className="wb-kv wb-rows">
          {shown.map((it, i) => (
            <div key={i}>
              <dt>{it.key}</dt>
              <dd>
                <span>{it.value}</span>
                {it.copyable && (
                  <IconButton label={t("blocks.copyValue", { name: it.key })} onClick={() => actions.copyText(it.value)}>
                    <Copy size={16} aria-hidden />
                  </IconButton>
                )}
              </dd>
            </div>
          ))}
        </dl>
        <More n={more} t={t} />
      </>
    );
  },

  rich_list: ({ f, hud, actions, t }) => {
    const { shown, more } = clip(f.items as any[], hud ? 4 : 200);
    const keys = rowKeys(shown, (it) => it.title);
    return (
      <>
        <Rows order={keys} className="wb-rich wb-rows">
          {shown.map((it, i) => (
            <li key={keys[i]} data-row={keys[i]} className={it.tone ? `wb-tone-${it.tone}` : ""}>
              {/* The tile says what it is; a tone is a mark before the words. */}
              <IconTile name={it.icon} />
              <div className="wb-rich-main">
                <p className="wb-toned">
                  <ToneMark tone={it.tone} size={15} />
                  <ExtLink url={it.url} actions={actions} className="wb-rich-title">
                    {it.title}
                  </ExtLink>
                </p>
                {it.detail && !hud && <p className="wb-meta">{it.detail}</p>}
              </div>
              {it.meta && <span className="wb-meta wb-num">{it.meta}</span>}
            </li>
          ))}
        </Rows>
        <More n={more} t={t} />
      </>
    );
  },

  ranked_list: ({ f, hud, actions, t }) => {
    const items = f.items as any[];
    const { shown, more } = clip(items, hud ? 3 : 50);
    // Plain numbers can be compared, so each gets its share of the largest as a line; text values can't.
    const top = items.every((it) => typeof it.value === "number" && it.value >= 0) ? Math.max(...items.map((it) => it.value)) : 0;
    const keys = rowKeys(shown, (it) => it.label);
    return (
      <>
        <Rows as="ol" order={keys} className="wb-ranked wb-rows">
          {shown.map((it, i) => (
            <li key={keys[i]} data-row={keys[i]}>
              <span className="wb-rank wb-num">{i + 1}</span>
              <div className="wb-pair">
                <div className="wb-rich-main">
                  <ExtLink url={it.url} actions={actions}>
                    {it.label}
                  </ExtLink>
                  {it.note && !hud && <p className="wb-meta">{it.note}</p>}
                  {top > 0 && !hud && <Bar thin level={pad01(it.value / top)} />}
                </div>
                {it.value !== undefined && (
                  <span className="wb-num wb-strong">{typeof it.value === "number" ? fmtNum(it.value) : it.value}</span>
                )}
              </div>
            </li>
          ))}
        </Rows>
        <More n={more} t={t} />
      </>
    );
  },

  steps: ({ f, hud, edit, t }) => {
    const steps = f.steps as { label: string; note?: string }[];
    const cur = Math.min(f.current as number, steps.length);
    if (hud) {
      return (
        <div className="wb-steps-hud">
          <p className="wb-meta">{t("blocks.steps.of", { n: Math.min(cur + 1, steps.length), total: steps.length })}</p>
          <p className="wb-lead">{steps[cur]?.label ?? t("blocks.steps.finished")}</p>
          <Bar level={cur / steps.length} />
        </div>
      );
    }
    return (
      <ol className="wb-steps">
        {steps.map((s, i) => (
          <li key={i} className={i < cur ? "is-done" : i === cur ? "is-current" : ""} aria-current={i === cur ? "step" : undefined}>
            <span className="wb-stop wb-num" aria-hidden>
              <b>{i + 1}</b>
              <Check size={14} strokeWidth={3} />
            </span>
            <div>
              <p>{s.label}</p>
              {s.note && <p className="wb-meta">{s.note}</p>}
            </div>
            {edit && i === cur && (
              <button type="button" className="wb-btn" onClick={() => edit((l: any) => ({ current: Math.min((l.current as number) + 1, (l.steps as unknown[]).length) }))}>
                {t("blocks.steps.done")}
              </button>
            )}
          </li>
        ))}
      </ol>
    );
  },

  matrix: ({ f, hud, t }) => (
    <div className="wb-matrix">
      <div className="wb-matrix-grid">
        {(f.quadrants as { title: string; items: string[]; tone?: string }[]).map((q, i) => {
          const { shown, more } = clip(q.items, hud ? 2 : 30);
          return (
            <section key={i} className={`wb-quad ${q.tone ? `wb-tone-${q.tone}` : ""}`} aria-label={q.title}>
              <h4>
                <ToneMark tone={q.tone} />
                {q.title} <span className="wb-meta wb-num">{q.items.length}</span>
              </h4>
              <ul>
                {shown.map((x, j) => (
                  <li key={j}>{x}</li>
                ))}
              </ul>
              <More n={more} t={t} />
            </section>
          );
        })}
      </div>
      {!hud && f.y_label && <p className="wb-meta wb-axis-y">{f.y_label}</p>}
      {!hud && f.x_label && <p className="wb-meta wb-axis-x">{f.x_label}</p>}
    </div>
  ),
};
