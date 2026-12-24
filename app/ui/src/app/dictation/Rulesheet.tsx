import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ipc } from "@/ipc";
import { Button, Chip, EmptyState, TextArea } from "@/design/primitives";
import { modeHue } from "@/design/tokens";
import { LoadState } from "./LoadState";
import { errorText, unwrap, useLoad, type LoadHandle } from "./useLoad";
import { modeName } from "./logic";
import { PenTitle } from "./PenTitle";

// Unsaved edits per mode, for the whole session: they survive switching modes, pages and app
// tabs (the tab unmounts when you leave it, vf-42). Each keeps the rules it was written on, so a
// weekly rewrite meanwhile is caught as a conflict, not silently overwritten (vf-48).
const drafts = new Map<string, { text: string; base: string }>();

interface Props {
  modes: LoadHandle<string[]>;
  mode: string | null;
  onPick: (mode: string) => void;
}

type SaveStatus = "idle" | "saved" | { error: string };

/** Board 2: each mode's rulesheet, edited by hand and condensed weekly by the core. */
export function Rulesheet({ modes, mode, onPick }: Props) {
  const { t } = useTranslation();
  const list = modes.load.state === "ready" ? modes.load.data : [];
  return (
    <div className="ds-page">
      {mode ? (
        <Sheet key={mode} mode={mode} list={list} onPick={onPick} />
      ) : (
        <>
          <header className="ds-head">
            <div>
              <h1><PenTitle shape={2}>{t("dictationSettings.rulesheet.title")}</PenTitle></h1>
              <p>{t("dictationSettings.rulesheet.description")}</p>
            </div>
          </header>
          <LoadState load={modes.load} onRetry={modes.reload} />
          {modes.load.state === "ready" && (
            <section className="ds-card">
              <EmptyState title={t("dictationSettings.modes.empty")} body={t("dictationSettings.modes.emptyBody")} />
            </section>
          )}
        </>
      )}
    </div>
  );
}

