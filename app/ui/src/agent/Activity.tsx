import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { LogRow } from "@/bindings";
import { describeLog } from "./logWords";
import { Empty, Skeleton } from "./parts";

/**
 * What the agent did, in plain words (t6-26, G6). Routine steps (Whisper tools that never ask) wait
 * behind "Show every step"; asks, denials, browser steps and results always show.
 */
export function Activity({ rows }: { rows: LogRow[] | null }) {
  const { t, i18n } = useTranslation();
  const [every, setEvery] = useState(false);
  if (!rows) return <Skeleton />;
  if (rows.length === 0)
    return <Empty title={t("agent.activity.emptyTitle")} body={t("agent.activity.emptyBody")} />;
  const time = new Intl.DateTimeFormat(i18n.language, { hour: "numeric", minute: "2-digit" });
  const lines = rows.map((r) => ({ row: r, line: describeLog(r.text, t) }));
  const hidden = lines.filter((l) => l.line.routine).length;
  const shown = every ? lines : lines.filter((l) => !l.line.routine);
  return (
    <div className="agent-activity">
      {hidden > 0 && (
        <div className="agent-activity__bar">
          {!every && <p className="agent-activity__hidden">{t("agent.activity.hidden", { count: hidden })}</p>}
          <button
            type="button"
            className="agent-link"
            aria-pressed={every}
            onClick={() => setEvery((e) => !e)}
          >
            {t("agent.activity.showEvery")}
          </button>
        </div>
      )}
      {shown.length > 0 && (
        <ol className="agent-log">
          {shown.map(({ row, line }) => (
            <li key={row.id} className="agent-log__row" data-routine={line.routine || undefined}>
              <time dateTime={row.at} className="agent-log__time">
                {Number.isNaN(Date.parse(row.at)) ? "" : time.format(new Date(row.at))}
              </time>
              <span className="agent-log__text" dir="auto" data-tone={line.tone}>
                {line.text}
              </span>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
