import { useCallback, useEffect, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Pencil, Trash2 } from "lucide-react";
import { lessonDelete, lessonsList, lessonUpdate, type Lesson, type LessonText } from "./lessonsApi";
import { HOLE, Isolated } from "./Isolated";
import { Empty, LoadError, Skeleton } from "./parts";
import { shown } from "./text";

/** The core's limit for each field, in characters as it counts them. */
const MAX_FIELD = 200;

// A lesson is the agent's writing, after reading pages: no hidden or direction control is drawn, and each
// field is its own isolate with its own direction, so none can reorder the words beside it.
const Words = ({ text }: { text: string }) => (
  <bdi>
    <Isolated text={shown(text)} />
  </bdi>
);

function ShortcutIs({ name }: { name: string }) {
  const { t } = useTranslation();
  const [before, after = ""] = t("agent.lessons.shortcutIs", { name: HOLE }).split(HOLE);
  return (
    <>
      {before}
      <Words text={name} />
      {after}
    </>
  );
}

/** Every lesson, read again whenever `at` changes and on `reload`. With an empty `at`, nothing is read. */
export function useLessons(at: string) {
  const [rows, setRows] = useState<Lesson[]>([]);
  const [again, setAgain] = useState(0);
  useEffect(() => {
    if (!at) return;
    let live = true;
    void lessonsList().then((r) => {
      if (live && r.status === "ok" && Array.isArray(r.data)) setRows(r.data);
    });
    return () => {
      live = false;
    };
  }, [at, again]);
  const reload = useCallback(() => setAgain((n) => n + 1), []);
  return { rows, reload };
}

