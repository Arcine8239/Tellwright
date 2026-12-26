// t6-31 (decision 70): every step a job takes, for the user's timeline. Built from the SDK's own
// messages: Claude's reasoning summary, text between tool calls, each tool call with its input,
// result, time and the gate's decision, model switches, and the final answer. Nothing is filtered
// out. The core caps and stores them; secrets typed into a password field are never sent.
import { HAIKU, SONNET, effectOf, quotedName, shownText } from "./gate.ts";

export type StepDecision = { auto: boolean; rule: string };
export type StepOut = {
  kind: "reasoning" | "text" | "tool" | "approval" | "error" | "route" | "answer" | "screenshot";
  title: string;
  model?: string;
  input?: string;
  result_summary?: string;
  result_full?: string;
  thinking?: string;
  status?: "ok" | "error" | "waiting" | "approved" | "denied" | "info";
  // The tool's own run time; for an asked call, from the user's yes to its result (the #11 live findings, F5).
  duration_ms?: number;
  // How long the call waited for the user's yes (absent when it didn't wait).
  wait_ms?: number;
  input_tokens?: number;
  output_tokens?: number;
  cost_usd?: number;
  decided?: StepDecision;
};

// Decision 70's prices, US dollars per million tokens (input, output).
// Per million tokens: input, output, cache read, and what a request with a longer prompt costs.
type Price = { in: number; out: number; read: number; long?: { over: number; in: number; out: number; read: number } };
const PRICES: Record<string, Price> = {
  [HAIKU]: { in: 0.1, out: 0.5, read: 0.01, long: { over: 100_000, in: 0.5, out: 2.5, read: 0.05 } },
  [SONNET]: { in: 2, out: 10, read: 0.1 },
};

// The price of a model the user chose, as they entered it (or the one counted when they entered none).
export function setPrice(model: string, [input, output]: [number, number]): void {
  PRICES[model] = { in: input, out: output, read: input };
}

// One request's cost. `input` is its whole prompt; `cached` of it was read from the cache.
export function costFor(model: string | undefined, input: number, output: number, cached = 0): number {
  const base = model ? PRICES[model] : undefined;
  if (!base) return 0;
  const p = base.long && input > base.long.over ? base.long : base;
  return ((input - cached) * p.in + cached * p.read + output * p.out) / 1_000_000;
}

