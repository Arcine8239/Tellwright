import { cleanSummary } from "./text";

/**
 * What a BrowserOS element approval acts on (t6-26 G12, HIGH): the element by role and name, the
 * page, and whether the action is risky (Send, Delete, Buy...). Agent AI's sidecar sets these on act,
 * click, fill, select and type requests; they are read feature-detected until the bindings carry them.
 */
export type Target = {
  verb: "click" | "fill" | "type" | "select" | "act";
  element:
    | { kind: "named"; name: string; role: string }
    | { kind: "unnamed"; role: string }
    | { kind: "unknown" }
    | null;
  page: { title: string; host: string } | null;
  risky: boolean;
  /** Hidden characters were removed from the name, label or title (vf-62). */
  hadControls: boolean;
};

// Agent AI's RequestRow fields: element {role, name, label} | null,
// element_unknown (the snapshot doesn't show the ref exactly once), page {title, url} | null, risky.
// The string "unknown" for element is read too.
type Fields = {
  tool?: unknown;
  detail?: unknown;
  element?: unknown;
  element_unknown?: unknown;
  page?: unknown;
  risky?: unknown;
  /** t6-27 G15 (Agent AI): "script" for a page script, else null. */
  action?: unknown;
  /** A page script's code, escaped, capped at CODE_CAP characters; the whole input stays in detail. */
  code?: unknown;
};

const str = (v: unknown) => (typeof v === "string" ? v : "");

/** An act request's own verb: the `kind` of its action input (RequestRow.detail), e.g. {"kind":"click"}. */
function actKind(detail: string): string {
  try {
    const kind = (JSON.parse(detail) as { kind?: unknown } | null)?.kind;
    return typeof kind === "string" ? kind : "act";
  } catch {
    // The detail is escaped and may not be strict JSON; its "kind" field still names the verb.
    return /"kind":"(click|fill|type|select)"/.exec(detail)?.[1] ?? "act";
  }
}

function verbOf(tool: string, detail: string): Target["verb"] {
  let name = tool.replace(/^mcp__[A-Za-z0-9-]+__/, "");
  if (name === "act") name = actKind(detail);
  if (name === "click" || name === "fill" || name === "type") return name;
  if (name === "select" || name === "select_option") return "select";
  return "act";
}

function hostOf(url: string): string {
  try {
    return new URL(url).hostname || url;
  } catch {
    return url;
  }
}

/** The request's target, or null when it names no element, page or risk (any other action). */
export function readTarget(row: object): Target | null {
  // A page script is never an element action (G15): it has its own line, never "couldn't identify".
  if (isScript(row as Fields)) return null;
  const r = row as Fields;
  const risky = r.risky === true;
  const unknown = r.element_unknown === true || r.element === "unknown";
  const hasElement = unknown || (typeof r.element === "object" && r.element !== null);
  const hasPage = typeof r.page === "object" && r.page !== null;
  if (!hasElement && !hasPage && !risky) return null;

  let hadControls = false;
  const clean = (s: string) => {
    const c = cleanSummary(s);
    hadControls ||= c.hadControls;
    return c.text.trim();
  };

  let element: Target["element"] = null;
  if (hasElement) {
    const e = !unknown && typeof r.element === "object" ? (r.element as Record<string, unknown>) : null;
    const role = e ? clean(str(e.role)) : "";
    const name = e ? clean(str(e.name)) || clean(str(e.label)) : "";
    if (!e || !role) element = name && e ? { kind: "named", name, role: "element" } : { kind: "unknown" };
    else element = name ? { kind: "named", name, role } : { kind: "unnamed", role };
  }

  let page: Target["page"] = null;
  if (hasPage) {
    const p = r.page as Record<string, unknown>;
    page = { title: clean(str(p.title)), host: hostOf(clean(str(p.url))) };
  }

  // The chief of staff's G12 ruling: an element Whisper couldn't identify is always risky, like the
  // sidecar's fail-safe: it could be Send or Delete, and the UI must not look calmer than the backend.
  const shownRisky = risky || element?.kind === "unknown";
  return { verb: verbOf(str(r.tool), str(r.detail)), element, page, risky: shownRisky, hadControls };
}

/** The core cuts an approval step's title here (MAX_TITLE in core/src/agent/steps.rs). */
export const STEP_TITLE_MAX = 300;

/**
 * Whether the card says the request's line itself: not where a script's code and reason already say it,
 * nor at its approval step, whose title says it, unless the title would cut it (d233: a card names an
 * upload's full path).
 */
export function showsSummary({ code, inStep, length }: { code: boolean; inStep: boolean; length: number }): boolean {
  return !code && (!inStep || length > STEP_TITLE_MAX);
}

// t6-27 G15: BrowserOS's page-script tools, by short name (Agent AI's list; execute_action is a
// connector action, not a script).
const SCRIPT_TOOLS = new Set(["evaluate", "evaluate_script", "run"]);
// The sidecar caps RequestRow.code at this many characters.
const CODE_CAP = 4000;
// Where a script's code sits in its action input, when the request carries no code.
const CODE_KEYS = ["script", "expression", "function", "code"] as const;

function isScript(r: Fields): boolean {
  if (r.action === "script") return true;
  return SCRIPT_TOOLS.has(str(r.tool).replace(/^mcp__[A-Za-z0-9-]+__/, ""));
}

function codeFromDetail(detail: string): string {
  try {
    const input = JSON.parse(detail) as Record<string, unknown> | null;
    for (const key of CODE_KEYS) if (typeof input?.[key] === "string") return input[key] as string;
  } catch {
    // Not JSON: no code to show; the request still reads as a script.
  }
  return "";
}

/** A page script (G15) to show as "Run a script on this page" with its code, or null for any other action. */
export function readScript(
  row: object,
): { code: string; page: Target["page"]; hadControls: boolean; capped: boolean; everyTab: boolean } | null {
  const r = row as Fields;
  if (!isScript(r)) return null;
  const given = typeof r.code === "string" && r.code !== "";
  const raw = given ? (r.code as string) : codeFromDetail(str(r.detail));
  // At the cap, the code shown may be cut; the whole action is in the detail (Show all).
  const capped = given && raw.length >= CODE_CAP;
  const code = cleanSummary(raw);
  let hadControls = code.hadControls;
  let page: Target["page"] = null;
  if (typeof r.page === "object" && r.page !== null) {
    const p = r.page as Record<string, unknown>;
    const title = cleanSummary(str(p.title));
    const url = cleanSummary(str(p.url));
    hadControls ||= title.hadControls || url.hadControls;
    page = { title: title.text.trim(), host: hostOf(url.text.trim()) };
  }
  // d233: BrowserOS's "run" names no page; it can act on any tab.
  const everyTab = /(^|__)run$/.test(str(r.tool));
  return { code: code.text, page, hadControls, capped, everyTab };
}
