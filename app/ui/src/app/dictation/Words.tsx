import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Check, Pencil, Pin, PinOff, Trash2, X } from "lucide-react";
import { events } from "@/bindings";
import { Button, Chip, EmptyState, Segmented, Spinner, Switch, TextField } from "@/design/primitives";
import { LoadState } from "./LoadState";
import { MoreMenu } from "./MoreMenu";
import { say, SuggestedWordActions, WordsAnnouncer } from "./SuggestedWordActions";
import type { Load } from "./useLoad";
import { appLocale } from "@/lib/utils/appLocale";
import {
  checkForm,
  editedHeard,
  inView,
  liveForms,
  parseHeard,
  tidy,
  waitingForms,
  wordsApi,
  wordsError,
  type Learning,
  type Problem,
  type View,
  type WordRow,
} from "./lexicon";
import { PenTitle } from "./PenTitle";

const VIEWS: View[] = ["active", "waiting", "removed"];
const bySpelling = (a: WordRow, b: WordRow) => a.text.localeCompare(b.text, undefined, { sensitivity: "base" });

/**
 * Dictation › Your words (t10 W7): the names and terms Whisper hears and spells the user's way.
 * "In use" replaces and biases now; "To review" is what was learned from draft fixes and waits for
 * Keep; "Never learn" stays so the same fix doesn't teach it again.
 */
