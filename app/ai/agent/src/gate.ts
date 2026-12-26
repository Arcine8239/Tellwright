// The approval gate. Deny by default: only the read-only list runs without the user's yes.
// PreToolUse defers every gated call that has no stored answer (the job pauses); canUseTool is the backstop.
import { CAUSES } from "./cause.ts";
import { createHash } from "node:crypto";
import { z } from "zod";
import { CATALOGUE } from "./catalogue.ts";
import { canonicalEvery, describeEvery, EVERY_FORMS, suggestEvery } from "./schedule.ts";
import { quiet, actProblem, usedFields, browserVerdict, hasRule, linkUrls, needsLinkText, noteAllowed, noteFocus, type Focus, pageLinks, type PageLink, RULE, siteWords, type Verdict, type View } from "./policy.ts";
import { isFileUrl, isUploadTool, needsSite, uploadPaths } from "./target.ts";
import type { CanUseTool, HookCallback, PermissionResult, PreToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";

export const HAIKU = "claude-haiku-5-5";
export const SONNET = "claude-sonnet-5-5";
export const ALLOWED_MODELS = [HAIKU, SONNET];

export type Shortcut = { name: string; steps: string };
// origins: hostnames named in the job or a shortcut; urls: exact URLs named there; current: the open tab's hostname;
// approved: tool_use_id -> the exact input the user said yes to, so whisper's tools forward it unchanged to the core.
// drafts (t6-32, decision 71 amendment 2): pages where the agent opened a new document in this job, so
// typing there is auto.
export type Ctx = {
  origins: Set<string>;
  urls: Set<string>;
  // d332: the links of the page the agent last read, to judge an address it opens later.
  read?: PageLink[];
  // d340: the gate's record of the focus, and what it will be once the call's result says it worked.
  focus?: Map<string, Focus>;
  focusing?: Map<string, Focus & { key: string }>;
  current?: string;
  approved: Map<string, Record<string, unknown>>;
  drafts: Set<number>;
  // d233: the job has opened or seen a file: page, so going back or forward asks.
  file?: boolean;
  // Decision 80: the words of the user's own job text (a site named in words counts as given).
  words: Set<string>;
  // Decision 81: full domains the job's own text names ("wikipedia.org", "bbc.co.uk").
  domains: Set<string>;
  // Decision 83 (8): free hops this job made to hosts the user didn't give or name, and whether the user
  // allowed going past 20. (10): http addresses this job opened as https.
  hops: number;
  manyOk: boolean;
  upgraded: Set<string>;
  // Decision 83 (9): a click landed on a user-content host or redirector, so the next action asks; and
  // the look at where the last click landed, which the gate waits for before its next verdict.
  tripped: boolean;
  landing?: Promise<void>;
  // The CoS's ruling on 83: the Google document id each page's own "new document" action landed on.
  draftDocs: Map<number, string>;
  // Decision 83.8: words the job names only by a phrase (hints), and the registrable domains of those
  // the agent reached from a search-engine results page (then given). `words` holds the well-known ones.
  hints: Set<string>;
  confirmed: Set<string>;
  // B2 (b): an address did not load in this job: nothing found afterwards is confirmed.
  addressFailed?: boolean;
  // B+5: pages that asked for a sign-in, each at the address it did.
  signIn?: Map<number, string | undefined>;
  // Tabs, windows and tab groups this job opened (from its own new/create results): closing is free.
  opened: { tabs: Set<number>; windows: Set<number>; groups: Set<string> };
  // vc-t6-32-M1: pages where the agent typed into a form field in this job (-1: a page it didn't name).
  typed: Set<number>;
  // vb-hunt-a-M9: each block's version as the agent last read it (get_tab), or as the gate saw it when it
  // asked about a change to a block the agent never read; an update names it, so a change made meanwhile
  // (another job's rows, the user's edit while the yes waited) is never silently dropped.
  versions?: Map<number, number>;
};
// A block's provenance, from the core (get_block). undefined: no such block.
// fields: the block's latest stored fields, so a partial update can be checked merged.
// version (vb-hunt-a-M9): the block's version now, when the core gives it.
export type BlockInfo = { origin: "agent" | "user"; user_edited: boolean; block_type: string; pinned?: boolean; fields?: Record<string, unknown>; version?: number };

// update_block is a partial merge (chief of staff, t8-vf-21): given keys replace, null removes, the rest stay.
export function mergePatch(base: Record<string, unknown>, patch: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = { ...base };
  for (const [k, v] of Object.entries(patch)) {
    // Never a key that reaches an object's prototype (Verification B round 3).
    if (k === "__proto__" || k === "constructor" || k === "prototype") continue;
    if (v === null) delete out[k];
    else out[k] = v;
  }
  return out;
}
export type BlockLookup = (blockId: number) => Promise<BlockInfo | undefined>;
// created and snapshot are the request's own, kept across a restart; restored: this process resumed it.
// url: the page the card named (d233).
export type Pending = { id: string; tool: string; hash: string; created: number; snapshot?: string; restored?: boolean; url?: string };

const BROWSEROS = "mcp__browseros__";
const WHISPER = "mcp__whisper__";
// BrowserOS's reads (decision 12), each free only with exactly its read-only parameters (BrowserOS-agent
// apps/server/src/tools, v0.46.0 surface). Strict: any other field (a script, an expression, an action, a file path) asks.
const page = z.number().int();
const READS: Record<string, z.ZodType> = Object.fromEntries(
  Object.entries({
    take_snapshot: { page },
    take_enhanced_snapshot: { page },
    get_page_content: { page, selector: z.string().optional(), viewportOnly: z.boolean().optional(), includeLinks: z.boolean().optional(), includeImages: z.boolean().optional() },
    get_page_links: { page },
    get_dom: { page, selector: z.string().optional() },
    search_dom: { page, query: z.string(), limit: z.number().int().min(1).max(200).optional() },
    // Inline only: BrowserOS's take_screenshot returns the image and writes no file (save_screenshot does, and asks).
    take_screenshot: { page, format: z.enum(["png", "jpeg", "webp"]).optional(), quality: z.number().min(0).max(100).optional(), fullPage: z.boolean().optional() },
    list_pages: {},
    get_active_page: {},
    list_windows: {},
    list_tab_groups: {},
    wait_for: { page, text: z.string().optional(), selector: z.string().optional(), timeout: z.number().min(0).max(30_000) },
    // t6-32 (decision 71): reading is auto, the browser's history and bookmarks included.
    get_bookmarks: {},
    search_bookmarks: { query: z.string() },
  }).map(([name, shape]) => [`${BROWSEROS}${name}`, z.strictObject(shape)]),
);
const FREE = new Set([
  `${WHISPER}create_tab`,
  `${WHISPER}add_block`,
  `${WHISPER}append_rows`,
  `${WHISPER}append_items`,
  `${WHISPER}describe_block`,
  `${WHISPER}get_tab`,
  `${WHISPER}list_notes`,
  `${WHISPER}read_note`,
  `${WHISPER}list_shortcuts`,
  `${WHISPER}start_timer`,
  `${WHISPER}route_to_sonnet`,
  `${WHISPER}now`,
  `${WHISPER}search_dashboard`,
  `${WHISPER}list_schedules`,
  `${WHISPER}end_job`,
  // AI-14: what may go into a lesson is checked before it leaves (lessons.ts).
  `${WHISPER}save_lesson`,
  // B+1: it looks up only addresses the user gave (address.ts).
  `${WHISPER}check_address`,
  // B+2, B+3: looks at the app's own records.
  `${WHISPER}browser_status`,
  `${WHISPER}past_jobs`,
  // A3: starting the user's own browser.
  `${WHISPER}open_browser`,
]);
// Ruling R1: free only on a block the agent made that the user hasn't edited since; the core says which.
const BLOCK_CHANGE = new Set([`${WHISPER}update_block`, `${WHISPER}remove_block`, `${WHISPER}pin_block`]);
const APPEND = new Set([`${WHISPER}append_rows`, `${WHISPER}append_items`]);
// d326: the free tools that add to the Dashboard; their step says so, not the other Whisper tools' line.
const ADDS = new Set([`${WHISPER}create_tab`, `${WHISPER}add_block`, `${WHISPER}append_rows`, `${WHISPER}append_items`]);
// Decisions 14 and 19: a field marked job_text stores job text that a click runs later (standing
// behaviour, like a schedule), so setting or changing one asks, and so does adding to a block that has
// one. Removing or pinning adds no job.
const jobTexts = (type: unknown, fields: unknown) => (typeof type === "string" ? CATALOGUE.jobTexts(type, fields) : []);
const holdsJobs = (type: string) => CATALOGUE.jobText(type).length > 0;
// Any job text these fields or items set, whatever the block type (for a request's summary).
const anyJobTexts = (v: unknown) => [...new Set(CATALOGUE.types.flatMap((t) => CATALOGUE.jobTexts(t, v)))];
const NAVIGATE = new Set([`${BROWSEROS}navigate_page`, `${BROWSEROS}new_hidden_page`, `${BROWSEROS}new_page`, `${BROWSEROS}navigate`, `${BROWSEROS}tabs`]);
// Amendment 2: addresses that open a new, empty document.
const NEW_DOC = /^(docs|sheets|slides|forms|sites|word|excel|powerpoint|notion|keep)\.new\/?$|^docs\.google\.com\/(document|spreadsheets|presentation|forms)\/(u\/\d+\/)?create|^(www\.)?notion\.so\/new/i;
export const isNewDocument = (u: URL) => NEW_DOC.test(`${u.hostname}${u.pathname}`.toLowerCase());
const LATE_MS = 60_000;

const URLS = /https?:\/\/[^\s"'<>),]+/gi;
const HOSTS = /\b(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}\b/gi;
// vb-eg-filehost-L1: "README.md" or "deploy.sh" in a job is a file, though anyone can register those
// endings. A bare name with one of them is a site only when written as an address: https://, www., a
// path after it, or after an @.
const FILE_ENDINGS = new Set(["md", "py", "sh", "zip", "mov", "rs", "pl", "ml", "pm", "ps", "tf", "mk"]);

// The hosts a text names as sites, and the text with each file name swapped for "the file", so
// "open notes.md" makes no site hint of "notes".
function namedHosts(text: string): { hosts: string[]; prose: string } {
  // A URL names its own host only, never a file or another site in its path or query.
  const bare = text.replace(URLS, (u) => {
    try {
      return `//${new URL(u).hostname}`;
    } catch {
      return " ";
    }
  });
  const hosts: string[] = [];
  const files: string[] = [];
  for (const m of bare.matchAll(HOSTS)) {
    const name = m[0];
    const h = name.toLowerCase();
    const before = bare.slice(Math.max(0, m.index - 2), m.index);
    // A step in a path (src/main.rs, C:\work\notes.md) is no host.
    const inPath = before.endsWith("\\") || (before.endsWith("/") && before !== "//");
    const address = before === "//" || before.endsWith("@") || h.startsWith("www.") || bare[m.index + name.length] === "/";
    if (inPath || (!address && FILE_ENDINGS.has(h.slice(h.lastIndexOf(".") + 1)))) files.push(name);
    else hosts.push(h);
  }
  return { hosts, prose: files.reduce((t, f) => t.split(f).join(" the file "), text) };
}

/** The hosts a text names as sites, by the same rules as newCtx. */
export const hostsIn = (text: string) => namedHosts(text).hosts;

export function newCtx(text: string, shortcuts: Shortcut[]): Ctx {
  const all = [text, ...shortcuts.map((s) => s.steps)].join("\n");
  const urls = new Set(all.match(URLS) ?? []);
  const origins = new Set(namedHosts(all).hosts);
  // Only the job's own text: a shortcut's steps are the user's too, but the ruling names the job.
  // Decision 83 (6) and 83.8: only the words it uses as a site; a phrase alone makes a hint.
  const job = namedHosts(text);
  const { grants: words, hints } = siteWords(job.prose);
  const domains = new Set(job.hosts);
  return {
    origins,
    urls,
    approved: new Map(),
    drafts: new Set(),
    typed: new Set(),
    words,
    domains,
    opened: { tabs: new Set(), windows: new Set(), groups: new Set() },
    hops: 0,
    manyOk: false,
    upgraded: new Set(),
    tripped: false,
    draftDocs: new Map(),
    hints,
    confirmed: new Set(),
  };
}

function url(input: Record<string, unknown>): URL | undefined {
  try {
    return typeof input.url === "string" ? new URL(input.url) : undefined;
  } catch {
    return undefined;
  }
}

// t6-32 (decision 71): of Whisper's own tools, those that edit the person's notes and the like, or
// schedule a job (amendment 3), ask; the others run without asking.
const WHISPER_ASK: Record<string, string> = {
  [`${WHISPER}schedule_job`]: RULE.repeating,
  [`${WHISPER}cancel_schedule`]: RULE.repeating,
  [`${WHISPER}write_note`]: RULE.document,
  [`${WHISPER}delete_note`]: RULE.deletes,
  [`${WHISPER}remember_shortcut`]: RULE.account,
};
// Browser calls the policy decides from the page itself (the gate's own snapshot and URL).
const LOOKS = new Set(["click", "check", "uncheck", "select_option", "select", "drag", "fill", "type", "press_key", "act"].map((t) => `${BROWSEROS}${t}`));
// B+5: the calls that do something on a page.
const ACTS = new Set(["act", "click", "check", "uncheck", "select_option", "select", "drag", "fill", "type", "press_key", "upload", "upload_file", "download", "handle_dialog", "evaluate", "evaluate_script"]);
// session: the BrowserOS session handle the call carries (page ids are per session), so the gate's own
// look is at the same page the call acts on.
// url: the page's address alone (no page: the front tab's), which every call on a page is checked
// against (d233).
export type See = ((page: number | undefined, links?: boolean, session?: string) => Promise<View>) & {
  url?: (page: number | undefined, session?: string) => Promise<string | undefined>;
};
export const sessionOf = (input: Record<string, unknown>) => (typeof input.session === "string" && input.session ? input.session : undefined);
// t6-32 (the CoS's ruling on decision 71): whether a note by that name exists, from the core. "new"
// only on the core's own not_found; anything else counts as unknown, so it asks.
export type NoteLookup = (name: string) => Promise<"new" | "exists" | "unknown">;
export type Judged = { kind: "free" | "ask" | "missing" | "refuse"; rule: string; view?: View; url?: string };
// d340: what a refused "type" is told, so the agent can do it a way the gate can judge.
export const TYPE_REFUSED = "Tellwright can't tell that a text field has the focus, so it didn't type. Use act kind=fill with the field's ref.";

// The verdict without the core's word on a block, and with the page as `view` shows it (none: unknown).
function judgeNow(tool: string, input: Record<string, unknown>, ctx: Ctx, view: View): Verdict {
  if (tool === `${WHISPER}add_block` && jobTexts(input.block_type, input.fields).length > 0) return { kind: "ask", rule: RULE.repeating };
  if (FREE.has(tool)) return { kind: "free", rule: ADDS.has(tool) ? RULE.dashboard : RULE.whisper };
  if (tool in WHISPER_ASK) return { kind: "ask", rule: WHISPER_ASK[tool] };
  if (tool in READS) return READS[tool].safeParse(input).success ? { kind: "free", rule: RULE.read } : { kind: "ask", rule: RULE.unknownAction };
  if (tool.startsWith(BROWSEROS)) return browserVerdict(tool, input, view, ctx);
  return { kind: "ask", rule: tool.startsWith(WHISPER) ? RULE.unknownAction : RULE.outside };
}

export function classify(tool: string, input: Record<string, unknown>, ctx: Ctx): "free" | "ask" {
  return judgeNow(tool, input, ctx, {}).kind === "free" ? "free" : "ask";
}

// The calls that return what their page shows.
const PAGE_READS = new Set(["snapshot", "read", "grep", "diff", "screenshot", "pdf", "wait", "take_snapshot", "take_enhanced_snapshot", "get_page_content", "get_page_links", "get_dom", "search_dom", "take_screenshot", "wait_for"]);
/** A BrowserOS call that returns what its page shows. */
export const isPageRead = (tool: string) => tool.startsWith(BROWSEROS) && PAGE_READS.has(tool.slice(BROWSEROS.length));
// Calls that read or act on what their page shows. Moving tabs about doesn't, nor does opening another address.
const ABOUT_TABS = new Set(["tabs", "windows", "tab_groups", "show_page", "move_page", "close_page", "group_tabs", "update_tab_group", "ungroup_tabs", "close_tab_group"]);
function touchesPage(tool: string, input: Record<string, unknown>): boolean {
  const t = tool.slice(BROWSEROS.length);
  return !ABOUT_TABS.has(t) && !(NAVIGATE.has(tool) && input.url !== undefined);
}

// d332: the links in what the agent read are where a later address may come from. No extra look: an
// address it took from a page is in the text it was given. A read with no link keeps the earlier ones.
export function noteRead(ctx: Ctx, tool: string, answer: string): void {
  if (!isPageRead(tool)) return;
  const links = pageLinks({ snapshot: answer, linkText: answer });
  if (links.length) ctx.read = links;
}

// The full verdict: the core's word on a block change ("missing": no such block, or the lookup failed,
// so the call is denied), and the page as the gate's own snapshot shows it for a browser action.
export async function judge(tool: string, input: Record<string, unknown>, ctx: Ctx, lookup: BlockLookup, see?: See, notes?: NoteLookup): Promise<Judged> {
  // d233: a call on a tab showing a file on this PC asks, a read included: its result goes to the model.
  // A read of a page whose address can't be told asks too, since it may be one.
  const at = pageOf(input);
  const reading = isPageRead(tool);
  let listed: string | undefined;
  if (see?.url && tool.startsWith(BROWSEROS) && (reading || (at !== undefined && touchesPage(tool, input)))) {
    const shown = await see.url(at, sessionOf(input)).catch(() => undefined);
    if (shown && isFileUrl(shown)) {
      ctx.file = true;
      return { kind: "ask", rule: RULE.outside };
    }
    // Whatever else is done on it returns what it shows, too.
    if (!shown) return { kind: "ask", rule: RULE.unknownPage };
    listed = shown;
  }
  // Creating a new note is the agent's own; replacing one asks (the core enforces the same).
  if (tool === `${WHISPER}write_note` && notes && typeof input.name === "string") {
    const state = await notes(input.name).catch(() => "unknown" as const);
    if (state === "new") return { kind: "free", rule: RULE.whisper };
  }
  if (BLOCK_CHANGE.has(tool) || APPEND.has(tool)) {
    if (!Number.isInteger(input.block_id)) return { kind: "missing", rule: RULE.whisper };
    const info = await lookup(input.block_id as number).catch(() => undefined);
    if (!info) return { kind: "missing", rule: RULE.whisper };
    if (APPEND.has(tool)) return holdsJobs(info.block_type) ? { kind: "ask", rule: RULE.repeating } : { kind: "free", rule: RULE.dashboard };
    if (tool === `${WHISPER}update_block` && jobTexts(info.block_type, input.fields).length > 0) return { kind: "ask", rule: RULE.repeating };
    // d326: the agent's own block that nobody edited is free to change unless it's pinned.
    const own = info.origin === "agent" && !info.user_edited;
    if (own && !info.pinned) return { kind: "free", rule: RULE.dashboard };
    return { kind: "ask", rule: tool === `${WHISPER}remove_block` ? RULE.deletes : own ? RULE.pinned : RULE.document };
  }
  // Fail closed: no look at the page makes its element unknown, and no list of its links offers none.
  // d332: a link pointing at an address judges it, so a navigation looks at the page even when the address
  // alone is free; one the user typed is theirs.
  if (NAVIGATE.has(tool)) {
    const first = judgeNow(tool, input, ctx, {});
    const settled = typeof input.url !== "string" || ctx.urls.has(input.url) || (first.kind === "ask" && first.rule !== RULE.link);
    if (settled || !see) return first;
    const view: View = {
      ...(await see(at, false, sessionOf(input)).catch(() => ({}))),
      ...(await see(at, true, sessionOf(input)).catch(() => ({}))),
    };
    return { ...judgeNow(tool, input, ctx, view), view };
  }
  let view: View = see && LOOKS.has(tool) ? await see(pageOf(input), false, sessionOf(input)).catch(() => ({})) : {};
  // d238: two answers from the tab list that differ (the page moved between the looks) name no page.
  if (listed && view.url && view.url !== listed) view = { ...view, url: undefined };
  // Decision 83 (9): a click on a link the snapshot shows no href for reads the page's links first.
  if (see && needsLinkText(tool, input, view, ctx)) {
    const l: View = await see(pageOf(input), true, sessionOf(input)).catch(() => ({}));
    view = { ...view, links: l.links, linkText: l.linkText };
  }
  return { ...judgeNow(tool, input, ctx, view), view };
}

export async function kind(tool: string, input: Record<string, unknown>, ctx: Ctx, lookup: BlockLookup, see?: See, notes?: NoteLookup): Promise<Judged["kind"]> {
  return (await judge(tool, input, ctx, lookup, see, notes)).kind;
}

// Text from the model, shown to the user exactly: JSON-quoted, then escaped by the one shared rule
// (visible(), below; t8-vf-100, vf-101), so it can't break a line, reorder or hide what they read.
const quote = (s: string) => visible(JSON.stringify(s));

// What the user sees in the request. A block that stores job text lists each exact text (decisions 14, 19).
// P0 (installer #10): an ask names its effect ("Open a new tab: en.wikipedia.org/wiki/Main_Page"),
// never just the tool's name; a tool Whisper doesn't know says so and shows what it would send.
function where_(raw: unknown): string {
  try {
    const u = new URL(String(raw));
    // d233: a file: address (or any other that isn't the web) is shown whole, with its scheme.
    if (u.protocol !== "http:" && u.protocol !== "https:") return visible(u.href);
    return shownText(`${u.hostname}${u.pathname === "/" ? "" : u.pathname}${u.search}${u.hash}`, 200);
  } catch {
    return shownText(JSON.stringify(raw ?? null), 200);
  }
}
// The #11 live findings (F2, F3): what a call would do, in plain words, for every tool: the ask's
// summary and title never show a raw tool name or its arguments (the request's detail has the whole
// action). `where` is the element and site (" button "Send" on mail.example.com"), when known.
const lower = (v: unknown) => (typeof v === "string" ? v.toLowerCase() : "");
const idOf = (v: unknown) => shownText(String(v ?? "?"), 20);
// The site part of `where` alone (" on mail.example.com"), for an action that names no element.
const siteOnly = (where: string) => / on (an unknown site|\S+)$/.exec(where)?.[0] ?? "";
// " in <element> on <site>" for a key press or a choice; " on <site>" when there's no element.
const inWhere = (where: string) => (where && !where.startsWith(" on ") ? ` in${where}` : where);
const ACT: Record<string, string> = {
  click: "Click", dblclick: "Double-click", doubleclick: "Double-click", type: "Type into", fill: "Type into", hover: "Point at",
  focus: "Focus", check: "Tick", uncheck: "Untick", scroll: "Scroll", drag: "Drag",
};
const AT: Record<string, string> = { click_at: "Click a point on the page", type_at: "Type at a point on the page", hover_at: "Point at a point on the page", drag_at: "Drag across the page" };
const CONNECTOR_LOOKUPS = new Set(["discover_server_categories_or_actions", "get_category_actions", "get_action_details", "search_documentation"]);
const appName = (input: Record<string, unknown>) =>
  typeof input.server_name === "string" && input.server_name.trim() ? shownText(input.server_name, 120) : "an app the call doesn't name";
// d233: a path in full, its backslashes as they are; one holding a quote is JSON-quoted so it can't end early.
const pathShown = (p: unknown) => (typeof p === "string" && !p.includes('"') ? `"${visible(p)}"` : visible(JSON.stringify(p)));
function browserEffect(t: string, input: Record<string, unknown>, where: string): string {
  const action = lower(input.action);
  const kind = lower(input.kind);
  switch (t) {
    case "tabs":
      if (["new", "open", "create"].includes(action)) return input.url === undefined ? "Open a new tab" : `Open a new tab: ${where_(input.url)}`;
      if (action === "close") return `Close tab ${idOf(input.tabId ?? input.page ?? input.id)}`;
      if (action === "list") return "List the open tabs";
      if (["switch", "select", "activate", "focus", "active"].includes(action)) return `Switch to tab ${idOf(input.tabId ?? input.page ?? input.id)}`;
      return action ? `Change the browser's tabs (${shownText(action, 20)})` : "Change the browser's tabs";
    case "windows":
      if (action === "list") return "List the browser windows";
      if (action === "create") return "Open a new browser window";
      if (["activate", "focus"].includes(action)) return `Switch to window ${idOf(input.windowId)}`;
      if (action === "close") return `Close window ${idOf(input.windowId)}`;
      return action ? `Change the browser's windows (${shownText(action, 20)})` : "Change the browser's windows";
    case "tab_groups":
      if (action === "list") return "List the tab groups";
      if (action === "create") return "Group tabs";
      if (action === "update") return "Change a tab group";
      if (action === "ungroup") return "Ungroup tabs";
      if (action === "close") return "Close a tab group";
      return "Change the browser's tab groups";
    case "navigate":
    case "navigate_page":
      if (input.url !== undefined) return `Open ${where_(input.url)}`;
      if (action === "back") return "Go back";
      if (action === "forward") return "Go forward";
      if (action === "reload") return "Reload the page";
      return "Open a page";
    case "new_page":
    case "new_hidden_page":
      return input.url === undefined ? "Open a new tab" : `Open a new tab: ${where_(input.url)}`;
    case "snapshot":
    case "take_snapshot":
    case "take_enhanced_snapshot":
    case "get_dom":
    case "search_dom":
      return "Read the page";
    case "read":
      return lower(input.format) === "links" ? "List the page's links" : "Read the page's text";
    case "get_page_content":
      return "Read the page's text";
    case "get_page_links":
      return "List the page's links";
    case "grep":
      return "Search the page";
    case "diff":
      return "Check what changed on the page";
    case "screenshot":
    case "take_screenshot":
      return "Take a screenshot";
    case "pdf":
    case "save_pdf":
    case "print_to_pdf":
      return "Save the page as a PDF";
    case "save_screenshot":
      return "Save a screenshot to a file";
    case "wait":
    case "wait_for":
      return "Wait for the page";
    case "history":
    case "search_history":
    case "get_recent_history":
      return "Read your browsing history";
    case "get_bookmarks":
    case "search_bookmarks":
      return "Read your bookmarks";
    case "list_pages":
    case "get_active_page":
      return "List the open tabs";
    case "list_windows":
      return "List the browser windows";
    case "list_tab_groups":
      return "List the tab groups";
    case "show_page":
    case "move_page":
      return "Switch tabs";
    case "close_page":
      return `Close tab ${idOf(input.page)}`;
    case "group_tabs":
      return "Group tabs";
    case "update_tab_group":
      return "Change a tab group";
    case "ungroup_tabs":
      return "Ungroup tabs";
    case "close_tab_group":
      return "Close a tab group";
    case "evaluate":
    case "evaluate_script":
    case "run":
      return "Run a script on the page";
    case "connector_mcp_servers":
      return input.server_name === undefined ? "List the apps BrowserOS can connect to" : `Connect ${appName(input)} to BrowserOS`;
    case "execute_action":
      return `Run an action in a connected app (${appName(input)}: ${shownText(String(input.action_name ?? "?"), 120)})`;
    case "handle_auth_failure":
      return input.intention === "save_auth_data" ? `Save sign-in details for ${appName(input)}` : `Sign in to ${appName(input)}`;
    case "act":
      if (AT[kind]) return `${AT[kind]}${siteOnly(where)}`;
      if (Array.isArray(input.fields)) return `Fill in several fields${siteOnly(where)}`;
      if (["press", "press_key", "key"].includes(kind)) return `Press ${shownText(String(input.key ?? "a key"), 30)}${inWhere(where)}`;
      if (kind === "select") return `Choose ${quote(String(input.value ?? ""))}${inWhere(where)}`;
      return ACT[kind] ? `${ACT[kind]}${where}` : `Do ${quote(kind || "?")} on the page${siteOnly(where)}`;
    case "click":
      return `Click${where}`;
    case "hover":
      return `Point at${where}`;
    case "fill":
    case "type":
      return `Type into${where}`;
    case "press_key":
      return `Press ${shownText(String(input.key ?? "a key"), 30)}${inWhere(where)}`;
    case "check":
      return `Tick${where}`;
    case "uncheck":
      return `Untick${where}`;
    case "select_option":
    case "select":
      return `Choose ${quote(String(input.value ?? ""))}${inWhere(where)}`;
    case "drag":
      return `Drag${where}`;
    case "upload":
    case "upload_file":
      return `Upload ${uploadPaths(input).map(pathShown).join(", ") || "a file the call doesn't name"}${where && !where.startsWith(" on ") ? ` to${where}` : where}`;
    case "download":
    case "download_file":
      return `Download${where}`;
    case "handle_dialog":
      return `${input.accept === false ? "Dismiss" : "Accept"} the page's dialog${siteOnly(where)}`;
    default:
      if (CONNECTOR_LOOKUPS.has(t)) return "Look up what a connected app can do";
      return `Use BrowserOS's ${JSON.stringify(t)} (Tellwright doesn't know what it does)`;
  }
}
const blockOf = (input: Record<string, unknown>) => `block ${idOf(input.block_id)}`;
function whisperEffect(t: string, input: Record<string, unknown>): string {
  switch (t) {
    case "write_note":
      return `Replace the note ${quote(String(input.name ?? ""))}`;
    case "delete_note":
      return `Delete the note ${quote(String(input.name ?? ""))}`;
    case "remember_shortcut":
      return `Save the shortcut ${quote(String(input.name ?? ""))}`;
    case "update_block":
      return `Change one of your blocks (${blockOf(input)})`;
    case "remove_block":
      return `Remove one of your blocks (${blockOf(input)})`;
    case "pin_block":
      return `Pin one of your blocks (${blockOf(input)})`;
    case "add_block":
      return `Add a block (${shownText(String(input.block_type ?? "?"), 40)})`;
    case "append_rows":
    case "append_items":
      return `Add to a block (${blockOf(input)})`;
    case "cancel_schedule":
      return `Cancel repeating job ${idOf(input.id)}`;
    default:
      return `Use Tellwright's ${JSON.stringify(t)}`;
  }
}
/** What a call would do, in plain words (present tense), with no raw arguments. */
export function effectOf(tool: string, input: Record<string, unknown>, where = ""): string {
  if (tool.startsWith(BROWSEROS)) return browserEffect(tool.slice(BROWSEROS.length), input, where);
  if (tool.startsWith(WHISPER)) return whisperEffect(tool.slice(WHISPER.length), input);
  return `Use a tool outside Tellwright (${JSON.stringify(tool)})`;
}

export function summarize(tool: string, raw: Record<string, unknown>, where = ""): string {
  const input = usedFields(tool, raw);
  // t6-30 (decision 66, item 5): a new repeating job in plain words. The Agent page adds when it runs
  // (Whisper open, even with work mode off) under the request; the core's result says it too.
  if (tool === `${WHISPER}schedule_job` && typeof input.text === "string" && typeof input.every === "string") {
    const every = canonicalEvery(input.every) ?? input.every;
    return `Schedule the repeating job ${shownText(JSON.stringify(input.text), 300)} (${shownText(describeEvery(every), 80)})`;
  }
  const fields = input.fields as { buttons?: unknown } | undefined;
  const jobs = APPEND.has(tool) ? anyJobTexts({ buttons: input.items }) : anyJobTexts(fields);
  // The #11 live findings (F2): the effect in plain words; the arguments are in the request's detail.
  if (jobs.length === 0) return effectOf(tool, input, where);
  const head = effectOf(tool, input);
  // Buttons are named by their label; other job text (a form's submit template) is shown as it is.
  const labelled = Array.isArray(fields?.buttons) ? (fields!.buttons as { label?: unknown; job?: unknown }[]) : [];
  const lines = jobs.map((j) => {
    const b = labelled.find((x) => x?.job === j);
    return b ? `- ${quote(String(b.label ?? ""))} runs the job: ${quote(j)}` : `- runs the job: ${quote(j)}`;
  });
  return [`${head}: this block keeps job text that starts an agent job when you click it.`, ...lines].join("\n");
}

// The reason a call can never succeed, so it is denied before anyone is asked: the catalogue's (a bad
// block, an append the block can't take), or a schedule whose `every` isn't a form the core takes
// (t6-26: a form the core refuses, such as "30 minutes", is never approved first and asked again as "30m").
// Undefined when the call is fine, or not one checked here.
export async function precheck(tool: string, input: Record<string, unknown>, lookup: BlockLookup): Promise<string | undefined> {
  const extra = actProblem(tool, input);
  if (extra) return extra;
  if (isUploadTool(tool)) return uploadProblem(input);
  if (tool.startsWith(BROWSEROS) && url(input)?.protocol === "javascript:")
    return "A javascript: address is a page script with no site the user can check. Use evaluate, which names its page.";
  if (tool === `${WHISPER}schedule_job`) return scheduleProblem(input);
  if (tool === `${WHISPER}add_block`)
    return typeof input.block_type === "string" ? CATALOGUE.check(input.block_type, input.fields) : "add_block needs a block_type.";
  if (tool !== `${WHISPER}update_block` && !APPEND.has(tool)) return undefined;
  if (!Number.isInteger(input.block_id)) return undefined;
  const info = await lookup(input.block_id as number).catch(() => undefined);
  if (!info) return undefined; // kind() denies a missing block
  if (tool === `${WHISPER}update_block`) {
    // Checked as merged into the block's latest fields; the core checks the merged block again.
    // Fail closed (Verification B round 3, M1): with no stored fields there's nothing to check the merge against.
    if (!info.fields) return `Couldn't read block ${JSON.stringify(input.block_id)}'s fields to check this change. Try again.`;
    if (typeof input.fields !== "object" || input.fields === null || Array.isArray(input.fields)) return "update_block needs fields: an object.";
    return CATALOGUE.check(info.block_type, mergePatch(info.fields, input.fields as Record<string, unknown>));
  }
  const op = tool === `${WHISPER}append_rows` ? "append_rows" : "append_items";
  const entries = (op === "append_rows" ? input.rows : input.items) as unknown[];
  return Array.isArray(entries) ? CATALOGUE.checkAppend(info.block_type, op, entries, input.column as string | undefined) : undefined;
}

// d233: the card names each file by its full path, so a call it couldn't name exactly is refused.
const FULL_PATH = /^([A-Za-z]:[\\/]|[\\/])/;
const CLIMBS = /(^|[\\/])\.\.([\\/]|$)/;
const MAX_PATHS = 1500;
function uploadProblem(input: Record<string, unknown>): string | undefined {
  const paths = uploadPaths(input);
  if (paths.length === 0 || !paths.every((p): p is string => typeof p === "string" && FULL_PATH.test(p) && !CLIMBS.test(p)))
    return "upload needs each file's full path (C:/...), with no '..' in it, so the user can see which file it is.";
  if (paths.join("").length > MAX_PATHS) return "That upload names more files than the user can check at once. Upload fewer at a time.";
  return undefined;
}

function scheduleProblem(input: Record<string, unknown>): string | undefined {
  if (typeof input.text !== "string" || !input.text.trim() || input.text.length > 2000)
    return "schedule_job needs text: the job to run, 1 to 2000 characters.";
  if (canonicalEvery(input.every)) return undefined;
  const form = suggestEvery(input.every);
  return form
    ? `${JSON.stringify(input.every)} isn't a form schedule_job takes. Call it again with every: ${JSON.stringify(form)}.`
    : `${JSON.stringify(input.every ?? null)} isn't a form schedule_job takes: ${EVERY_FORMS}.`;
}

const missing = (input: Record<string, unknown>) => `No block ${JSON.stringify(input.block_id ?? null)} on the dashboard. Check the block id.`;

// A password or code field on the page: the agent stops and asks the user to sign in.
export function needsSignIn(snapshot: string): boolean {
  return snapshot
    .split("\n")
    .some((l) => /\btextbox\b/i.test(l) && /(password|passcode|one-time|verification code|\bcode\b|\botp\b|\b2fa\b)/i.test(l));
}

export const hashInput = (input: unknown) => createHash("sha256").update(JSON.stringify(input)).digest("hex");

// The target: the snapshot lines of the elements the call names (BrowserOS lists each as "[N] ..."), else the whole page.
export function target(snapshot: string, input: Record<string, unknown>): string {
  const ids = [input.element, input.sourceElement, input.targetElement].filter((v) => Number.isInteger(v));
  if (ids.length === 0) return snapshot;
  return snapshot
    .split("\n")
    .map((l) => l.trim())
    // Only the element's own line, the one that starts with its "[N]" (t8-vf-39: page text that mentions
    // "[N]" can't stand in for it).
    .filter((l) => ids.some((id) => l === `[${id}]` || l.startsWith(`[${id}] `)))
    .join("\n");
}

// Page text shown to the user can't break a line or reorder what they read (t8-vf-33): control, line and
// paragraph separator and bidi characters become spaces, and the text is capped.
// One escape for everything the user reads (t8-vf-100, vf-101, chief of staff's ruling): a character is
// shown as itself only if it's a plain space or a letter, number, punctuation or symbol (L, N, P, S) and
// not a known invisible one. A combining mark (M) is shown too, but only directly after a shown letter or
// number, at most MAX_MARKS in a row, so Hindi, Thai or Arabic read as themselves (follow-up 1).
// Everything else (controls, format and bidi characters, separators, marks with no base, unassigned and
// private-use) is written as an escape (backslash, u, 4 hex digits), a surrogate pair above U+FFFF, so
// JSON stays valid.
const BACKSLASH = String.fromCharCode(92);
const SHOWN = new RegExp(`^[${BACKSLASH}p{L}${BACKSLASH}p{N}${BACKSLASH}p{P}${BACKSLASH}p{S}]$`, "u");
const BASE = new RegExp(`^[${BACKSLASH}p{L}${BACKSLASH}p{N}]$`, "u");
// Nonspacing and spacing marks (Mn, Mc) only: an enclosing mark (Me, e.g. U+0488, U+20DD) can draw over
// its neighbours, so it is always escaped (VB's low).
const MARK = new RegExp(`^[${BACKSLASH}p{Mn}${BACKSLASH}p{Mc}]$`, "u");
const MAX_MARKS = 4;
// Shown as blank or not at all, though their category would show them (follow-up 3 adds U+1D159, U+13441,
// U+13442, U+303F, U+FFFC; VB adds U+16FE4, the Khitan filler); and invisible marks: the grapheme joiner, Khmer inherent vowels, Mongolian
// variation selectors and all variation selectors (they can carry hidden data after any character).
const INVISIBLE = new Set([0x115f, 0x1160, 0x3164, 0xffa0, 0x2800, 0x034f, 0x1d159, 0x13441, 0x13442, 0x303f, 0xfffc, 0x17b4, 0x17b5, 0x16fe4]);
const invisible = (cp: number) =>
  INVISIBLE.has(cp) || (cp >= 0xfe00 && cp <= 0xfe0f) || (cp >= 0xe0100 && cp <= 0xe01ef) || (cp >= 0x180b && cp <= 0x180f);
const escaped = (ch: string) =>
  Array.from({ length: ch.length }, (_, i) => `${BACKSLASH}u${ch.charCodeAt(i).toString(16).padStart(4, "0")}`).join("");
function visibleTokens(s: string): string[] {
  const out: string[] = [];
  let marks = -1; // marks shown since the last shown letter or number; -1: none to attach to
  for (const ch of s) {
    const cp = ch.codePointAt(0)!;
    if (invisible(cp)) {
      out.push(escaped(ch));
      marks = -1;
    } else if (ch === " " || SHOWN.test(ch)) {
      out.push(ch);
      marks = BASE.test(ch) ? 0 : -1;
    } else if (MARK.test(ch) && marks >= 0 && marks < MAX_MARKS) {
      out.push(ch);
      marks++;
    } else {
      out.push(escaped(ch));
      marks = -1;
    }
  }
  return out;
}
export function visible(s: string): string {
  return visibleTokens(s).join("");
}
const ELLIPSIS = String.fromCharCode(0x2026);
// The same, capped at `max` characters, never cutting an escape in half.
export function shownText(s: string, max = 160): string {
  const tokens = visibleTokens(s.trim());
  return tokens.length > max ? `${tokens.slice(0, max - 1).join("")}${ELLIPSIS}` : tokens.join("");
}

// vc-t633-L2: a page-controlled name in a line: capped at `max` characters, then JSON-quoted (so an
// inner quote can't end it early and make the rest of the line read as another site), with control,
// format and bidi characters written out as codes.
export function quotedName(s: string, max = 80): string {
  const chars = Array.from(s.trim());
  return quote(chars.length > max ? `${chars.slice(0, max - 1).join("")}${ELLIPSIS}` : chars.join(""));
}
/** An element as an ask names it: its role, its quoted name, and its quoted label in brackets. */
export function elementWhere(role: string, name?: string, label?: string): string {
  return `${shownText(role, 40)}${name?.trim() ? ` ${quotedName(name)}` : ""}${label?.trim() ? ` (${quotedName(label)})` : ""}`;
}

// The element a call acts on, as the page's snapshot shows it: its own "[N]" line, escaped and capped.
// An element that isn't a number names nothing on the page, and no other page text is shown.
export function elementLabel(snapshot: string | undefined, input: Record<string, unknown>): string {
  if (input.element === undefined) return "";
  if (!Number.isInteger(input.element)) return "(an element the page doesn't list)";
  if (!snapshot) return "";
  // Exactly one "[N]" line, or none shown (t8-vf-70: page text with a raw newline can forge a second).
  const lines = target(snapshot, input).split(String.fromCharCode(10)).filter((l) => l.length > 0);
  return lines.length === 1 ? shownText(lines[0]) : "";
}

// An approval never hides what it approves (t8-vf-90): `detail` is the whole action input, with every
// control, format, line or paragraph separator character written out visibly as its code, never cut.
// Past MAX_DETAIL the action is refused, not shortened.
export const MAX_DETAIL = 20 * 1024;
export function detailOf(input: Record<string, unknown>): string {
  return visible(JSON.stringify(input));
}
const tooBigToShow = (input: Record<string, unknown>) => Buffer.byteLength(detailOf(input)) > MAX_DETAIL;
const TOO_BIG = "This action is too large to show the user in full (over 20 kB), so it can't be asked. Split it into smaller actions.";

// BrowserOS's page tools name their page as a number (from list_pages).
export const pageOf = (input: Record<string, unknown>) => (Number.isInteger(input.page) ? (input.page as number) : undefined);

const allow = (input: Record<string, unknown>): PermissionResult => ({ behavior: "allow", updatedInput: input });
const deny = (message: string): PermissionResult => ({ behavior: "deny", message });
const DEFER = { hookSpecificOutput: { hookEventName: "PreToolUse" as const, permissionDecision: "defer" as const } };
const NO_SITE = "Tellwright can't tell which site this page is on, so it can't ask the user. List the tabs again, then retry.";
export const ONE_AT_A_TIME =
  "Only one action can wait for the user's yes at a time (one action at a time). Ask for this action again on its own once the first is answered.";

export function makeGate(d: {
  ctx: Ctx;
  answers: Map<string, boolean>;
  pending: () => Pending | undefined;
  now: () => number;
  snapshot: (page: number | undefined, session?: string) => Promise<string>;
  // The page's URL when its snapshot doesn't say (BrowserOS's list_pages).
  pageUrl?: (page: number | undefined, session?: string) => Promise<string | undefined>;
  // d233: the same, and with no page number the front tab's.
  targetUrl?: (page: number | undefined, session?: string) => Promise<string | undefined>;
  // vc-t6-32-H1: the links the page itself offers, as BrowserOS answers read {format: "links"}.
  pageLinks?: (page: number | undefined, session?: string) => Promise<string>;
  shuttingDown: () => boolean;
  log: (text: string) => void;
  blockInfo: BlockLookup;
  notes?: NoteLookup;
  // B+5: whether BrowserOS answers now; asked before a browser call goes to the user.
  reachable?: () => Promise<boolean>;
  // A4: whether this open_browser call has had its start (it is paused until then).
  opened?: (id: string) => boolean;
}): {
  hook: HookCallback;
  canUseTool: (...a: Parameters<CanUseTool>) => Promise<PermissionResult>;
  // t6-31: how each call was decided (auto or asked, and the rule), by tool_use_id, for the timeline.
  verdicts: Map<string, { auto: boolean; rule: string; at: number }>;
} {
  // at: when the verdict was reached (an asked call's: the user's yes or no), for its step's run time (F5).
  const verdicts = new Map<string, { auto: boolean; rule: string; at: number }>();
  // One gate per run of the session: at most one call is deferred per run.
  let deferred = false;
  const see: See = async (page, wantLinks, session) => {
    if (wantLinks) {
      const linkText = d.pageLinks ? await d.pageLinks(page, session).catch(() => "") : "";
      return { links: linkUrls(linkText), linkText };
    }
    const snapshot = await d.snapshot(page, session).catch(() => undefined);
    const url = d.pageUrl ? await d.pageUrl(page, session).catch(() => undefined) : undefined;
    return { snapshot, url };
  };
  const urlNow = d.targetUrl ?? d.pageUrl;
  see.url = urlNow;
  const lookUp = (input: Record<string, unknown>) => urlNow?.(pageOf(input), sessionOf(input)).catch(() => undefined);
  // Returns at once: hooks time out, so nothing ever waits in here.
  const hook: HookCallback = async (raw) => {
    const i = raw as PreToolUseHookInput;
    if (d.shuttingDown()) return DEFER;
    const input = (i.tool_input ?? {}) as Record<string, unknown>;
    // A block the catalogue refuses is denied now, never put to the user (verification round 1).
    const bad = await precheck(i.tool_name, input, d.blockInfo);
    if (bad) return { hookSpecificOutput: { hookEventName: "PreToolUse" as const, permissionDecision: "deny" as const, permissionDecisionReason: bad } };
    await d.ctx.landing?.catch(() => {});
    // A4: the job pauses here while BrowserOS starts; the resumed run connects to it afresh.
    if (i.tool_name === `${WHISPER}open_browser` && d.opened && !d.opened(i.tool_use_id)) {
      if (deferred) return { hookSpecificOutput: { hookEventName: "PreToolUse" as const, permissionDecision: "deny" as const, permissionDecisionReason: ONE_AT_A_TIME } };
      deferred = true;
      return DEFER;
    }
    const no = (reason: string) => ({ hookSpecificOutput: { hookEventName: "PreToolUse" as const, permissionDecision: "deny" as const, permissionDecisionReason: reason } });
    const k = (await judge(i.tool_name, input, d.ctx, d.blockInfo, see, d.notes)).kind;
    // B+5: on a page that asked for a sign-in, nothing more is done; looking and leaving stay as they are.
    const at = pageOf(input);
    const acts = i.tool_name.startsWith(BROWSEROS) && at !== undefined && ACTS.has(i.tool_name.slice(BROWSEROS.length));
    if (acts && d.ctx.signIn?.has(at) && d.ctx.signIn.get(at) === (await lookUp(input))) return no(CAUSES.sign_in);
    if (k === "free") return {};
    if (k === "missing" || k === "refuse")
      return { hookSpecificOutput: { hookEventName: "PreToolUse" as const, permissionDecision: "deny" as const, permissionDecisionReason: k === "refuse" ? TYPE_REFUSED : missing(input) } };
    if (tooBigToShow(input)) return { hookSpecificOutput: { hookEventName: "PreToolUse" as const, permissionDecision: "deny" as const, permissionDecisionReason: TOO_BIG } };
    // B+5: no card for a browser that is closed, or for a page that wants a sign-in.
    if (i.tool_name.startsWith(BROWSEROS)) {
      if (d.reachable && !(await d.reachable())) return no(CAUSES.browser_closed);
      // A file asks for no sign-in: it is not looked at here (d233).
      const file = at !== undefined && isFileUrl((await lookUp(input)) ?? "");
      const shown = at === undefined || file ? undefined : await d.snapshot(at, sessionOf(input)).catch(() => undefined);
      if (shown !== undefined && needsSignIn(shown)) {
        (d.ctx.signIn ??= new Map()).set(at!, await lookUp(input));
        return no(CAUSES.sign_in);
      }
    }
    // d233: a script or upload whose site can't be told is refused, not put to the user without one.
    if (urlNow && needsSite(i.tool_name) && !(await lookUp(input)))
      return { hookSpecificOutput: { hookEventName: "PreToolUse" as const, permissionDecision: "deny" as const, permissionDecisionReason: NO_SITE } };
    // Through only once this process has the request on record and the user's answer.
    if (d.pending()?.id === i.tool_use_id && d.answers.has(i.tool_use_id)) return {};
    // A second gated call in the same turn: SDK 0.3.332 keeps one deferral and drops the other call unseen, so deny it plainly.
    if (deferred)
      return { hookSpecificOutput: { hookEventName: "PreToolUse" as const, permissionDecision: "deny" as const, permissionDecisionReason: ONE_AT_A_TIME } };
    deferred = true;
    return DEFER;
  };

  const noteNavigate = (tool: string, input: Record<string, unknown>) => {
    if (!NAVIGATE.has(tool)) return;
    const u = url(input);
    d.ctx.current = u?.hostname.toLowerCase();
    // Amendment 2: a page the agent opens on a new document is its own draft until it goes elsewhere.
    const page = pageOf(input);
    if (page === undefined) return;
    if (u && isNewDocument(u)) d.ctx.drafts.add(page);
    else d.ctx.drafts.delete(page);
    // A new page: what was typed on the old one isn't waiting to be submitted here.
    d.ctx.typed.delete(page);
  };

  // The rule behind the last auto decision, for the log line (decision 71: every action is shown).
  let autoRule = "";
  const decide = async (tool: string, input: Record<string, unknown>, id: string): Promise<PermissionResult> => {
    const bad = await precheck(tool, input, d.blockInfo);
    if (bad) return deny(bad);
    // Decision 83 (9): where the last click landed is known before the next verdict.
    await d.ctx.landing?.catch(() => {});
    const judged = await judge(tool, input, d.ctx, d.blockInfo, see, d.notes);
    const k = judged.kind;
    if (k !== "missing" && k !== "refuse") verdicts.set(id, { auto: k === "free", rule: judged.rule, at: Date.now() });
    autoRule = k === "free" ? judged.rule : "";
    if (k === "free") {
      // Decision 83 (10): http on a site the user named opens as https.
      const opened = judged.url ? { ...input, url: judged.url } : input;
      noteNavigate(tool, opened);
      noteAllowed(tool, input, { kind: "free", rule: judged.rule, url: judged.url }, judged.view ?? {}, d.ctx);
      noteFocus(tool, input, id, judged.view ?? {}, d.ctx);
      return allow(opened);
    }
    if (k === "missing") return deny(missing(input));
    if (k === "refuse") return deny(TYPE_REFUSED);
    if (tooBigToShow(input)) return deny(TOO_BIG);
    const answer = d.answers.get(id);
    const p = d.pending();
    if (answer === undefined || !p || p.id !== id)
      return deny(ONE_AT_A_TIME);
    d.answers.delete(id);
    if (p.tool !== tool || p.hash !== hashInput(input)) return deny("This action is not the one the user approved. Ask again.");
    if (!answer) return deny("The user said no to this action.");
    // d233: a script or upload goes where the card said, and a file: page is the one it named, however
    // fresh the yes: a tab can move on by itself.
    if (urlNow && tool.startsWith(BROWSEROS) && (needsSite(tool) || touchesPage(tool, input))) {
      const now = await lookUp(input);
      const onFile = [p.url, now].some((u) => u !== undefined && isFileUrl(u));
      if (needsSite(tool) ? !now || now !== p.url : onFile && now !== p.url)
        return deny("The page is no longer at the address the user said yes to. Take a fresh snapshot and ask again.");
    }
    // A yes over 60 s old, or one answered across a restart, checks the page again first (t8-vf-01).
    if (tool.startsWith(BROWSEROS) && (d.now() - p.created > LATE_MS || p.restored)) {
      // Fail closed: no snapshot from pause time, or none now, counts as changed.
      const fresh = p.snapshot === undefined ? undefined : await d.snapshot(pageOf(input)).catch(() => undefined);
      if (p.snapshot === undefined || fresh === undefined || target(p.snapshot, input) !== target(fresh, input))
        return deny("The page may have changed since the user said yes. Take a fresh snapshot and ask again.");
    }
    noteNavigate(tool, input);
    noteAllowed(tool, input, { kind: "ask", rule: judged.rule }, judged.view ?? {}, d.ctx);
    noteFocus(tool, input, id, judged.view ?? {}, d.ctx);
    d.ctx.approved.set(id, input);
    // B2: the sites in a shortcut the user said yes to are theirs from now on, this job included. Its
    // addresses are not "typed in full": the yes was to saving them, so each is judged when it is opened.
    if (tool === `${WHISPER}remember_shortcut` && typeof input.steps === "string") {
      for (const h of hostsIn(input.steps)) d.ctx.origins.add(h);
    }
    return allow(input);
  };

  const canUseTool = async (...[tool, input, o]: Parameters<CanUseTool>): Promise<PermissionResult> => {
    const r = await decide(tool, input, o.toolUseID);
    if (r.behavior === "allow" && r.updatedInput) r.updatedInput = quiet(tool, r.updatedInput as Record<string, unknown>);
    // A denial carries its reason, so the Activity tab can say why (t6-26); the UI hides allowed calls.
    const rule = r.behavior === "allow" ? autoRule : "";
    const why = r.behavior === "deny" ? ` (${r.message})` : rule ? ` (auto: ${rule})` : "";
    d.log(`can_use_tool ${tool} ${o.toolUseID}: ${r.behavior}${why}`);
    // Decision 71: every action the agent took on its own is shown, with its rule (Dict FE parses
    // "auto (<rule>): <summary>"); reads and Whisper's own tools aren't actions on the user's things.
    // Decision 83 (8) and L3: every navigation (a search too) and every pdf the agent saves is shown.
    const shown = NAVIGATE.has(tool) || tool === `${BROWSEROS}pdf`;
    if (rule && ((rule !== RULE.read && rule !== RULE.whisper && rule !== RULE.dashboard) || shown))
      d.log(`auto (${rule}): ${tool.replace(/^mcp__[a-z]+__/, "")} ${shownText(JSON.stringify(input), 200)}`);
    return r;
  };
  return { hook, canUseTool, verdicts };
}
