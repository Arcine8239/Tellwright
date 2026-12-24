import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { Button, Spinner } from "@/design/primitives";
import { isMissingCommand } from "./optional";
import { errorText } from "./useLoad";

// runtime-2's docs_dir_get/set/open (planner #27). Called by name until its bindings merge; a
// "command not found" reply hides the card. shortcut: switch to commands.docsDir* once merged.
type DocsDir = { path: string; synced: boolean };
/**
 * Rulings vf-47/47b (runtime-2 87be329): the core copies each app-owned file the new folder lacks,
 * keeps the ones it already has, never deletes or overwrites, and refuses the change (folder
 * unchanged) if a mode's rules would arrive missing or empty. Paths are relative to the folder.
 */
type DocsDirSet = DocsDir & { copied?: string[]; kept?: string[] };
type State = { kind: "loading" } | { kind: "absent" } | { kind: "error"; error: string } | { kind: "ready"; dir: DocsDir };

/** Where Whisper keeps rulesheets, notes and meeting transcripts as Markdown. */
export function NotesFolder() {
  const { t } = useTranslation();
  const [state, setState] = useState<State>({ kind: "loading" });
  const [busy, setBusy] = useState(false);
  const [changeError, setChangeError] = useState<string | null>(null);
  // A picked folder waiting for the user's yes: the confirm names what moves and what stays.
  const [pending, setPending] = useState<string | null>(null);
  const [report, setReport] = useState<{ copied?: number; kept?: number; old: string } | null>(null);

  const load = useCallback(async () => {
    setState({ kind: "loading" });
    try {
      setState({ kind: "ready", dir: await invoke<DocsDir>("docs_dir_get") });
    } catch (err) {
      setState(isMissingCommand(err) ? { kind: "absent" } : { kind: "error", error: errorText(err) });
    }
  }, []);
  useEffect(() => {
    void load();
  }, [load]);

  if (state.kind === "absent") return null;

  const openFolder = async () => {
    setChangeError(null);
    try {
      await invoke("docs_dir_open");
    } catch (err) {
      setChangeError(t("dictationSettings.notes.openFailed", { error: errorText(err) }));
    }
  };

  const choose = async (current: string) => {
    setChangeError(null);
    setReport(null);
    let picked: string | string[] | null;
    try {
      picked = await pickFolder({ directory: true, multiple: false, defaultPath: current });
    } catch (err) {
      // A failed picker is not a cancel: say so (vf-49).
      setChangeError(t("dictationSettings.notes.pickFailed", { error: errorText(err) }));
      return;
    }
    if (typeof picked === "string" && picked && picked !== current) setPending(picked);
  };

  const confirm = async (path: string, old: string) => {
    setBusy(true);
    try {
      const r = await invoke<DocsDirSet>("docs_dir_set", { path });
      setState({ kind: "ready", dir: { path: r.path, synced: r.synced } });
      setReport({
        copied: Array.isArray(r.copied) ? r.copied.length : undefined,
        kept: Array.isArray(r.kept) ? r.kept.length : undefined,
        old,
      });
      setPending(null);
    } catch (err) {
      // Only the setting is unchanged: the core may have copied some files before refusing (vf-58).
      setChangeError(t("dictationSettings.notes.changeFailed", { error: errorText(err), old }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="ds-card" aria-labelledby="ds-notes">
      <div className="ds-card__head">
        <h2 id="ds-notes">{t("dictationSettings.notes.title")}</h2>
      </div>
      {state.kind === "loading" && (
        <p className="ds-inline ds-pad ds-status">
          <Spinner label={t("dictationSettings.loading")} />
          <span aria-hidden="true">{t("dictationSettings.loading")}</span>
        </p>
      )}
      {state.kind === "error" && (
        <div className="ds-inline ds-pad" role="alert">
          <p className="ds-error">{t("dictationSettings.notes.readFailed", { error: state.error })}</p>
          <Button size="sm" onClick={() => void load()}>
            {t("dictationSettings.retry")}
          </Button>
        </div>
      )}
      {state.kind === "ready" && (
        <>
          <div className="ds-row">
            <div className="ds-row__text">
              <strong className="ds-mono ds-path">{state.dir.path}</strong>
              <span>{t("dictationSettings.notes.help")}</span>
              <span>{t("dictationSettings.notes.changeNote")}</span>
            </div>
            <Button size="sm" onClick={() => void openFolder()}>
              {t("dictationSettings.notes.open")}
            </Button>
            <Button size="sm" disabled={pending !== null} onClick={() => void choose(state.dir.path)}>
              {t("dictationSettings.notes.change")}
            </Button>
          </div>
          {pending !== null && (
            <div className="ds-confirm ds-pad">
              <p>
                <strong className="ds-path">{t("dictationSettings.notes.confirmTitle", { path: pending })}</strong>
              </p>
              <p>{t("dictationSettings.notes.confirmRules")}</p>
              <p className="ds-path">{t("dictationSettings.notes.confirmNotes", { old: state.dir.path })}</p>
              <div className="ds-inline">
                <Button size="sm" variant="ghost" onClick={() => setPending(null)}>
                  {t("dictationSettings.notes.cancel")}
                </Button>
                <Button size="sm" variant="primary" loading={busy} onClick={() => void confirm(pending, state.dir.path)}>
                  {t("dictationSettings.notes.confirm")}
                </Button>
              </div>
            </div>
          )}
          {report && (
            <p className="ds-status ds-pad ds-path" role="status">
              {report.copied !== undefined && report.copied > 0 && (
                <>{t("dictationSettings.notes.copied", { count: report.copied })} </>
              )}
              {report.kept !== undefined && report.kept > 0 && (
                <>{t("dictationSettings.notes.kept", { count: report.kept })} </>
              )}
              {report.copied === 0 && !report.kept && <>{t("dictationSettings.notes.nothingToCopy")} </>}
              {t("dictationSettings.notes.oldStays", { old: report.old })}
            </p>
          )}
          {state.dir.synced && (
            <p className="ds-callout ds-callout--inset">
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M17.5 19a4.5 4.5 0 1 0-1.4-8.8A6 6 0 0 0 4.5 12.5 3.5 3.5 0 0 0 6 19z" />
              </svg>
              <span>{t("dictationSettings.notes.synced")}</span>
            </p>
          )}
          {changeError && (
            <p className="ds-error ds-pad" role="alert">
              {changeError}
            </p>
          )}
        </>
      )}
    </section>
  );
}