export function Words() {
  const { t } = useTranslation();
  const [load, setLoad] = useState<Load<WordRow[]>>({ state: "loading" });
  const [nonce, setNonce] = useState(0);
  // cl-audit-W1: a read that fails says so; the switch is drawn only from what was read.
  const [learning, setLearning] = useState<Load<Learning>>({ state: "loading" });
  // d261 (vc-d254-M1): the after-typing switch and its copy show only when the core says the reader is
  // built. Hidden until it says so, and when it can't be asked: nothing here promises what can't run.
  const [readerBuilt, setReaderBuilt] = useState(false);
  useEffect(() => {
    let live = true;
    wordsApi.afterPasteReader().then(
      (built) => live && setReaderBuilt(built === true),
      () => live && setReaderBuilt(false),
    );
    return () => {
      live = false;
    };
  }, []);
  const [learnNonce, setLearnNonce] = useState(0);
  const [refocusEdit, setRefocusEdit] = useState<number | null>(null);
  const tableRef = useRef<HTMLTableElement>(null);
  const cardRef = useRef<HTMLElement>(null);
  /** The control a change started from, so focus isn't left on the page when it ends (cl-audit-W2). */
  const from = useRef<Element | null>(null);
  const [view, setView] = useState<View>("active");
  const [query, setQuery] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<number | null>(null);
  const [editing, setEditing] = useState<number | null>(null);
  const [confirming, setConfirming] = useState<number | null>(null);
  const spellingRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    let live = true;
    setLoad({ state: "loading" });
    wordsApi.list().then(
      (data) => live && setLoad({ state: "ready", data }),
      (err) => live && setLoad({ state: "error", error: wordsError(err) }),
    );
    return () => {
      live = false;
    };
  }, [nonce]);

  useEffect(() => {
    let live = true;
    setLearning({ state: "loading" });
    wordsApi.learning().then(
      (data) => live && setLearning({ state: "ready", data }),
      (err) => live && setLearning({ state: "error", error: wordsError(err) }),
    );
    return () => {
      live = false;
    };
  }, [nonce, learnNonce]);

  // cl-audit-W2: once a change is done, focus goes back to its control; if the row left the view,
  // to the table (or the view switch when the table is gone). Focus the user moved stays put.
  useEffect(() => {
    const was = from.current;
    if (!was || busy !== null) return;
    from.current = null;
    const now = document.activeElement;
    if (now && now !== document.body && now.isConnected) return;
    if (was.isConnected) (was as HTMLElement).focus();
    else (tableRef.current ?? cardRef.current?.querySelector<HTMLElement>("[role=radio][aria-checked=true]"))?.focus();
  }, [busy, load]);

  const words = useMemo(() => (load.state === "ready" ? [...load.data].sort(bySpelling) : []), [load]);
  const shown = inView(words, view, query);
  const ready = load.state === "ready";
  const toReview = useMemo(() => inView(words, "waiting", "").length, [words]);
  const inUse = useMemo(() => inView(words, "active", "").length, [words]);

  // W-c (live test of #9): with nothing in use yet and words waiting (a fresh seed), open on To
  // review, once per visit; after that the user's choice stands.
  const opened = useRef(false);
  useEffect(() => {
    if (!ready || opened.current) return;
    opened.current = true;
    if (inUse === 0 && toReview > 0) setView("waiting");
  }, [ready, inUse, toReview]);

  // vc-hunt-M18: the page loads once, but words are learned while it is open (a draft fix in the
  // overlay). It reads the list again when the overlay says one was learned, and reads a word again
  // right before Pin or Edit send its heard list back. Each change to a row bumps `changes`, so an
  // older read never overwrites a row the user just changed.
  const changes = useRef(0);
  const reread = useCallback(async () => {
    const at = changes.current;
    const data = await wordsApi.list();
    if (changes.current === at) setLoad({ state: "ready", data });
    return data;
  }, []);
  const latest = async (w: WordRow) => (await reread()).find((x) => x.id === w.id) ?? w;

  // d254: the after-typing answer is the core's, and the overlay can change it from its own window. The
  // page reads it again when its window gains focus and when the overlay says a word was learned.
  // Each save here bumps `learningChanges`, so an older read never overwrites an answer just saved.
  const learningChanges = useRef(0);
  const rereadLearning = useCallback(async () => {
    const at = learningChanges.current;
    try {
      const data = await wordsApi.learning();
      if (learningChanges.current === at) setLearning((l) => (l.state === "ready" ? { state: "ready", data } : l));
    } catch {
      // The page keeps what it shows; a failed read is not worth an alarm on focus.
    }
  }, []);
  useEffect(() => {
    const onFocus = () => void rereadLearning();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [rereadLearning]);

  // A learn that finishes after the overlay has gone, or a queued retry, sends no event, so the
  // list is read again when the window is focused.
  useEffect(() => {
    const focused = () => void reread().catch(() => {});
    window.addEventListener("focus", focused);
    return () => window.removeEventListener("focus", focused);
  }, [reread]);

  useEffect(() => {
    const off = events.overlay.listen(({ payload }) => {
      if (payload.type === "Learned") {
        reread().catch(() => {});
        void rereadLearning();
      }
    });
    off.catch(() => {});
    return () => void off.then((unlisten) => unlisten(), () => {});
  }, [reread, rereadLearning]);

  const put = useCallback((row: WordRow) => {
    changes.current += 1;
    setLoad((l) =>
      l.state === "ready"
        ? { state: "ready", data: l.data.some((w) => w.id === row.id) ? l.data.map((w) => (w.id === row.id ? row : w)) : [...l.data, row] }
        : l,
    );
  }, []);

  // One change to one word: shown in place, or its error named with the word.
  const act = async (w: WordRow, call: () => Promise<WordRow | null>, done = "") => {
    from.current = document.activeElement;
    setBusy(w.id);
    setError(null);
    // vb-w1-L1: a status line only changes aloud when its text does, and no old success stays.
    say("");
    try {
      const row = await call();
      if (row) put(row);
      else {
        changes.current += 1;
        setLoad((l) => (l.state === "ready" ? { state: "ready", data: l.data.filter((x) => x.id !== w.id) } : l));
      }
      say(done);
      return true;
    } catch (err) {
      setError(t("dictationSettings.words.actionFailed", { word: w.text, error: wordsError(err) }));
      return false;
    } finally {
      setBusy(null);
    }
  };

  // Keep all (t10-5): the word and all its waiting forms in one transaction (words_keep_all), so
  // a failure keeps nothing and the row stays as it was.
  const keepAll = async (w: WordRow) => {
    from.current = document.activeElement;
    setBusy(w.id);
    setError(null);
    // vb-w1-L1: a status line only changes aloud when its text does, and no old success stays.
    say("");
    try {
      put(await wordsApi.keepAll(w.id));
      return true;
    } catch (err) {
      setError(t("dictationSettings.words.keepAllFailed", { word: w.text, error: wordsError(err) }));
      return false;
    } finally {
      setBusy(null);
    }
  };

  const toggleLearning = async (on: boolean) => {
    if (learning.state !== "ready") return;
    setError(null);
    learningChanges.current += 1;
    try {
      // null leaves the after-typing answer as it is (the core's rule): it has its own switch above.
      setLearning({ state: "ready", data: await wordsApi.setLearning(on, null) });
    } catch (err) {
      setError(t("dictationSettings.words.learningFailed", { error: wordsError(err) }));
    }
  };

  // d254 (vc-hunt-M22): the overlay's one-time question, "Also learn from fixes you make after Whisper
  // types?", as a switch that stays. The same setting (the core's), so the draft switch's own value is
  // read again before it is sent, as the overlay does, and this never turns that one on.
  const toggleAfterPaste = async (on: boolean) => {
    if (learning.state !== "ready") return;
    setError(null);
    learningChanges.current += 1;
    say("");
    try {
      const now = await wordsApi.learning();
      const data = await wordsApi.setLearning(now.from_drafts, on);
      setLearning({ state: "ready", data });
      say(t(on ? "dictationSettings.words.learnAfterPasteOnSaid" : "dictationSettings.words.learnAfterPasteOffSaid"));
    } catch (err) {
      setError(t("dictationSettings.words.learningFailed", { error: wordsError(err) }));
    }
  };

  return (
    <div className="ds-page">
      <header className="ds-head">
        <div>
          <h1><PenTitle shape={0}>{t("dictationSettings.words.title")}</PenTitle></h1>
          <p>{t("dictationSettings.words.description")}</p>
        </div>
        <div className="ds-head__actions">
          {learning.state === "ready" && readerBuilt && (
            <div className="ds-head__learn">
              <div className="ds-head__learn-text">
                <strong id="ds-learn-after-paste">{t("dictationSettings.words.learnAfterPaste")}</strong>
                <span id="ds-learn-after-paste-hint">{t("dictationSettings.words.learnAfterPasteHint")}</span>
              </div>
              <Switch
                checked={learning.data.after_paste === true}
                labelledBy="ds-learn-after-paste"
                aria-describedby="ds-learn-after-paste-hint"
                onChange={(on) => void toggleAfterPaste(on)}
              />
            </div>
          )}
          <Button variant="primary" disabled={!ready} onClick={() => spellingRef.current?.focus()}>
            {t("dictationSettings.words.addWord")}
          </Button>
        </div>
      </header>
      {error && (
        <p className="ds-error" role="alert">
          {error}
        </p>
      )}
      <section className="ds-card ds-row ds-words-learn">
        <div className="ds-row__text">
          <strong id="ds-learn-drafts">{t("dictationSettings.words.learnFromDrafts")}</strong>
          <span>{t("dictationSettings.words.learnFromDraftsHint")}</span>
        </div>
        {learning.state === "ready" ? (
          <Switch checked={learning.data.from_drafts} labelledBy="ds-learn-drafts" onChange={(on) => void toggleLearning(on)} />
        ) : learning.state === "loading" ? (
          <Spinner label={t("dictationSettings.loading")} />
        ) : (
          <span className="ds-inline" role="alert">
            <span className="ds-error">{t("dictationSettings.words.learningReadFailed", { error: learning.error })}</span>
            <Button size="sm" onClick={() => setLearnNonce((n) => n + 1)}>
              {t("dictationSettings.retry")}
            </Button>
          </span>
        )}
      </section>
      <section className="ds-card ds-words-card" ref={cardRef}>
        <div className="ds-card__head ds-words-tools">
          <Segmented
            label={t("dictationSettings.words.views.label")}
            value={view}
            options={VIEWS.map((v) => ({
              value: v,
              label:
                v === "waiting" && toReview > 0
                  ? t("dictationSettings.words.views.waitingCount", { count: toReview })
                  : t(`dictationSettings.words.views.${v}`),
            }))}
            onChange={(v) => {
              setView(v);
              setEditing(null);
              setConfirming(null);
            }}
          />
          <span className="ds-spacer" />
          <TextField
            type="search"
            className="ds-words-search"
            aria-label={t("dictationSettings.words.search")}
            placeholder={t("dictationSettings.words.search")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
        <LoadState load={load} onRetry={() => setNonce((n) => n + 1)} />
        {ready && shown.length === 0 && (
          tidy(query) ? (
            <p className="ds-pad ds-status" role="status">
              {t("dictationSettings.words.noMatch", { query: tidy(query) })}
            </p>
          ) : (
            <EmptyState
              title={t(`dictationSettings.words.empty.${view}`)}
              body={t(`dictationSettings.words.emptyBody.${view}`)}
              action={
                view === "active" && toReview > 0 ? (
                  <span className="ds-inline ds-words-review">
                    <span>{t("dictationSettings.words.reviewCount", { count: toReview })}</span>
                    <Button size="sm" onClick={() => setView("waiting")}>
                      {t("dictationSettings.words.reviewThem")}
                    </Button>
                  </span>
                ) : undefined
              }
            />
          )
        )}
        {/* cl-audit-W5: the waiting forms' hint, said in words: its tooltip reaches a mouse only. */}
        {shown.some((w) => waitingForms(w).length > 0) && (
          <p className="ds-pad ds-soft" data-testid="pending-hint">
            {t("dictationSettings.words.pendingHint")}
          </p>
        )}
        {shown.length > 0 && (
          <div className="ds-table-wrap">
            <table ref={tableRef} tabIndex={-1} className="ds-table ds-words" aria-label={t("dictationSettings.words.tableLabel")}>
              <thead>
                <tr>
                  <th scope="col">{t("dictationSettings.words.word")}</th>
                  <th scope="col">{t("dictationSettings.words.heard")}</th>
                  <th scope="col">{t("dictationSettings.words.from")}</th>
                  <th scope="col" className="ds-num">
                    {t("dictationSettings.words.lastUsed")}
                  </th>
                  <th scope="col">
                    <span className="ds-sr">{t("dictationSettings.words.actions")}</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {shown.map((w) =>
                  editing === w.id ? (
                    <EditRow
                      key={w.id}
                      word={w}
                      busy={busy === w.id}
                      onCancel={() => {
                        setEditing(null);
                        setRefocusEdit(w.id);
                      }}
                      onSave={async (text, live, opened) => {
                        // The edit covers the live forms; the waiting and paused ones go back as
                        // they were, so a save never makes a learned slip live, and a form learned
                        // since the editor opened stays (vc-hunt-M18): it is sent, and `read` is the
                        // list the editor opened with, so only a form it showed can be taken out.
                        const saved = await act(
                          w,
                          async () => {
                            const now = await latest(w);
                            return wordsApi.update(w.id, text, editedHeard(opened, now, live), w.pinned, opened.heard);
                          },
                          t("dictationSettings.words.said.saved", { word: text }),
                        );
                        if (saved) {
                          setEditing(null);
                          setRefocusEdit(w.id);
                        }
                      }}
                    />
                  ) : (
                    <WordLine
                      key={w.id}
                      word={w}
                      view={view}
                      busy={busy === w.id}
                      confirming={confirming === w.id}
                      focusEdit={refocusEdit === w.id}
                      onEditFocused={() => setRefocusEdit(null)}
                      onEdit={() => {
                        setConfirming(null);
                        setEditing(w.id);
                      }}
                      onPin={() =>
                        void act(w, async () => {
                          // vc-hunt-M18: the heard list as the core has it now, and `read` as the page
                          // had it, so only a form the page showed can be taken out.
                          const now = await latest(w);
                          return wordsApi.update(w.id, now.text, now.heard, !w.pinned, w.heard);
                        })
                      }
                      onState={(to) =>
                        void act(
                          w,
                          () => wordsApi.setState(w.id, to),
                          t(`dictationSettings.words.said.${to === "removed" ? "neverLearn" : "kept"}`, { word: w.text }),
                        )
                      }
                      onSwitchOn={(heard) =>
                        void act(w, () => wordsApi.switchOn(w.id, heard), t("dictationSettings.words.said.switchedOn", { heard, word: w.text }))
                      }
                      onKeepHeard={(heard) =>
                        void act(w, () => wordsApi.keep(w.id, heard), t("dictationSettings.words.said.keptHeard", { heard, word: w.text }))
                      }
                      onDropHeard={(heard) =>
                        void act(w, () => wordsApi.dropPending(w.id, heard), t("dictationSettings.words.said.droppedHeard", { heard, word: w.text }))
                      }
                      // vc-hunt-M18: not set_state, which is Learn again and would bring back a
                      // word set to Never learn since the page read it. Keep with no heard form
                      // keeps the word alone and refuses a removed one.
                      onKeep={() => act(w, () => wordsApi.keep(w.id, ""))}
                      onKeepAll={() => keepAll(w)}
                      onRow={put}
                      onAskDelete={() => setConfirming(w.id)}
                      onCancelDelete={() => setConfirming(null)}
                      onDelete={() => {
                        setConfirming(null);
                        void act(
                          w,
                          async () => {
                            await wordsApi.remove(w.id);
                            return null;
                          },
                          t("dictationSettings.words.said.deleted", { word: w.text }),
                        );
                      }}
                    />
                  ),
                )}
              </tbody>
            </table>
          </div>
        )}
        <WordsAnnouncer />
      </section>
      <AddWord
        ready={ready}
        spellingRef={spellingRef}
        onAdded={(row) => {
          put(row);
          say(t("dictationSettings.words.said.added", { word: row.text }));
        }}
        onError={(message) => {
          say("");
          setError(message);
        }}
      />
    </div>
  );
}

interface LineProps {
  word: WordRow;
  view: View;
  busy: boolean;
  confirming: boolean;
  /** The editor just closed: focus goes back to this row's Edit (cl-audit-W3). */
  focusEdit: boolean;
  onEditFocused: () => void;
  onEdit: () => void;
  onPin: () => void;
  onState: (to: WordRow["state"]) => void;
  onSwitchOn: (heard: string) => void;
  onKeepHeard: (heard: string) => void;
  onDropHeard: (heard: string) => void;
  onKeep: () => Promise<boolean>;
  onKeepAll: () => Promise<boolean>;
  onRow: (row: WordRow) => void;
  onAskDelete: () => void;
  onCancelDelete: () => void;
  onDelete: () => void;
}

function WordLine({ word: w, view, busy, confirming, focusEdit, onEditFocused, ...on }: LineProps) {
  const { t } = useTranslation();
  // cl-audit-W2: the confirm takes focus on Cancel; cancelling gives it back to Delete.
  const editRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const deleteRef = useRef<HTMLButtonElement>(null);
  const cancelled = useRef(false);
  useEffect(() => {
    if (confirming) cancelRef.current?.focus();
    else if (cancelled.current) {
      cancelled.current = false;
      deleteRef.current?.focus();
    }
  }, [confirming]);
  const cancelDelete = () => {
    cancelled.current = true;
    on.onCancelDelete();
  };
  useEffect(() => {
    if (!focusEdit) return;
    editRef.current?.focus();
    onEditFocused();
  }, [focusEdit, onEditFocused]);
  const k = "dictationSettings.words";
  const date = w.last_used ? new Date(w.last_used) : null;
  const waiting = waitingForms(w);
  const why = `ds-off-why-${w.id}`;
  return (
    <tr data-testid="word-row" data-state={w.state}>
      <td className="ds-words__word">
        <span className="ds-word">
          <strong data-testid="word-text">{w.text}</strong>
          {w.pinned && (
            <span data-pinned className="ds-word__pin" role="img" aria-label={t(`${k}.pinned`)} title={t(`${k}.pinned`)}>
              <Pin size={13} aria-hidden="true" />
            </span>
          )}
        </span>
      </td>
      <td className="ds-words__heard">
        <span className="ds-chips">
          {/* `heard` lists every form; each is drawn once, as what it is: live, paused
              (decision 168), or waiting (`pending`). Paused wins over waiting. */}
          {liveForms(w).map((h) => (
            <Chip key={h} plain>
              {h}
            </Chip>
          ))}
          {w.off.map((h) => (
            <span key={h} className="ds-off" data-off>
              <Chip plain>{h}</Chip>
              <span className="ds-off__tag">{t(`${k}.offLabel`)}</span>
              {/* The core refuses a removed word's forms, so only a kept or suggested word offers it. */}
              {w.state !== "removed" && (
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy}
                  label={t(`${k}.switchOn`, { heard: h, word: w.text })}
                  aria-describedby={why}
                  onClick={() => on.onSwitchOn(h)}
                >
                  {t(`${k}.switchOnShort`)}
                </Button>
              )}
            </span>
          ))}
          {waiting.map((h) => (
            <span key={h} className="ds-pending" data-pending title={t(`${k}.pendingHint`)}>
              <Chip plain hue="amber">
                {h}
                {/* vc-t10-4-L2 (3): what the amber means, for a screen reader too (the legend above says it in words). */}
                <span className="ds-sr"> {t(`${k}.waitingSr`)}</span>
              </Chip>
              {view === "waiting" && (
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<Check size={14} aria-hidden="true" />}
                  disabled={busy}
                  label={t(`${k}.keepHeard`, { heard: h, word: w.text })}
                  onClick={() => on.onKeepHeard(h)}
                >
                  {t(`${k}.keepHeardShort`)}
                </Button>
              )}
              {view === "waiting" && (
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<X size={14} aria-hidden="true" />}
                  disabled={busy}
                  label={t(`${k}.dropHeard`, { heard: h, word: w.text })}
                  onClick={() => on.onDropHeard(h)}
                />
              )}
            </span>
          ))}
        </span>
        {w.off.length > 0 && (
          <span id={why} className="ds-off-note">
            {t(`${k}.offReason`)}
          </span>
        )}
      </td>
      <td className="ds-soft ds-nowrap ds-words__from">{t(`${k}.source.${w.source}`)}</td>
      <td className="ds-num ds-soft ds-words__used">
        {/* VC L3: a word not used yet says so plainly, without "Last used" before it. */}
        {date ? (
          <>
            <span className="ds-words__inline-label">{t(`${k}.lastUsedInline`)} </span>
            <time dateTime={w.last_used!}>{date.toLocaleDateString(appLocale(), { day: "numeric", month: "short" })}</time>
          </>
        ) : (
          t(`${k}.never`)
        )}
      </td>
      <td className="ds-words__actions">
        <span
          className="ds-inline ds-words-actions"
          onKeyDown={(e) => {
            if (confirming && e.key === "Escape") {
              e.preventDefault();
              cancelDelete();
            }
          }}
        >
          {confirming ? (
            <>
              <Button ref={cancelRef} variant="ghost" size="sm" onClick={cancelDelete}>
                {t(`${k}.cancel`)}
              </Button>
              <Button variant="danger" size="sm" disabled={busy} label={t(`${k}.confirmDelete`, { word: w.text })} onClick={on.onDelete}>
                {t(`${k}.confirmDeleteShort`)}
              </Button>
            </>
          ) : w.state === "removed" ? (
            <>
              <Button variant="ghost" size="sm" disabled={busy} label={t(`${k}.learnAgain`, { word: w.text })} onClick={() => on.onState("active")}>
                {t(`${k}.learnAgainShort`)}
              </Button>
              <Button
                ref={deleteRef}
                variant="ghost"
                size="sm"
                icon={<Trash2 size={14} aria-hidden="true" />}
                disabled={busy}
                label={t(`${k}.delete`, { word: w.text })}
                onClick={on.onAskDelete}
              />
            </>
          ) : (
            <>
              {/* vc-hunt-M22: Keep (or Keep all) and Never learn on a suggested word, as the overlay offers them.
                  Never on an active word: Keep all there would make its learned slips live (VB). */}
              {w.state === "suggested" && <SuggestedWordActions word={w} busy={busy} onKeep={on.onKeep} onKeepAll={on.onKeepAll} onRow={on.onRow} />}
              {/* One row: edit, pin and the menu button never wrap under each other. */}
              <span className="ds-words-row">
              <Button
                ref={editRef}
                variant="ghost"
                size="sm"
                icon={<Pencil size={14} aria-hidden="true" />}
                disabled={busy}
                label={t(`${k}.edit`, { word: w.text })}
                onClick={on.onEdit}
              />
              <Button
                variant="ghost"
                size="sm"
                icon={w.pinned ? <PinOff size={14} aria-hidden="true" /> : <Pin size={14} aria-hidden="true" />}
                disabled={busy}
                // vc-t10-4-L2: the name says what the press does, so no pressed state beside it.
                label={t(w.pinned ? `${k}.unpin` : `${k}.pin`, { word: w.text })}
                onClick={on.onPin}
              />
              {/* vc-t10-4-L2 (2), d244: Never learn and Delete sit behind More; Delete still asks first. A suggested
                  word's Never learn is per heard form, above; one with none keeps this one here. */}
              <MoreMenu
                ref={deleteRef}
                label={t(`${k}.more`, { word: w.text })}
                text={t(`${k}.moreShort`)}
                menuLabel={t(`${k}.more`, { word: w.text })}
                busy={busy}
                items={[
                  ...(w.state !== "suggested" || w.heard.length === 0
                    ? [{ key: "never", label: t(`${k}.neverLearnShort`), onSelect: () => on.onState("removed") }]
                    : []),
                  { key: "delete", label: t(`${k}.deleteShort`), icon: <Trash2 size={14} aria-hidden="true" />, onSelect: on.onAskDelete },
                ]}
              />
              </span>
            </>
          )}
        </span>
      </td>
    </tr>
  );
}