function Sheet({ mode, list, onPick }: { mode: string; list: string[]; onPick: (m: string) => void }) {
  const { t } = useTranslation();
  const sheet = useLoad(() => ipc.settings.getRulesheet(mode), mode);
  const restored = drafts.get(mode);
  const [text, setText] = useState<string | null>(restored?.text ?? null);
  // The rules this edit started from: the compare-and-swap base. shortcut: the text itself, until
  // the core gives set_rulesheet a version or mtime.
  const [base, setBase] = useState<string | null>(restored?.base ?? null);
  const [status, setStatus] = useState<SaveStatus>("idle");
  const [askRevert, setAskRevert] = useState(false);
  const [saving, setSaving] = useState(false);
  // The rules as they are now on disk, when they changed under the user's edits (vf-43).
  const [conflict, setConflict] = useState<string | null>(null);
  const saved = sheet.load.state === "ready" ? sheet.load.data : null;
  const value = text ?? saved ?? "";
  const dirty = text !== null && text !== (base ?? saved);
  const startedFrom = base ?? saved;

  // A draft restored onto rules that changed since it was written: show the conflict at once (vf-48).
  useEffect(() => {
    if (saved !== null && base !== null && text !== null && saved !== base) setConflict(saved);
    // Only when the file is (re)loaded.
  }, [saved]);

  useEffect(() => {
    if (dirty && startedFrom !== null) drafts.set(mode, { text: value, base: startedFrom });
    else drafts.delete(mode);
  }, [dirty, mode, value, startedFrom]);

  // Compare-and-swap on the text: the weekly learn job may have rewritten the file since it was
  // read, so check before writing and let the user choose. shortcut: the core has no version or
  // mtime on set_rulesheet yet; a write landing between the check and the save still wins.
  const save = async (force: boolean) => {
    const mine = value;
    setSaving(true);
    setStatus("idle");
    try {
      if (!force) {
        const now = await unwrap(ipc.settings.getRulesheet(mode));
        if (now !== startedFrom) {
          setConflict(now);
          return;
        }
      }
      await unwrap(ipc.settings.setRulesheet(mode, mine));
      sheet.set(mine);
      setBase(null);
      // Typing during the save is kept: only clear the edit if it is still what was saved (vf-41).
      setText((cur) => (cur === mine ? null : cur));
      setConflict(null);
      setStatus("saved");
    } catch (err) {
      setStatus({ error: errorText(err) });
    } finally {
      setSaving(false);
    }
  };

  const takeNew = (latest: string) => {
    sheet.set(latest);
    setBase(null);
    setText(null);
    setConflict(null);
    setStatus("idle");
  };

  return (
    <>
      <header className="ds-head">
        <div>
          <h1><PenTitle shape={2}>{t("dictationSettings.rulesheet.title")}</PenTitle></h1>
          <p>{t("dictationSettings.rulesheet.description")}</p>
        </div>
        <div className="ds-head__actions">
          {dirty && <span className="ds-status">{t("dictationSettings.unsaved")}</span>}
          {status === "saved" && (
            <span className="ds-status" role="status">
              {t("dictationSettings.saved")}
            </span>
          )}
          <Button variant="ghost" disabled={!dirty || askRevert} onClick={() => setAskRevert(true)}>
            {t("dictationSettings.rulesheet.revert")}
          </Button>
          <Button
            variant="primary"
            disabled={!dirty || conflict !== null || sheet.load.state !== "ready"}
            loading={saving}
            onClick={() => void save(false)}
          >
            {t("dictationSettings.rulesheet.save")}
          </Button>
        </div>
      </header>
      <div className="ds-chips">
        {list.map((m) => (
          <Chip key={m} hue={modeHue(m)} pressed={m === mode} onClick={() => onPick(m)}>
            {modeName(m)}
          </Chip>
        ))}
      </div>
      {askRevert && (
        <div className="ds-callout" role="alert">
          <span>{t("dictationSettings.rulesheet.revertAsk")}</span>
          <span className="ds-inline">
            <Button size="sm" variant="ghost" onClick={() => setAskRevert(false)}>
              {t("dictationSettings.rulesheet.keepEditing")}
            </Button>
            <Button
              size="sm"
              variant="danger"
              onClick={() => {
                setAskRevert(false);
                // Reverting during a conflict goes to the rules as they are now, not the old base (vf-49).
                if (conflict !== null) takeNew(conflict);
                else {
                  setText(null);
                  setBase(null);
                  setStatus("idle");
                }
              }}
            >
              {t("dictationSettings.rulesheet.discard")}
            </Button>
          </span>
        </div>
      )}
      {conflict !== null && (
        <div className="ds-callout" role="alert">
          <span>{t("dictationSettings.rulesheet.conflict")}</span>
          <span className="ds-inline">
            <Button size="sm" variant="ghost" onClick={() => takeNew(conflict)}>
              {t("dictationSettings.rulesheet.useNew")}
            </Button>
            <Button size="sm" variant="primary" loading={saving} onClick={() => void save(true)}>
              {t("dictationSettings.rulesheet.keepMine")}
            </Button>
          </span>
        </div>
      )}
      <section className="ds-card">
        <div className="ds-card__head">
          <h2>{t("dictationSettings.rulesheet.cardTitle", { mode: modeName(mode) })}</h2>
          <span className="ds-spacer" />
          <span className="ds-meta">{t("dictationSettings.rulesheet.format")}</span>
        </div>
        <LoadState load={sheet.load} onRetry={sheet.reload} />
        {sheet.load.state === "ready" && (
          <div className="ds-pad ds-sheet">
            <TextArea
              aria-label={t("dictationSettings.rulesheet.cardTitle", { mode: modeName(mode) })}
              hint={t("dictationSettings.rulesheet.help")}
              error={typeof status === "object" ? t("dictationSettings.saveFailed", { error: status.error }) : undefined}
              rows={14}
              value={value}
              placeholder={t("dictationSettings.rulesheet.empty")}
              onChange={(e) => {
                setText(e.target.value);
                setStatus("idle");
              }}
            />
          </div>
        )}
      </section>
    </>
  );
}
