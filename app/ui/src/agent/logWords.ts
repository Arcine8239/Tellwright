import type { TFunction } from "i18next";
import { shown } from "./text";

/** One Activity line as the user reads it (t6-26, G6). */
export type LogLine = {
  text: string;
  /** A step the agent takes on its own (never asked): hidden until the user asks for every step. */
  routine: boolean;
  tone?: "warning";
};

const WHISPER = "mcp__whisper__";

// The gate's FREE set (app/ai/agent/src/gate.ts): Whisper tools that never ask. An allowed one is a
// routine step; everything else (an ask, a denial, a browser step, a result) stays in view.
const ROUTINE = new Set([
  "create_tab",
  "add_block",
  "append_rows",
  "append_items",
  "describe_block",
  "get_tab",
  "list_notes",
  "read_note",
  "list_shortcuts",
  "start_timer",
  "route_to_sonnet",
  // Agent AI: also free.
  "now",
  "search_dashboard",
]);

const WHISPER_WORDED = new Set([
  ...ROUTINE,
  "update_block",
  "remove_block",
  "pin_block",
  "write_note",
  "delete_note",
  "remember_shortcut",
  "schedule_job",
]);

// BrowserOS tools, grouped by what the user would call them.
const BROWSER_WORDED: Record<string, string> = {
  navigate_page: "open",
  new_page: "open",
  new_hidden_page: "open",
  take_snapshot: "read",
  take_enhanced_snapshot: "read",
  get_page_content: "read",
  get_page_links: "read",
  get_dom: "read",
  search_dom: "read",
  take_screenshot: "read",
  list_pages: "tabs",
  get_active_page: "tabs",
  list_windows: "tabs",
  list_tab_groups: "tabs",
  wait_for: "wait",
  click: "click",
  type: "type",
  fill: "form",
  evaluate_script: "script",
  close_page: "close",
  // #11 live test F3: the 24 tools the installed BrowserOS exposes (Agent AI's list, from its
  // tools/list), worded to match Agent AI's own summaries.
  tabs: "tabsTool",
  tab_groups: "tabGroups",
  windows: "windows",
  navigate: "open",
  snapshot: "read",
  read: "read",
  grep: "search",
  diff: "diff",
  screenshot: "screenshot",
  pdf: "pdf",
  wait: "wait",
  act: "act",
  download: "download",
  upload: "upload",
  history: "history",
  evaluate: "script",
  run: "script",
  connector_mcp_servers: "appConnect",
  execute_action: "appAction",
  discover_server_categories_or_actions: "appLookup",
  get_category_actions: "appLookup",
  get_action_details: "appLookup",
  search_documentation: "appLookup",
  handle_auth_failure: "appSignIn",
};

// "can_use_tool <tool> <tool_use_id>: allow|deny", and since Agent AI's t6-26 a denial carries
// " (<reason>)" (gate.ts canUseTool). Both forms are read.
const GATE = /^can_use_tool (\S+) \S+: (allow|deny)(?: \(([\s\S]*)\))?$/;
const TOOL_ID = /\s*\btoolu_[A-Za-z0-9_-]+/g;
const MCP_NAME = /\bmcp__[A-Za-z0-9-]+__([A-Za-z0-9_]+)/g;
const SERVER = /^mcp__([A-Za-z0-9-]+)__(.+)$/;
// t6-32 (decision 71): "auto (<rule id>): <tool> <input JSON>" for a step the agent took on its own.
// The input is never shown (it can hold typed text); the tool is a BrowserOS short name.
const AUTO = /^auto \((\w+)\): (\S+)/;
// Auto steps that only look, or only change Whisper (and can be undone), so they sit with the routine
// steps behind "Show every step". Decision 79: a page script always asks now, and one that ran on its
// own (older history, read_only_script) can have read, changed or sent anything, so it is not routine.
const ROUTINE_AUTO = new Set(["reading", "whisper"]);

const readable = (name: string) => name.replace(/_/g, " ");

/**
 * Markdown as plain text, line by line (G10): list items keep a bullet; headings, quotes, fences,
 * links, images, code and emphasis keep only their words. Never HTML: the result is rendered as text.
 */
