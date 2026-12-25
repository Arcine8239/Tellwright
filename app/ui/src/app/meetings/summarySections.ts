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
  /** What stays open above the card: the rest of the opening, the user's own headings, the decisions. */
  body: string;
  /** "## Important moments", under the card. */
  moments: string;
  /** The rest, folded under "All details": the topics and "Other points". */
  details: string;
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

const headingText = (line: string) => HEADING.exec(line.trimEnd())?.[2]!.trim().toLowerCase() ?? null;

/** The headings of a Markdown text (not those inside a code fence), as their lower-case words. */
const headingsOf = (md: string) => {
  let fenced = false;
  const found: string[] = [];
  for (const line of md.replace(/\r\n/g, "\n").split("\n")) {
    if (FENCE.test(line)) fenced = !fenced;
    const text = fenced ? null : headingText(line);
    if (text !== null) found.push(text);
  }
  return found;
};

/**
 * The lines cut at each heading of level 1 or 2, or one of the user's own. The first may have none.
 */
const sectionsOf = (lines: string[], own: Set<string>) => {
  let fenced = false;
  const sections: { heading: string | null; lines: string[] }[] = [{ heading: null, lines: [] }];
  for (const line of lines) {
    if (FENCE.test(line)) fenced = !fenced;
    const found = fenced ? null : HEADING.exec(line.trimEnd());
    const text = found ? headingText(line) : null;
    if (found && text !== null && (found[1]!.length <= 2 || own.has(text))) sections.push({ heading: text, lines: [] });
    sections[sections.length - 1]!.lines.push(line);
  }
  return sections;
};

/**
 * The summary as the meeting's page sets it: the opening, the user's own headings (those of `notes`)
 * and the decisions, the tasks, the flagged moments, then everything else folded. A summary with no
 * "## Overview" was made from the user's headings, so only "Other points" folds there. Every line of
 * text lands in exactly one part.
 */
export function summaryParts(md: string, notes = ""): SummaryParts {
  let lines = md.replace(/\r\n/g, "\n").split("\n");
  const own = new Set(headingsOf(notes));
  const overview = headingsOf(md).includes("overview");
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
  const above: string[] = [];
  const decisions: string[] = [];
  const unlisted: string[] = [];
  const moments: string[] = [];
  const details: string[] = [];
  for (const { heading, lines: section } of sectionsOf(rest, own)) {
    if (heading === null || heading === "overview") above.push(...section);
    else if (own.has(heading)) above.push(...section);
    else if (heading === "decisions") decisions.push(...section);
    else if (heading === "tasks") unlisted.push(...section);
    else if (heading === "important moments") moments.push(...section);
    else if (heading.startsWith("other points") || heading.startsWith("other discussion") || overview) details.push(...section);
    else above.push(...section);
  }
  const text = (part: string[]) => part.join("\n").trim();
  return { lead, more, tasks, body: text([...above, ...decisions, ...unlisted]), moments: text(moments), details: text(details) };
}
