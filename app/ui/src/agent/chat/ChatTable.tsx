import { useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowDown, ArrowUp, Check, Copy } from "lucide-react";
import { Button } from "../../design/primitives";
import { sortRows } from "../../blocks/logic";
import { columnIsNumeric, numericValue, toTsvGuarded, type PipeTable } from "./pipeTable";
import "./chat.css";

/** The app's click-to-copy path (the same call the settings fields use). Nothing is kept. */
const copyToClipboard = (text: string) => navigator.clipboard.writeText(text);

const COPIED_MS = 2000;
const NOTE_MS = 6000;
const DRAW_LIMIT = 200;

export interface ChatTableProps {
  table: PipeTable;
  /** Writes the clipboard. Defaults to the app's own click-to-copy call. */
  copyText?: (text: string) => Promise<void>;
  /** True while a dictation paste or restore is in flight: a click then copies nothing (d240). */
  copyBlocked?: boolean;
  /** The host page can save: each opens its own exact card there. Without them there is no Save button.
   *  `order` is the data rows as sorted on screen (their numbers in the answer), absent when unsorted. */
  onSaveCsv?: (order?: number[]) => void;
  onSaveNote?: (order?: number[]) => void;
  /** Rows drawn before "Show all"; Copy and Save always take every row. */
  renderLimit?: number;
}

type Sort = { col: number; dir: "asc" | "desc" } | undefined;

