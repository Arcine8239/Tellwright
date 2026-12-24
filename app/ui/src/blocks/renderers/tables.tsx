import { Fragment, useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { ArrowDown, ArrowUp, Check, Plus } from "lucide-react";
import { Bar, More, ExtLink, ToneMark, fmtShortDate, type Renderer, type RendererProps } from "../parts";
import { Rows } from "../motion";
import { breakPieces, clip, columnFits, keepsWhole, sortRows, fmtNum, domainOf, isHttpUrl, rowKeys, type ColumnFit } from "../logic";

type Col = { key: string; label: string; type: string; align?: "start" | "end" };
type Cell = string | number | boolean | null;
type Sort = { key: string; dir: "asc" | "desc" };

const STATUS_TONE: [RegExp, string][] = [
  [/^(ok|done|yes|in stock|active|paid|open|ready|delivered|passed|online|up)$/i, "success"],
  [/^(low|pending|waiting|delayed|due|warn|warning|partial|busy)$/i, "warning"],
  [/^(no|error|failed|out of stock|overdue|closed|cancelled|down|offline|blocked)$/i, "danger"],
];
const statusTone = (v: string) => STATUS_TONE.find(([re]) => re.test(v.trim()))?.[1] ?? "neutral";

/** Text that may break inside a long address, never inside a word. */
const Words = ({ text }: { text: string }) => (
  <>
    {breakPieces(text).map((p, i) => (
      <Fragment key={i}>
        {i > 0 && <wbr />}
        {p}
      </Fragment>
    ))}
  </>
);

/** What a cell shows, as text, to weigh its column. */
const cellText = (col: Col, v: Cell | undefined): string =>
  v === null || v === undefined ? "" : col.type === "link" && isHttpUrl(v) ? domainOf(v) : col.type === "number" && typeof v === "number" ? fmtNum(v) : String(v);

const fitClass = (fit: ColumnFit, text: string) =>
  `${typeof fit === "number" ? "is-mid" : `is-${fit}`}${fit !== "tight" && keepsWhole(text) ? " is-whole" : ""}`;
const fitStyle = (fit: ColumnFit) => (typeof fit === "number" ? ({ "--wb-col": `${fit}ch` } as CSSProperties) : undefined);
/** A short heading stays on one line; a longer one wraps between its words. */
const headClass = (label: string) => (label.length <= 12 ? "is-brief" : "");

const FADE = 56;
/** The table in its card. When it can't fit it scrolls sideways: it fades out at the side that has more, less and less
 *  as that end comes near, and the keyboard can reach it (then the arrow keys scroll). */
function TableBox({ label, children, after }: { label: string; children: ReactNode; after?: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const [scrolls, setScrolls] = useState(false);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => {
      const room = Math.max(0, el.scrollWidth - el.clientWidth);
      const begun = Math.min(room, Math.abs(el.scrollLeft));
      const rtl = getComputedStyle(el).direction === "rtl";
      const fade = (left: number) => `${room > 1 && left > 1 ? Math.min(FADE, Math.round(left)) : 0}px`;
      el.style.setProperty(rtl ? "--wb-fade-right" : "--wb-fade-left", fade(begun));
      el.style.setProperty(rtl ? "--wb-fade-left" : "--wb-fade-right", fade(room - begun));
      setScrolls(room > 1);
    };
    measure();
    el.addEventListener("scroll", measure, { passive: true });
    const sized = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measure);
    sized?.observe(el);
    if (el.firstElementChild) sized?.observe(el.firstElementChild);
    return () => {
      el.removeEventListener("scroll", measure);
      sized?.disconnect();
    };
  }, []);
  return (
    <div className="wb-table-box">
      <div ref={box} className={`wb-table-wrap${scrolls ? " is-scrolling" : ""}`} {...(scrolls && { tabIndex: 0, role: "region", "aria-label": label })}>
        {children}
      </div>
      {after}
    </div>
  );
}

function CellView({ col, v, actions, t }: { col: Col; v: Cell } & Pick<RendererProps, "actions" | "t">) {
  if (v === null || v === undefined || v === "") return <span className="wb-meta">–</span>;
  switch (col.type) {
    case "number":
      return <span className="wb-num">{typeof v === "number" ? fmtNum(v) : String(v)}</span>;
    case "date":
      return <span className="wb-num">{typeof v === "string" && /^\d{4}-\d{2}-\d{2}$/.test(v) ? fmtShortDate(v) : String(v)}</span>;
    case "link":
      return isHttpUrl(v) ? (
        <ExtLink url={v} actions={actions}>
          {domainOf(v)}
        </ExtLink>
      ) : (
        <span dir="auto">
          <Words text={String(v)} />
        </span>
      );
    case "status":
      return (
        <span className={`wb-toned wb-tone-${statusTone(String(v))}`}>
          <ToneMark tone={statusTone(String(v))} />
          <span dir="auto">{String(v)}</span>
        </span>
      );
    case "progress": {
      const n = Math.max(0, Math.min(100, Number(v) || 0));
      return (
        <span className="wb-cell-progress" role="meter" aria-valuenow={n} aria-valuemin={0} aria-valuemax={100}>
          <Bar level={n / 100} />
          <em className="wb-num">{n}%</em>
        </span>
      );
    }
    case "check":
      return v === true || v === "true" || v === "yes" ? <Check size={16} strokeWidth={2.5} role="img" aria-label={t("blocks.yes")} /> : <span className="wb-meta">–</span>;
    default:
      return (
        <span dir="auto">
          <Words text={String(v)} />
        </span>
      );
  }
}

