// t6-26 G12 (HIGH, safety; live A8): what a browser action acts on. A click approval showed only
// `{"kind":"click","ref":"e264"}`, so the user couldn't tell Compose from Send or Delete. The element
// is named from a snapshot (the gate's own at pause, else the agent's latest): its role, accessible
// name and label. A ref the snapshot doesn't show exactly once is unknown, and unknown is risky.
// Snapshots come in two forms: BrowserOS's "[N] role "name"" lines, and the aria form its newer
// `act` tool works against, "- role "name" [ref=eN]".

export type ElementInfo = { role: string; name: string; label?: string };
export type PageInfo = { title: string; url: string };

const ELEMENT_ACTIONS = new Set(["act", "click", "fill", "type", "select", "select_option", "fill_form", "upload_file", "drag", "hover", "check", "uncheck"]);
const BROWSEROS = "mcp__browseros__";

/** The element ref a call names: act's `ref`, or the N of "[N]" (`element`, `sourceElement`). */
export function refOf(input: Record<string, unknown>): string | undefined {
  for (const k of ["ref", "element", "uid", "sourceElement"]) {
    const v = input[k];
    if (typeof v === "string" && v.trim()) return v.trim();
    if (Number.isInteger(v)) return String(v);
  }
  return undefined;
}

/** Whether a browser call acts on one element of the page (act, click, fill, select, type...). */
export function isElementAction(tool: string, input: Record<string, unknown>): boolean {
  if (!tool.startsWith(BROWSEROS)) return false;
  return ELEMENT_ACTIONS.has(tool.slice(BROWSEROS.length)) || refOf(input) !== undefined;
}

const QUOTED = /"(?:[^"\\]|\\.)*"/g;
const unescape = (s: string) => s.replace(/\\(.)/g, "$1");

// The line is the element's own: its ref mark outside any quoted (page) text, or it starts "[ref]".
function isRefLine(line: string, ref: string): boolean {
  if (line.replace(QUOTED, '""').includes(`[ref=${ref}]`)) return true;
  const t = line.trim().replace(/^- /, "");
  return t === `[${ref}]` || t.startsWith(`[${ref}] `);
}

/** The element `ref` names in `snapshot`, or undefined when it isn't there exactly once. */
export function resolveElement(snapshot: string | undefined, ref: string): ElementInfo | undefined {
  if (!snapshot) return undefined;
  const hits = snapshot.split(/\r?\n/).filter((l) => isRefLine(l, ref));
  if (hits.length !== 1) return undefined;
  let t = hits[0].trim().replace(/^- /, "");
  if (t.startsWith(`[${ref}]`)) t = t.slice(ref.length + 2).trim();
  const role = /^([A-Za-z][\w-]*)/.exec(t)?.[1];
  if (!role) return undefined;
  const first = t.match(QUOTED)?.[0];
  const name = first !== undefined && t.indexOf(first) <= role.length + 1 ? unescape(first.slice(1, -1)) : "";
  const label = /\blabel="((?:[^"\\]|\\.)*)"/.exec(first === undefined ? t : t.replace(first, '""'))?.[1];
  return { role, name, ...(label ? { label: unescape(label) } : {}) };
}

export type DialogInfo = { text: string; readable: boolean };
const roleOf = (l: string) => /^(?:- )?(?:\[\d+\] )?([A-Za-z][\w-]*)/.exec(l.trim())?.[1] ?? "";
// The line's own marks: quoted page text and the text after a colon don't make a popup.
const marks = (l: string) => l.replace(/(=?)("(?:[^"\\]|\\.)*")/g, (_, eq: string, q: string) => (eq ? eq + q : '""')).split(/:(?:\s|$)/)[0];
const isPopup = (l: string) => /^(alert)?dialog$/i.test(roleOf(l)) || /(?:\[|\s)(?:aria-)?modal(?:=(?:true|"true"))?(?=[\s\],]|$)/i.test(marks(l));
/** d331: whether any popup is on the page. */
export const hasPopup = (snapshot: string | undefined): boolean => (snapshot ?? "").split(/\r?\n/).some(isPopup);

/**
 * d326/d328: the popup `ref` sits in, by the snapshot's indentation (a dialog, an alertdialog, or a box
 * marked modal), and its own text: the quoted strings and the text after a colon of its line and
 * everything under it, buttons and the element itself left out. Undefined when the element is in none.
 */
export function dialogAround(snapshot: string | undefined, ref: string): DialogInfo | undefined {
  if (!snapshot) return undefined;
  const lines = snapshot.split(/\r?\n/);
  const at = lines.flatMap((l, i) => (isRefLine(l, ref) ? [i] : []));
  if (at.length !== 1) return undefined;
  const indent = (l: string) => l.length - l.trimStart().length;
  let depth = indent(lines[at[0]]);
  for (let i = at[0] - 1; i >= 0 && depth > 0; i--) {
    if (!lines[i].trim() || indent(lines[i]) >= depth) continue;
    depth = indent(lines[i]);
    if (!isPopup(lines[i])) continue;
    const text: string[] = [];
    for (let j = i; j < lines.length && (j === i || !lines[j].trim() || indent(lines[j]) > depth); j++) {
      if (j === at[0] || lines[j].trim().startsWith("- /") || /^(button|menuitem)$/i.test(roleOf(lines[j]))) continue;
      const said = (lines[j].match(QUOTED) ?? []).map((q) => unescape(q.slice(1, -1)));
      const tail = /:\s+(\S.*)$/.exec(lines[j].replace(QUOTED, '""').replace(/\[[^\]]*\]/g, ""))?.[1];
      if (tail && tail !== '""') said.push(tail);
      const words = said.join(" ").trim();
      if (words) text.push(words);
    }
    return { text: text.join(" "), readable: text.length > 0 };
  }
  return undefined;
}