export function plainText(md: string): string {
  return md
    .split(/\r?\n/)
    .filter((line) => !/^\s*```/.test(line))
    .map((line) =>
      line
        .replace(/^\s{0,3}#{1,6}\s+/, "")
        .replace(/^\s*>\s?/, "")
        .replace(/^(\s*)[-*+]\s+/, "$1• ")
        .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
        .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
        .replace(/`([^`]+)`/g, "$1")
        .replace(/(\*\*|__)(?=\S)(.*?\S)\1/g, "$2")
        .replace(/(^|[^\w*])\*(?=\S)([^*]*?\S)\*(?![\w*])/g, "$1$2")
        .replace(/(^|\W)_(?=\S)([^_]*?\S)_(?!\w)/g, "$1$2"),
    )
    .join("\n");
}

/** Which wording a tool takes: by its mcp__ server, or for a bare name, by looking the name up. */
function wording(tool: string): { key: string; name?: string } {
  const server = SERVER.exec(tool);
  const name = server ? server[2] : tool;
  if ((!server || server[1] === "whisper") && WHISPER_WORDED.has(name)) return { key: name };
  if ((!server || server[1] === "browseros") && BROWSER_WORDED[name]) return { key: `browser_${BROWSER_WORDED[name]}` };
  if (server?.[1] === "browseros") return { key: "browser_other", name: readable(name) };
  return { key: "other", name: server ? readable(name) : name };
}

/** A tool as a request's chip names it: what the action does ("Fill in a form field"), never mcp__. */
export function toolLabel(tool: string, t: TFunction): string {
  const w = wording(tool);
  return t(`agent.activity.ask.${w.key}`, { name: w.name });
}

/** A stored log line in the user's words: gate lines worded, markdown made plain, no tool ids or mcp__ names. */
export function describeLog(raw: string, t: TFunction): LogLine {
  // vc-dfp-L3: an activity line shows no hidden or direction controls.
  const text = shown(raw);
  const auto = AUTO.exec(text.trim());
  if (auto) {
    const [, rule, tool] = auto;
    const w = wording(SERVER.test(tool) ? tool : `mcp__browseros__${tool}`);
    return {
      text: t("agent.activity.onItsOwn", { action: t(`agent.activity.done.${w.key}`, { name: w.name }) }),
      routine: ROUTINE_AUTO.has(rule),
    };
  }
  const gate = GATE.exec(text.trim());
  if (!gate)
    return { text: plainText(text.replace(TOOL_ID, "").replace(MCP_NAME, (_m, n: string) => readable(n))), routine: false };
  const [, tool, behavior, reason] = gate;
  const w = wording(tool);
  if (behavior === "deny") {
    const words = t(`agent.activity.denied.${w.key}`, { name: w.name });
    const why = reason?.trim() ? plainText(reason.trim().replace(TOOL_ID, "")) : "";
    return { text: why ? `${words}: ${why}` : words, routine: false, tone: "warning" };
  }
  // The gate's allow for an auto step repeats its own "auto (...)" line, so it waits with the routine ones.
  const routine =
    /^auto: /.test(reason?.trim() ?? "") || (tool.startsWith(WHISPER) && ROUTINE.has(tool.slice(WHISPER.length)));
  return { text: t(`agent.activity.done.${w.key}`, { name: w.name }), routine };
}

// RequestRow.rule ids (Agent AI, t6-32): the class of action that made it ask.
const RULES = new Set([
  "sends_to_people",
  "money",
  "deletes",
  "account_settings",
  "upload",
  "download",
  "form_submit",
  "confirms",
  "unknown_element",
  "outside_whisper",
  "existing_document",
  "pinned_block",
  "repeating_job",
  "page_script",
  "unknown_page",
  "unknown_action",
  "sends_data_in_link",
  // Agent AI 06e6cb9: reading the user's browsing history (private, and it would go to the model).
  "browsing_history",
  // Decisions 82 and 83 (Agent AI's browse security fix).
  "types_into_unnamed_site",
  "many_unnamed_sites",
  "local_address",
  "insecure_link",
  "landed_on_user_content",
]);

/** Why an action asks, from its rule id: "Asks because it sends something to other people." Null for none. */
export function ruleWords(rule: string | null | undefined, t: TFunction): string | null {
  if (!rule) return null;
  return t(`agent.rules.${RULES.has(rule) ? rule : "other"}`);
}