function Table({ f, hud, actions, t }: RendererProps) {
  const cols = f.columns as Col[];
  const [sort, setSort] = useState<Sort | undefined>(f.sort);
  const rows = sortRows(f.rows as Record<string, Cell>[], sort);
  const shownCols = hud ? cols.slice(0, 2) : cols;
  const { shown, more } = clip(rows, hud ? 5 : 500);
  // A row is known by its first cell, so sorting is seen as rows changing places.
  const keys = rowKeys(shown, (r) => String(r[cols[0]!.key] ?? ""));
  const fits = columnFits(shownCols.map((c) => ({ texts: shown.map((r) => cellText(c, r[c.key])), mark: c.type === "progress" || c.type === "check" })));
  const toggle = (key: string) =>
    setSort((s) => (s?.key !== key ? { key, dir: "asc" } : s.dir === "asc" ? { key, dir: "desc" } : undefined));
  return (
    <TableBox label={f.title || cols.map((c) => c.label).join(", ")} after={<More n={more} t={t} />}>
      <table className="wb-table">
        <thead>
          <tr>
            {shownCols.map((c) => (
              <th
                key={c.key}
                scope="col"
                className={`${headClass(c.label)}${c.align === "end" || c.type === "number" ? " is-end" : ""}`}
                aria-sort={sort?.key === c.key ? (sort.dir === "asc" ? "ascending" : "descending") : "none"}
              >
                {hud ? (
                  c.label
                ) : (
                  <button type="button" onClick={() => toggle(c.key)} title={t("blocks.table.sortBy", { name: c.label })}>
                    {c.label}
                    {sort?.key === c.key &&
                      (sort.dir === "asc" ? <ArrowUp size={14} aria-hidden /> : <ArrowDown size={14} aria-hidden />)}
                  </button>
                )}
              </th>
            ))}
          </tr>
        </thead>
        <Rows as="tbody" order={keys} fold={false}>
          {shown.map((r, i) => (
            <tr key={keys[i]} data-row={keys[i]}>
              {shownCols.map((c, ci) => (
                <td key={c.key} className={`${fitClass(fits[ci]!, cellText(c, r[c.key]))}${c.align === "end" || c.type === "number" ? " is-end" : ""}`} style={fitStyle(fits[ci]!)}>
                  <CellView col={c} v={r[c.key]} actions={actions} t={t} />
                </td>
              ))}
            </tr>
          ))}
        </Rows>
      </table>
    </TableBox>
  );
}

/** Editable grid: a cell commits on blur or Enter, so typing doesn't flood the host with updates. */
function NotesTable({ f, hud, edit, t }: RendererProps) {
  const columns = f.columns as string[];
  const rows = f.rows as string[][];
  const { shown, more } = clip(rows, hud ? 4 : 500);
  const fits = columnFits(columns.map((_, ci) => ({ texts: shown.map((r) => r[ci] ?? "") })));
  const commit = (ri: number, ci: number, value: string) => {
    if ((rows[ri]?.[ci] ?? "") === value) return; // unchanged: no edit, so the block isn't marked user-edited
    edit?.((l: any) => {
      const cur = l.rows as string[][];
      if (!cur[ri]) return {};
      const next = cur.map((r) => [...r]);
      while (next[ri].length < (l.columns as string[]).length) next[ri].push("");
      next[ri][ci] = value.replace(/\s*[\r\n]+\s*/g, " "); // a pasted line break is a space, as in any one-line field
      return { rows: next };
    });
  };
  return (
    <TableBox
      label={f.title || columns.join(", ")}
      after={
        <>
          <More n={more} t={t} />
          {rows.length === 0 && <p className="wb-empty">{t("blocks.empty.notes_table")}</p>}
          {edit && !hud && (
            <button
              type="button"
              className="wb-btn"
              onClick={() => edit((l: any) => ({ rows: [...l.rows, (l.columns as string[]).map(() => "")] }))}
            >
              <Plus size={14} aria-hidden />
              {t("blocks.table.addRow")}
            </button>
          )}
        </>
      }
    >
      <table className="wb-table wb-notes-table">
        <thead>
          <tr>
            {columns.map((c, i) => (
              <th key={i} scope="col" className={headClass(c)}>
                {c}
              </th>
            ))}
          </tr>
        </thead>
        <Rows as="tbody" order={shown.map((_, ri) => `${ri}`)} fold={false}>
          {shown.map((r, ri) => (
            <tr key={ri} data-row={ri}>
              {columns.map((c, ci) => (
                <td key={ci} className={fitClass(fits[ci]!, r[ci] ?? "")} style={fitStyle(fits[ci]!)}>
                  {edit && !hud ? (
                    // It wraps, so a long note is read whole; still one line of text: Enter saves it. The unseen copy
                    // gives the column the width that plain words would, which a field alone can't.
                    <div className="wb-cell">
                      <span className="wb-cell-size" aria-hidden>
                        <Words text={r[ci] ?? ""} />
                      </span>
                      <textarea
                        key={`${ci}:${r[ci] ?? ""}`}
                        rows={1}
                        dir="auto"
                        defaultValue={r[ci] ?? ""}
                        aria-label={`${c} ${ri + 1}`}
                        maxLength={2000}
                        onBlur={(e) => commit(ri, ci, e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
                          e.preventDefault();
                          e.currentTarget.blur();
                        }}
                      />
                    </div>
                  ) : (
                    <span dir="auto">
                      <Words text={r[ci] ?? ""} />
                    </span>
                  )}
                </td>
              ))}
            </tr>
          ))}
        </Rows>
      </table>
    </TableBox>
  );
}

export const tableRenderers: Record<string, Renderer> = { table: Table, notes_table: NotesTable };
