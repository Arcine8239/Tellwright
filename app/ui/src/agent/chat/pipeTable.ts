// chat-4: reading a Markdown pipe table out of the agent's answer, with no package for it.
//
// The answer stays the Markdown string it was stored as. This only splits it into plain-text segments
// and table segments, so the table is a way of drawing the text, not new data. Every segment keeps the
// original lines, and joining the segments with a line break gives the answer back.

export type Align = "start" | "center" | "end" | null;

export interface PipeTable {
  /** The header cells, as plain text. */
  headers: string[];
  /** One entry per column, from the rule row: left, centre, right, or none. */
  align: Align[];
  /** The body rows, as plain text, every row as wide as the header. */
  rows: string[][];
  /** The table's own lines, as the answer had them (for showing it as text if it can't be drawn). */
  raw: string;
}

export type Segment = { kind: "text"; text: string } | { kind: "table"; table: PipeTable };

/** Splits one table line into its cells: an unescaped pipe divides, `\|` is a pipe inside a cell. */
function cellsOf(line: string): string[] {
  let s = line.trim();
  if (s.startsWith("|")) s = s.slice(1);
  // A trailing pipe closes the last cell, unless it is escaped.
  if (s.endsWith("|") && !s.endsWith("\\|")) s = s.slice(0, -1);
  const cells: string[] = [];
  let cur = "";
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (c === "\\" && s[i + 1] === "|") {
      cur += "|";
      i++;
    } else if (c === "|") {
      cells.push(cur.trim());
      cur = "";
    } else cur += c;
  }
  cells.push(cur.trim());
  return cells;
}

const RULE_CELL = /^:?-+:?$/;

/** The rule row's alignments, or null when the line is not a rule row. */
function ruleOf(line: string): Align[] | null {
  if (!line.includes("-")) return null;
  const cells = cellsOf(line);
  if (!cells.every((c) => RULE_CELL.test(c))) return null;
  return cells.map((c) => {
    const left = c.startsWith(":");
    const right = c.endsWith(":");
    return left && right ? "center" : right ? "end" : left ? "start" : null;
  });
}

