import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/design/primitives";
import { waitingForms, wordsApi, wordsError, type WordRow } from "./lexicon";

// What the last change to a word did, for the page's one polite live region (vc-hunt-M22,
// cl-audit-W4). A row may leave the list when it changes, so the region lives on the page
// (WordsAnnouncer).
let said = "";
const listeners = new Set<() => void>();
export function say(text: string) {
  said = text;
  for (const l of listeners) l();
}
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

/** The Words page's polite live region: what a change just did, or why an answer couldn't. */
export function WordsAnnouncer() {
  const text = useSyncExternalStore(subscribe, () => said);
  useEffect(() => () => say(""), []);
  return (
    <p className="ds-status ds-words-said" role="status" aria-live="polite" data-testid="words-said">
      {text}
    </p>
  );
}

/**
 * Where a keyboard user's focus goes once an answer is done (vc-hunt-M22, condition 3), taken when
 * the button is pressed: the row, the row's controls after the pressed one, the rows around it and
 * the To review section. Focus never drops to the page body.
 */
interface FocusPlan {
  row: HTMLElement;
  after: HTMLElement[];
  next: Element | null;
  prev: Element | null;
  section: HTMLElement | null;
}

function planFrom(pressed: HTMLElement): FocusPlan | null {
  const row = pressed.closest("tr");
  if (!row) return null;
  const buttons = Array.from(row.querySelectorAll<HTMLElement>("button"));
  return {
    row,
    after: buttons.slice(buttons.indexOf(pressed) + 1),
    next: row.nextElementSibling,
    prev: row.previousElementSibling,
    section: row.closest<HTMLElement>(".ds-words-card"),
  };
}

/** A row's first answer (Keep or Keep all), else its first button. */
const firstControl = (row: Element | null) =>
  row?.querySelector<HTMLElement>("[data-first-answer]") ?? row?.querySelector<HTMLElement>("button") ?? null;

/** Focus is still the user's to place only if it is in this row, or was lost with a removed button. */
function ours(plan: FocusPlan) {
  const a = document.activeElement;
  return !a || a === document.body || !a.isConnected || plan.row.contains(a);
}

/** The row left To review: the next row's first answer, else the previous row's, else the section. */
function focusAway(plan: FocusPlan) {
  const target = firstControl(plan.next) ?? firstControl(plan.prev);
  if (target) return target.focus();
  if (!plan.section) return;
  // Not a control, so focusable only from script; its ring is in dictation.css.
  plan.section.setAttribute("tabindex", "-1");
  plan.section.focus();
}

interface Props {
  word: WordRow;
  /** Another change to this word is running. */
  busy: boolean;
  /** Keep (the word goes active); resolves true once the page shows it. A failure is named by the page. */
  onKeep: () => Promise<boolean>;
  /** Keep all: the word and every waiting heard form, in one transaction. */
  onKeepAll: () => Promise<boolean>;
  /** The row words_undo answered with. */
  onRow: (row: WordRow) => void;
}

/**
 * vc-hunt-M22: a suggested word's answers, the same ones the overlay's "Learned …" notice offers but
 * untimed and reachable by keyboard (native buttons). Keep, or Keep all when heard forms wait; and
 * a Never learn per heard form that is the overlay's Undo itself (words_undo with the word's id and
 * that heard form): a word with no other live form is moved to Never learn, its forms kept so the
 * same fix isn't learned again; otherwise only that form goes.
 */
export function SuggestedWordActions({ word: w, busy, onKeep, onKeepAll, onRow }: Props) {
  const { t } = useTranslation();
  const k = "dictationSettings.words";
  const [working, setWorking] = useState(false);
  const running = useRef(false);
  const off = busy || working;
  const focusPlan = useRef<FocusPlan | null>(null);
  // A switched-off form (decision 168) is not waiting.
  const waiting = waitingForms(w);

  // The row stayed (one of several heard forms went, or the change failed): once it is drawn, a
  // focus lost with the gone button goes to the row's next control, else its first one.
  useLayoutEffect(() => {
    const plan = focusPlan.current;
    if (!plan || off) return;
    focusPlan.current = null;
    if (!plan.row.isConnected || !ours(plan) || plan.row.contains(document.activeElement)) return;
    (plan.after.find((b) => plan.row.contains(b)) ?? firstControl(plan.row))?.focus();
  });
  // The row left To review (kept, or its last form never learned): focus moves on before it goes.
  useLayoutEffect(() => {
    const plans = focusPlan;
    return () => {
      const plan = plans.current;
      if (plan && ours(plan)) focusAway(plan);
    };
  }, []);

  // One answer at a time. The buttons stay enabled while it runs (aria-disabled, not disabled), so
  // the pressed one keeps focus (as vc-hunt-M26 on Keybinds); a press then does nothing.
  const answer = async (pressed: HTMLElement, run: () => Promise<void>) => {
    if (off || running.current) return;
    running.current = true;
    focusPlan.current = planFrom(pressed);
    // vb-w1-L1: no old success stays while this one runs.
    say("");
    setWorking(true);
    try {
      await run();
    } finally {
      running.current = false;
      setWorking(false);
    }
  };
  const keep = (call: () => Promise<boolean>) => async () => {
    if (await call()) say(t(`${k}.keptSaid`, { word: w.text }));
  };
  const neverLearn = (heard: string) => async () => {
    try {
      const row = await wordsApi.undo(w.id, heard);
      onRow(row);
      say(
        row.state === "removed"
          ? t(`${k}.neverLearnSaid`, { word: w.text })
          : t(`${k}.neverLearnHeardSaid`, { word: w.text, heard }),
      );
    } catch (err) {
      // Said politely, as the result would have been (a gone word: "no longer in your list").
      say(t(`${k}.actionFailed`, { word: w.text, error: wordsError(err) }));
    }
  };

  return (
    <>
      {waiting.length > 0 ? (
        // t10-5: one tap keeps the word and every heard form waiting with it; the plain Keep would
        // leave those forms waiting.
        <Button
          variant="secondary"
          size="sm"
          aria-disabled={off || undefined}
          data-first-answer
          title={t(`${k}.keepAllTitle`, { word: w.text, forms: waiting.join(", ") })}
          // VC L1 (WCAG 2.5.3): the name starts with the "Keep all" it shows; the title lists the forms.
          label={t(`${k}.keepAllLabel`, { word: w.text, count: waiting.length })}
          onClick={(e) => void answer(e.currentTarget, keep(onKeepAll))}
        >
          {t(`${k}.keepAllShort`)}
        </Button>
      ) : (
        <Button
          variant="secondary"
          size="sm"
          aria-disabled={off || undefined}
          data-first-answer
          label={t(`${k}.keepWord`, { word: w.text })}
          onClick={(e) => void answer(e.currentTarget, keep(onKeep))}
        >
          {t(`${k}.keep`)}
        </Button>
      )}
      {w.heard.map((heard) => (
        <Button
          key={heard}
          variant="ghost"
          size="sm"
          aria-disabled={off || undefined}
          label={t(`${k}.neverLearnHeard`, { word: w.text, heard })}
          onClick={(e) => void answer(e.currentTarget, neverLearn(heard))}
        >
          {/* One form: "Never learn"; several: which one, so the buttons differ to the eye too. */}
          {w.heard.length > 1 ? t(`${k}.neverLearnHeardShort`, { heard }) : t(`${k}.neverLearnShort`)}
        </Button>
      ))}
    </>
  );
}
