// Whisper's agent sidecar: runs each job through the Claude Agent SDK behind the approval gate,
// talking to the core over newline-delimited JSON on stdin/stdout. Run: node src/main.ts --data <data_dir>
import { mkdirSync, readdirSync, readFileSync, renameSync, rmdirSync, rmSync, statSync, writeFileSync, realpathSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { pathToFileURL } from "node:url";
import { randomUUID } from "node:crypto";
import { createInterface } from "node:readline";
import type { Readable, Writable } from "node:stream";
import type { CanUseTool, HookCallback, Options, PostToolUseFailureHookInput, PostToolUseHookInput, PreToolUseHookInput, Query, SDKResultMessage, SDKSystemMessage } from "@anthropic-ai/claude-agent-sdk";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { quotedName, ALLOWED_MODELS, hashInput, HAIKU, SONNET, judge, makeGate, needsSignIn, elementWhere, isNewDocument, newCtx, noteRead, pageOf, sessionOf, summarize, shownText, visible, elementLabel, detailOf, isPageRead, MAX_DETAIL, ONE_AT_A_TIME, type BlockInfo, type BlockLookup, type Ctx, type NoteLookup, type Pending, type Shortcut } from "./gate.ts";
import { popupOf, docIdOf, landingAsks, linkPairs, linkUrls, focusOn, focusResult, PRESS_KINDS, RULE, isSearch, namedSite } from "./policy.ts";
import { parseIn, writer, type DashboardOp, type FromSidecar, type ToSidecar } from "./protocol.ts";
import { registerTools, WHISPER_TOOLS, type ToolJob } from "./tools.ts";
import { startWhisperMcp } from "./whisper-mcp.ts";
import { systemPrompt } from "./prompt.ts";
import { CIRCLE_REFUSAL, circles } from "./circle.ts";
import { withHistory, type Turn } from "./history.ts";
import { addressCheck, type Net } from "./address.ts";
import { causeOf, CAUSES, deadAddress, errorHeading, waitedOut } from "./cause.ts";
import { withLessons, typedIn, site as siteOf } from "./lessons.ts";
import { ASK_YOURSELF, changedSomething, gotAround, handBack, LESSON_OWED, lessonTurn, nextTurn, refusal, type Call, type Facts } from "./ending.ts";
import { localNow, systemTimeZone } from "./clock.ts";
import { describeEvery } from "./schedule.ts";
import { costFor, inputFor, REASONING, refusedTitle, resultOf, setPrice, titleFor, tokensOf, type StepOut } from "./steps.ts";
import { costOfUsage, priceFrom, providerFromEnv, startProxy, UNPRICED, type Run } from "./provider.ts";
import { isBrowserScript, isElementAction, isFileUrl, needsSite, isRisky, isRiskyTool, isScriptTool, scriptOf, refOf, resolveElement, type ElementInfo, type PageInfo } from "./target.ts";

export { WHISPER_TOOLS };

// BrowserOS's MCP endpoint when BROWSEROS_MCP_URL isn't set: its current port 9000 (the user's install),
// then 9239 (older builds). Only one that answers as BrowserOS is used (findBrowserOS).
// A cancel waits this long for the interrupted run's result (and its cost) before aborting it.
const CANCEL_GRACE_MS = 3_000;
// t8-vf-04: the longest the gate waits for the core's get_block or read_note answer (both are local reads).
const LOOKUP_TIMEOUT_MS = 10_000;
// A4: the longest open_browser waits for BrowserOS to answer after the core started it.
const OPEN_WAIT_MS = 45_000;
const OPEN = "mcp__whisper__open_browser";
const OPEN_FAILED: Record<string, string> = {
  not_installed: "BrowserOS isn't installed on this computer. Tell the user; browser steps can't be done.",
  only_neo: "Only BrowserOS neo is installed, and Tellwright works with BrowserOS. Tell the user; browser steps can't be done.",
  start_failed: "BrowserOS didn't start. Tell the user to open it.",
};

export const BROWSEROS_CANDIDATES = ["http://127.0.0.1:9000/mcp", "http://127.0.0.1:9239/mcp"];
const ENV_KEYS = [
  "PATH",
  "SYSTEMROOT",
  "ANTHROPIC_API_KEY",
  "CLAUDE_CONFIG_DIR",
  "LOCALAPPDATA",
  "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
  "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
  "CLAUDE_CODE_DISABLE_ATTACHMENTS",
  "WHISPER_MCP_TOKEN",
];
const TOKEN_HEADER = { Authorization: "Bearer ${WHISPER_MCP_TOKEN}" };
const OFFICIAL_API = "https://api.anthropic.com";
// Claude Code 2.1.332's own agents, skills, slash commands and plugins, listed at init even with settingSources: [].
// None is reachable: tools: [] removes the Agent and Skill tools. Anything else came from outside and stops the sidecar.
const BUILTIN_AGENTS = ["claude", "Explore", "general-purpose", "Plan", "statusline-setup"];
const BUILTIN_SKILLS = ["deep-research", "dataviz", "update-config", "verify", "debug", "code-review", "simplify", "batch", "fewer-permission-prompts", "doctor", "loop", "claude-api", "workflow-authoring", "run", "run-skill-generator", "plugin-authoring"];
const BUILTIN_COMMANDS = [
  ...BUILTIN_SKILLS,
  "agents", "auto-mode-setup", "autocompact", "clear", "color", "compact", "config", "output-style", "context", "effort", "fast", "focus",
  "heapdump", "init", "mcp", "model", "__remote-workflow", "workflow-launch-exec", "reload-plugins", "reload-skills", "rename",
  "security-review", "usage", "insights", "recap", "goal", "list-agents", "team-onboarding",
];

// Unset, the official API, or `own`: the sidecar's own proxy, which calls the provider the user chose. Only the
// tests (testStub, never set by `main`) may point it at another loopback stub.
export function baseUrlAllowed(url: string | undefined, testStub = false, own?: string): boolean {
  if (!url || url === own) return true;
  if (url.replace(/\/+$/, "") === OFFICIAL_API) return true;
  if (!testStub) return false;
  try {
    const u = new URL(url);
    return u.protocol === "http:" && u.hostname === "127.0.0.1";
  } catch {
    return false;
  }
}
const SHUTDOWN_GRACE_MS = 15_000;

// The app hashes claude.exe and sdk.mjs at every start and holds them open (core agent/sidecar.rs).
// A file added to their folder after that would be loaded when the program next starts, so the folder
// is listed before each job. The list and the line are the core's.
export const IN_PROGRAM_FOLDER = ["claude.exe", "sdk.mjs", "program.tgz", "program.tgz.part", "sdk.tgz", "sdk.tgz.part", "claude.exe.tmp", "sdk.mjs.tmp"];
export const PROGRAM_CHANGED = "The agent's program didn't pass its check. Download it again";
export function assertProgramFolder(program: string | undefined): void {
  if (program && readdirSync(dirname(program)).some((n) => !IN_PROGRAM_FOLDER.includes(n.toLowerCase()))) throw new Error(PROGRAM_CHANGED);
}

// The SDK is proprietary, so the installer leaves it out with the program: the app fetches sdk.mjs
// (one file, Node's own modules only) beside claude.exe. A dev checkout uses npm's copy.
export function loadSdk(program: string | undefined): Promise<typeof import("@anthropic-ai/claude-agent-sdk")> {
  return program ? import(pathToFileURL(join(dirname(program), "sdk.mjs")).href) : import("@anthropic-ai/claude-agent-sdk");
}

// The program writes its debug logs under LOCALAPPDATA (claude-cli-nodejs). It gets a folder of the app's
// own, under agent\config so that "Delete the application data" removes it, never the user's, which Claude
// Code itself may be using. Only the program has this environment: what the agent opens for the user is
// started by the app.
const programLocal = (dataDir: string) => join(dataDir, "agent", "config", "local");
const LOG_DAYS = 14;

// Removes files last written before `before` under `dir`, and the folders that empties. Links are left alone.
function clearOldLogs(dir: string, before: number): void {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return; // No logs yet.
  }
  for (const e of entries) {
    const path = join(dir, e.name);
    try {
      if (e.isDirectory()) {
        clearOldLogs(path, before);
        rmdirSync(path); // Refused while anything is left in it.
      } else if (e.isFile() && statSync(path).mtimeMs < before) rmSync(path);
    } catch {
      // In use, or not empty: the next start tries again.
    }
  }
}

// Where those logs are, unless a link stands anywhere below the data folder on the way there: clearing
// through one would delete someone else's files, so then nothing is cleared.
function ownLogs(dataDir: string): string | undefined {
  const logs = join(programLocal(dataDir), "claude-cli-nodejs");
  try {
    return realpathSync.native(logs) === join(realpathSync.native(dataDir), relative(dataDir, logs)) ? logs : undefined;
  } catch {
    return undefined; // No logs yet.
  }
}

// The child's whole environment, built here and never inherited, so the SDK can't use the user's own Claude login, settings or memory.
export function buildEnv(env: Record<string, string | undefined>, dataDir: string): Record<string, string> {
  const out: Record<string, string> = {
    PATH: env.PATH ?? "",
    SYSTEMROOT: env.SYSTEMROOT ?? "",
    ANTHROPIC_API_KEY: env.ANTHROPIC_API_KEY ?? "",
    CLAUDE_CONFIG_DIR: join(dataDir, "agent", "config"),
    LOCALAPPDATA: programLocal(dataDir),
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
    CLAUDE_CODE_DISABLE_AUTO_MEMORY: "1",
    // A job has no file tool, but "@<path>" in its text would still attach that file to the request.
    CLAUDE_CODE_DISABLE_ATTACHMENTS: "1",
    // Claude Code expands ${WHISPER_MCP_TOKEN} in the whisper server's header, so the token never goes on argv.
    WHISPER_MCP_TOKEN: env.WHISPER_MCP_TOKEN ?? "",
  };
  // Checked by baseUrlAllowed: the official API, or the tests' stub.
  if (env.ANTHROPIC_BASE_URL) out.ANTHROPIC_BASE_URL = env.ANTHROPIC_BASE_URL;
  return out;
}

// vc-t6-32-L4b: the budget left after a run, against the SDK session's running total: only what this
// run added comes off (a resumed session re-reports its earlier total first, which adds nothing).
export function nextBudget(budget: number | undefined, total: unknown, lastSeen: number): number | undefined {
  if (budget === undefined) return undefined;
  return Math.max(0, budget - costOf(total, lastSeen).cost_usd);
}

export function lockedOptions(o: {
  dataDir: string;
  env: Record<string, string>;
  browserosUrl: string;
  whisperUrl: string;
  model: string;
  systemPrompt: string;
  canUseTool: CanUseTool;
  hook: HookCallback;
  resume?: string;
  // vc-t6-32-M3: the rest of today's spend cap, as the SDK's own limit for this run.
  maxBudgetUsd?: number;
  // B4: our own job on Sonnet runs at high effort.
  raised?: boolean;
  // B+5: after a tool ran, whether it worked or not.
  after?: HookCallback;
  // The SDK's native program where the app fetched it; unset, the SDK's own from node_modules.
  program?: string;
}): Options {
  return {
    model: o.model,
    systemPrompt: o.systemPrompt,
    settingSources: [],
    permissionMode: "default",
    strictMcpConfig: true,
    tools: [],
    allowedTools: [],
    mcpServers: {
      browseros: { type: "http", url: o.browserosUrl, alwaysLoad: true },
      whisper: { type: "http", url: o.whisperUrl, headers: { ...TOKEN_HEADER }, alwaysLoad: true },
    },
    cwd: join(o.dataDir, "agent", "work"),
    env: o.env,
    canUseTool: o.canUseTool,
    hooks: Object.fromEntries([
      ["PreToolUse", [{ hooks: [o.hook] }]],
      ...["PostToolUse", "PostToolUseFailure"].map((name) => [name, [{ hooks: [o.after ?? (async () => ({}))] }]]),
    ]),
    ...(o.resume ? { resume: o.resume } : {}),
    ...(o.program ? { pathToClaudeCodeExecutable: o.program } : {}),
    ...(o.maxBudgetUsd !== undefined ? { maxBudgetUsd: o.maxBudgetUsd } : {}),
    // t6-31 (decision 70): adaptive thinking with its summary shown (the default omits it), at
    // medium effort; high once our own job is on Sonnet (B4). Checked against the pinned SDK's types
    // (ThinkingAdaptive.display).
    thinking: { type: "adaptive", display: "summarized" },
    effort: o.raised ? "high" : "medium",
  };
}

const LOCKED_KEYS = new Set([
  "model",
  "systemPrompt",
  "settingSources",
  "permissionMode",
  "strictMcpConfig",
  "tools",
  "allowedTools",
  "mcpServers",
  "cwd",
  "env",
  "canUseTool",
  "hooks",
  "resume",
  "abortController",
  "maxBudgetUsd",
  "pathToClaudeCodeExecutable",
  "thinking",
  "effort",
]);
const isEmpty = (v: unknown) => Array.isArray(v) && v.length === 0;