const FENCE = /^\s{0,3}(```|~~~)/;

/** Splits an answer into text and table segments, in order. */
export function parseAnswer(markdown: string): Segment[] {
  const lines = markdown.replace(/\r\n/g, "\n").split("\n");
  const segs: Segment[] = [];
  let text: string[] = [];
  const flush = () => {
    if (text.length) segs.push({ kind: "text", text: text.join("\n") });
    text = [];
  };
  let fence: string | null = null;
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    const f = FENCE.exec(line);
    if (f) {
      if (fence === null) fence = f[1];
      else if (f[1] === fence) fence = null;
      text.push(line);
      i++;
      continue;
    }
    const next = lines[i + 1];
    if (fence === null && line.includes("|") && next !== undefined && next.includes("|")) {
      const rule = ruleOf(next);
      const headers = rule ? cellsOf(line) : [];
      if (rule && headers.length === rule.length) {
        let end = i + 2;
        while (end < lines.length && lines[end].trim() !== "" && lines[end].includes("|")) end++;
        // A row with more cells than the header widens the table (blank-named columns): nothing the
        // agent wrote is lost on screen, in Copy or in Save. Short rows are padded.
        const body = lines.slice(i + 2, end).map(cellsOf);
        const width = Math.max(headers.length, ...body.map((cells) => cells.length));
        const rows = body.map((cells) => {
          const full = [...cells];
          while (full.length < width) full.push("");
          return full.map(inlineText);
        });
        const names = headers.map(inlineText);
        for (let c = names.length; c < width; c++) names.push(`Column ${c + 1}`);
        const align: Align[] = [...rule];
        while (align.length < width) align.push(null);
        flush();
        segs.push({ kind: "table", table: { headers: names, align, rows, raw: lines.slice(i, end).join("\n") } });
        i = end;
        continue;
      }
    }
    text.push(line);
    i++;
  }
  flush();
  return segs;
}

/**
 * A cell's inline Markdown as the plain words it means: bold, italic and code marks go, a link keeps
 * its address in brackets, a line break tag is a space. Anything else (a tag, an angle bracket) stays
 * as typed: it is drawn as text, never as markup.
 */
export function inlineText(cell: string): string {
  return cell
    .replace(/<br\s*\/?>/gi, " ")
    .replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, "$1 ($2)")
    .replace(/`([^`]*)`/g, "$1")
    .replace(/(\*\*|__)(.+?)\1/g, "$2")
    .replace(/(^|[\s(])([*_])([^*_\s][^*_]*?)\2(?=$|[\s).,;:!?])/g, "$1$3")
    .trim();
}

// Groups: 1 sign, 2 currency, 3 sign after the currency, 4 whole part, 5 fraction, 6 unit.
const NUMBER = /^([+\-−])?([$€£¥])?([+\-−])?(\d{1,3}(?:,\d{3})+|\d+)(\.\d+)?\s*(%|[A-Za-z°µ/]{1,6})?$/;

/** The number a cell holds ("$1,150", "11 h", "12%", "-5"), or null when it is not one. */
export function numericValue(cell: string): number | null {
  const m = NUMBER.exec(cell.trim());
  if (!m) return null;
  const n = Number(m[4].replace(/,/g, "") + (m[5] ?? ""));
  const neg = [m[1], m[3]].some((s) => s === "-" || s === "−");
  return neg ? -n : n;
}

/** "$|" for "$5", "|kg" for "5 kg", "|" for "5": what a number's cell has besides the number (the unit's case is ignored). */
function shapeOf(cell: string): string | null {
  const m = NUMBER.exec(cell.trim());
  return m ? `${m[2] ?? ""}|${(m[6] ?? "").toLowerCase()}` : null;
}

/**
 * A column sorts as numbers only when every filled cell is a number of the same shape: the same unit (or
 * none) and the same currency. "5 kg", "10 kg", "2 g" are not comparable by their bare numbers, so that
 * column sorts as text; so does a unit beside no unit, or "$5" beside "€3". At least one cell is filled.
 */
export function columnIsNumeric(rows: string[][], col: number): boolean {
  let shape: string | null = null;
  for (const r of rows) {
    const v = r[col] ?? "";
    if (v === "") continue;
    const s = shapeOf(v);
    if (s === null || (shape !== null && s !== shape)) return false;
    shape = s;
  }
  return shape !== null;
}

// The one rule that keeps a spreadsheet from running a cell (Save applies the same rule in the core): a cell that
// starts with = + - @ or a tab or carriage return, and is not a plain number, gets a leading '. Plain numbers
// (-5, +3, 12.5, -1,234, 2e3) stay numbers. Every Copy goes through guardCell. Save is the core's
// agent/table.rs guard: the two rules below are its rules, and a change there belongs here too.
const FORMULA_START = /^[=+\-@\t\r]/;
const PLAIN_NUMBER = /^[+-]?(?:\d+(?:,\d+)*(?:\.\d+)?|\.\d+)(?:[eE][+-]?\d+)?$/;

const startsFormula = (s: string) => FORMULA_START.test(s) && !PLAIN_NUMBER.test(s);

// d315: a spreadsheet may split on ";" (a CSV in some locales, a paste after Text to Columns), so a formula start
// after one (spaces and quotes don't hide it) gets the ' right after the ";". A plain number stays a number.
const guardAfterSemicolons = (cell: string) =>
  cell
    .split(";")
    .map((part, i) => (i > 0 && startsFormula(part.replace(/^[ \t\r\n"]+|[ \t\r\n"]+$/g, "")) ? `'${part}` : part))
    .join(";");

export function guardCell(cell: string): { text: string; guarded: boolean } {
  const inner = guardAfterSemicolons(cell);
  const text = startsFormula(cell) ? `'${inner}` : inner;
  return { text, guarded: text !== cell };
}

// d305: a spreadsheet reads a double quote in pasted tab-separated text as a text qualifier. It takes the
// quotes off, which can uncover a formula, and an unclosed one swallows the cells after it.

/** A single cell copied on its own: quotes in front of a formula start get the leading ' too. */
export function cellCopyText(cell: string): string {
  const bare = cell.replace(/^"+/, "");
  const { text } = guardCell(cell);
  return bare !== cell && startsFormula(bare) ? `'${text}` : text;
}

/**
 * Tab-separated text for a spreadsheet, every cell guarded (headers too), and how many were. A tab or line
 * break inside a cell becomes a space, judged after the guard so a leading one is still seen. Then a cell
 * that holds a double quote is written as a quoted field (wrapped, the quotes inside doubled).
 */
export function toTsvGuarded(headers: string[], rows: string[][]): { text: string; guarded: number } {
  let guarded = 0;
  const clean = (c: string) => {
    const g = guardCell(c);
    if (g.guarded) guarded++;
    const flat = g.text.replace(/[\t\r\n]+/g, " ");
    return flat.includes('"') ? `"${flat.replace(/"/g, '""')}"` : flat;
  };
  const text = [headers, ...rows].map((r) => r.map(clean).join("\t")).join("\n");
  return { text, guarded };
}

export const toTsv = (headers: string[], rows: string[][]): string => toTsvGuarded(headers, rows).text;
