// t10 W7: the user's words (the lexicon), through the core's words_* commands (Dict Backend W1;
// generated bindings).
import { ipc } from "@/ipc";
import { commands } from "@/bindings";
import type { WordRow, WordSource, WordState, WordsLearning } from "@/bindings";
import { unwrap } from "./useLoad";

export type { WordRow, WordSource, WordState };
/** The learning switches. `after_paste` is null until the user is asked (held until W6). */
export type Learning = WordsLearning;

const s = ipc.settings;

/** Each command's data, or throws its error text (commands answer with a Result). */
export const wordsApi = {
  list: () => unwrap(s.wordsList()),
  add: (text: string, heard: string[]) => unwrap(s.wordsAdd(text, heard)),
  // vc-hunt-M18: `read` is the row's heard list as the page loaded it; only forms in it can go.
  update: (id: number, text: string, heard: string[], pinned: boolean, read: string[] | null = null) =>
    unwrap(s.wordsUpdate(id, text, heard, pinned, read)),
  setState: (id: number, to: WordState) => unwrap(s.wordsSetState(id, to)),
  remove: (id: number) => unwrap(s.wordsDelete(id)),
  keep: (id: number, heard: string) => unwrap(s.wordsKeep(id, heard)),
  undo: (id: number, heard: string) => unwrap(s.wordsUndo(id, heard)),
  // t10-5: the word and all its pending forms, in one transaction (a removed or active word is refused).
  keepAll: (id: number) => unwrap(s.wordsKeepAll(id)),
  // t10-5: one waiting form dropped; the word and its live forms stay.
  dropPending: (id: number, heard: string) => unwrap(s.wordsDropPending(id, heard)),
  // Decision 168: one paused form live again (a removed word, or a form that isn't paused, is
  // refused).
  switchOn: (id: number, heard: string) => unwrap(s.wordsSwitchOn(id, heard)),
  learning: () => unwrap(s.wordsLearningGet()),
  // d261: whether the core's after-paste reader is built (the page's after-typing switch shows only then).
  // A missing command (a stripped-down test mock) rejects like a failed call: the page hides the switch.
  afterPasteReader: () => Promise.resolve().then(() => commands.wordsAfterPasteReader()),
  setLearning: (fromDrafts: boolean, afterPaste: boolean | null) => unwrap(s.wordsLearningSet(fromDrafts, afterPaste)),
};

/** The core's limits for a spelling or a heard form. */
export const MAX_CHARS = 64;
export const MAX_WORDS = 4;

export const tidy = (s: string) => s.replace(/\s+/g, " ").trim();

/** Whether `list` has `s`, any case. */
const named = (list: string[], s: string) => list.some((x) => x.toLowerCase() === s.toLowerCase());

/** The heard-forms field: comma-separated, tidied, blanks and repeats (any case) dropped. */
export function parseHeard(field: string): string[] {
  const out: string[] = [];
  for (const part of field.split(",")) {
    const h = tidy(part);
    if (h && !out.some((o) => o.toLowerCase() === h.toLowerCase())) out.push(h);
  }
  return out;
}

export type Problem = "empty" | "long" | "words" | "same" | "edge";

const problemOf = (s: string): Problem | undefined =>
  s.length > MAX_CHARS ? "long" : s.split(" ").length > MAX_WORDS ? "words" : undefined;

const EDGE = /^[^\p{Alphabetic}\p{N}]|[^\p{Alphabetic}\p{N}]$/u;

/**
 * vc-hunt-L24, the core's rule: a heard form with punctuation at the start or end of a word, or a
 * word ending in 's, never matches (the transcript's words are compared without them).
 * Punctuation inside a word ("sherpa-onnx", "O'Tori") is fine.
 */
export function edgePunctuation(heard: string): boolean {
  return heard
    .split(" ")
    .some((w) => EDGE.test(w) || (w.length > 2 && w.toLowerCase().replace(/’/g, "'").endsWith("'s")));
}

/**
 * What's wrong with the add or edit form, by field; `{}` when it can be sent. `kept` are the forms
 * the word already has: the core keeps those as they are, even ones from before a rule.
 */
export function checkForm(textField: string, heardField: string, kept: string[] = []): { text?: Problem; heard?: Problem } {
  const text = tidy(textField);
  if (!text) return { text: "empty" };
  const t = problemOf(text);
  if (t) return { text: t };
  const heard = parseHeard(heardField);
  for (const h of heard) {
    const p = problemOf(h);
    if (p) return { heard: p };
    if (h.toLowerCase() === text.toLowerCase()) return { heard: "same" };
    if (!named(kept, h) && edgePunctuation(h)) return { heard: "edge" };
  }
  return {};
}

/**
 * The forms waiting for Keep. A paused form (decision 168) isn't, even if it was waiting:
 * paused wins over waiting.
 */
export const waitingForms = (w: WordRow) => w.pending.filter((h) => !w.off.includes(h));

/** The forms that replace now: neither waiting nor paused. */
export const liveForms = (w: WordRow) => w.heard.filter((h) => !w.pending.includes(h) && !w.off.includes(h));

/**
 * The heard list an edit sends (vc-hunt-M18): the user's live forms, then every form the word has
 * now (`latest`) that the editor didn't show when it opened (`opened`): waiting, paused, or
 * learned since. So a save takes out only what the user took out of the field.
 */
export function editedHeard(opened: WordRow, latest: WordRow, live: string[]): string[] {
  const shown = liveForms(opened);
  return [...live, ...latest.heard.filter((h) => !named(live, h) && !named(shown, h))];
}

/** The three lists the screen shows. */
export type View = "active" | "waiting" | "removed";

/**
 * The words in a view, filtered by `query` on the spelling and every heard form. "waiting" is what
 * needs the user: suggested words, and words with heard forms awaiting Keep.
 */
export function inView(words: WordRow[], view: View, query: string): WordRow[] {
  const q = tidy(query).toLowerCase();
  return words.filter((w) => {
    const shown =
      view === "active"
        ? w.state === "active"
        : view === "waiting"
          ? w.state === "suggested" || (w.state === "active" && waitingForms(w).length > 0)
          : w.state === "removed";
    if (!shown) return false;
    if (!q) return true;
    return [w.text, ...w.heard, ...w.pending].some((s) => s.toLowerCase().includes(q));
  });
}

/** An error from a words command as text (Tauri rejects with the command's error string). */
export const wordsError = (err: unknown) => (err instanceof Error ? err.message : String(err));