// The sidecar refuses to run with any locked option changed.
// `chosen`: the one model the user picked on Anthropic itself, which widens the list to it and no further.
export function assertLocked(o: Options, dataDir: string, testStub = false, own?: string, chosen?: string, program?: string): void {
  const fail = (what: string): never => {
    throw new Error(`agent config is not locked: ${what}`);
  };
  for (const k of Object.keys(o)) if (!LOCKED_KEYS.has(k)) fail(`unexpected option ${k}`);
  if (chosen ? o.model !== chosen : !ALLOWED_MODELS.includes(o.model ?? "")) fail("model");
  if (o.pathToClaudeCodeExecutable !== program) fail("program");
  if ("maxBudgetUsd" in o && !(typeof o.maxBudgetUsd === "number" && Number.isFinite(o.maxBudgetUsd) && o.maxBudgetUsd > 0)) fail("maxBudgetUsd");
  if (JSON.stringify(o.thinking) !== JSON.stringify({ type: "adaptive", display: "summarized" })) fail("thinking");
  if (o.effort !== (!chosen && !own && o.model === SONNET ? "high" : "medium")) fail("effort");
  if (!isEmpty(o.settingSources)) fail("settingSources");
  if (o.permissionMode !== "default") fail("permissionMode");
  if (o.strictMcpConfig !== true) fail("strictMcpConfig");
  if (!isEmpty(o.tools)) fail("tools");
  if (!isEmpty(o.allowedTools)) fail("allowedTools");
  const servers = o.mcpServers ?? {};
  if (Object.keys(servers).sort().join() !== "browseros,whisper") fail("mcpServers");
  for (const s of Object.values(servers)) if (s.type !== "http") fail("mcpServers type");
  const whisper = servers.whisper as { url: string; headers?: Record<string, string> };
  if (new URL(whisper.url).hostname !== "127.0.0.1") fail("whisper server not on loopback");
  if (JSON.stringify(whisper.headers) !== JSON.stringify(TOKEN_HEADER)) fail("whisper headers");
  if (o.cwd !== join(dataDir, "agent", "work")) fail("cwd");
  const env = o.env ?? {};
  const keys = Object.keys(env).filter((k) => k !== "ANTHROPIC_BASE_URL");
  if (keys.sort().join() !== [...ENV_KEYS].sort().join()) fail("env");
  if (env.CLAUDE_CONFIG_DIR !== join(dataDir, "agent", "config")) fail("CLAUDE_CONFIG_DIR");
  if (env.LOCALAPPDATA !== programLocal(dataDir)) fail("LOCALAPPDATA");
  if (!baseUrlAllowed(env.ANTHROPIC_BASE_URL, testStub, own)) fail("ANTHROPIC_BASE_URL");
  if (env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC !== "1" || env.CLAUDE_CODE_DISABLE_AUTO_MEMORY !== "1" || env.CLAUDE_CODE_DISABLE_ATTACHMENTS !== "1") fail("env flags");
  if (typeof o.canUseTool !== "function") fail("canUseTool");
  const hooks = o.hooks ?? {};
  if (Object.keys(hooks).join() !== "PreToolUse,PostToolUse,PostToolUseFailure") fail("hooks");
  for (const [name, set] of Object.entries(hooks)) if (set.length !== 1 || set[0].hooks.length !== 1 || set[0].matcher !== undefined) fail(`${name} hook`);
}

// The SDK's init message must list exactly the two MCP servers and only their tools, an allowed model, and only built-ins.
export function checkInit(m: SDKSystemMessage, chosen?: string): void {
  if (chosen ? m.model !== chosen : !ALLOWED_MODELS.includes(m.model)) throw new Error(`unexpected model: ${m.model}`);
  const extra = (kind: string, got: string[] | undefined, known: string[]) => {
    const odd = (got ?? []).filter((x) => !known.includes(x));
    if (odd.length) throw new Error(`unexpected ${kind}: ${odd.join(", ")}`);
  };
  extra("agent", m.agents, BUILTIN_AGENTS);
  extra("skill", m.skills, BUILTIN_SKILLS);
  extra("slash command", m.slash_commands, BUILTIN_COMMANDS);
  const plugins = (m.plugins ?? []).filter((p) => p.path !== "builtin").map((p) => p.name);
  if (plugins.length) throw new Error(`unexpected plugin: ${plugins.join(", ")}`);
  const names = m.mcp_servers.map((s) => s.name).sort();
  if (names.join() !== "browseros,whisper") throw new Error(`unexpected MCP servers: ${names.join(", ")}`);
  const status = (n: string) => m.mcp_servers.find((s) => s.name === n)?.status;
  // A4: BrowserOS closed is fine when none of its tools are listed; open_browser starts it.
  if (status("browseros") !== "connected" && m.tools.some((t) => t.startsWith("mcp__browseros__"))) throw new Error("BrowserOS isn't reachable. Open BrowserOS, then send the job again.");
  if (status("whisper") !== "connected") throw new Error("Tellwright's own tools didn't connect.");
  const whisper = m.tools.filter((t) => t.startsWith("mcp__whisper__")).map((t) => t.slice("mcp__whisper__".length));
  for (const t of m.tools)
    if (!t.startsWith("mcp__browseros__") && !(t.startsWith("mcp__whisper__") && WHISPER_TOOLS.includes(t.slice(14))))
      throw new Error(`unexpected tool: ${t}`);
  if (whisper.length !== WHISPER_TOOLS.length) throw new Error("whisper tools missing");
}

// A page script for the user to read (t6-27 G15): each line escaped like any shown text (lines kept),
// at most 4,000 characters; the whole input is in `detail`.
function scriptCode(code: string): string {
  const lines = code.split(/\r?\n/).map(visible).join(String.fromCharCode(10));
  return lines.length > 4000 ? `${lines.slice(0, 3999)}\u2026` : lines;
}

// The page a BrowserOS page number is on now, from list_pages ("N. title (tab T)" then its URL on the
// next line): its title and URL (t6-26 G12), or undefined when BrowserOS can't say.
// P0 (installer #10): the gate's own looks at a page use the installed build's tools (snapshot, read,
// tabs) and fall back to the older names (take_snapshot, get_page_links, list_pages). The first one
// that answers without an error wins.
async function firstText(client: Client, calls: { name: string; arguments: Record<string, unknown> }[]): Promise<string | undefined> {
  for (const c of calls) {
    try {
      const r = await client.callTool(c);
      if (!r.isError) return (r.content as { text?: string }[]).map((x) => x.text ?? "").join(String.fromCharCode(10));
    } catch {
      // This build doesn't have it: try the next name.
    }
  }
  return undefined;
}

// An address in a text tabs list (the schemes a browser tab can show), and the start of a page's row.
const ADDRESS = "(?:view-source:)?(?:https?|file|ftp|wss?|data|blob|about|chrome|chrome-extension|chrome-untrusted|devtools|browseros):[^\\s\"<>]+";
const ROW = /^(\d+[.)]\s|\[\d+\]|page\D{0,3}\d+\b)/i;
// The live build's tabs list: JSON rows ({page, title, url}) or text lines naming the page and its URL.
// Only for a named page: the front tab comes from `tabs active` alone, never a row marked active (vb M1).
export function pageFromTabs(out: string, page: number): PageInfo | undefined {
  const at = (raw: string, title = ""): PageInfo | undefined => {
    try {
      return { title, url: new URL(raw).href };
    } catch {
      return undefined;
    }
  };
  let rows: unknown;
  try {
    rows = JSON.parse(out);
  } catch {
    // Not JSON: text lines, read below.
  }
  if (rows !== undefined) {
    const list = Array.isArray(rows) ? rows : Array.isArray((rows as { tabs?: unknown })?.tabs) ? (rows as { tabs: unknown[] }).tabs : [];
    const hit = (list as { page?: unknown; id?: unknown; title?: unknown; url?: unknown }[]).find((r) => (r?.page === page || r?.id === page) && typeof r.url === "string");
    return hit && at(hit.url as string, typeof hit.title === "string" ? hit.title : "");
  }
  const lines = out.split(String.fromCharCode(10)).map((l) => l.trim());
  // Only a line's start names a row: a title can carry another page's number. Two rows is no guess.
  const mark = new RegExp(`^(${page}[.)]\\s|page\\D{0,3}${page}\\b|\\[${page}\\])`, "i");
  const hits = lines.flatMap((l, n) => (mark.test(l) ? [n] : []));
  if (hits.length !== 1) return undefined;
  const i = hits[0];
  // d233: the page's own address, of any scheme: the one right after its number, or a next line that is an
  // address and not another page's row, or the only one in the row. Two to choose from is no guess.
  const found = mark.exec(lines[i])!;
  const rest = lines[i].slice(found.index + found[0].length).replace(/^[\s:-]+/, "");
  const next = lines[i + 1] ?? "";
  const first = new RegExp(`^${ADDRESS}`, "i").exec(rest);
  const below = ROW.test(next) ? null : new RegExp(`^${ADDRESS}`, "i").exec(next);
  if (first && below) return undefined;
  const own = first ?? below;
  if (own) return at(own[0]);
  const all = rest.match(new RegExp(ADDRESS, "gi")) ?? [];
  return all.length === 1 ? at(all[0]) : undefined;
}

// vb-t8-mediums M1: the answer to `tabs {action:"active"}` is ASSUMED to be "Active page: [N] <url> (<title>)", the
// shape in published source (github.com/browseros-ai/BrowserOS, packages/browseros-agent/packages/browser-mcp/
// src/tools/tabs.ts at 4f6c34d5). It is unconfirmed for the installed build until the orchestrator's live test.
// Anything else fails safe: no page, so the card says "unknown site" and still asks. The first such line wins,
// so a page title naming another page can't move the site; the title is the rest of that line.
export function pageFromActive(out: string): PageInfo | undefined {
  const m = out.match(/^Active page:\s*\[\d+\]\s+(\S+)(.*)$/m);
  if (!m) return undefined;
  try {
    const url = new URL(m[1]).href;
    const rest = m[2].trim();
    return { title: rest.startsWith("(") ? rest.slice(1).replace(/\)$/, "") : "", url };
  } catch {
    return undefined;
  }
}

// Decision 83 (9): page ids are per BrowserOS session, so the gate's own look carries the call's session.
const inSession = (args: Record<string, unknown>, session: string | undefined) => (session ? { ...args, session } : args);

// `active`: with no page number, the front tab (only the approval card asks, for an element action or script).
async function pageInfoOf(url: string, page: number | undefined, session?: string, active = false): Promise<PageInfo | undefined> {
  if (page === undefined && !active) return undefined;
  const client = new Client({ name: "whisper-gate", version: "0.1.0" });
  try {
    // Inside the try (t8-vf-35): BrowserOS not answering means an unknown site, never a failed job.
    await client.connect(new StreamableHTTPClientTransport(new URL(url)));
    if (page === undefined) {
      // M1 (VB): with no page number only `tabs active` may name the page. An answer that doesn't parse is an
      // unknown site, never a guess from the tabs list.
      const front = await firstText(client, [{ name: "tabs", arguments: inSession({ action: "active" }, session) }]);
      return front === undefined ? undefined : pageFromActive(front);
    }
    const live = await firstText(client, [{ name: "tabs", arguments: inSession({ action: "list" }, session) }]);
    const fromTabs = live === undefined ? undefined : pageFromTabs(live, page);
    if (fromTabs) return fromTabs;
    const r = await client.callTool({ name: "list_pages", arguments: {} });
    const out = (r.content as { text?: string }[]).map((c) => c.text ?? "").join(String.fromCharCode(10));
    const lines = out.split(String.fromCharCode(10)).map((l) => l.trim());
    const at = lines.findIndex((l) => l.startsWith(`${page}. `));
    // Two rows for one page is no guess (a title can forge one).
    if (at < 0 || lines.slice(at + 1).some((l) => l.startsWith(`${page}. `)) || !lines[at + 1]) return undefined;
    const href = new URL(lines[at + 1]).href;
    return { title: lines[at].slice(`${page}. `.length).replace(/\s*\(tab \d+\)$/, ""), url: href };
  } catch {
    return undefined;
  } finally {
    await client.close().catch(() => {});
  }
}

// The first candidate that answers as BrowserOS: an MCP server whose tools look like it (looksLikeBrowserOS), so
// another program on port 9000 is never taken for it. Each try gives up after `timeoutMs`.
export async function findBrowserOS(candidates: string[] = BROWSEROS_CANDIDATES, timeoutMs = 1500): Promise<string | undefined> {
  for (const url of candidates) if (await isBrowserOS(url, timeoutMs)) return url;
  return undefined;
}

// vc-t6-22-L3: where calls go before BrowserOS is found: the override, else the first of the candidates this
// sidecar was given (a test's stubs, never the real port), else the discard port, where nothing answers.
export function browserosStart(envUrl: string | undefined, candidates: string[]): string {
  return envUrl || candidates[0] || "http://127.0.0.1:9/mcp";
}

/**
 * An MCP server's tools look like BrowserOS's: a page snapshot tool (the live build's `snapshot`, older
 * builds' `take_snapshot`) and a page tool beside it.
 */
export function looksLikeBrowserOS(tools: string[]): boolean {
  const has = (n: string) => tools.includes(n);
  return (has("snapshot") || has("take_snapshot")) && ["act", "click", "tabs", "list_pages", "navigate", "navigate_page"].some(has);
}

async function isBrowserOS(url: string, timeoutMs: number): Promise<boolean> {
  const client = new Client({ name: "whisper-probe", version: "0.1.0" });
  const check = (async () => {
    try {
      await client.connect(new StreamableHTTPClientTransport(new URL(url)));
      const { tools } = await client.listTools();
      return looksLikeBrowserOS(tools.map((t) => t.name));
    } catch {
      return false;
    }
  })();
  const timeout = new Promise<boolean>((r) => setTimeout(() => r(false), timeoutMs).unref());
  try {
    return await Promise.race([check, timeout]);
  } finally {
    void client.close().catch(() => {});
  }
}

// The gate's own look at the page a call names (BrowserOS's take_snapshot needs its page id).
// vc-t6-32-H1 and decision 83 (9): the links a page offers, BrowserOS's answer as it came ([text](url)
// lines from the live build's read, or the older get_page_links).
async function linksOf(url: string, page: number | undefined, session?: string): Promise<string> {
  if (page === undefined) return "";
  const client = new Client({ name: "whisper-gate", version: "0.1.0" });
  await client.connect(new StreamableHTTPClientTransport(new URL(url)));
  try {
    const text = await firstText(client, [
      { name: "read", arguments: inSession({ page, format: "links" }, session) },
      { name: "get_page_links", arguments: { page } },
    ]);
    return text ?? "";
  } finally {
    await client.close();
  }
}

// vc-t6-32-M3: what a job says when today's spend cap stops it, and the least a run may be given.
const CAP_REACHED =
  "This job stopped at a spending limit: its $2 per job, today's agent spending cap, or the $50 total. Today's cap can be raised on the Agent page, and it resets at midnight.";
const MIN_RUN_BUDGET = 0.005;
// vb-hunt-a-M1: what a job resumed by "Continue?" is told (a resume alone sends no prompt, so it would wait).
const CONTINUE = "You stopped at a spending limit, and the user chose to continue. Carry on with the job from where you stopped.";
// d264 chat (vb-d264chat-M1): the gate's context is built from the job's own message and its shortcuts alone. The thread's
// earlier turns (msg.history) are untrusted-origin text (an answer may carry what a page said), so no host or word an
// earlier turn holds is ever counted as named by the user.
export function jobContext(msg: Extract<ToSidecar, { type: "job" }>): Ctx {
  return newCtx(msg.text, msg.shortcuts) as Ctx;
}
// t8-vf-09: Claude Code runs a prompt that starts with "/" as one of its own commands. A job's text is
// only ever words for the model, so such a one starts on the next line, where it is read as text.
const asText = (prompt: string) => (prompt.startsWith("/") ? `\n${prompt}` : prompt);

