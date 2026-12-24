import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { ipc } from "@/ipc";
import type { ModeRow } from "@/bindings";
import { Button, EmptyState, ModeChip, TextField } from "@/design/primitives";
import { LoadState } from "./LoadState";
import { addRule, inMatchOrder, removeRule, withPriorities, modeName } from "./logic";
import { errorText, unwrap, useLoad } from "./useLoad";
import { PenTitle } from "./PenTitle";

const EMPTY = { exe: "", title: "", mode: "" };
const ruleKey = (r: ModeRow) => [r.exe, r.title_contains, r.mode].map((v) => v.toLowerCase()).join("\u0000");

/** Board 3: which mode Whisper picks for the app (and window title) in front. First match wins. */
export function Apps({ modes }: { modes: string[] }) {
  const { t } = useTranslation();
  const table = useLoad(() => ipc.settings.getModeTable(), "mode-table");
  const rows = useMemo(() => (table.load.state === "ready" ? inMatchOrder(table.load.data) : []), [table.load]);
  const [form, setForm] = useState(EMPTY);
  const [invalid, setInvalid] = useState<{ target?: boolean; mode?: boolean }>({});
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The rule waiting for "Confirm remove", by its content, not its row: rows move when rules are
  // added or reloaded, and the confirm must never land on a different rule (vf-54).
  const [confirming, setConfirming] = useState<string | null>(null);
  const appRef = useRef<HTMLInputElement>(null);
  const modeRef = useRef<HTMLInputElement>(null);
  // vb-t6-46-focus-L1: the button that was pressed leaves the page when its rule goes, so focus is
  // handed on once the save has settled: to the Remove now at that row's place, or the one before when
  // the last went, or the add-rule field when none is left. A failed save leaves the rule, and focus
  // returns to its Remove.
  const card = useRef<HTMLElement>(null);
  const refocus = useRef<number | null>(null);
  const [settled, setSettled] = useState(0);
  useEffect(() => {
    const at = refocus.current;
    if (at === null) return;
    refocus.current = null;
    const removes = card.current?.querySelectorAll<HTMLElement>("[data-remove-rule]") ?? [];
    (removes[Math.min(at, removes.length - 1)] ?? appRef.current)?.focus();
  }, [settled]);

  // Edits need the table loaded: saving onto an empty copy would wipe every rule (vf-40).
  const ready = table.load.state === "ready";

  // Every change re-reads the table and applies itself to that, so a rule the core or another
  // window added meanwhile is kept; priorities are written from the order shown.
  const save = async (change: (latest: ModeRow[]) => ModeRow[]) => {
    setSaving(true);
    setError(null);
    try {
      const latest = inMatchOrder(await unwrap(ipc.settings.getModeTable()));
      const out = withPriorities(change(latest));
      await unwrap(ipc.settings.setModeTable(out));
      table.set(out);
      return true;
    } catch (err) {
      setError(t("dictationSettings.saveFailed", { error: errorText(err) }));
      return false;
    } finally {
      setSaving(false);
    }
  };

  const add = async (e?: FormEvent) => {
    e?.preventDefault();
    const row = { exe: form.exe.trim(), title_contains: form.title.trim(), mode: form.mode.trim(), priority: 0 };
    const bad = { target: !row.exe && !row.title_contains, mode: !row.mode };
    setInvalid(bad);
    if (bad.target) return appRef.current?.focus();
    if (bad.mode) return modeRef.current?.focus();
    if (!ready) return;
    if (await save((latest) => addRule(latest, row))) setForm(EMPTY);
  };

  return (
    <div className="ds-page">
      <header className="ds-head">
        <div>
          <h1><PenTitle shape={1}>{t("dictationSettings.apps.title")}</PenTitle></h1>
          <p>{t("dictationSettings.apps.description")}</p>
        </div>
        <Button variant="primary" disabled={!ready} onClick={() => appRef.current?.focus()}>
          {t("dictationSettings.apps.addRule")}
        </Button>
      </header>
      {error && (
        <p className="ds-error" role="alert">
          {error}
        </p>
      )}
      <section ref={card} className="ds-card">
        <LoadState load={table.load} onRetry={table.reload} />
        {table.load.state === "ready" && rows.length === 0 && (
          <EmptyState title={t("dictationSettings.apps.empty")} body={t("dictationSettings.apps.emptyBody")} />
        )}
        {rows.length > 0 && (
          <div className="ds-table-wrap">
            <table className="ds-table" aria-label={t("dictationSettings.apps.tableLabel")}>
              <thead>
                <tr>
                  <th scope="col">{t("dictationSettings.apps.exe")}</th>
                  <th scope="col">{t("dictationSettings.apps.title_contains")}</th>
                  <th scope="col">{t("dictationSettings.apps.mode")}</th>
                  <th scope="col">{t("dictationSettings.apps.order")}</th>
                  <th scope="col">
                    <span className="ds-sr">{t("dictationSettings.apps.actions")}</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {rows.map((r, i) => (
                  <tr key={`${r.exe}|${r.title_contains}|${i}`}>
                    <td className="ds-mono">{r.exe || <span className="ds-soft">{t("dictationSettings.apps.any")}</span>}</td>
                    <td>{r.title_contains || <span className="ds-soft">{t("dictationSettings.apps.any")}</span>}</td>
                    <td>
                      <ModeChip mode={modeName(r.mode)} />
                    </td>
                    <td>{i + 1}</td>
                    <td>
                      {confirming === ruleKey(r) ? (
                        <span className="ds-inline">
                          <Button variant="ghost" size="sm" onClick={() => setConfirming(null)}>
                            {t("dictationSettings.apps.keep")}
                          </Button>
                          <Button
                            variant="danger"
                            size="sm"
                            disabled={saving || !ready}
                            label={t("dictationSettings.apps.confirmRemoveRow", { app: r.exe || r.title_contains })}
                            onClick={() => {
                              setConfirming(null);
                              // Re-checked against the table as it is now: gone already = nothing to do.
                              void save((latest) => (latest.some((x) => ruleKey(x) === ruleKey(r)) ? removeRule(latest, r) : latest)).then(() => {
                                refocus.current = i;
                                setSettled((n) => n + 1);
                              });
                            }}
                          >
                            {t("dictationSettings.apps.confirmRemove")}
                          </Button>
                        </span>
                      ) : (
                        <Button
                          variant="ghost"
                          size="sm"
                          data-remove-rule=""
                          disabled={saving || !ready}
                          label={t("dictationSettings.apps.removeRow", { app: r.exe || r.title_contains })}
                          onClick={() => setConfirming(ruleKey(r))}
                        >
                          {t("dictationSettings.apps.remove")}
                        </Button>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
      <section className="ds-card" aria-labelledby="ds-new-rule">
        <div className="ds-card__head">
          <h2 id="ds-new-rule">{t("dictationSettings.apps.newRule")}</h2>
        </div>
        {!ready && <p className="ds-status ds-pad">{t("dictationSettings.apps.waitForTable")}</p>}
        <form className="ds-pad ds-new-rule" onSubmit={add} noValidate>
          <TextField
            ref={appRef}
            label={t("dictationSettings.apps.exe")}
            placeholder={t("dictationSettings.apps.exePlaceholder")}
            error={invalid.target ? t("dictationSettings.apps.needTarget") : undefined}
            value={form.exe}
            onChange={(e) => setForm({ ...form, exe: e.target.value })}
          />
          <TextField
            label={t("dictationSettings.apps.title_contains")}
            placeholder={t("dictationSettings.apps.any")}
            value={form.title}
            onChange={(e) => setForm({ ...form, title: e.target.value })}
          />
          <TextField
            ref={modeRef}
            role="combobox"
            list="ds-mode-names"
            label={t("dictationSettings.apps.mode")}
            placeholder={t("dictationSettings.apps.modePlaceholder")}
            hint={t("dictationSettings.apps.modeHint")}
            error={invalid.mode ? t("dictationSettings.apps.needMode") : undefined}
            value={form.mode}
            onChange={(e) => setForm({ ...form, mode: e.target.value })}
          />
          <Button type="submit" loading={saving} disabled={!ready}>
            {t("dictationSettings.apps.add")}
          </Button>
        </form>
        <datalist id="ds-mode-names">
          {modes.map((m) => (
            <option key={m} value={m} />
          ))}
        </datalist>
      </section>
    </div>
  );
}
