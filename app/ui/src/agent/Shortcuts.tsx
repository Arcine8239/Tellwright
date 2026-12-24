import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { Pencil, Plus, Trash2 } from "lucide-react";
import { commands, type Shortcut } from "@/bindings";
import { Empty, LoadError, Skeleton } from "./parts";

type Editing = { mode: "new" } | { mode: "edit"; name: string } | null;

/** The shortcuts editor: names the user says ("club") and the steps the agent follows. */
export function Shortcuts() {
  const { t } = useTranslation();
  const [rows, setRows] = useState<Shortcut[] | null>(null);
  const [editing, setEditing] = useState<Editing>(null);
  const [confirm, setConfirm] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loadFailed, setLoadFailed] = useState<string | null>(null);

  const load = useCallback(async () => {
    const r = await commands.agentShortcutsList().catch((e) => ({ status: "error" as const, error: String(e) }));
    // A failed load is shown as such with a retry, never as an empty list.
    setLoadFailed(r.status === "error" ? String(r.error) : null);
    if (r.status === "ok") setRows(Array.isArray(r.data) ? r.data : []);
  }, []);
  useEffect(() => {
    void load();
  }, [load]);

  const remove = async (name: string) => {
    // vc-hunt-L27: a binding that throws is said, never an unhandled rejection.
    const r = await commands.agentShortcutDelete(name).catch((e) => ({ status: "error" as const, error: String(e) }));
    setConfirm(null);
    if (r.status === "ok") {
      setError(null);
      await load();
    } else setError(t("agent.shortcuts.deleteFailed", { error: r.error }));
  };

  if (loadFailed)
    return <LoadError title={t("agent.load.shortcuts")} error={loadFailed} onRetry={() => void load()} />;
  if (!rows) return <Skeleton />;
  const current =
    editing?.mode === "edit"
      ? rows.find((r) => r.name === editing.name)
      : undefined;

  return (
    <div className="agent-shortcuts">
      <div className="agent-shortcuts__bar">
        <p className="agent-shortcuts__hint">{t("agent.shortcuts.hint")}</p>
        {!editing && (
          <button
            type="button"
            className="w-btn w-btn--secondary"
            onClick={() => setEditing({ mode: "new" })}
          >
            <Plus size={14} strokeWidth={2} aria-hidden />
            {t("agent.shortcuts.new")}
          </button>
        )}
      </div>

      {editing?.mode === "new" && (
        <ShortcutForm
          taken={rows.map((r) => r.name)}
          onCancel={() => setEditing(null)}
          onSaved={async () => {
            setEditing(null);
            await load();
          }}
        />
      )}

      {error && (
        <p className="agent-error" role="alert">
          {error}
        </p>
      )}

      {rows.length === 0 && !editing ? (
        <Empty
          title={t("agent.shortcuts.emptyTitle")}
          body={t("agent.shortcuts.emptyBody")}
        />
      ) : (
        <ul className="agent-list">
          {rows.map((s) =>
            editing?.mode === "edit" && editing.name === s.name ? (
              <li key={s.name}>
                <ShortcutForm
                  initial={current}
                  taken={[]}
                  onCancel={() => setEditing(null)}
                  onSaved={async () => {
                    setEditing(null);
                    await load();
                  }}
                />
              </li>
            ) : (
              <li key={s.name} className="agent-shortcut">
                <div className="agent-shortcut__text">
                  <span className="agent-shortcut__name">{s.name}</span>
                  <span className="agent-shortcut__steps">{s.steps}</span>
                </div>
                {confirm === s.name ? (
                  <div
                    className="agent-shortcut__confirm"
                    role="group"
                    aria-label={t("agent.shortcuts.confirm", { name: s.name })}
                  >
                    <span>
                      {t("agent.shortcuts.confirm", { name: s.name })}
                    </span>
                    <button
                      type="button"
                      className="w-btn w-btn--secondary"
                      onClick={() => setConfirm(null)}
                    >
                      {t("agent.shortcuts.cancel")}
                    </button>
                    <button
                      type="button"
                      className="w-btn w-btn--danger"
                      onClick={() => remove(s.name)}
                    >
                      {t("agent.shortcuts.delete")}
                    </button>
                  </div>
                ) : (
                  <div className="agent-shortcut__actions">
                    <button
                      type="button"
                      className="agent-icon-btn"
                      aria-label={t("agent.shortcuts.editNamed", {
                        name: s.name,
                      })}
                      title={t("agent.shortcuts.editNamed", { name: s.name })}
                      onClick={() => setEditing({ mode: "edit", name: s.name })}
                    >
                      <Pencil size={14} strokeWidth={1.75} aria-hidden />
                    </button>
                    <button
                      type="button"
                      className="agent-icon-btn"
                      aria-label={t("agent.shortcuts.deleteNamed", {
                        name: s.name,
                      })}
                      title={t("agent.shortcuts.deleteNamed", { name: s.name })}
                      onClick={() => setConfirm(s.name)}
                    >
                      <Trash2 size={14} strokeWidth={1.75} aria-hidden />
                    </button>
                  </div>
                )}
              </li>
            ),
          )}
        </ul>
      )}
    </div>
  );
}

