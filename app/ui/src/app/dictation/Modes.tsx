import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ipc } from "@/ipc";
import type { CommentRow } from "@/bindings";
import { PenLine } from "lucide-react";
import { Button, ModeChip, Tile } from "@/design/primitives";
import { LoadState } from "./LoadState";
import { modeName, modeTile, ruleCount } from "./logic";
import { errorText, unwrap, useLoad, type LoadHandle } from "./useLoad";
import { PenTitle } from "./PenTitle";

/** What each mode that comes with the app writes; a mode of the user's own has the last one. */
const ABOUT: Record<string, string> = { basic: "basic", email: "email", "chill message": "chillMessage", "AI prompt": "aiPrompt", notes: "notes" };

interface Props {
  modes: LoadHandle<string[]>;
  mode: string | null;
  onPick: (mode: string) => void;
  onOpenRulesheet: () => void;
}

/** One mode's page: its comment bank and the way to its rules. */
export function Modes({ modes, mode, onOpenRulesheet }: Props) {
  const { t } = useTranslation();

  return (
    <div className="ds-page">
      <header className="ds-head">
        {mode && (
          <Tile area={modeTile(modes.load.state === "ready" ? modes.load.data.indexOf(mode) : 0)} className="ds-head__tile">
            <PenLine />
          </Tile>
        )}
        <div>
          <h1><PenTitle shape={1}>{mode ? modeName(mode) : t("dictationSettings.modes.title")}</PenTitle></h1>
          <p>{t(mode ? `dictationSettings.modes.about.${ABOUT[mode] ?? "own"}` : "dictationSettings.modes.description")}</p>
        </div>
      </header>
      <LoadState load={modes.load} onRetry={modes.reload} />
      {mode && (
        <>
          <CommentBank key={`c-${mode}`} mode={mode} />
          <RulesLink key={`r-${mode}`} mode={mode} onOpen={onOpenRulesheet} />
        </>
      )}
    </div>
  );
}

function CommentBank({ mode }: { mode: string }) {
  const { t, i18n } = useTranslation();
  const comments = useLoad(() => ipc.settings.getComments(mode), mode);
  const [confirming, setConfirming] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  // vb-t6-46-focus-L1: the pressed button leaves the page when its comment goes, so focus is handed on:
  // to the Delete now at that place, or the one before when the last went, or the bank's heading when
  // none is left. A failed delete leaves the comment, and focus is back on its Delete.
  const card = useRef<HTMLElement>(null);
  const refocus = useRef<number | null>(null);
  const [settled, setSettled] = useState(0);
  useEffect(() => {
    const at = refocus.current;
    if (at === null) return;
    refocus.current = null;
    const deletes = card.current?.querySelectorAll<HTMLElement>("[data-delete-comment]") ?? [];
    (deletes[Math.min(at, deletes.length - 1)] ?? card.current?.querySelector<HTMLElement>("h2"))?.focus();
  }, [settled]);

  const remove = async (c: CommentRow, at: number) => {
    setError(null);
    try {
      await unwrap(ipc.settings.deleteComment(mode, c.id));
      if (comments.load.state === "ready") comments.set(comments.load.data.filter((x) => x.id !== c.id));
    } catch (err) {
      setError(t("dictationSettings.comments.deleteFailed", { error: errorText(err) }));
    }
    setConfirming(null);
    refocus.current = at;
    setSettled((n) => n + 1);
  };

  const when = (at: string) => {
    const d = new Date(at);
    return Number.isNaN(d.getTime())
      ? at
      : d.toLocaleString(i18n.language, { weekday: "short", hour: "numeric", minute: "2-digit", day: "numeric", month: "short" });
  };

  return (
    <section ref={card} className="ds-card" aria-labelledby={`bank-${mode}`}>
      <div className="ds-card__head">
        <ModeChip mode={modeName(mode)} />
        <h2 id={`bank-${mode}`} tabIndex={-1}>
          {t("dictationSettings.comments.title")}
        </h2>
        <span className="ds-spacer" />
        <span className="ds-meta">{t("dictationSettings.comments.condenses")}</span>
      </div>
      <LoadState load={comments.load} onRetry={comments.reload} />
      {error && (
        <p className="ds-error ds-pad" role="alert">
          {error}
        </p>
      )}
      {comments.load.state === "ready" && comments.load.data.length === 0 && (
        <p className="ds-status ds-pad">{t("dictationSettings.comments.empty")}</p>
      )}
      {comments.load.state === "ready" && comments.load.data.length > 0 && (
        <ul className="ds-rows">
          {comments.load.data.map((c, at) => (
            <li key={c.id} className="ds-comment">
              <q>{c.text}</q>
              <span className="ds-comment__actions">
                {confirming === c.id ? (
                  <>
                    <Button variant="ghost" size="sm" onClick={() => setConfirming(null)}>
                      {t("dictationSettings.comments.keep")}
                    </Button>
                    <Button variant="danger" size="sm" onClick={() => remove(c, at)}>
                      {t("dictationSettings.comments.confirmDelete")}
                    </Button>
                  </>
                ) : (
                  <Button variant="ghost" size="sm" data-delete-comment="" onClick={() => setConfirming(c.id)}>
                    {t("dictationSettings.comments.delete")}
                  </Button>
                )}
              </span>
              <span className="ds-meta">
                <time dateTime={c.at}>{when(c.at)}</time>
              </span>
              <span className="ds-comment__draft">{t("dictationSettings.comments.onDraft", { draft: c.draft })}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** The mode's rule count, and the way to its rulesheet. */
function RulesLink({ mode, onOpen }: { mode: string; onOpen: () => void }) {
  const { t } = useTranslation();
  const sheet = useLoad(() => ipc.settings.getRulesheet(mode), mode);
  const count = sheet.load.state === "ready" ? ruleCount(sheet.load.data) : null;
  return (
    <section className="ds-card">
      <div className="ds-row">
        <div className="ds-row__text">
          <strong>{t("dictationSettings.rulesheet.cardTitle", { mode: modeName(mode) })}</strong>
          {sheet.load.state !== "error" && (
            <span>
              {count === null ? t("dictationSettings.loading") : t("dictationSettings.rulesheet.count", { count })}
            </span>
          )}
        </div>
        <Button size="sm" onClick={onOpen}>
          {t("dictationSettings.rulesheet.open")}
        </Button>
      </div>
      {sheet.load.state === "error" && <LoadState load={sheet.load} onRetry={sheet.reload} />}
    </section>
  );
}