/**
 * Decision 83 (9): the URL a link in `snapshot` points to, as the snapshot shows it: a url="..." or
 * href="..." on the element's own line (outside its quoted name), or a "- /url: ..." line nested under
 * it (the aria form). Undefined when the element isn't there exactly once or no URL is shown.
 */
export function hrefOf(snapshot: string | undefined, ref: string): string | undefined {
  if (!snapshot) return undefined;
  const lines = snapshot.split(/\r?\n/);
  const at = lines.flatMap((l, i) => (isRefLine(l, ref) ? [i] : []));
  if (at.length !== 1) return undefined;
  const quoted: string[] = [];
  const masked = lines[at[0]].replace(QUOTED, (m) => `"${quoted.push(m) - 1}"`);
  const attr = /\b(?:url|href)="(\d+)"/.exec(masked);
  if (attr) return unescape(quoted[Number(attr[1])].slice(1, -1));
  const indent = (l: string) => l.length - l.trimStart().length;
  for (let i = at[0] + 1; i < lines.length; i++) {
    if (!lines[i].trim()) continue;
    if (indent(lines[i]) <= indent(lines[at[0]])) break;
    const child = /^\s*-\s*\/url:\s*(\S+)\s*$/.exec(lines[i]);
    if (child) return child[1].replace(/^"(.*)"$/, "$1");
  }
  return undefined;
}

/** The page a snapshot says it is of ("- Page URL: ..." and "- Page Title: ..."), when it says. */
export function pageFromSnapshot(snapshot: string | undefined): PageInfo | undefined {
  if (!snapshot) return undefined;
  const url = /^\s*-?\s*Page URL:\s*(\S+)/m.exec(snapshot)?.[1];
  const title = /^\s*-?\s*Page Title:\s*(.*)$/m.exec(snapshot)?.[1]?.trim();
  return url ? { title: title ?? "", url } : undefined;
}

// Send-like words, in English and a few other languages (ASCII spellings only: this source stays ASCII).
const RISKY =
  /\b(send|submit|post|publish|pay|buy|order|purchase|checkout|delete|remove|discard|trash|transfer|confirm|enviar|envoyer|senden|inviare|verzenden|skicka|eliminar|supprimer|loeschen|borrar|pagar|comprar|kaufen|acheter|publicar|publier)\b/i;

// Tools that can send, fetch, run or connect things whatever element they name (the live BrowserOS's
// list, orchestrator's read; evaluate and run execute page scripts).
const RISKY_TOOLS = new Set(["execute_action", "upload", "upload_file", "download", "connector_mcp_servers", "evaluate", "evaluate_script", "run"]);

// d233: a page showing a file on this PC. Nothing on it is read or acted on without its own yes.
export const isFileUrl = (url: string) => /^\s*(view-source:)?file:/i.test(url);
const UPLOAD_TOOLS = new Set(["upload", "upload_file"]);
export const isUploadTool = (tool: string) => tool.startsWith(BROWSEROS) && UPLOAD_TOOLS.has(tool.slice(BROWSEROS.length));
/** BrowserOS's browser-wide script: it names no page and can act on any (d233). */
export const isBrowserScript = (tool: string) => tool === `${BROWSEROS}run`;

/** A call whose card must name its site, so one whose page can't be told is never asked (d233). */
export const needsSite = (tool: string) => (isScriptTool(tool) && !isBrowserScript(tool)) || isUploadTool(tool);

/** The paths an upload names (`file`, `files`), whatever they are. */
export function uploadPaths(input: Record<string, unknown>): unknown[] {
  const many = Array.isArray(input.files) ? input.files : input.files === undefined ? [] : [input.files];
  return [...(input.file === undefined ? [] : [input.file]), ...many];
}

// Page-script tools: their request says so and shows the code (t6-27 G15).
const SCRIPT_TOOLS = new Set(["evaluate", "evaluate_script", "run"]);

/** Whether a browser tool runs a script on the page. */
export function isScriptTool(tool: string): boolean {
  return tool.startsWith(BROWSEROS) && SCRIPT_TOOLS.has(tool.slice(BROWSEROS.length));
}

/** A page script's code, from its input's usual field names; else the whole input as JSON. */
export function scriptOf(input: Record<string, unknown>): string {
  for (const k of ["expression", "script", "code", "function", "js", "source"]) if (typeof input[k] === "string") return input[k] as string;
  return JSON.stringify(input);
}

/** Whether a browser tool is risky by itself. */
export function isRiskyTool(tool: string): boolean {
  return tool.startsWith(BROWSEROS) && RISKY_TOOLS.has(tool.slice(BROWSEROS.length));
}

/** Whether clicking or filling this element could send, pay, post or delete. Unknown is risky. */
export function isRisky(element: ElementInfo | "unknown"): boolean {
  return element === "unknown" || RISKY.test(`${element.name} ${element.label ?? ""}`);
}