function ShortcutForm({
  initial,
  taken,
  onCancel,
  onSaved,
}: {
  initial?: Shortcut;
  taken: string[];
  onCancel: () => void;
  onSaved: () => void;
}) {
  const { t } = useTranslation();
  const [name, setName] = useState(initial?.name ?? "");
  const [steps, setSteps] = useState(initial?.steps ?? "");
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const first = useRef<HTMLInputElement | HTMLTextAreaElement | null>(null);

  useEffect(() => {
    first.current?.focus();
  }, []);

  const clean = name.trim();
  const duplicate = taken.some((n) => n.toLowerCase() === clean.toLowerCase());
  const ready =
    clean.length > 0 && steps.trim().length > 0 && !duplicate && !saving;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    setSaving(true);
    // vc-hunt-L27: a binding that throws must not leave Save disabled for good.
    const r = await commands
      .agentShortcutSave(clean, steps.trim())
      .catch((e) => ({ status: "error" as const, error: String(e) }));
    setSaving(false);
    if (r.status === "ok") onSaved();
    else setError(t("agent.shortcuts.saveFailed", { error: r.error }));
  };

  return (
    <form
      className="agent-form"
      onSubmit={submit}
      onKeyDown={(e) => {
        if (e.key === "Escape") onCancel();
      }}
    >
      <label className="agent-field">
        <span className="agent-field__label">{t("agent.shortcuts.name")}</span>
        <input
          ref={initial ? undefined : (el) => void (first.current = el)}
          className="agent-input"
          value={name}
          disabled={!!initial}
          maxLength={60}
          placeholder={t("agent.shortcuts.namePlaceholder")}
          aria-invalid={duplicate || undefined}
          aria-describedby={duplicate ? "agent-shortcut-dup" : undefined}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      {duplicate && (
        <p id="agent-shortcut-dup" className="agent-error">
          {t("agent.shortcuts.duplicate", { name: clean })}
        </p>
      )}
      <label className="agent-field">
        <span className="agent-field__label">{t("agent.shortcuts.steps")}</span>
        <textarea
          ref={initial ? (el) => void (first.current = el) : undefined}
          className="agent-input agent-input--area"
          value={steps}
          rows={3}
          maxLength={2000}
          placeholder={t("agent.shortcuts.stepsPlaceholder")}
          onChange={(e) => setSteps(e.target.value)}
        />
      </label>
      {error && (
        <p className="agent-error" role="alert">
          {error}
        </p>
      )}
      <div className="agent-form__actions">
        <button type="button" className="w-btn w-btn--secondary" onClick={onCancel}>
          {t("agent.shortcuts.cancel")}
        </button>
        <button
          type="submit"
          className="w-btn w-btn--primary"
          disabled={!ready}
        >
          {t("agent.shortcuts.save")}
        </button>
      </div>
    </form>
  );
}