// What a job opens, and how its result names the new id ("page": 12, "Opened page 12", "windowId": 3,
// "groupId": "g1"). An id the result doesn't name stays unknown, so closing it still asks.
const OPENS: Record<string, "tabs" | "windows" | "groups"> = {
  "mcp__browseros__tabs:new": "tabs",
  "mcp__browseros__windows:create": "windows",
  "mcp__browseros__tab_groups:create": "groups",
};
export function openedId(kind: "tabs" | "windows" | "groups", text: string): number | string | undefined {
  // VB's F8-M1: the result may carry the new page's own text (its title, its content), which the page
  // controls. So the id comes from BrowserOS's own words, and it must be the only one they name: two
  // ids leave it unknown (the tab then stays open and closing it asks), never a guess.
  const id = (v: unknown) => (kind === "groups" ? (typeof v === "string" && v ? v : undefined) : Number.isInteger(v) ? (v as number) : undefined);
  // A JSON result: its own key, never a number inside a string such as the page's title.
  try {
    const o = JSON.parse(text) as Record<string, unknown>;
    if (o && typeof o === "object" && !Array.isArray(o)) {
      const keys = kind === "tabs" ? ["page", "pageId", "tabId"] : kind === "windows" ? ["windowId", "window"] : ["groupId", "group"];
      for (const k of keys) if (id(o[k]) !== undefined) return id(o[k]);
      return undefined;
    }
  } catch {
    // Not JSON: its words.
  }
  // vc-t634-L1: BrowserOS wraps the page's own text in [UNTRUSTED_PAGE_CONTENT ...]; nothing from there
  // on is BrowserOS's words, so ids are read only from before it.
  const cut = text.indexOf("[UNTRUSTED_PAGE_CONTENT");
  const own = cut < 0 ? text : text.slice(0, cut);
  const only = (re: RegExp) => {
    const ids = new Set<number | string>();
    for (const m of own.matchAll(re)) {
      const v = kind === "groups" ? m[1] : /^\d+$/.test(m[1]) ? Number(m[1]) : undefined;
      if (v !== undefined) ids.add(v);
    }
    return ids;
  };
  // "Opened page 3" or "Opened new tab (tab id: 9)" (BrowserOS's phrasings) first; else a key and its
  // value ("tab id: 9", "page 4"). Either way a second id anywhere in its words leaves it unknown.
  const word = kind === "tabs" ? "(?:page|tab)" : kind === "windows" ? "window" : "group";
  const opened = only(new RegExp(`\\bopened\\s+(?:new\\s+)?${word}(?:\\s+|\\s*\\(\\s*${word}\\s*id\\s*[:=]?\\s*)([A-Za-z0-9_-]+)`, "gi"));
  const ids = opened.size ? opened : only(new RegExp(`\\b${word}(?:\\s*id)?["'\\s:=#]*([A-Za-z0-9_-]+)`, "gi"));
  return ids.size === 1 ? [...ids][0] : undefined;
}

// #12 live (F8): the session BrowserOS started for a call made without one. It names it only in the
// result's _meta (at "com.browseros/session"), which the CLI keeps on the SDK's tool_use_result and the
// model never sees.
export function sessionFromMeta(toolUseResult: unknown): string | undefined {
  const meta = (toolUseResult as { _meta?: Record<string, unknown> } | undefined)?._meta;
  const s = meta && typeof meta === "object" ? meta["com.browseros/session"] : undefined;
  return typeof s === "string" && s.trim() ? s : undefined;
}

async function snapshotOf(url: string, page: number | undefined, session?: string): Promise<string> {
  if (page === undefined) throw new Error("no page to snapshot");
  const client = new Client({ name: "whisper-gate", version: "0.1.0" });
  await client.connect(new StreamableHTTPClientTransport(new URL(url)));
  try {
    const text = await firstText(client, [
      { name: "snapshot", arguments: inSession({ page }, session) },
      { name: "take_snapshot", arguments: { page } },
    ]);
    if (text === undefined) throw new Error("no snapshot");
    return text;
  } finally {
    await client.close();
  }
}

type Job = ToolJob & {
  text: string;
  shortcuts: Shortcut[];
  session?: string;
  pending?: Pending;
  query?: Query;
  running?: Promise<void>;
  resumeAfter?: boolean;
  // Started from a saved session (a restart): its requests predate this process.
  resumed?: boolean;
  // Every request this job saved, all deleted when it ends (t8-vf-32).
  savedIds: Set<string>;
  // This process has paused the job once (so later requests are its own, t8-vf-38).
  pausedOnce?: boolean;
  // Ended: cleaned up and its last word sent (once, whichever path ends it).
  ended?: boolean;
  // The same job sent again while its cancel was still finishing; it starts once the old run has ended.
  respawn?: ToSidecar;
  closed?: boolean;
  // vb-hunt-a-M1: stopped at a spending limit: its session and cost total stay for the core's "Continue?".
  keep?: boolean;
  // The job's last word (done or error), sent once its run has ended and its saved session and requests are gone.
  outcome?: FromSidecar;
  abort: AbortController;
  // t6-26 G12: the agent's latest page snapshot, and its tool calls' names by tool_use_id.
  lastSnapshot?: string;
  // AI-13: a lesson is asked for once, and a question the agent could answer itself is held once.
  lessonAsked?: boolean;
  lessonSaved?: boolean;
  askHeld?: boolean;
  unopened?: boolean;
  // The answer a finished job gave before its turn for the lesson; calls: the steps done by then.
  held?: { said: string; stuck?: boolean; calls: number };
  toolNames: Map<string, string>;
  // The #11 live findings (F8): the BrowserOS session handle the job's calls carry, and each opened tab's.
  browserSession?: string;
  tabSessions: Map<number, string | undefined>;
  openingSession: Map<string, string | undefined>;
  // Decision 83 (9): click calls by tool-use id, with their page and BrowserOS session.
  clicks: Map<string, { page: number | undefined; session: string | undefined }>;
  // The CoS's ruling on 83: "new document" calls by tool-use id (tabs new names its page in the result).
  newDocs: Map<string, { page: number | undefined; session: string | undefined; tabsNew: boolean }>;
  // Calls opening a tab, window or tab group, by tool_use_id, until their result names the new id.
  opening: Map<string, "tabs" | "windows" | "groups">;
  // vc-t6-32-M3: what is left of today's cap for this job (the core's word, less what this job has spent since).
  budget?: number;
  // t6-31: tool calls waiting for their result, and an API turn's tokens not yet on a step.
  calls: Map<string, { name: string; input: Record<string, unknown>; started: number; model: string; element?: { name: string; label?: string; line?: string } }>;
  // AI-13: the job's own record of its calls, how often its ending was refused with nothing new tried, and the
  // words the next turn starts with.
  log: Call[];
  // Calls that opened an address whose name does not exist, by tool_use_id: they did not work.
  dead: Set<string>;
  gone: ReturnType<typeof addressCheck>["gone"];
  // AI-14: what was read from pages (this job's and, in a chat, the replayed turns') and typed into fields.
  pages: string[];
  entered: string[];
  seen: Set<string>;
  refusals: number;
  next?: string;
  // C3: how the job is ending. notDone: it needs the user or is stuck; stopped: the user's Stop; declined: the user
  // said no and nothing has worked since. lastPage: the page its latest browser call was on.
  // saidNo: the user said no at least once, so the sidecar starts no turn of its own any more.
  saidNo?: boolean;
  notDone?: boolean;
  stopped?: boolean;
  declined?: boolean;
  lastPage?: number;
  // B3: the calls that keep failing the same way.
  circles: ReturnType<typeof circles>;
  usageCarry?: { input: number; output: number; cost: number; model: string };
  // B4: why the job moved to Sonnet, to be said after the step that caused it.
  routeNote?: string;
  pendingText: { text: string; model: string }[];
};

/**
 * What one SDK result adds to a job's cost (vc-t6-26-M1). `total` is the result's total_cost_usd: the
 * SESSION's running total (a pause and resume reports 6, 12, 18 micro-dollars; a resume after a
 * restart re-reports the earlier total first). Only the increase over `lastSeen`, the session's last
 * total, is added, never a negative amount. No total from the SDK adds nothing and is marked
 * estimated (no price table exists here to estimate with; the tokens still count).
 */
export function costOf(total: unknown, lastSeen: number): { cost_usd: number; total: number; estimated: boolean } {
  if (typeof total !== "number" || !Number.isFinite(total)) return { cost_usd: 0, total: lastSeen, estimated: true };
  const t = Math.max(0, total);
  // Rounded to a millionth of a cent: float subtraction would otherwise leave noise.
  const add = Math.round(Math.max(0, t - lastSeen) * 1e12) / 1e12;
  return { cost_usd: add, total: Math.max(lastSeen, t), estimated: false };
}

// The agent's word on its own job, and its choice of model: neither is work done for the user.
const END = "mcp__whisper__end_job";
const ROUTE = "mcp__whisper__route_to_sonnet";
// B4: what makes a job a browser job: BrowserOS's own tools, and ours that look at the browser or a site.
const BROWSER_OWN = new Set(["mcp__whisper__open_browser", "mcp__whisper__browser_status", "mcp__whisper__check_address"]);
const isBrowserCall = (tool: string) => tool.startsWith("mcp__browseros__") || BROWSER_OWN.has(tool);
const userNo = (result: string) => /^The user said no/.test(result);
// B+5: BrowserOS can report a failed load as a result that worked, on its error page.
const errorPage = (tool: string, response: unknown) => {
  if (!["mcp__browseros__navigate", "mcp__browseros__tabs", "mcp__browseros__snapshot"].includes(tool)) return undefined;
  const said = JSON.stringify(response ?? "");
  return tool !== "mcp__browseros__snapshot" && said.includes("chrome-error://") ? said : errorHeading(said);
};
const NAVIGATION = new Set(["mcp__browseros__navigate", "mcp__browseros__tabs", "mcp__browseros__navigate_page", "mcp__browseros__new_page", "mcp__browseros__new_hidden_page"]);
// B2 (b): a named address that does not exist or does not answer counts as failed too.
const marking = (check: ToolJob["checkAddress"], failed: () => void): ToolJob["checkAddress"] => async (address, endings) => {
  const r = await check(address, endings);
  if (r.ok && /"(exists|answers)":false/.test(r.text)) failed();
  return r;
};
// In a replayed history only a browser step is given a page, an address or a tab action.
const usedBrowser = (history: Turn[]) =>
  history.some((t) =>
    t.steps?.some((s) => {
      if (s.kind === "screenshot" || s.title === "Opened BrowserOS") return true;
      try {
        const input = JSON.parse(s.input ?? "") as Record<string, unknown>;
        return ["page", "url", "action", "address"].some((k) => k in input);
      } catch {
        return false;
      }
    }),
  );
// A lesson is no step towards the job: saved or refused, it counts for nothing.
const LESSON = "mcp__whisper__save_lesson";
const OWN_WORD = new Set([END, ROUTE, LESSON]);