/** An API turn's tokens (cache reads and writes count as input). */
export function tokensOf(usage: unknown): { input: number; output: number; cached: number } {
  const u = (usage ?? {}) as Record<string, unknown>;
  const n = (k: string) => (typeof u[k] === "number" && (u[k] as number) > 0 ? Math.round(u[k] as number) : 0);
  return { input: n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"), output: n("output_tokens"), cached: n("cache_read_input_tokens") };
}

const short = (tool: string) => tool.replace(/^mcp__[a-z]+__/, "");
const words = (tool: string) => short(tool).replace(/_/g, " ");
const urlOf = (input: Record<string, unknown>) => {
  try {
    const u = new URL(String(input.url));
    return `${u.hostname}${u.pathname === "/" ? "" : u.pathname}`;
  } catch {
    return String(input.url ?? "");
  }
};

type Element = { name: string; label?: string };
// The element as the page names it ("Lighthouse"), else its ref.
// vc-t633-L2: quoted (JSON-escaped), so an inner quote can't end the name early.
const named = (element: Element | undefined, el: unknown) => (element?.name?.trim() ? quotedName(element.name, 80) : `element ${shownText(String(el ?? "?"), 20)}`);
const idOf = (v: unknown) => shownText(String(v ?? "?"), 20);

/** A tool call in plain words ("Opened sono.example/book", "Clicked "Lighthouse"", "Listed the open tabs"). */
export function titleFor(tool: string, input: Record<string, unknown>, element?: Element): string {
  const t = short(tool);
  const el = input.element ?? input.ref ?? input.uid;
  const action = String(input.action ?? "").toLowerCase();
  const kind = String(input.kind ?? "").toLowerCase();
  // The #11 live findings (F3): the installed BrowserOS's tools in plain past-tense words.
  if (tool.startsWith("mcp__browseros__")) {
    switch (t) {
      case "tabs":
        if (["new", "open", "create"].includes(action)) return input.url === undefined ? "Opened a new tab" : `Opened a new tab: ${urlOf(input)}`;
        if (action === "list") return "Listed the open tabs";
        if (action === "close") return `Closed tab ${idOf(input.tabId ?? input.page ?? input.id)}`;
        if (["switch", "select", "activate", "focus", "active"].includes(action)) return `Switched to tab ${idOf(input.tabId ?? input.page ?? input.id)}`;
        return "Changed the browser's tabs";
      case "windows":
        return action === "list" ? "Listed the browser windows" : action === "create" ? "Opened a new browser window" : "Changed the browser's windows";
      case "tab_groups":
        return action === "list" ? "Listed the tab groups" : "Changed the browser's tab groups";
      case "navigate":
        if (input.url !== undefined) return `Opened ${urlOf(input)}`;
        return action === "back" ? "Went back" : action === "forward" ? "Went forward" : action === "reload" ? "Reloaded the page" : "Opened a page";
      case "snapshot":
        return "Read the page";
      case "read":
        return String(input.format ?? "").toLowerCase() === "links" ? "Listed the page's links" : "Read the page's text";
      case "grep":
        return "Searched the page";
      case "diff":
        return "Checked what changed on the page";
      case "screenshot":
        return "Took a screenshot";
      case "pdf":
        return "Saved the page as a PDF";
      case "wait":
        return "Waited for the page";
      case "history":
        return "Read your browsing history";
      case "download":
        return `Downloaded ${named(element, el)}`;
      case "upload":
        return `Uploaded a file to ${named(element, el)}`;
      case "act":
        if (["click", "dblclick", "doubleclick"].includes(kind)) return `Clicked ${named(element, el)}`;
        if (Array.isArray(input.fields)) return "Filled in several fields";
        if (kind === "type" || kind === "fill") return `Typed into ${named(element, el)}`;
        if (["press", "press_key", "key"].includes(kind)) return `Pressed ${shownText(String(input.key ?? input.text ?? input.value ?? "a key"), 30)}`;
        if (kind === "check") return `Ticked ${named(element, el)}`;
        if (kind === "uncheck") return `Unticked ${named(element, el)}`;
        if (kind === "select") return `Chose ${quotedName(String(input.value ?? ""), 80)} in ${named(element, el)}`;
        if (kind === "hover" || kind === "focus") return `Pointed at ${named(element, el)}`;
        if (kind === "scroll") return "Scrolled the page";
        if (kind === "drag") return `Dragged ${named(element, el)}`;
        if (kind.endsWith("_at")) return "Acted on a point on the page";
        return `Did "${shownText(kind || "?", 20)}" on the page`;
    }
  }
  switch (t) {
    case "navigate_page":
      return input.url ? `Opened ${urlOf(input)}` : `Went ${String(input.action ?? "to a page")}`;
    case "new_page":
    case "new_hidden_page":
      return `Opened ${urlOf(input)} in a new tab`;
    case "take_snapshot":
    case "take_enhanced_snapshot":
      return "Read the page";
    case "get_page_content":
      return "Read the page's text";
    case "get_page_links":
      return "Listed the page's links";
    case "take_screenshot":
      return "Took a screenshot";
    case "click":
      return `Clicked ${named(element, el)}`;
    case "fill":
    case "type":
      return `Typed into ${named(element, el)}`;
    case "press_key":
      return `Pressed ${String(input.key ?? "a key")}`;
    case "select_option":
      return `Chose ${quotedName(String(input.value ?? ""), 80)} in ${named(element, el)}`;
    case "act":
      return `${String(input.kind ?? "acted")} on ${String(el ?? "the page")}`;
    case "evaluate_script":
    case "evaluate":
      return "Ran a page script";
    case "save_lesson":
      return "Wrote down a lesson";
    case "end_job":
      return input.ending === "done" ? "Says the job is done" : input.ending === "needs_user" ? "Needs you" : "Says it can't be done";
    case "open_browser":
      return "Opened BrowserOS";
    case "browser_status":
      return "Checked the browser";
    case "past_jobs":
      return "Looked at your recent jobs";
    case "check_address":
      return `Checked the address ${shownText(String(input.address ?? ""), 80)}`;
    case "search_dashboard":
      return `Searched the dashboard for ${quotedName(String(input.query ?? ""), 80)}`;
    default:
      if (tool.startsWith("mcp__browseros__")) return `Used BrowserOS's ${JSON.stringify(t)}`;
      return words(tool).replace(/^./, (c) => c.toUpperCase());
  }
}

/** A call the user said no to, by what didn't happen ("Didn't open a new tab: ...") (the #11 live findings, F3). */
export function refusedTitle(tool: string, input: Record<string, unknown>, element?: Element): string {
  const said = effectOf(tool, input, element?.name?.trim() ? ` ${quotedName(element.name, 80)}` : "");
  return `Didn't ${said.charAt(0).toLowerCase()}${said.slice(1)}`;
}

// A field whose value must never be stored (decision 70: three bullets).
const MASK = "\u2022\u2022\u2022";
// vb-t6-31-L2: PINs, passphrases, SSNs and password fields with no label (their snapshot line) too.
const SECRET = /\b(password|passcode|passphrase|passwd|pin|one-time|otp|verification code|security code|security answer|ssn|social security|card number|cvc|cvv)\b/i;

/** A tool's input as stored: JSON, with what was typed into a secret field written as three bullets (MASK). */
export function inputFor(input: Record<string, unknown>, element?: { name: string; label?: string; line?: string }): string {
  const secret = element && SECRET.test(`${element.name} ${element.label ?? ""} ${element.line ?? ""}`);
  const shown = secret ? { ...input, ...(typeof input.text === "string" ? { text: MASK } : {}), ...(typeof input.value === "string" ? { value: MASK } : {}) } : input;
  return JSON.stringify(shown);
}

/** A tool result's text (images are named, never kept), as a one-line summary and the full text. */
export function resultOf(content: unknown): { summary: string; full: string; image: boolean } {
  const parts = typeof content === "string" ? [{ type: "text", text: content }] : Array.isArray(content) ? (content as { type?: string; text?: unknown }[]) : [];
  let image = false;
  const texts: string[] = [];
  for (const p of parts) {
    if (p?.type === "image") image = true;
    else if (typeof p?.text === "string") texts.push(p.text);
  }
  const full = texts.join("\n");
  const summary = full.trim() ? shownText(full.replace(/\s+/g, " "), 300) : image ? "(an image)" : "(no output)";
  return { summary, full, image };
}

export const REASONING = "Reasoning (Claude's summary)";
