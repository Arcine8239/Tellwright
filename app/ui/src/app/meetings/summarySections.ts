export interface SummaryTask {
  /** The task's line as Markdown, without the "(owner unsure)" mark. */
  markdown: string;
  unsure: boolean;
  /** The line's text in the file, without its box. */
  line: string;
  /** Ticked in the file. */
  marked: boolean;
}

export interface SummaryParts {
  /** The first sentence, set larger; null when the summary opens with anything else. */
  lead: string | null;
  /** The rest of the opening paragraph. */
  more: string;
  /** The "## Tasks" list, for the card; empty when there is none, or it isn't a plain list. */
  tasks: SummaryTask[];
  /** Everything else, as it was written. */
  body: string;
}

const HEADING = /^(#{1,6})\s+(.*?)\s*#*\s*$/;
const FENCE = /^\s*(```|~~~)/;
const ITEM = /^[-*+]\s+(.*)$/;
// A ticked task in summary.md (the core writes it), or an empty box.
const BOX = /^\[([ xX])\]\s+/;
// Not the start of a plain paragraph: a heading, a list, a quote, a table, a fence.
const BLOCK = /^\s*(#|[-*+]\s|\d+[.)]\s|>|\||```|~~~)/;
// Decision 231: the mark ends a task line, before any "(context: ...)".
const UNSURE = /\s*\(owner unsure\)(?=\s*(\(context:[^\n]*)?$)/i;

/** Where the last "## Tasks" section is: its heading's line and the line after its last. */
const tasksAt = (lines: string[]) => {
  let fenced = false;
  let from = -1;
  let to = lines.length;
  lines.forEach((line, i) => {
    if (FENCE.test(line)) fenced = !fenced;
    const heading = fenced ? null : HEADING.exec(line.trimEnd());
    if (!heading) return;
    if (heading[1] === "##" && heading[2]!.toLowerCase() === "tasks") {
      from = i;
      to = lines.length;
    } else if (from >= 0 && to === lines.length && heading[1]!.length <= 2) to = i;
  });
  return from < 0 ? null : { from, to };
};

/** The section's lines as tasks, or null when they aren't a plain list of them ("- None" is none). */
const asTasks = (lines: string[]): SummaryTask[] | null => {
  const items: { line: string; text: string; marked: boolean }[] = [];
  for (const line of lines) {
    if (!line.trim()) continue;
    const item = ITEM.exec(line);
    if (item) {
      const box = BOX.exec(item[1]!);
      const text = item[1]!.slice(box?.[0].length ?? 0).trimEnd();
      items.push({ line: text, text: text.trim(), marked: box?.[1]!.toLowerCase() === "x" });
    } else if (/^\s+\S/.test(line) && !BLOCK.test(line) && items.length) items[items.length - 1]!.text += ` ${line.trim()}`;
    else return null;
  }
  if (!items.length || (items.length === 1 && /^none\.?$/i.test(items[0]!.text))) return null;
  return items.map(({ line, text, marked }) => ({ markdown: text.replace(UNSURE, ""), unsure: UNSURE.test(text), line, marked }));
};

// The end of a sentence: the mark, then a space and a capital or a digit (or a CJK full stop).
const SENTENCE_END = /[.!?](?=\s+["“(*_[]*[\p{Lu}\p{Lo}\p{N}])|[。！？]/gu;
const ABBREVIATION = /(\b(Mr|Mrs|Ms|Dr|Prof|St|vs|etc|e\.g|i\.e|approx)|\b\p{Lu})\.$/u;
// Not inside bold, code, a link or brackets: a cut there would break the Markdown.
const whole = (s: string) =>
  [/\*\*/g, /`/g].every((mark) => (s.match(mark)?.length ?? 0) % 2 === 0) &&
  s.split("[").length === s.split("]").length &&
  s.split("(").length === s.split(")").length;

/** A paragraph's first sentence, and what follows it. */
const firstSentence = (text: string): [string, string] => {
  for (const found of text.matchAll(SENTENCE_END)) {
    const head = text.slice(0, found.index! + 1);
    if (!ABBREVIATION.test(head) && whole(head)) return [head, text.slice(head.length).trim()];
  }
  return [text, ""];
};

/** The opening paragraph apart from the rest. An "## Overview" heading over nothing else goes with it. */
const openingOf = (lines: string[]): { lead: string | null; rest: string[] } => {
  const skip = (from: number) => {
    let i = from;
    while (i < lines.length && !lines[i]!.trim()) i++;
    return i;
  };
  let start = skip(0);
  const heading = start < lines.length ? HEADING.exec(lines[start]!.trimEnd()) : null;
  const overview = heading?.[2]!.toLowerCase() === "overview";
  if (overview) start = skip(start + 1);
  else if (heading) return { lead: null, rest: lines };
  let end = start;
  while (end < lines.length && lines[end]!.trim() && !BLOCK.test(lines[end]!)) end++;
  if (end === start) return { lead: null, rest: lines };
  const lead = lines.slice(start, end).join("\n");
  const after = skip(end);
  const alone = after >= lines.length || HEADING.test(lines[after]!.trimEnd());
  const head = overview && !alone ? lines.slice(0, start) : [];
  return { lead, rest: [...head, ...lines.slice(end)] };
};

/** The summary as the meeting's page sets it: the opening, the tasks, then the rest. Every line of
 *  text lands in exactly one of them. */
export function summaryParts(md: string): SummaryParts {
  let lines = md.replace(/\r\n/g, "\n").split("\n");
  let tasks: SummaryTask[] = [];
  const at = tasksAt(lines);
  if (at) {
    const found = asTasks(lines.slice(at.from + 1, at.to));
    if (found) {
      tasks = found;
      lines = [...lines.slice(0, at.from), ...lines.slice(at.to)];
    }
  }
  const { lead: opening, rest } = openingOf(lines);
  const [lead, more] = opening === null ? [null, ""] : firstSentence(opening);
  return { lead, more, tasks, body: rest.join("\n").trim() };
}
