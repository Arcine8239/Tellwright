import { forwardRef, useId } from "react";
import { useTranslation } from "react-i18next";
import { Button, Signature } from "../../design/primitives";
import { fmtBytes } from "../../blocks/logic";
import "./chat.css";

export type SavePhase = "ask" | "saving" | "saved" | "failed";

export interface SaveCardProps {
  kind: "csv" | "note";
  /** Where the file will be written: the real path from core, after the user chose it in the native dialog. */
  path: string;
  rows: number;
  columns: number;
  /** The size of exactly what core will write. */
  bytes: number;
  /** CSV only: cells core will prefix with an apostrophe so a spreadsheet does not run them. */
  formulaCells?: number;
  /** A file with this name is already there. */
  replaces?: boolean;
  /** d319: core says the folder syncs to the cloud, so what is written there gets uploaded. */
  synced?: boolean;
  phase: SavePhase;
  /** Why it failed, in words (phase "failed"). */
  error?: string;
  onAllow: () => void;
  onCancel: () => void;
  /** Opens the folder. Without it there is no Show in folder button. */
  onShow?: () => void;
  onDone: () => void;
}

// d242: each folder and file name is its own isolate (<bdi>), so a right-to-left name, or a hidden
// direction override in one, can't move the names, numbers or separators beside it.
const SavePath = ({ path }: { path: string }) => (
  <span className="cs-path" dir="ltr">
    {path.split(/([\\/])/).map((part, i) => (i % 2 || !part ? part : <bdi key={i}>{part}</bdi>))}
  </span>
);

/**
 * The exact card for Save as CSV and Save as note. It only renders: core opened the dialog, chose
 * nothing for the user, re-derived the content from the stored answer and sent the numbers shown
 * here. Allow is the user's click and is used once. The path is left-to-right and each name in it is
 * isolated, so a right-to-left name can't reorder what the user is approving, like every approval card.
 * It takes no focus on its own; the page moves focus here when the user's click opened it.
 */
export const SaveCard = forwardRef<HTMLDivElement, SaveCardProps>(function SaveCard(
  { kind, path, rows, columns, bytes, formulaCells = 0, replaces, synced, phase, error, onAllow, onCancel, onShow, onDone },
  ref,
) {
  const { t } = useTranslation();
  const titleId = useId();
  const saving = phase === "saving";
  const contents = t("agent.chat.save.contents", {
    rows: t("agent.chat.table.rows", { count: rows }),
    columns: t("agent.chat.table.columns", { count: columns }),
  });

  return (
    <div ref={ref} role="group" tabIndex={-1} aria-labelledby={titleId} className="cs" data-phase={phase}>
      <h3 id={titleId} className="cs-title">
        {t(kind === "csv" ? "agent.chat.save.csvTitle" : "agent.chat.save.noteTitle")}
      </h3>

      {phase === "saved" ? (
        <>
          {/* "saved" is the core's own yes. */}
          <Signature label={t("agent.requests.approved")} />
          <p role="status" className="cs-saved">
            {t("agent.chat.save.savedTo")}{" "}
            <SavePath path={path} />
          </p>
          <div className="cs-actions">
            {onShow && (
              <Button size="sm" variant="secondary" onClick={onShow}>
                {t("agent.chat.save.showInFolder")}
              </Button>
            )}
            <Button size="sm" variant="primary" onClick={onDone}>
              {t("agent.chat.save.done")}
            </Button>
          </div>
        </>
      ) : (
        <>
          {/* Every ask says why it asks, without a click. */}
          <p className="cs-note cs-why">{t("agent.rules.save_file")}</p>
          <dl className="cs-fields">
            <dt>{t("agent.chat.save.where")}</dt>
            <dd>
              <SavePath path={path} />
            </dd>
            <dt>{t("agent.chat.save.contentsLabel")}</dt>
            <dd>{contents}</dd>
            <dt>{t("agent.chat.save.size")}</dt>
            <dd>{t("agent.chat.save.about", { size: fmtBytes(bytes) })}</dd>
          </dl>
          <p className={synced ? "cs-warn" : "cs-note"}>{t(synced ? "agent.chat.save.synced" : "agent.chat.save.stays")}</p>
          {kind === "csv" && formulaCells > 0 && (
            <p className="cs-warn">{t("agent.chat.save.formula", { count: formulaCells })}</p>
          )}
          {replaces && <p className="cs-warn">{t("agent.chat.save.replaces")}</p>}
          {phase === "failed" && error && (
            <p role="alert" className="cs-error">
              {error}
            </p>
          )}
          {phase === "failed" ? (
            // The yes is used up and the core has closed the request: there is nothing to retry here.
            // Save on the table again opens a new card, so each write keeps its own yes (d233).
            <>
              <p className="cs-note">{t("agent.chat.save.again")}</p>
              <div className="cs-actions">
                <Button size="sm" variant="secondary" onClick={onDone}>
                  {t("agent.chat.save.close")}
                </Button>
              </div>
            </>
          ) : (
            <div className="cs-actions">
              <Button size="sm" variant="secondary" disabled={saving} onClick={onCancel}>
                {t("agent.chat.save.cancel")}
              </Button>
              <Button size="sm" variant="primary" loading={saving} onClick={onAllow}>
                {saving ? t("agent.chat.save.saving") : t(kind === "csv" ? "agent.chat.save.saveFile" : "agent.chat.save.saveNote")}
              </Button>
            </div>
          )}
        </>
      )}
    </div>
  );
});