export async function runSidecar(o: {
  input: Readable;
  output: Writable;
  env: Record<string, string | undefined>;
  dataDir: string;
  now?: () => number;
  // Tests only: the user's time zone (else the OS's).
  timeZone?: string;
  // Tests only: allows a loopback ANTHROPIC_BASE_URL (the stub). `main` never sets it.
  testStub?: boolean;
  // Tests only: a PreToolUse hook that passes every call through, to show canUseTool alone denies.
  testNoHook?: boolean;
  // Tests only: where to look for BrowserOS without BROWSEROS_MCP_URL (never the user's real ports).
  browserosCandidates?: string[];
  // Tests only: how long the gate waits for the core's get_block or read_note answer (else LOOKUP_TIMEOUT_MS).
  lookupTimeoutMs?: number;
  // Tests only: the lookups and HEAD check_address uses (else the machine's own).
  net?: Net;
  // Tests only: how long open_browser waits for BrowserOS to answer (else OPEN_WAIT_MS).
  openWaitMs?: number;
  // Tests only: every new job starts on Sonnet, so its first turn already runs at high effort.
  startSonnet?: boolean;
}): Promise<void> {
  const now = o.now ?? Date.now;
  const timeZone = o.timeZone ?? systemTimeZone();
  if (!baseUrlAllowed(o.env.ANTHROPIC_BASE_URL, o.testStub))
    throw new Error(`ANTHROPIC_BASE_URL must be unset or ${OFFICIAL_API}; refusing to start.`);
  const token = o.env.WHISPER_MCP_TOKEN ?? "";
  const emit = writer(o.output, [o.env.ANTHROPIC_API_KEY, token]);
  mkdirSync(join(o.dataDir, "agent", "work"), { recursive: true });
  mkdirSync(join(o.dataDir, "agent", "config"), { recursive: true });
  const programLogs = ownLogs(o.dataDir);
  if (programLogs) clearOldLogs(programLogs, now() - LOG_DAYS * 86_400_000);
  // BrowserOS's MCP endpoint: BROWSEROS_MCP_URL, else the first local port that answers as BrowserOS.
  // Its own settings file isn't read: that's the user's browser data. Until one is found, each job looks
  // again (BrowserOS may start after Whisper); meanwhile calls go to the first candidate (9000) and fail
  // as "not running".
  const candidates = o.browserosCandidates ?? BROWSEROS_CANDIDATES;
  let browserosUrl = browserosStart(o.env.BROWSEROS_MCP_URL, candidates);
  let browserosFound = !!o.env.BROWSEROS_MCP_URL;
  const findBrowserOSOnce = async () => {
    if (browserosFound) return;
    const url = await findBrowserOS(candidates);
    if (url) [browserosUrl, browserosFound] = [url, true];
  };
  await findBrowserOSOnce();
  const childEnv = buildEnv(o.env, o.dataDir);
  const program = o.env.WHISPER_AGENT_PROGRAM || undefined;
  const { query } = await loadSdk(program);
  // Another address than Anthropic's: the SDK talks to the sidecar's own proxy, which alone holds the key.
  const provider = providerFromEnv(o.env);
  const proxy = provider ? await startProxy(provider) : undefined;
  if (provider && proxy) {
    childEnv.ANTHROPIC_BASE_URL = proxy.url;
    childEnv.ANTHROPIC_API_KEY = "";
    setPrice(provider.model, provider.price ?? UNPRICED);
  }
  // A Claude model the user chose, on Anthropic itself: the job runs on it alone, priced by the SDK.
  const chosen = provider ? undefined : o.env.WHISPER_AGENT_MODEL?.trim() || undefined;
  const chosenPrice = priceFrom(o.env);
  if (chosen && chosenPrice) setPrice(chosen, chosenPrice);

  const jobs = new Map<string, Job>();
  const answers = new Map<string, boolean>();
  const callJob = new Map<string, Job>(); // tool_use_id -> job, for whisper's tools
  const replies = new Map<string, (m: ToSidecar) => void>(); // op_id / call_id -> waiter
  let shuttingDown = false;

  const ask = <T extends ToSidecar>(id: string, msg: FromSidecar) =>
    new Promise<T>((resolve) => {
      replies.set(id, resolve as (m: ToSidecar) => void);
      emit(msg);
    });

  // t8-vf-04: the gate's lookups (get_block, read_note) don't wait forever: a core that never answers
  // counts as a failed call after the timeout, which the gate treats as no such block (a deny) or an
  // unknown note. A late answer then finds no waiter and is dropped.
  const lookupMs = o.lookupTimeoutMs ?? LOOKUP_TIMEOUT_MS;
  const askLookup = (call_id: string, msg: FromSidecar) =>
    new Promise<Extract<ToSidecar, { type: "tool_result" }>>((resolve) => {
      const timer = setTimeout(() => {
        replies.delete(call_id);
        resolve({ type: "tool_result", call_id, ok: false, error: "timeout" });
      }, lookupMs);
      timer.unref();
      replies.set(call_id, (m) => {
        clearTimeout(timer);
        resolve(m as Extract<ToSidecar, { type: "tool_result" }>);
      });
      emit(msg);
    });

  const whisper = await startWhisperMcp({
    token,
    register: (mcp) =>
      registerTools(mcp, {
        job: (id) => (id ? callJob.get(id) : undefined),
        now,
        timeZone,
        answering: async () => (await findBrowserOS([browserosUrl])) !== undefined,
        op: async (job, op: DashboardOp, request_id) => {
          const op_id = randomUUID();
          const r = await ask<Extract<ToSidecar, { type: "op_result" }>>(op_id, { type: "op", op_id, job: job.id, op, ...(request_id ? { request_id } : {}) });
          return { ok: r.ok, error: r.error, block_id: r.block_id, tab_id: r.tab_id };
        },
        call: async (job, tool, input, request_id) => {
          const call_id = randomUUID();
          const r = await ask<Extract<ToSidecar, { type: "tool_result" }>>(call_id, {
            type: "tool_call",
            call_id,
            job: job.id,
            tool,
            input,
            ...(request_id ? { request_id } : {}),
          });
          return { ok: r.ok, data: r.data, error: r.error };
        },
      }),
  });

  // The gate's provenance lookup (ruling R1): the core's word, never the model's. Anything malformed counts as no such block.
  const blockInfo =
    (job: Job): BlockLookup =>
    async (block_id) => {
      const call_id = randomUUID();
      const r = await askLookup(call_id, { type: "tool_call", call_id, job: job.id, tool: "get_block", input: { block_id } });
      const b = r.data as Partial<BlockInfo> | undefined;
      if (!r.ok || !b || (b.origin !== "agent" && b.origin !== "user") || typeof b.user_edited !== "boolean" || typeof b.pinned !== "boolean" || typeof b.block_type !== "string")
        return undefined;
      const fields = b.fields && typeof b.fields === "object" && !Array.isArray(b.fields) ? (b.fields as Record<string, unknown>) : undefined;
      // vb-hunt-a-M9: a block the agent never read is changed from the version the gate sees as it asks.
      const version = Number.isSafeInteger(b.version) ? (b.version as number) : undefined;
      const versions = (job.ctx.versions ??= new Map());
      if (version !== undefined && !versions.has(block_id)) versions.set(block_id, version);
      return { origin: b.origin, user_edited: b.user_edited, pinned: b.pinned, block_type: b.block_type, fields, ...(version !== undefined ? { version } : {}) };
    };

  // t6-32: whether a note exists, from the core's read_note ("new" only on its own not_found).
  const noteState =
    (job: Job): NoteLookup =>
    async (name) => {
      const call_id = randomUUID();
      const r = await askLookup(call_id, { type: "tool_call", call_id, job: job.id, tool: "read_note", input: { name } });
      if (r.ok) return "exists";
      return r.error === "not_found" ? "new" : "unknown";
    };

  // t6-31 (decision 70): the timeline. Tool calls wait for their result; an API turn's tokens go on
  // the first step made from it (or the next one, when it made none).
  const step = (job: Job, s: StepOut) => {
    const carry = job.usageCarry;
    if (carry) {
      job.usageCarry = undefined;
      s.input_tokens = (s.input_tokens ?? 0) + carry.input;
      s.output_tokens = (s.output_tokens ?? 0) + carry.output;
      s.cost_usd = (s.cost_usd ?? 0) + carry.cost;
      s.model ??= carry.model;
    }
    emit({ type: "step", job: job.id, step: s });
  };
  const noteAssistant = (job: Job, m: { model?: unknown; content?: unknown; usage?: unknown }) => {
    const model = typeof m.model === "string" ? m.model : job.model;
    const blocks = Array.isArray(m.content) ? (m.content as Record<string, unknown>[]) : [];
    const t = tokensOf(m.usage);
    const cost = (job.usageCarry?.cost ?? 0) + costFor(model, t.input, t.output, t.cached);
    job.usageCarry = { input: (job.usageCarry?.input ?? 0) + t.input, output: (job.usageCarry?.output ?? 0) + t.output, cost, model };
    for (const b of blocks) {
      if (b?.type === "thinking" && typeof b.thinking === "string" && b.thinking.trim()) step(job, { kind: "reasoning", title: REASONING, thinking: b.thinking, model });
      // Text waits: a tool call after it makes it text between tools; the run's end makes it the answer.
      if (b?.type === "text" && typeof b.text === "string" && b.text.trim()) job.pendingText.push({ text: b.text, model });
      if (b?.type === "tool_use") flushText(job);
      if (b?.type === "tool_use" && typeof b.id === "string" && typeof b.name === "string")
        job.calls.set(b.id, { name: b.name, input: (b.input ?? {}) as Record<string, unknown>, started: Date.now(), model, element: elementOf(job, (b.input ?? {}) as Record<string, unknown>) });
    }
  };
  // B4: the one place a run's model changes: our own job, from Haiku to Sonnet, never back. It leaves the job's
  // money as it is. The program fixes the effort for a whole turn, so "high" comes with the job's next run.
  const toSonnet = async (job: Job, why?: string) => {
    if (job.fixedModel || job.model === SONNET) return;
    job.model = SONNET;
    job.routeNote = why;
    try {
      await job.query?.setModel(SONNET);
    } catch (e) {
      // No run left to change: the next one starts on Sonnet.
      emit({ type: "log", job: job.id, text: `The switch to Sonnet waits for the next run: ${e instanceof Error ? e.message : String(e)}` });
    }
  };
  // A wrong or refused result: finding its cause is what the stronger model is for.
  const failed = async (job: Job, tool: string, reason: string) => {
    if (tool !== ROUTE && !userNo(reason) && !reason.includes(ONE_AT_A_TIME)) await toSonnet(job, "Switched to Sonnet: a step failed");
  };
  // B2 (b): an address that did not load: a site found by search afterwards is never confirmed.
  const noteAddressFailed = (job: Job, tool: string, reason: string) => {
    if (NAVIGATION.has(tool) && !["browser_closed", "no_page"].includes(causeOf(reason))) job.ctx.addressFailed = true;
  };
  const sayRoute = (job: Job) => {
    if (job.routeNote) step(job, { kind: "route", title: job.routeNote });
    job.routeNote = undefined;
  };
  const flushText = (job: Job) => {
    for (const t of job.pendingText.splice(0)) step(job, { kind: "text", title: shownText(t.text, 300), result_full: t.text, model: t.model });
  };
  // vb-t6-31-L2: the element as the snapshot names it, with its whole line (a password field with no
  // label still says so there), so what is typed into it is masked.
  const elementOf = (job: Job, input: Record<string, unknown>) => {
    const ref = refOf(input);
    if (ref === undefined) return undefined;
    const e = resolveElement(job.lastSnapshot, ref);
    const line = (job.lastSnapshot ?? "").split(/\r?\n/).find((l) => l.includes(`[ref=${ref}]`) || l.trim().replace(/^- /, "").startsWith(`[${ref}]`));
    return e || line ? { name: e?.name ?? "", label: e?.label, line } : undefined;
  };
  const noteResults = (job: Job, content: unknown, verdicts: Map<string, { auto: boolean; rule: string; at: number }>) => {
    if (!Array.isArray(content)) return;
    for (const b of content as { type?: string; tool_use_id?: string; content?: unknown; is_error?: boolean }[]) {
      if (b?.type !== "tool_result" || typeof b.tool_use_id !== "string") continue;
      // vb-t6-31-L5: a call made before a sidecar restart is in its saved request record.
      const call = job.calls.get(b.tool_use_id) ?? readSaved(b.tool_use_id)?.call;
      if (!call) continue;
      job.calls.delete(b.tool_use_id);
      const r = resultOf(b.content);
      // B3: a failure counts towards going in circles; the user's no and the gate's "one at a time" are no failures.
      if (!b.is_error) job.circles.note(call.name, call.input);
      else if (![CIRCLE_REFUSAL, ONE_AT_A_TIME].some((s) => r.full.includes(s)) && !/^The user said no/.test(r.summary)) job.circles.note(call.name, call.input, r.full);
      // The core's rule for "declined", and its own two tools aren't work done after a no.
      if (/^The user said no/.test(r.summary)) job.declined = job.saidNo = true;
      else if (!b.is_error && !OWN_WORD.has(call.name)) job.declined = false;
      const verdict = verdicts.get(b.tool_use_id);
      const decided = verdict ? { auto: verdict.auto, rule: verdict.rule } : undefined;
      // The #11 live findings (F5): an asked call ran from the user's yes; the wait before it is its own field.
      const asked = verdict !== undefined && !verdict.auto;
      const ranFrom = asked ? Math.max(call.started, verdict.at) : call.started;
      const base = {
        model: call.model,
        duration_ms: Math.max(0, Date.now() - ranFrom),
        ...(asked ? { wait_ms: Math.max(0, ranFrom - call.started) } : {}),
        // "info" for end_job, as for closing tabs: it is no work done after the user's no.
        status: (b.is_error ? "error" : call.name === END ? "info" : "ok") as "error" | "info" | "ok",
        ...(decided ? { decided } : {}),
      };
      if (/^mcp__browseros__(act|fill|type|type_at|select|select_option|handle_dialog)$/.test(call.name)) {
        job.entered.push(...typedIn((call.input ?? {}) as Record<string, unknown>));
      }
      // F3: a call the user said no to is titled by what didn't happen.
      const refused = asked && b.is_error && /^The user said no/.test(r.summary);
      if (b.is_error && !userNo(r.summary) && call.name !== LESSON) {
        noteAddressFailed(job, call.name, r.full);
        void failed(job, call.name, r.full);
      }
      if (call.name === ROUTE) {
        const stays = provider?.model ?? chosen;
        // Already there: the switch has been said.
        if (!stays && call.model === SONNET) continue;
        const title = stays ? `Stayed on ${shownText(stays, 80)}` : `Switched to Sonnet: ${JSON.stringify(String(call.input.reason ?? ""))}`;
        step(job, { ...base, kind: "route", title });
        sayRoute(job);
        continue;
      }
      if (call.name === LESSON && !b.is_error) job.lessonSaved = true;
      // AI-13: what was really done. The gate's own refusals of a repeat and the user's no are not tries.
      if (!OWN_WORD.has(call.name) && !userNo(r.summary) && ![CIRCLE_REFUSAL, ONE_AT_A_TIME].some((s) => r.full.includes(s))) {
        const ok = !b.is_error && !job.dead.has(b.tool_use_id) && errorPage(call.name, b.content) === undefined;
        job.log.push({ tool: call.name, input: call.input, ok, title: titleFor(call.name, call.input, call.element) });
        const key = `${call.name} ${JSON.stringify(call.input)}`;
        if (!job.seen.has(key)) {
          job.seen.add(key);
          job.refusals = 0;
        }
      }
      const shot = r.image || call.name.endsWith("take_screenshot");
      step(job, {
        ...base,
        kind: shot ? "screenshot" : "tool",
        title: refused ? refusedTitle(call.name, call.input, call.element) : b.is_error && call.name === OPEN ? "Couldn't open BrowserOS" : titleFor(call.name, call.input, call.element),
        input: inputFor(call.input, call.element),
        result_summary: shot && !b.is_error ? "Took a screenshot (deleted when the job ends)" : r.summary,
        ...(shot ? {} : { result_full: r.full }),
      });
      sayRoute(job);
    }
  };

  // Claude Code saves each session under CLAUDE_CONFIG_DIR/projects: the transcript, with screenshots inline, and a
  // tool-results folder of image files. A paused job needs it to resume; once a job has ended, nothing of it stays on disk.
  const projects = join(o.dataDir, "agent", "config", "projects");
  // t8-blocks-vb-r4g3: a session that couldn't all be deleted gets a mark here (an empty file named for it),
  // and is deleted again at the next start and at each later job end, until nothing of it is left.
  const forgetDir = join(o.dataDir, "agent", "forget");
  const sessionOk = (session: string | undefined): session is string => !!session && /^[A-Za-z0-9-]{1,200}$/.test(session);
  // vc-t6-26-M1: each session's last reported total cost, in <data>/agent/cost/<session>.json.
  const costDir = join(o.dataDir, "agent", "cost");
  // Everything of one session on disk (B4b: its cost total too; vb-b4-M4: and the block versions its agent
  // read); true when all of it is gone. Each path on its own, so a file still held open (Windows) doesn't keep
  // the rest, or the job's last word.
  const dropSession = (session: string): boolean => {
    let dirs: string[] = [];
    try {
      dirs = readdirSync(projects);
    } catch {
      // No saved sessions at all; the cost total may still be there.
    }
    const paths = dirs.flatMap((d) => [join(projects, d, `${session}.jsonl`), join(projects, d, session)]);
    paths.push(join(costDir, `${session}.json`), join(costDir, `${session}.json.tmp`));
    const read = join(o.dataDir, "agent", "versions");
    paths.push(join(read, `${session}.json`), join(read, `${session}.json.tmp`));
    let gone = true;
    for (const p of paths) {
      try {
        rmSync(p, { recursive: true, force: true });
      } catch (e) {
        gone = false;
        emit({ type: "log", job: "-", text: `couldn't delete saved session ${session} yet: ${e instanceof Error ? e.message : String(e)}` });
      }
    }
    return gone;
  };
  const sweepForgets = () => {
    let marks: string[] = [];
    try {
      marks = readdirSync(forgetDir);
    } catch {
      return; // Nothing marked.
    }
    for (const s of marks) {
      if (sessionOk(s) && !dropSession(s)) continue;
      try {
        rmSync(join(forgetDir, s), { force: true });
      } catch {
        // Tried again next time.
      }
    }
  };
  const forget = (session: string | undefined) => {
    if (!sessionOk(session)) return;
    sweepForgets();
    if (!dropSession(session)) {
      try {
        mkdirSync(forgetDir, { recursive: true });
        writeFileSync(join(forgetDir, session), "");
      } catch (e) {
        emit({ type: "log", job: "-", text: `couldn't mark saved session ${session} for a later delete: ${e instanceof Error ? e.message : String(e)}` });
      }
    }
  };

  const fail = (job: Job, message: string) => {
    job.closed = true;
    job.outcome = { type: "error", job: job.id, message };
  };

  // The job paused on a gated call: ask the user, or stop if the page wants a sign-in.
  // A request's own time, page snapshot and site, kept on disk so a restart can't reset them (t8-vf-01).
  // call: vb-t6-31-L5, the paused tool call as the timeline needs it, so a result that comes back after a
  // sidecar restart (the user's yes answered later) still gets its tool step.
  type SavedCall = { name: string; input: Record<string, unknown>; started: number; model: string; element?: { name: string; label?: string; line?: string } };
  // job: t8-vf-32b, the job that made it, so its end deletes it even when this process never paused on it.
  type Saved = { created: number; snapshot?: string; site?: string; page?: PageInfo; call?: SavedCall; job?: string };
  const callOk = (c: unknown): c is SavedCall => {
    const v = c as SavedCall | undefined;
    const element = v?.element as { name?: unknown; label?: unknown; line?: unknown } | undefined;
    const elementOk =
      element === undefined ||
      (typeof element === "object" &&
        typeof element.name === "string" &&
        (element.label === undefined || typeof element.label === "string") &&
        (element.line === undefined || typeof element.line === "string"));
    return !!v && typeof v.name === "string" && typeof v.model === "string" && typeof v.started === "number" && !!v.input && typeof v.input === "object" && elementOk;
  };

  // AI-14: what a kept session read and typed, and whether the user said no in it, in memory only: none of it
  // goes to disk.
  const sessionKnown = new Map<string, { pages: string[]; entered: string[]; partial?: boolean; saidNo?: boolean }>();
  // What earlier turns of the chat typed, from their steps' inputs (stored as JSON).
  const typedBefore = (history: { steps?: { input?: string }[] }[]) =>
    history.flatMap((t) => (t.steps ?? []).flatMap((s) => {
      try {
        const i = JSON.parse(s.input ?? "") as unknown;
        return i && typeof i === "object" ? typedIn(i as Record<string, unknown>) : [];
      } catch {
        return [];
      }
    }));

  // vc-t6-26-M1: each session's last reported total cost, in memory and in costDir (above).
  const sessionCost = new Map<string, number>();
  const costPath = (session: string) => (/^[A-Za-z0-9_-]{1,200}$/.test(session) ? join(costDir, `${session}.json`) : undefined);
  const readCost = (session: string): number => {
    const p = costPath(session);
    try {
      const v = p ? (JSON.parse(readFileSync(p, "utf8")) as { total?: unknown }).total : undefined;
      return typeof v === "number" && Number.isFinite(v) && v > 0 ? v : 0;
    } catch {
      return 0;
    }
  };
  const writeCost = (session: string, total: number) => {
    const p = costPath(session);
    if (!p) return;
    try {
      mkdirSync(costDir, { recursive: true });
      writeFileSync(`${p}.tmp`, JSON.stringify({ total }));
      renameSync(`${p}.tmp`, p);
    } catch (e) {
      emit({ type: "log", job: "-", text: `couldn't keep a session's cost total: ${e instanceof Error ? e.message : String(e)}` });
    }
  };
  // Its job has ended: called after forget(), whose delete already took the file (or marked the session
  // for the next sweep when the file is held). This never throws, so the job's last word still goes out.
  const dropCost = (session: string | undefined) => {
    if (session) sessionCost.delete(session);
    const p = session ? costPath(session) : undefined;
    try {
      if (p) rmSync(p, { force: true });
    } catch (e) {
      emit({ type: "log", job: "-", text: `couldn't delete a session's cost total yet: ${e instanceof Error ? e.message : String(e)}` });
    }
  };

  // vb-b4-M4: the block versions a job's agent read (ctx.versions), kept per session in
  // <data>/agent/versions/<session>.json like its cost total, so a resumed job's updates still name what it
  // read before the stop. Saved on every change; gone with the session (the core's drop_job too).
  const versionsDir = join(o.dataDir, "agent", "versions");
  const versionsPath = (session: string | undefined) => (sessionOk(session) ? join(versionsDir, `${session}.json`) : undefined);
  const readVersions = (session: string | undefined): [number, number][] => {
    const p = versionsPath(session);
    try {
      const v = p ? (JSON.parse(readFileSync(p, "utf8")) as unknown) : undefined;
      if (!Array.isArray(v)) return [];
      return v.filter((e): e is [number, number] => Array.isArray(e) && e.length === 2 && Number.isSafeInteger(e[0]) && Number.isSafeInteger(e[1]));
    } catch {
      return [];
    }
  };
  const writeVersions = (session: string | undefined, versions: Map<number, number>) => {
    const p = versionsPath(session);
    if (!p) return;
    try {
      mkdirSync(versionsDir, { recursive: true });
      writeFileSync(`${p}.tmp`, JSON.stringify([...versions]));
      renameSync(`${p}.tmp`, p);
    } catch (e) {
      emit({ type: "log", job: "-", text: `couldn't keep the block versions a job read: ${e instanceof Error ? e.message : String(e)}` });
    }
  };
  const dropVersions = (session: string | undefined) => {
    const p = versionsPath(session);
    try {
      if (p) rmSync(p, { force: true });
    } catch {
      // Left over: the core deletes it with the job's session.
    }
  };
  // A job's versions map, which saves itself under its session on every change.
  const savedVersions = (session: () => string | undefined, entries: [number, number][]) => {
    const versions = new Map<number, number>(entries);
    const set = versions.set.bind(versions);
    versions.set = (block, version) => {
      set(block, version);
      writeVersions(session(), versions);
      return versions;
    };
    return versions;
  };
  // vb-hunt-a-M1: a job stopped at a spending limit keeps its session and cost total, marked in
  // <data>/agent/kept/<job>.json with the session, so a later process knows it too. The core's Continue
  // resumes it; once it won't continue, the core deletes the session, its cost total and this mark
  // (vc-hunt-H6, session_files.rs).
  const keptDir = join(o.dataDir, "agent", "kept");
  const keptPath = (id: string) => (/^[A-Za-z0-9_-]{1,200}$/.test(id) ? join(keptDir, `${id}.json`) : undefined);
  const readKept = (id: string): string | undefined => {
    const p = keptPath(id);
    try {
      const v = p ? (JSON.parse(readFileSync(p, "utf8")) as { session?: unknown }).session : undefined;
      return typeof v === "string" && sessionOk(v) ? v : undefined;
    } catch {
      return undefined;
    }
  };
  // Written whole or not at all; false when it couldn't be, so the session is forgotten as before.
  const writeKept = (id: string, session: string): boolean => {
    const p = keptPath(id);
    if (!p) return false;
    try {
      mkdirSync(keptDir, { recursive: true });
      writeFileSync(`${p}.tmp`, JSON.stringify({ session }));
      renameSync(`${p}.tmp`, p);
      return true;
    } catch (e) {
      emit({ type: "log", job: id, text: `couldn't keep the session for Continue: ${e instanceof Error ? e.message : String(e)}` });
      return false;
    }
  };
  const dropKept = (id: string) => {
    const p = keptPath(id);
    try {
      if (p) rmSync(p, { force: true });
    } catch {
      // A mark left names a session the core deletes with the job.
    }
  };
  const pendingDir = join(o.dataDir, "agent", "pending");
  const savedPath = (id: string) => (/^[A-Za-z0-9_-]{1,200}$/.test(id) ? join(pendingDir, `${id}.json`) : undefined);
  const ownSaves = new Set<string>(); // requests this process saved itself
  // A record that can't be read or isn't well formed counts as missing (t8-vf-30).
  const readSaved = (id: string): Saved | undefined => {
    const p = savedPath(id);
    try {
      const v = p ? (JSON.parse(readFileSync(p, "utf8")) as Saved) : undefined;
      const ok =
        !!v &&
        typeof v.created === "number" &&
        (v.snapshot === undefined || typeof v.snapshot === "string") &&
        (v.site === undefined || typeof v.site === "string") &&
        (v.job === undefined || typeof v.job === "string");
      // A call that isn't well formed is dropped; the record itself still counts.
      if (ok && v.call !== undefined && !callOk(v.call)) delete v.call;
      return ok ? v : undefined;
    } catch {
      return undefined;
    }
  };
  // Written whole or not at all (t8-vf-31): a temp file, then a rename.
  const writeSaved = (id: string, saved: Saved) => {
    const p = savedPath(id);
    if (!p) return;
    try {
      mkdirSync(pendingDir, { recursive: true });
      writeFileSync(`${p}.tmp`, JSON.stringify(saved));
      renameSync(`${p}.tmp`, p);
      ownSaves.add(id);
    } catch {
      // Not saved: after a restart this request counts as unreadable, so its yes is re-asked, never applied blind.
    }
  };
  const dropSaved = (id: string | undefined) => {
    const p = id ? savedPath(id) : undefined;
    try {
      if (p) rmSync(p, { force: true });
    } catch {
      // A record that can't be removed now is swept at a later start.
    }
  };
  // t8-vf-32b: every record this job made, in this process or an earlier one (one answered before a
  // restart is never paused on again here, so it is in no savedIds).
  const dropJobRecords = (jobId: string) => {
    let files: string[] = [];
    try {
      files = readdirSync(pendingDir);
    } catch {
      return;
    }
    for (const f of files) {
      if (!f.endsWith(".json")) continue;
      const id = f.slice(0, -".json".length);
      if (readSaved(id)?.job === jobId) dropSaved(id);
    }
  };
  // Startup sweep (t8-vf-32, 32b): records hold page snapshots. One over a day old is stale (its request
  // would be re-asked anyway), so it goes; each file on its own, a failure logged and the sweep going on.
  let records: string[] = [];
  try {
    records = readdirSync(pendingDir);
  } catch {
    // No records yet.
  }
  for (const f of records) {
    const p = join(pendingDir, f);
    try {
      if (Date.now() - statSync(p).mtimeMs > 24 * 3_600_000) rmSync(p, { force: true, recursive: true });
    } catch (e) {
      emit({ type: "log", job: "-", text: `couldn't sweep saved request ${f}: ${e instanceof Error ? e.message : String(e)}` });
    }
  }
  // r4g3: saved sessions an earlier process couldn't delete.
  sweepForgets();

  // The gate's own look at a page (decision 71): its snapshot, and its URL from BrowserOS's list.
  const see = async (page: number | undefined, links?: boolean, session?: string) => {
    if (links) {
      const linkText = await linksOf(browserosUrl, page, session).catch(() => "");
      return { links: linkUrls(linkText), linkText };
    }
    return {
      snapshot: await snapshotOf(browserosUrl, page, session).catch(() => undefined),
      url: (await pageInfoOf(browserosUrl, page, session).catch(() => undefined))?.url,
    };
  };
  // d233: a page's address; with no page number, the front tab's.
  const targetUrl = async (page: number | undefined, session?: string) => (await pageInfoOf(browserosUrl, page, session, true).catch(() => undefined))?.url;
  see.url = targetUrl;
  // A3: the core starts BrowserOS; the sidecar alone can tell when it answers.
  const openBrowser = async (job: Job): Promise<{ ok: boolean; text: string }> => {
    step(job, { kind: "tool", title: "Opening BrowserOS", status: "info" });
    const call_id = randomUUID();
    const r = await ask<Extract<ToSidecar, { type: "tool_result" }>>(call_id, { type: "tool_call", call_id, job: job.id, tool: "open_browser", input: {} });
    if (!r.ok) return { ok: false, text: OPEN_FAILED[r.error ?? ""] ?? OPEN_FAILED.start_failed };
    const until = Date.now() + (o.openWaitMs ?? OPEN_WAIT_MS);
    for (;;) {
      const url = await findBrowserOS(o.env.BROWSEROS_MCP_URL ? [o.env.BROWSEROS_MCP_URL] : candidates);
      if (url) {
        [browserosUrl, browserosFound] = [url, true];
        return { ok: true, text: "BrowserOS is running. Its tools are yours now." };
      }
      if (job.closed || shuttingDown || Date.now() >= until) return { ok: false, text: "BrowserOS was started but did not answer in time. Tell the user to check it." };
      await new Promise((done) => setTimeout(done, 500).unref());
    }
  };
  const paused = async (job: Job, d: { id: string; name: string; input: Record<string, unknown> }) => {
    if (d.name === OPEN) {
      // A shutdown defers every call: nothing is started on the way out.
      if (shuttingDown) return;
      const result = await openBrowser(job);
      if (job.closed) return;
      job.opened.set(d.id, result);
      // The resumed run connects to BrowserOS afresh and passes the same start check; its hook lets the call run.
      job.resumeAfter = true;
      return;
    }
    // Deferred only for shutdown: a free call runs on resume, a missing block is denied then.
    // t6-32 (decision 71): the rule that made it ask goes with the request.
    const judged = await judge(d.name, d.input, job.ctx, blockInfo(job), see, noteState(job));
    // vb-hunt-a-M2: cancelled (Stop all) while the ask was prepared: it never goes out. Checked after
    // every wait below too.
    if (judged.kind !== "ask" || job.closed) return;
    // `detail` is the whole action, escaped (t8-vf-90). A shutdown defers any call, even one too large to
    // show in full (t8-vf-102): it is never put to the user, and never dropped silently either (chief of
    // staff's follow-up 2): it's logged, nothing is saved for it, and the job fails saying why.
    const detail = detailOf(d.input);
    if (Buffer.byteLength(detail) > MAX_DETAIL) {
      emit({ type: "log", job: job.id, text: `${d.name}: action too large to show in full (${Buffer.byteLength(detail)} bytes, over 20 kB); not asked` });
      return fail(job, "This action was too large to show you in full (over 20 kB), so it wasn't asked. Send the job again and ask for smaller steps.");
    }
    const browser = d.name.startsWith("mcp__browseros__");
    let saved = readSaved(d.id);
    // A request from before a restart: its answer is checked against the page as it was then. With no
    // readable record there is nothing to check against, so a browser action is denied and asked again
    // (t8-vf-30: never applied blind).
    // Only a request from BEFORE this process counts (t8-vf-38): one with a record an earlier process
    // wrote, one whose answer the core re-sent, or the first pause of a resumed job. A new request after
    // the resume goes through the normal yes flow.
    const restored = !ownSaves.has(d.id) && (saved !== undefined || answers.has(d.id) || (!!job.resumed && !job.pausedOnce));
    job.pausedOnce = true;
    if (!saved && restored) saved = { created: 0 };
    if (!saved) {
      const snapshot = browser ? await snapshotOf(browserosUrl, pageOf(d.input), sessionOf(d.input)).catch(() => undefined) : undefined;
      if (job.closed) return;
      // B+5: the page asks for a sign-in: no card. The call is marked, and the hook refuses it on the resume.
      // Not a file: the hook does not refuse one for that, so it would be asked and paused for ever.
      const asksSignIn = snapshot !== undefined && needsSignIn(snapshot);
      const signInAt = asksSignIn ? await targetUrl(pageOf(d.input), sessionOf(d.input)) : undefined;
      if (job.closed) return;
      if (asksSignIn && !isFileUrl(signInAt ?? "")) {
        const page = pageOf(d.input);
        if (page !== undefined) (job.ctx.signIn ??= new Map()).set(page, signInAt);
        job.resumeAfter = true;
        return;
      }
      // vb L1: only an element action or a page script with no page acts on the front tab; a tabs or
      // windows call names its own target, so it gets no front-tab page line.
      // d233: a browser-wide script has no one page, so none is looked up or named.
      const anyTab = isBrowserScript(d.name);
      const onFront = isElementAction(d.name, d.input) || isScriptTool(d.name) || isPageRead(d.name);
      const info = browser && !anyTab ? await pageInfoOf(browserosUrl, pageOf(d.input), sessionOf(d.input), onFront) : undefined;
      if (job.closed) return;
      // d233: the page went between the hook's look and this one: no card without its site. The call is
      // resumed, and the hook refuses it or defers it again.
      if (!info && needsSite(d.name)) {
        job.resumeAfter = true;
        return;
      }
      const site = info ? new URL(info.url).hostname || (needsSite(d.name) ? info.url : undefined) : undefined;
      const call = job.calls.get(d.id);
      saved = { created: now(), snapshot, site, ...(info ? { page: info } : {}), ...(call ? { call } : {}), job: job.id };
      writeSaved(d.id, saved);
    }
    job.savedIds.add(d.id);
    if (job.pending?.id !== d.id)
      job.pending = { id: d.id, tool: d.name, hash: hashInput(d.input), created: saved.created, snapshot: saved.snapshot, restored, url: saved.page?.url };
    // The exact action (t8-vf-02, 33, 34): the element as the page shows it (escaped, capped), on the site
    // BrowserOS says the page is on now, or "an unknown site" when it can't say; job text listed (decisions 14, 19).
    // t6-26 G12: an element action names its element (the gate's own snapshot first, else the agent's
    // latest), the page, and whether it could send, pay or delete. Unknown is still asked, and risky.
    // t6-27 G15: a page script is not an element action; its request carries its code instead.
    const script = browser && isScriptTool(d.name) ? scriptOf(d.input) : undefined;
    // d340: type and press act on whatever has the focus, so the card names that, never the call's ref.
    const short = d.name.slice("mcp__browseros__".length);
    const kind = short === "act" ? String(d.input.kind ?? "").toLowerCase() : short;
    const keyed = browser && script === undefined && (kind === "type" || PRESS_KINDS.includes(kind));
    const focus = keyed ? focusOn(d.input, { snapshot: saved.snapshot, url: saved.page?.url }, job.ctx) : undefined;
    const ref = keyed ? (focus ?? "") : browser && script === undefined && isElementAction(d.name, d.input) ? (refOf(d.input) ?? "") : undefined;
    const lookUpRef = (r: string) => resolveElement(saved.snapshot, r) ?? resolveElement(job.lastSnapshot, r);
    const found = ref === undefined ? undefined : lookUpRef(ref);
    const target: ElementInfo | "unknown" | undefined =
      ref === undefined ? undefined : found ? { role: shownText(found.role, 40), name: shownText(found.name), ...(found.label ? { label: shownText(found.label) } : {}) } : "unknown";
    const risky = (target !== undefined && isRisky(target)) || isRiskyTool(d.name);
    // The #11 live findings (F3): the call's step names the element the request named.
    const waiting = job.calls.get(d.id);
    if (waiting && !waiting.element?.name && found) waiting.element = { name: found.name, label: found.label };
    // t8-vf-02/34: page and site come only from the gate's own lookup of the call's page; the agent's
    // latest snapshot may be of another tab or from before a link click, so it's never used to guess.
    const page = browser ? saved.page : undefined;
    // d233: a file: page is named by its whole address, never cut and never "an unknown site".
    const file = page && isFileUrl(page.url) ? visible(page.url) : undefined;
    const shownPage = page ? { title: shownText(page.title), url: file ?? shownText(page.url, 300) } : undefined;
    const site = browser && !isBrowserScript(d.name) && !file ? (saved.site ?? "an unknown site") : undefined;
    const element =
      target === undefined
        ? browser
          ? elementLabel(saved.snapshot, d.input)
          : ""
        : target === "unknown"
          ? `an element the page's snapshot doesn't show (${shownText(ref ?? "", 40)})`
          : // vc-t633-L2: the raw name and label, quoted so an inner quote can't fake the site.
            elementWhere(found?.role ?? target.role, found?.name, found?.label);
    // d339: a drag acts where it drops, so the card says where.
    const end = kind === "drag" && ref !== undefined ? lookUpRef(String(d.input.targetRef ?? d.input.targetElement ?? "")) : undefined;
    const onto = kind === "drag" && ref !== undefined ? ` onto ${end ? elementWhere(end.role, end.name, end.label) : "a place the page's snapshot doesn't show"}` : "";
    const shownElement = keyed && focus === undefined ? "whatever has the focus" : element;
    const where = `${shownElement ? ` ${shownElement}` : ""}${onto}${site ? ` on ${site}` : ""}`;
    // d328: the card shows what the popup says, since its button's name rarely does.
    const pressed = browser && script === undefined && (isElementAction(d.name, d.input) || d.name.endsWith("__press_key"));
    const popup = pressed ? popupOf(ref, ref !== undefined && !resolveElement(saved.snapshot, ref) ? job.lastSnapshot : saved.snapshot) : undefined;
    const says =
      browser && d.name.endsWith("__handle_dialog") && d.input.accept !== false
        ? ". Tellwright can't read what the dialog says."
        : !popup
          ? ""
          : popup.readable
            ? `. The popup says: ${quotedName(popup.text, 400)}`
            : ". Tellwright can't read what the popup says.";
    // The summary is one capped line; `detail` (above) is the whole action.
    // t6-27 G13: cancelling a repeating job names it, in plain words.
    const cancelling = d.name === "mcp__whisper__cancel_schedule" ? await scheduleNamed(job, d.input.id) : undefined;
    const effect =
      script !== undefined && isBrowserScript(d.name)
        ? `Run a script in BrowserOS (it can open, read or change any tab or site, control the browser, and send data elsewhere): ${shownText(script, 300)}`
        : script !== undefined
        ? `Run a script on ${site ?? "an unknown site"} (it can read or change anything on the page, and send it elsewhere): ${shownText(script, 300)}`
        : d.name === "mcp__whisper__cancel_schedule"
          ? cancelling
            ? `Cancel the repeating job ${visible(JSON.stringify(cancelling.text))} (${shownText(describeEvery(cancelling.every), 80)})`
            : `Cancel repeating job ${shownText(JSON.stringify(d.input.id ?? null), 40)} (not in the list of repeating jobs)`
          : summarize(d.name, d.input, where);
    const said = file ? `On the local file ${file}: ${effect}` : effect;
    const summary = `${risky ? "Risky, this could send, pay or delete: " : ""}${said}${says}`;
    if (job.closed) return;
    emit({
      type: "approval_request",
      request_id: d.id,
      job: job.id,
      tool: d.name,
      input: d.input,
      summary,
      detail,
      rule: judged.rule,
      ...(target !== undefined ? { element: target } : {}),
      ...(target !== undefined || risky ? { risky } : {}),
      ...(script !== undefined ? { action: "script", code: scriptCode(script) } : {}),
      ...(shownPage ? { page: shownPage } : {}),
    });
    // The answer may already be here (sent while the job was resuming after a restart).
    if (answers.has(d.id)) job.resumeAfter = true;
  };

  // t6-26 G12: the agent's latest page snapshot (a BrowserOS snapshot tool's result, or any of its
  // results with [ref=...] marks), so an approval can name the element a later act or click targets.
  const noteToolUses = (job: Job, content: unknown) => {
    if (!Array.isArray(content)) return;
    for (const b of content as { type?: string; id?: string; name?: string; input?: Record<string, unknown> }[]) {
      if (b?.type === "tool_use" && typeof b.id === "string" && typeof b.name === "string") job.toolNames.set(b.id, b.name);
      // C3: the page the job was last on (a close leaves nothing to look at).
      if (b?.type === "tool_use" && b.name?.startsWith("mcp__browseros__") && b.input?.action !== "close") job.lastPage = pageOf(b.input ?? {}) ?? job.lastPage;
      // The #11 live findings (F8): the BrowserOS session the job's tabs belong to.
      if (b?.type === "tool_use" && b.name?.startsWith("mcp__browseros__") && sessionOf(b.input ?? {})) job.browserSession = sessionOf(b.input ?? {});
      // What this job opens: its id comes back in the result (closing it later is then free).
      const action = typeof b?.input?.action === "string" ? b.input.action : "";
      if (b?.type === "tool_use" && typeof b.id === "string" && OPENS[`${b.name}:${action}`]) {
        job.opening.set(b.id, OPENS[`${b.name}:${action}`]);
        // VB's LS-L1: the session the call opens it in (none on a job's first call: BrowserOS starts one
        // and says which only in the result's _meta, which the SDK doesn't pass on).
        job.openingSession.set(b.id, sessionOf(b.input ?? {}));
      }
      // Decision 83 (9): a click, whose landing is looked at once its result is back.
      const kind = typeof b?.input?.kind === "string" ? b.input.kind.toLowerCase() : "";
      const click = b?.name === "mcp__browseros__click" || (b?.name === "mcp__browseros__act" && ["click", "dblclick", "doubleclick"].includes(kind));
      if (b?.type === "tool_use" && typeof b.id === "string" && click) job.clicks.set(b.id, { page: pageOf(b.input ?? {}), session: sessionOf(b.input ?? {}) });
      // The CoS's ruling on 83: a "new document" this job opens; the id it lands on is the job's own.
      const nav = ["mcp__browseros__navigate", "mcp__browseros__navigate_page", "mcp__browseros__new_page"].includes(b?.name ?? "") || (b?.name === "mcp__browseros__tabs" && action === "new");
      const target = typeof b?.input?.url === "string" ? (() => { try { return new URL(b.input.url as string); } catch { return undefined; } })() : undefined;
      if (b?.type === "tool_use" && typeof b.id === "string" && nav && target && isNewDocument(target))
        job.newDocs.set(b.id, { page: pageOf(b.input ?? {}), session: sessionOf(b.input ?? {}), tabsNew: b.name === "mcp__browseros__tabs" });
    }
  };
  // Decision 83 (9), final: after every click, where it landed goes in the job's log, and a landing on a
  // user-content host, a redirector or a local address makes the job's next action ask. The gate waits
  // for this look before its next verdict.
  const noteLanding = (job: Job, content: unknown) => {
    if (!Array.isArray(content)) return;
    for (const b of content as { type?: string; tool_use_id?: string; is_error?: boolean; content?: unknown }[]) {
      const doc = b?.type === "tool_result" && typeof b.tool_use_id === "string" ? job.newDocs.get(b.tool_use_id) : undefined;
      if (doc) {
        job.newDocs.delete(b.tool_use_id as string);
        const said = typeof b.content === "string" ? b.content : Array.isArray(b.content) ? (b.content as { text?: unknown }[]).map((c) => (typeof c?.text === "string" ? c.text : "")).join(" ") : "";
        const opened = doc.tabsNew ? openedId("tabs", said) : doc.page;
        const page = typeof opened === "number" ? opened : undefined;
        if (!b.is_error && page !== undefined) {
          const before = job.ctx.landing ?? Promise.resolve();
          job.ctx.landing = before.then(async () => {
            const info = await pageInfoOf(browserosUrl, page, doc.session).catch(() => undefined);
            const id = info ? docIdOf(info.url) : undefined;
            if (id !== undefined) job.ctx.draftDocs.set(page, id);
          });
        }
      }
      const click = b?.type === "tool_result" && typeof b.tool_use_id === "string" ? job.clicks.get(b.tool_use_id) : undefined;
      if (!click) continue;
      job.clicks.delete(b.tool_use_id as string);
      if (b.is_error) continue;
      const before = job.ctx.landing ?? Promise.resolve();
      job.ctx.landing = before.then(async () => {
        const info = await pageInfoOf(browserosUrl, click.page, click.session).catch(() => undefined);
        if (!info) return;
        emit({ type: "log", job: job.id, text: `auto (${RULE.click}): landed on ${shownText(info.url, 200)}` });
        if (landingAsks(info.url)) job.ctx.tripped = true;
      });
    }
  };
  const noteOpened = (job: Job, content: unknown, toolUseResult?: unknown) => {
    if (!Array.isArray(content)) return;
    // #12 live (F8): a message's tool_use_result belongs to its one tool result.
    const results = (content as { type?: string }[]).filter((b) => b?.type === "tool_result").length;
    const metaSession = results === 1 ? sessionFromMeta(toolUseResult) : undefined;
    for (const b of content as { type?: string; tool_use_id?: string; content?: unknown; is_error?: boolean }[]) {
      const kind = b?.type === "tool_result" && typeof b.tool_use_id === "string" ? job.opening.get(b.tool_use_id) : undefined;
      if (!kind || b.is_error) continue;
      job.opening.delete(b.tool_use_id as string);
      const session = job.openingSession.get(b.tool_use_id as string) ?? metaSession;
      job.openingSession.delete(b.tool_use_id as string);
      const text = typeof b.content === "string" ? b.content : Array.isArray(b.content) ? (b.content as { text?: unknown }[]).map((c) => (typeof c?.text === "string" ? c.text : "")).join(" ") : "";
      const id = openedId(kind, text);
      if (id === undefined) continue;
      if (kind === "groups") job.ctx.opened.groups.add(String(id));
      else job.ctx.opened[kind].add(Number(id));
      if (kind === "tabs") job.tabSessions.set(Number(id), session);
      if (kind === "tabs") job.lastPage = Number(id);
    }
  };
  const noteSnapshot = (job: Job, content: unknown) => {
    if (!Array.isArray(content)) return;
    for (const b of content as { type?: string; tool_use_id?: string; content?: unknown; is_error?: boolean }[]) {
      if (b?.type !== "tool_result" || typeof b.tool_use_id !== "string") continue;
      // d340: a click, focus or fill that worked is where the focus now is.
      focusResult(job.ctx, b.tool_use_id, b.is_error === true);
      const name = job.toolNames.get(b.tool_use_id) ?? "";
      if (!name.startsWith("mcp__browseros__")) continue;
      const parts = typeof b.content === "string" ? [b.content] : Array.isArray(b.content) ? (b.content as { text?: unknown }[]).map((c) => (typeof c?.text === "string" ? c.text : "")) : [];
      const text = parts.join(String.fromCharCode(10));
      if (name.includes("snapshot") || text.includes("[ref=")) job.lastSnapshot = text;
      job.pages.push(text);
      if (!b.is_error) noteRead(job.ctx, name, text);
    }
  };

  // t6-27 G13: a repeating job by id, from the core's list (for the cancel request's words).
  const scheduleNamed = async (job: Job, id: unknown): Promise<{ text: string; every: string } | undefined> => {
    if (!Number.isInteger(id)) return undefined;
    const call_id = randomUUID();
    const r = await ask<Extract<ToSidecar, { type: "tool_result" }>>(call_id, { type: "tool_call", call_id, job: job.id, tool: "list_schedules", input: {} });
    const rows = Array.isArray(r.data) ? (r.data as { id?: unknown; text?: unknown; every?: unknown }[]) : [];
    const row = rows.find((s) => s.id === id);
    return row && typeof row.text === "string" && typeof row.every === "string" ? { text: row.text, every: row.every } : undefined;
  };

  // t6-26 G7: what each SDK run cost (the user's test budget is $50). Every result counts, a pause
  // for approval and a cancelled job included: the SDK's own total_cost_usd, and the tokens.
  // vc-t6-26-M1: the SDK's total is the session's running total, so each result adds only its increase.
  // The last total per session is kept on disk too: a resume after a restart re-reports it first.
  const reportCost = (job: Job, m: SDKResultMessage) => {
    const u = (m as { usage?: Record<string, unknown> }).usage ?? {};
    const n = (k: string) => (typeof u[k] === "number" && (u[k] as number) > 0 ? Math.round(u[k] as number) : 0);
    const session = (m as { session_id?: unknown }).session_id;
    const key = typeof session === "string" ? session : job.session;
    const lastSeen = key ? Math.max(sessionCost.get(key) ?? 0, readCost(key)) : 0;
    const c = costOf((m as { total_cost_usd?: unknown }).total_cost_usd, lastSeen);
    job.budget = nextBudget(job.budget, (m as { total_cost_usd?: unknown }).total_cost_usd, lastSeen);
    // Sent before the total is saved: a crash between the two can only ever count too much, never too little.
    emit({
      type: "cost",
      job: job.id,
      cost_usd: c.cost_usd,
      input_tokens: n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"),
      output_tokens: n("output_tokens"),
      ...(c.estimated ? { estimated: true } : {}),
    });
    if (c.estimated) emit({ type: "log", job: job.id, text: "This run's cost is unknown (the SDK gave no total); its tokens were recorded." });
    if (key && c.total > lastSeen) {
      sessionCost.set(key, c.total);
      writeCost(key, c.total);
    }
  };

  // With a provider the SDK's own cost figure is Claude's, so the tokens the proxy counted are priced instead.
  const reportUsage = (job: Job, run: Run) => {
    const u = run.take();
    if (!u.input && !u.output) return;
    const cost_usd = costOfUsage(u, provider?.price);
    if (job.budget !== undefined) job.budget = Math.max(0, job.budget - cost_usd);
    emit({ type: "cost", job: job.id, cost_usd, input_tokens: u.input, output_tokens: u.output });
  };

  const facts = (job: Job): Facts => ({
    calls: job.log,
    wayOf: (raw) => {
      try {
        const u = new URL(raw);
        return isSearch(u) ? "search" : namedSite(u.hostname, job.ctx) ? "site" : "page";
      } catch {
        return "page";
      }
    },
    hasSite: job.ctx.origins.size + job.ctx.words.size + job.ctx.hints.size > 0,
    signIn: !!job.ctx.signIn?.size || (job.lastSnapshot !== undefined && needsSignIn(job.lastSnapshot)),
    unopened: job.unopened,
  });

  // AI-13: the turn ended. Either the job may end here (its last message comes back), or the next turn starts.
  const endingOf = (job: Job, said: string): { said: string; stuck?: boolean } | undefined => {
    // The turn that only wrote the lesson: the answer already given stands.
    const held = job.held;
    job.held = undefined;
    // Whatever it says, the answer stands; its words are added only if it did something more.
    if (held) return changedSomething(job.log.slice(held.calls)) ? { ...held, said: `${held.said}\n\n${said}`.trim() } : held;
    const claim = job.claim;
    const f = facts(job);
    const why = refusal(claim, f);
    // Never a next turn after the user's no, at Stop, at a shutdown or with nothing left to spend.
    const noMore = job.saidNo || job.stopped || shuttingDown || (job.budget !== undefined && job.budget < MIN_RUN_BUDGET);
    const owed = !noMore && !job.lessonAsked && !job.lessonSaved && claim?.ending !== "needs_user" && !job.known().partial && gotAround(f.calls);
    if (why === undefined) {
      if (claim?.ending === "needs_user" || claim?.ending === "stuck") job.notDone = true;
      const end = { said: said || claim?.ask || claim?.blocked || "", stuck: claim?.ending === "stuck" };
      if (!owed) return end;
      job.lessonAsked = true;
      job.held = { ...end, calls: job.log.length };
      job.next = lessonTurn;
      return undefined;
    }
    if (noMore) {
      job.notDone = true;
      return { said: said || claim?.ask || claim?.blocked || "", stuck: claim?.ending === "stuck" };
    }
    if (job.refusals >= 2) {
      // Refused twice with nothing new in between: the user decides.
      job.notDone = true;
      return { said: `${said}\n\n${handBack(f)}`.trim() };
    }
    job.refusals++;
    job.claim = undefined;
    if (why === ASK_YOURSELF) job.askHeld = true;
    // The lesson goes in the same turn: no extra round.
    if (owed) job.lessonAsked = true;
    job.next = nextTurn(job.text, owed ? `${why} Also: ${LESSON_OWED}` : why, f, job.refusals > 1);
    return undefined;
  };

  // AI-13: whether the page the job was last on has a link on its own site that was never opened or pressed.
  // The sidecar's own look, for a web page only; the model sees nothing of it.
  const unopenedLinks = async (job: Job): Promise<boolean> => {
    const page = job.lastPage;
    if (page === undefined) return false;
    const session = job.tabSessions.get(page);
    const url = await targetUrl(page, session);
    if (!url || !/^https?:/i.test(url)) return false;
    const bare = (u: string) => u.replace(/#.*$/, "").replace(/\/$/, "");
    const opened = new Set([url, ...job.log.flatMap((c) => (typeof c.input.url === "string" ? [c.input.url] : []))].map(bare));
    const home = siteOf(new URL(url).hostname);
    const links = linkPairs(await linksOf(browserosUrl, page, session).catch(() => ""), url);
    return links.some(
      (l) => URL.canParse(l.url) && /^https?:/i.test(l.url) && siteOf(new URL(l.url).hostname) === home && !opened.has(bare(l.url)) && !job.log.some((c) => c.title.includes(`"${l.text}"`)),
    );
  };

  // The job's last word.
  const conclude = (job: Job, ending: { said: string; stuck?: boolean }) => {
    job.pendingText.length = 0;
    step(job, { kind: "answer", title: shownText(ending.said || "(no answer)", 300), result_full: ending.said });
    if (ending.stuck) return fail(job, ending.said);
    job.closed = true;
    job.outcome = { type: "done", job: job.id, result: ending.said };
  };

  const finish = async (job: Job, m: SDKResultMessage, run?: Run) => {
    if (run) reportUsage(job, run);
    else reportCost(job, m);
    // Cancelled meanwhile: its last word is already set.
    if (job.closed) return;
    if (m.subtype === "success" && m.stop_reason === "tool_deferred" && m.deferred_tool_use) {
      const d = m.deferred_tool_use as { id: string; name: string; input: Record<string, unknown> };
      return paused(job, d);
    }
    if (m.subtype === "success" && !m.is_error) {
      const asks = job.claim?.ending === "needs_user" && !job.askHeld;
      job.unopened = asks ? await unopenedLinks(job) : false;
      if (job.closed) return;
      const ending = endingOf(job, m.result);
      if (!ending) {
        // Only a lesson is owed: the answer is shown once, at the end.
        if (job.held) {
          job.pendingText.length = 0;
          step(job, { kind: "tool", title: "Writing down a lesson", status: "info" });
        } else {
          flushText(job);
          step(job, { kind: "tool", title: "Not finished: looking further", status: "info" });
          // A new turn is where high effort takes effect: a wall is thought about there.
          await toSonnet(job, "Switched to Sonnet to think it through");
          sayRoute(job);
        }
        job.resumeAfter = true;
        return;
      }
      conclude(job, ending);
    } else if (job.held) {
      // The turn for the lesson broke or ran out of money: the job was already answered.
      conclude(job, job.held);
    } else if ((flushText(job), (m.subtype as string) === "error_max_budget_usd" || run?.over())) {
      // vb-t6-31-L3: neutral: the core names the limit (the job's own $2 asks "Continue?").
      step(job, { kind: "error", title: "Stopped at a spending limit", result_full: CAP_REACHED, status: "error" });
      // vb-hunt-a-M1: its session stays for "Continue?" (the core deletes it when it won't continue).
      job.keep = true;
      fail(job, CAP_REACHED);
    } else {
      step(job, { kind: "error", title: `The agent stopped (${m.subtype}).`, status: "error" });
      fail(job, `The agent stopped (${m.subtype}).`);
    }
  };

  const run = (job: Job, prompt?: string) => {
    // vc-t6-32-M3: nothing left of today's cap: no run starts.
    if (job.budget !== undefined && job.budget < MIN_RUN_BUDGET) {
      fail(job, CAP_REACHED);
      endJob(job);
      return;
    }
    job.running = (async () => {
      await findBrowserOSOnce();
      const gate = makeGate({
        ctx: job.ctx,
        answers,
        pending: () => job.pending,
        now,
        snapshot: (page, session) => snapshotOf(browserosUrl, page, session),
        pageUrl: async (page, session) => (await pageInfoOf(browserosUrl, page, session))?.url,
        targetUrl,
        pageLinks: (page, session) => linksOf(browserosUrl, page, session),
        shuttingDown: () => shuttingDown,
        opened: (id) => job.opened.has(id),
        reachable: async () => (await findBrowserOS([browserosUrl])) !== undefined,
        log: (text) => emit({ type: "log", job: job.id, text }),
        blockInfo: blockInfo(job),
        notes: noteState(job),
      });
      const canUseTool: CanUseTool = async (tool, input, opts) => {
        const r = await gate.canUseTool(tool, input, opts);
        if (r.behavior === "allow") callJob.set(opts.toolUseID, job);
        else await failed(job, tool, r.message);
        return r;
      };
      let release = () => {};
      const hold = new Promise<void>((r) => (release = r));
      // The proxy's budget is this run's: what the job has left.
      const paid = proxy?.open(job.budget);
      try {
        const options = lockedOptions({
          dataDir: o.dataDir,
          env: paid ? { ...childEnv, ANTHROPIC_API_KEY: paid.token } : childEnv,
          browserosUrl,
          whisperUrl: whisper.url,
          model: job.model,
          raised: !job.fixedModel && job.model === SONNET,
          // B+5: a failure gets its cause added. The hook only adds that sentence: it allows, changes and repeats nothing.
          after: async (raw) => {
            const i = raw as PostToolUseHookInput | PostToolUseFailureHookInput;
            if (i.hook_event_name === "PostToolUse" && NAVIGATION.has(i.tool_name)) {
              const url = (i.tool_input as { url?: unknown } | undefined)?.url;
              const endings = typeof url === "string" ? await job.gone(url) : undefined;
              if (endings !== undefined) {
                job.dead.add(i.tool_use_id);
                job.ctx.addressFailed = true;
                await failed(job, i.tool_name, "net::ERR_NAME_NOT_RESOLVED");
                return { hookSpecificOutput: { hookEventName: i.hook_event_name, additionalContext: deadAddress(endings) } };
              }
            }
            const error = i.hook_event_name === "PostToolUseFailure" ? (i.is_interrupt ? undefined : i.error) : errorPage(i.tool_name, i.tool_response);
            if (i.hook_event_name === "PostToolUse" && i.tool_name === "mcp__browseros__wait" && waitedOut(JSON.stringify(i.tool_response ?? "")))
              return { hookSpecificOutput: { hookEventName: i.hook_event_name, additionalContext: CAUSES.waited } };
            if (error === undefined || userNo(error)) return {};
            noteAddressFailed(job, i.tool_name, error);
            await failed(job, i.tool_name, error);
            if (!i.tool_name.startsWith("mcp__browseros__")) return {};
            return { hookSpecificOutput: { hookEventName: i.hook_event_name, additionalContext: CAUSES[causeOf(error)] } };
          },
          // The user's local time as each run starts, so a scheduled run knows it too (t6-26 G4).
          systemPrompt: systemPrompt(job.shortcuts, localNow(now(), timeZone).text),
          canUseTool,
          hook: o.testNoHook
            ? async () => ({})
            : // B3: a call that has failed three times the same way is refused before it can run or ask.
              async (raw, id, opts) => {
                const i = raw as PreToolUseHookInput;
                if (isBrowserCall(i.tool_name)) await toSonnet(job, "Switched to Sonnet to use the browser");
                const out =
                  !shuttingDown && job.circles.refuses(i.tool_name, i.tool_input ?? {})
                    ? { hookSpecificOutput: { hookEventName: "PreToolUse" as const, permissionDecision: "deny" as const, permissionDecisionReason: CIRCLE_REFUSAL } }
                    : await gate.hook(raw, id, opts);
                const said = (out as { hookSpecificOutput?: { permissionDecision?: string; permissionDecisionReason?: string } }).hookSpecificOutput;
                if (said?.permissionDecision === "deny") await failed(job, i.tool_name, said.permissionDecisionReason ?? "");
                return out;
              },
          resume: job.session,
          program,
          // With a provider the SDK would price the run as Claude's; the proxy holds the limit instead.
          maxBudgetUsd: paid ? undefined : job.budget,
        });
        options.abortController = job.abort;
        assertLocked(options, o.dataDir, o.testStub, proxy?.url, chosen, program);
        assertProgramFolder(program);
        // A resume sends no new prompt; the input stays open until the turn ends.
        const q = query({ prompt: prompt === undefined ? (async function* () { await hold; })() : asText(prompt), options });
        job.query = q;
        for await (const m of q) {
          if (m.type === "system" && m.subtype === "init") {
            checkInit(m, chosen);
            if (!job.session) {
              job.session = m.session_id;
              emit({ type: "session", job: job.id, session_id: m.session_id });
            }
          }
          if (m.type === "assistant") {
            noteToolUses(job, m.message.content);
            noteAssistant(job, m.message as { model?: unknown; content?: unknown; usage?: unknown });
          }
          if (m.type === "user") {
            noteSnapshot(job, m.message.content);
            noteResults(job, m.message.content, gate.verdicts);
            noteOpened(job, m.message.content, (m as { tool_use_result?: unknown }).tool_use_result);
            noteLanding(job, m.message.content);
          }
          if (m.type === "result") {
            release();
            await finish(job, m, paid);
          }
        }
      } catch (e) {
        if (!job.closed && !job.abort.signal.aborted) {
          if (job.held) conclude(job, job.held);
          else fail(job, e instanceof Error ? e.message : String(e));
        }
      } finally {
        release();
        // A cancelled or broken run gives no result: what it used still counts.
        if (paid) {
          reportUsage(job, paid);
          paid.close();
        }
        job.query = undefined;
        job.running = undefined;
        if (job.closed) endJob(job);
        else if (job.resumeAfter && !shuttingDown) {
          job.resumeAfter = false;
          const next = job.next;
          job.next = undefined;
          run(job, next);
        }
      }
    })();
  };

  // The #11 live findings (F8): close each tab the job opened, in its own BrowserOS session, and log it.
  const closeOwnTabs = async (job: Job) => {
    let ids = [...job.ctx.opened.tabs];
    job.ctx.opened.tabs.clear();
    // C3: without success, the page the job was last on stays open (when that is the user's own tab, it stays anyway).
    const failed = job.notDone || job.stopped || job.declined || job.outcome?.type === "error";
    const keep = failed ? (job.lastPage ?? ids.at(-1)) : undefined;
    // #12 live (F8): each close, or why a tab stayed open, is in the timeline as well as the log. Its
    // status is "info", so it never counts as work done after the user's no.
    const said = (title: string, log: string) => {
      step(job, { kind: "tool", title, status: "info" });
      emit({ type: "log", job: job.id, text: log });
    };
    const left = (page: number, why: string) => said(`Left tab ${page} open: ${why}`, `left tab ${page} open: ${why}`);
    // B+5: a page that asked for a sign-in stays, so the user can sign in there. Said first: it is why.
    for (const page of ids.filter((p) => job.ctx.signIn?.has(p))) left(page, "it needs your sign-in");
    ids = ids.filter((p) => !job.ctx.signIn?.has(p));
    if (keep !== undefined && ids.includes(keep)) {
      ids = ids.filter((page) => page !== keep);
      said(`Left tab ${keep} open, so you can see where the job stopped`, `left tab ${keep} open: the job didn't succeed`);
    }
    if (!ids.length) return;
    const client = new Client({ name: "whisper-gate", version: "0.1.0" });
    const todo = new Set(ids);
    try {
      await client.connect(new StreamableHTTPClientTransport(new URL(browserosUrl)));
      for (const page of ids) {
        todo.delete(page);
        // The CoS's ruling on VB's LS-L1: only in the session the tab was opened in, never without one;
        // a tab whose session isn't known stays open, and the timeline says so.
        const session = job.tabSessions.get(page);
        if (!session) {
          left(page, "the BrowserOS session it was opened in isn't known");
          continue;
        }
        const r = await client.callTool({ name: "tabs", arguments: { action: "close", page, session } }).catch((e: unknown) => ({
          isError: true,
          content: [{ type: "text", text: e instanceof Error ? e.message : String(e) }],
        }));
        if (!r.isError) said(`Closed tab ${page}, which this job opened`, `auto (${RULE.click}): closed tab ${page}, which this job opened`);
        else {
          const why = shownText((r.content as { text?: unknown }[]).map((c) => (typeof c?.text === "string" ? c.text : "")).join(" ").trim(), 160);
          left(page, `BrowserOS didn't close it${why ? ` (${why})` : ""}`);
        }
      }
    } catch {
      // BrowserOS not answering: the tabs stay open, and the timeline says so.
      for (const page of todo) left(page, "BrowserOS didn't answer");
    } finally {
      await client.close().catch(() => {});
    }
  };

  // A closed job's end, once: its saved requests go, then its last word, then any re-sent copy starts.
  const endJob = (job: Job) => {
    if (job.ended) return;
    job.ended = true;
    // The #11 live findings (F8): the tabs the job itself opened are closed (free: its own ids only).
    if (job.ctx.opened.tabs.size) void closeOwnTabs(job);
    if (jobs.get(job.id) === job) jobs.delete(job.id);
    // vb-hunt-a-M1: stopped at a spending limit, its session and cost total are kept (and marked) for
    // "Continue?"; any other end forgets them.
    const keep = !!job.keep && sessionOk(job.session) && writeKept(job.id, job.session);
    if (!keep) forget(job.session);
    else sessionKnown.set(job.session!, { pages: job.pages, entered: job.entered, partial: job.known().partial, saidNo: job.saidNo });
    // vb-b4-L1 (b): the core ends a job that can't continue instead of asking "Continue?".
    if (job.keep && !keep) emit({ type: "not_kept", job: job.id });
    for (const id of job.savedIds) dropSaved(id);
    dropJobRecords(job.id);
    // Its session won't run again: its cost total is no longer needed.
    if (!keep) {
      dropCost(job.session);
      dropVersions(job.session);
    }
    if (job.outcome) emit(job.outcome);
    if (job.respawn) handle(job.respawn);
  };

  const handle = (msg: ToSidecar) => {
    switch (msg.type) {
      case "job": {
        const existing = jobs.get(msg.id);
        if (existing?.running) {
          // Re-sent while its cancel finishes (t8-vf-32b): start it once the old run has ended.
          if (existing.closed) existing.respawn = msg;
          return;
        }
        // vb-hunt-a-M1: the core's Continue resumes the session kept at a spending limit, telling the
        // agent to go on; the run now owns it. A kept session not resumed here is forgotten now.
        const kept = readKept(msg.id);
        const continuing = kept !== undefined && kept === msg.resume_session;
        if (kept !== undefined) {
          dropKept(msg.id);
          if (!continuing) {
            forget(kept);
            dropCost(kept);
            dropVersions(kept);
            sessionKnown.delete(kept);
          }
        }
        // AI-14: what this session read and typed before a spending limit, for checking its lessons. A resumed
        // session this process knows nothing of saves none.
        const earlier = msg.resume_session ? sessionKnown.get(msg.resume_session) : undefined;
        if (msg.resume_session) sessionKnown.delete(msg.resume_session);
        // B+1: what the user typed themself in this chat, and no other text of the replay.
        const addresses = addressCheck([msg.text, ...msg.shortcuts.map((s) => s.steps), ...(msg.history ?? []).filter((t) => t.typed === true).map((t) => t.user)], o.net);
        const job: Job = {
          id: msg.id,
          text: msg.text,
          shortcuts: msg.shortcuts,
          ctx: jobContext(msg),
          // B4: a resumed job, and a reply to a job that used the browser, start on Sonnet at once.
          model: chosen ?? (!provider && (o.startSonnet || msg.resume_session || usedBrowser(msg.history ?? [])) ? SONNET : HAIKU),
          session: msg.resume_session,
          // A Continue isn't a restart: a job stopped at its limit had no ask open.
          resumed: !!msg.resume_session && !continuing,
          savedIds: new Set(),
          toolNames: new Map(),
          clicks: new Map(),
          newDocs: new Map(),
          opening: new Map(),
          tabSessions: new Map(),
          openingSession: new Map(),
          calls: new Map(),
          circles: circles(),
          pendingText: [],
          log: [],
          dead: new Set(),
          pages: [...(earlier?.pages ?? []), ...(msg.history ?? []).flatMap((t) => [t.answer, ...(t.steps ?? []).map((s) => s.result ?? "")])],
          entered: [...(earlier?.entered ?? []), ...typedBefore(msg.history ?? [])],
          known: () => ({
            own: [msg.text, ...msg.shortcuts.map((s) => s.steps), ...(msg.history ?? []).filter((t) => t.typed === true).map((t) => t.user)],
            pages: job!.pages,
            typed: job!.entered,
            // A record that was once incomplete stays so over a later Continue.
            partial: !!msg.resume_session && (!earlier || !!earlier.partial),
          }),
          seen: new Set(),
          refusals: 0,
          abort: new AbortController(),
          budget: typeof msg.budget_usd === "number" && Number.isFinite(msg.budget_usd) ? Math.max(0, msg.budget_usd) : undefined,
          fixedModel: provider?.model ?? chosen,
          toSonnet: () => toSonnet(job),
          saidNo: earlier?.saidNo,
          opened: new Map(),
          checkAddress: marking(addresses, () => (job!.ctx.addressFailed = true)),
          gone: addresses.gone,
        };
        // vb-b4-M4: a resumed job starts from the block versions its agent read before the stop.
        job.ctx.versions = savedVersions(() => job.session, readVersions(msg.resume_session));
        jobs.set(job.id, job);
        if (provider && !provider.price) emit({ type: "log", job: job.id, text: "No price is entered for this model: its tokens count at $2 and $10 per million, so the spending limits still hold." });
        const asked = withHistory(msg.text, msg.history ?? [], msg.history_cut ?? false);
        return run(job, continuing ? CONTINUE : msg.resume_session ? undefined : withLessons(asked, msg.lessons ?? [], asked !== msg.text));
      }
      case "approval": {
        answers.set(msg.request_id, msg.allow);
        const job = [...jobs.values()].find((j) => j.pending?.id === msg.request_id);
        if (job && !job.running && !shuttingDown) run(job);
        else if (job) job.resumeAfter = true;
        return;
      }
      case "cancel": {
        const job = jobs.get(msg.id);
        if (!job) return;
        job.closed = true;
        job.stopped = true;
        job.outcome = { type: "done", job: msg.id, result: "Cancelled." };
        // A running job stops; its run's end deletes its saved requests, then sends done. If the run
        // doesn't end within 10 s, it is ended anyway, so a cancel never hangs (t8-vf-32b).
        if (job.running) {
          // vc-t6-26-M1: interrupt first, so the run ends with a result that carries its cost (reported
          // as it arrives); abort only if that doesn't come within a few seconds, or interrupting fails.
          const stop = () => job.abort.abort();
          if (job.query) void job.query.interrupt().catch(stop);
          else stop();
          setTimeout(stop, CANCEL_GRACE_MS).unref();
          setTimeout(() => endJob(job), 10_000).unref();
          return;
        }
        return endJob(job);
      }
      case "op_result":
        replies.get(msg.op_id)?.(msg);
        return void replies.delete(msg.op_id);
      case "tool_result":
        replies.get(msg.call_id)?.(msg);
        return void replies.delete(msg.call_id);
    }
  };

  try {
    for await (const line of createInterface({ input: o.input, crlfDelay: Infinity })) {
      if (!line.trim()) continue;
      let msg: ToSidecar;
      try {
        msg = parseIn(line);
      } catch (e) {
        emit({ type: "log", job: "-", text: e instanceof Error ? e.message : String(e) });
        continue;
      }
      handle(msg);
    }
  } finally {
    // Stdin closed: work mode off or the app quitting. Running jobs pause at their next call (the hook defers everything).
    shuttingDown = true;
    const running = [...jobs.values()].flatMap((j) => (j.running ? [j.running] : []));
    const grace = new Promise<void>((r) => setTimeout(r, SHUTDOWN_GRACE_MS).unref());
    await Promise.race([Promise.all(running), grace]);
    for (const j of jobs.values()) if (j.running) j.abort.abort();
    await whisper.close();
    await proxy?.close();
  }
}

if (import.meta.main) {
  const i = process.argv.indexOf("--data");
  const dataDir = i > 0 ? process.argv[i + 1] : undefined;
  if (!dataDir) {
    process.stderr.write("usage: node src/main.ts --data <data_dir>\n");
    process.exit(2);
  }
  runSidecar({ input: process.stdin, output: process.stdout, env: process.env, dataDir }).then(
    () => process.exit(0),
    (e: unknown) => {
      // The token check's message never contains the token.
      process.stderr.write(`${e instanceof Error ? e.message : String(e)}\n`);
      process.exit(1);
    },
  );
}