/** The problem's message for a field, if any. */
function useProblem() {
  const { t } = useTranslation();
  return (p: Problem | undefined) => (p ? t(`dictationSettings.words.problem.${p}`) : undefined);
}

function EditRow({
  word,
  busy,
  onCancel,
  onSave,
}: {
  word: WordRow;
  busy: boolean;
  onCancel: () => void;
  /** `opened`: the word as the editor showed it when it opened (vc-hunt-M18). */
  onSave: (text: string, heard: string[], opened: WordRow) => Promise<void>;
}) {
  const { t } = useTranslation();
  const problem = useProblem();
  const [opened] = useState(word);
  const [text, setText] = useState(word.text);
  // The live forms only: the waiting ones are kept or dropped from the review list, and the
  // paused ones turned back on from the list, not here.
  const [heard, setHeard] = useState(liveForms(word).join(", "));
  const [bad, setBad] = useState<ReturnType<typeof checkForm>>({});
  const textRef = useRef<HTMLInputElement>(null);
  const heardRef = useRef<HTMLInputElement>(null);
  const save = (e?: FormEvent) => {
    e?.preventDefault();
    // A form the word already had passes as it is (the core keeps those, vc-hunt-L24).
    const found = checkForm(text, heard, opened.heard);
    setBad(found);
    if (found.text) return textRef.current?.focus();
    if (found.heard) return heardRef.current?.focus();
    void onSave(tidy(text), parseHeard(heard), opened);
  };
  return (
    <tr data-testid="word-row" data-editing>
      <td colSpan={5}>
        <form
          className="ds-words-edit"
          onSubmit={save}
          noValidate
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              onCancel();
            }
          }}
        >
          <TextField
            ref={textRef}
            autoFocus
            label={t("dictationSettings.words.editSpelling")}
            value={text}
            error={problem(bad.text)}
            onChange={(e) => setText(e.target.value)}
          />
          <TextField
            ref={heardRef}
            label={t("dictationSettings.words.editHeard")}
            value={heard}
            error={problem(bad.heard)}
            hint={t("dictationSettings.words.heardAsHint")}
            onChange={(e) => setHeard(e.target.value)}
          />
          <span className="ds-inline">
            <Button variant="ghost" size="sm" onClick={onCancel}>
              {t("dictationSettings.words.cancel")}
            </Button>
            <Button type="submit" variant="primary" size="sm" loading={busy}>
              {t("dictationSettings.words.save")}
            </Button>
          </span>
        </form>
      </td>
    </tr>
  );
}