/** The table in an agent answer: sortable, with Copy, and Save when the page can. */
export function ChatTable({ table, copyText = copyToClipboard, copyBlocked, onSaveCsv, onSaveNote, renderLimit = DRAW_LIMIT }: ChatTableProps) {
  const { t } = useTranslation();
  const { headers, align, rows } = table;
  const [sort, setSort] = useState<Sort>(undefined);
  const [showAll, setShowAll] = useState(false);
  const [everSorted, setEverSorted] = useState(false);
  const [copied, setCopied] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);
  const [guarded, setGuarded] = useState(0);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const noteTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const hintId = useId();
  useEffect(
    () => () => {
      clearTimeout(timer.current);
      clearTimeout(noteTimer.current);
    },
    [],
  );

  const numeric = useMemo(() => headers.map((_, c) => columnIsNumeric(rows, c)), [headers, rows]);

  // Sort on the same sorter the dashboard's table uses: numbers by value, text by the user's locale
  // (numbers inside text in order), empty cells last either way. The rows keep their position as __i.
  const order = useMemo(() => {
    const keyed = rows.map((r, i) => {
      const o: Record<string, string | number> = { __i: i };
      headers.forEach((_, c) => {
        const v = r[c] ?? "";
        o[`c${c}`] = numeric[c] && v !== "" ? (numericValue(v) as number) : v;
      });
      return o;
    });
    const sorted = sortRows(keyed, sort ? { key: `c${sort.col}`, dir: sort.dir } : undefined);
    return sorted.map((o) => o.__i as number);
  }, [rows, headers, numeric, sort]);
  const ordered = useMemo(() => order.map((i) => rows[i]), [order, rows]);

  const drawn = showAll ? ordered : ordered.slice(0, renderLimit);
  const toggle = (col: number) => {
    setEverSorted(true);
    setSort((s) => (s?.col !== col ? { col, dir: "asc" } : s.dir === "asc" ? { col, dir: "desc" } : undefined));
  };

  // "Original order." is only said after a sort was undone; a table nobody sorted says nothing.
  const sortStatus = sort
    ? t("agent.chat.table.sortedBy", {
        column: headers[sort.col],
        dir: t(`agent.chat.table.dir${numeric[sort.col] ? "Num" : "Text"}${sort.dir === "asc" ? "Asc" : "Desc"}`),
      })
    : everSorted
      ? t("agent.chat.table.original")
      : "";

  const copy = async () => {
    if (copyBlocked) return;
    clearTimeout(timer.current);
    clearTimeout(noteTimer.current);
    try {
      // Every cell a spreadsheet would run is guarded by the one rule Save uses; the note says so only then.
      const out = toTsvGuarded(headers, ordered);
      await copyText(out.text);
      setCopyFailed(false);
      setCopied(true);
      setGuarded(out.guarded);
      timer.current = setTimeout(() => setCopied(false), COPIED_MS);
      noteTimer.current = setTimeout(() => setGuarded(0), NOTE_MS);
    } catch {
      setCopied(false);
      setCopyFailed(true);
    }
  };

  const endAligned = (c: number) => align[c] === "end" || (align[c] === null && numeric[c]);
  const cls = (c: number) => (endAligned(c) ? "is-end" : align[c] === "center" ? "is-center" : "");

  return (
    <div className="ct">
      <div className="ct-bar">
        <p className="ct-count">
          {t("agent.chat.table.rows", { count: rows.length })} · {t("agent.chat.table.columns", { count: headers.length })}
        </p>
        <div className="ct-actions">
          <Button
            size="sm"
            variant="secondary"
            icon={copied ? <Check size={14} aria-hidden /> : <Copy size={14} aria-hidden />}
            aria-disabled={copyBlocked || undefined}
            aria-describedby={copyBlocked ? hintId : undefined}
            onClick={copy}
          >
            {copied ? t("agent.chat.table.copied") : t("agent.chat.table.copy")}
          </Button>
          {copyBlocked && (
            <span id={hintId} className="sr-only">
              {t("agent.chat.table.copyBlocked")}
            </span>
          )}
          {onSaveCsv && (
            <Button size="sm" variant="secondary" onClick={() => onSaveCsv(sort && order)}>
              {t("agent.chat.table.saveCsv")}
            </Button>
          )}
          {onSaveNote && (
            <Button size="sm" variant="secondary" onClick={() => onSaveNote(sort && order)}>
              {t("agent.chat.table.saveNote")}
            </Button>
          )}
        </div>
      </div>
      <div
        className="ct-scroll"
        role="region"
        tabIndex={0}
        aria-label={t("agent.chat.table.region", { name: headers[0] ?? "", count: rows.length })}
      >
        <table className="ct-table">
          <thead>
            <tr>
              {headers.map((h, c) => (
                <th
                  key={c}
                  scope="col"
                  className={cls(c)}
                  aria-sort={sort?.col === c ? (sort.dir === "asc" ? "ascending" : "descending") : "none"}
                >
                  <button type="button" onClick={() => toggle(c)} title={t("agent.chat.table.sortBy", { name: h })}>
                    {h}
                    {sort?.col === c && (sort.dir === "asc" ? <ArrowUp size={12} aria-hidden /> : <ArrowDown size={12} aria-hidden />)}
                  </button>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {drawn.map((r, i) => (
              <tr key={i}>
                {headers.map((_, c) => (
                  <td key={c} className={cls(c)}>
                    {r[c] === "" ? (
                      <>
                        <span className="ct-empty" aria-hidden="true">
                          {"–"}
                        </span>
                        <span className="sr-only">{t("agent.chat.table.empty")}</span>
                      </>
                    ) : (
                      r[c]
                    )}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {!showAll && ordered.length > drawn.length && (
        <Button size="sm" variant="ghost" className="ct-more" onClick={() => setShowAll(true)}>
          {t("agent.chat.table.showAll", { count: ordered.length })}
        </Button>
      )}
      <p className="ct-status" role="status" data-role="sort-status">
        {sortStatus}
      </p>
      <p className="sr-only" role="status">
        {copied ? t("agent.chat.table.copiedRows", { count: rows.length }) : ""}
      </p>
      {guarded > 0 && (
        <p className="ct-note" role="status">
          {t("agent.chat.table.guarded", { count: guarded })}
        </p>
      )}
      {copyFailed && (
        <p className="ct-error" role="alert">
          {t("agent.chat.table.copyFailed")}
        </p>
      )}
    </div>
  );
}