/** "Learned:" lines at the end of a job: what the agent wrote down at its walls, each with Undo. */
export function LearnedLines({ rows, reload }: { rows: Lesson[]; reload: () => void }) {
  const { t } = useTranslation();
  const [removed, setRemoved] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const undo = async (id: number) => {
    setError(null);
    const r = await lessonDelete(id);
    if (r.status === "ok") setRemoved(true);
    else setError(t("agent.lessons.deleteFailed", { error: r.error }));
    // Either way the list is read again: a lesson that was already gone leaves the page too.
    reload();
  };

  if (rows.length === 0 && !removed && !error) return null;
  return (
    <section className="aj-learned" aria-label={t("agent.lessons.learnedLabel")}>
      <ul>
        {rows.map((l) => (
          <li key={l.id} className="aj-learned__row">
            <div className="aj-learned__text">
              <p>
                {t("agent.lessons.learned")} <Words text={l.worked} />
              </p>
              <p className="aj-learned__why">
                <Words text={l.problem} /> · <Words text={l.cause} />
              </p>
            </div>
            <button
              type="button"
              className="agent-link"
              aria-label={t("agent.lessons.undoNamed", { name: shown(l.worked) })}
              onClick={() => void undo(l.id)}
            >
              {t("agent.lessons.undo")}
            </button>
          </li>
        ))}
      </ul>
      {removed && (
        <p className="aj-result__note" role="status">
          {t("agent.lessons.removed")}
        </p>
      )}
      {error && (
        <p className="agent-error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

/** The lines on a job's page. `at` changes when the job may have learned something more. */
export function JobLessons({ job, at }: { job: string; at: string }) {
  const { rows, reload } = useLessons(`${job}:${at}`);
  return <LearnedLines rows={rows.filter((l) => l.job === job)} reload={reload} />;
}

/** The Lessons tab: everything the agent learned, to read, edit and delete. */
export function Lessons() {
  const { t } = useTranslation();
  const [rows, setRows] = useState<Lesson[] | null>(null);
  const [editing, setEditing] = useState<number | null>(null);
  const [confirm, setConfirm] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loadFailed, setLoadFailed] = useState<string | null>(null);

  const load = useCallback(async () => {
    const r = await lessonsList();
    // A failed load is shown as such with a retry, never as an empty list.
    setLoadFailed(r.status === "ok" ? null : String(r.error));
    if (r.status === "ok") setRows(Array.isArray(r.data) ? r.data : []);
  }, []);
  useEffect(() => {
    void load();
  }, [load]);

  const remove = async (id: number) => {
    const r = await lessonDelete(id);
    setConfirm(null);
    setError(r.status === "ok" ? null : t("agent.lessons.deleteFailed", { error: r.error }));
    await load();
  };

  if (loadFailed) return <LoadError title={t("agent.lessons.loadFailed")} error={loadFailed} onRetry={() => void load()} />;
  if (!rows) return <Skeleton />;

  return (
    <div className="agent-lessons">
      <p className="agent-shortcuts__hint">{t("agent.lessons.hint")}</p>
      {error && (
        <p className="agent-error" role="alert">
          {error}
        </p>
      )}
      {rows.length === 0 ? (
        <Empty title={t("agent.lessons.emptyTitle")} body={t("agent.lessons.emptyBody")} />
      ) : (
        <ul className="agent-list">
          {rows.map((l) =>
            editing === l.id ? (
              <li key={l.id}>
                <LessonForm
                  lesson={l}
                  onCancel={() => setEditing(null)}
                  onSaved={async () => {
                    setEditing(null);
                    await load();
                  }}
                />
              </li>
            ) : (
              <li key={l.id} className="agent-shortcut agent-lesson">
                <div className="agent-shortcut__text">
                  {(l.site || l.shortcut) && (
                    <span className="agent-lesson__about">
                      {l.site && <Words text={l.site} />}
                      {l.site && l.shortcut && " · "}
                      {l.shortcut && <ShortcutIs name={l.shortcut} />}
                    </span>
                  )}
                  <span className="agent-shortcut__name">
                    <Words text={l.worked} />
                  </span>
                  <span className="agent-shortcut__steps">
                    <Words text={l.problem} /> · <Words text={l.cause} />
                  </span>
                </div>
                {confirm === l.id ? (
                  <div className="agent-shortcut__confirm" role="group" aria-label={t("agent.lessons.confirm")}>
                    <span>{t("agent.lessons.confirm")}</span>
                    <button type="button" className="w-btn w-btn--secondary" onClick={() => setConfirm(null)}>
                      {t("agent.lessons.cancel")}
                    </button>
                    <button type="button" className="w-btn w-btn--danger" onClick={() => void remove(l.id)}>
                      {t("agent.lessons.delete")}
                    </button>
                  </div>
                ) : (
                  <div className="agent-shortcut__actions">
                    <button
                      type="button"
                      className="agent-icon-btn"
                      aria-label={t("agent.lessons.editNamed", { name: shown(l.worked) })}
                      title={t("agent.lessons.editNamed", { name: shown(l.worked) })}
                      onClick={() => setEditing(l.id)}
                    >
                      <Pencil size={14} strokeWidth={1.75} aria-hidden />
                    </button>
                    <button
                      type="button"
                      className="agent-icon-btn"
                      aria-label={t("agent.lessons.deleteNamed", { name: shown(l.worked) })}
                      title={t("agent.lessons.deleteNamed", { name: shown(l.worked) })}
                      onClick={() => setConfirm(l.id)}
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

const FIELDS = ["problem", "cause", "worked", "site", "shortcut"] as const;
const OPTIONAL = new Set<string>(["site", "shortcut"]);

function LessonForm({ lesson, onCancel, onSaved }: { lesson: Lesson; onCancel: () => void; onSaved: () => void }) {
  const { t } = useTranslation();
  const [text, setText] = useState(() => Object.fromEntries(FIELDS.map((f) => [f, shown(lesson[f] ?? "")])) as Record<(typeof FIELDS)[number], string>);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const long = (f: (typeof FIELDS)[number]) => [...text[f].trim()].length > MAX_FIELD;
  const ready = !saving && FIELDS.every((f) => !long(f) && (OPTIONAL.has(f) || text[f].trim() !== ""));

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    setSaving(true);
    const value = (f: (typeof FIELDS)[number]) => text[f].trim();
    const next: LessonText = {
      site: value("site") || null,
      shortcut: value("shortcut") || null,
      problem: value("problem"),
      cause: value("cause"),
      worked: value("worked"),
    };
    const r = await lessonUpdate(lesson.id, next);
    setSaving(false);
    if (r.status === "ok") onSaved();
    else setError(t("agent.lessons.saveFailed", { error: r.error }));
  };

  return (
    <form
      className="agent-form"
      onSubmit={(e) => void submit(e)}
      onKeyDown={(e) => {
        if (e.key === "Escape") onCancel();
      }}
    >
      {FIELDS.map((f, i) => (
        <label key={f} className="agent-field">
          <span className="agent-field__label">{t(`agent.lessons.field.${f}`)}</span>
          <input
            autoFocus={i === 0}
            className="agent-input"
            dir="auto"
            value={text[f]}
            aria-invalid={long(f) || undefined}
            onChange={(e) => setText((all) => ({ ...all, [f]: e.target.value }))}
          />
          {long(f) && <span className="agent-error">{t("agent.lessons.tooLong", { max: MAX_FIELD })}</span>}
        </label>
      ))}
      {error && (
        <p className="agent-error" role="alert">
          {error}
        </p>
      )}
      <div className="agent-form__actions">
        <button type="button" className="w-btn w-btn--secondary" onClick={onCancel}>
          {t("agent.lessons.cancel")}
        </button>
        <button type="submit" className="w-btn w-btn--primary" disabled={!ready}>
          {t("agent.lessons.save")}
        </button>
      </div>
    </form>
  );
}