function AddWord({
  ready,
  spellingRef,
  onAdded,
  onError,
}: {
  ready: boolean;
  spellingRef: React.RefObject<HTMLInputElement>;
  onAdded: (row: WordRow) => void;
  onError: (message: string | null) => void;
}) {
  const { t } = useTranslation();
  const problem = useProblem();
  const [text, setText] = useState("");
  const [heard, setHeard] = useState("");
  const [bad, setBad] = useState<ReturnType<typeof checkForm>>({});
  const [saving, setSaving] = useState(false);
  const heardRef = useRef<HTMLInputElement>(null);

  const add = async (e?: FormEvent) => {
    e?.preventDefault();
    const found = checkForm(text, heard);
    setBad(found);
    if (found.text) return spellingRef.current?.focus();
    if (found.heard) return heardRef.current?.focus();
    if (!ready) return;
    const spelling = tidy(text);
    setSaving(true);
    onError(null);
    try {
      onAdded(await wordsApi.add(spelling, parseHeard(heard)));
      setText("");
      setHeard("");
    } catch (err) {
      // The core never names the word (privacy rule); the screen knows which one it sent.
      onError(t("dictationSettings.words.failed", { word: spelling, error: wordsError(err) }));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="ds-card" aria-labelledby="ds-new-word">
      <div className="ds-card__head">
        <h2 id="ds-new-word">{t("dictationSettings.words.newWord")}</h2>
      </div>
      <form className="ds-pad ds-words-new" onSubmit={add} noValidate>
        <TextField
          ref={spellingRef}
          label={t("dictationSettings.words.spelling")}
          placeholder={t("dictationSettings.words.spellingPlaceholder")}
          error={problem(bad.text)}
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
        <TextField
          ref={heardRef}
          label={t("dictationSettings.words.heardAs")}
          placeholder={t("dictationSettings.words.heardAsPlaceholder")}
          hint={t("dictationSettings.words.heardAsHint")}
          error={problem(bad.heard)}
          value={heard}
          onChange={(e) => setHeard(e.target.value)}
        />
        <Button type="submit" loading={saving} disabled={!ready}>
          {t("dictationSettings.words.add")}
        </Button>
      </form>
    </section>
  );
}
