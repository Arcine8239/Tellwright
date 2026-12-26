import { describe, expect, it } from "vitest";
import { join } from "node:path";
import { assertLocked, buildEnv, checkInit, loadSdk, lockedOptions, WHISPER_TOOLS } from "../src/main.ts";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { HAIKU } from "../src/gate.ts";

const dataDir = join("C:", "data");
const TOKEN = "f".repeat(64);
const sidecarEnv = { PATH: "p", SYSTEMROOT: "C:\\Windows", ANTHROPIC_API_KEY: "sk-test-123", WHISPER_MCP_TOKEN: TOKEN };
const base = () =>
  lockedOptions({
    dataDir,
    env: buildEnv(sidecarEnv, dataDir),
    browserosUrl: "http://127.0.0.1:9239/mcp",
    whisperUrl: "http://127.0.0.1:5555/mcp",
    model: HAIKU,
    systemPrompt: "x",
    canUseTool: async () => ({ behavior: "deny", message: "no" }),
    hook: async () => ({}),
  });

// vc-t6-32-M3: every run carries the SDK's own spend limit, the rest of today's cap; only a positive amount.
describe("the daily cap as the SDK's maxBudgetUsd", () => {
  const withBudget = (maxBudgetUsd: number) =>
    lockedOptions({
      dataDir,
      env: buildEnv(sidecarEnv, dataDir),
      browserosUrl: "http://127.0.0.1:9239/mcp",
      whisperUrl: "http://127.0.0.1:5555/mcp",
      model: HAIKU,
      systemPrompt: "x",
      canUseTool: async () => ({ behavior: "deny", message: "no" }),
      hook: async () => ({}),
      maxBudgetUsd,
    });
  it("is passed through and accepted", () => {
    expect(withBudget(1.25).maxBudgetUsd).toBe(1.25);
    expect(() => assertLocked(withBudget(1.25), dataDir)).not.toThrow();
  });
  it.each([0, -1, Number.NaN, Number.POSITIVE_INFINITY])("refuses %s", (v) => {
    const o = base();
    (o as { maxBudgetUsd?: number }).maxBudgetUsd = v;
    expect(() => assertLocked(o, dataDir)).toThrow(/maxBudgetUsd/);
  });
});

describe("config_is_locked", () => {
  it("accepts the locked options", () => {
    expect(() => assertLocked(base(), dataDir)).not.toThrow();
    const o = base();
    expect(o.settingSources).toEqual([]);
    expect(o.permissionMode).toBe("default");
    expect(o.strictMcpConfig).toBe(true);
    expect(o.tools).toEqual([]);
    expect(o.allowedTools).toEqual([]);
    expect(Object.keys(o.mcpServers!).sort()).toEqual(["browseros", "whisper"]);
    expect(Object.values(o.mcpServers!).map((s) => s.type)).toEqual(["http", "http"]);
    expect(o.cwd).toBe(join(dataDir, "agent", "work"));
  });

  const mutations: [string, (o: any) => void][] = [
    ["settingSources", (o) => (o.settingSources = ["user"])],
    ["permissionMode", (o) => (o.permissionMode = "acceptEdits")],
    ["strictMcpConfig", (o) => (o.strictMcpConfig = false)],
    ["tools", (o) => (o.tools = ["Read"])],
    ["allowedTools", (o) => (o.allowedTools = ["mcp__browseros__click"])],
    ["an extra MCP server", (o) => (o.mcpServers.other = { type: "http", url: "http://127.0.0.1:1/mcp" })],
    ["an in-process whisper server", (o) => (o.mcpServers.whisper = { type: "sdk", name: "whisper", instance: {} })],
    ["a non-loopback whisper server", (o) => (o.mcpServers.whisper.url = "http://example.com/mcp")],
    ["cwd", (o) => (o.cwd = "C:\\Users")],
    ["an extra env var", (o) => (o.env.HOME = "x")],
    ["a missing env var", (o) => delete o.env.CLAUDE_CODE_DISABLE_AUTO_MEMORY],
    ["file attachments left on", (o) => (o.env.CLAUDE_CODE_DISABLE_ATTACHMENTS = "0")],
    ["CLAUDE_CONFIG_DIR", (o) => (o.env.CLAUDE_CONFIG_DIR = "C:\\Users\\me\\.claude")],
    ["LOCALAPPDATA", (o) => (o.env.LOCALAPPDATA = "C:\\Users\\me\\AppData\\Local")],
    ["an extra hook", (o) => (o.hooks.Stop = [{ hooks: [async () => ({})] }])],
    ["a missing hook", (o) => delete o.hooks.PostToolUse],
    ["a second PreToolUse hook", (o) => o.hooks.PreToolUse.push({ hooks: [] })],
    ["no canUseTool", (o) => delete o.canUseTool],
    ["permissionPrompts", (o) => (o.permissionPrompts = "none")],
    ["allowDangerouslySkipPermissions", (o) => (o.allowDangerouslySkipPermissions = true)],
    ["an Opus model", (o) => (o.model = "claude-opus-5")],
    ["a fallback model", (o) => (o.fallbackModel = "claude-opus-5")],
    ["agents", (o) => (o.agents = {})],
  ];
  it.each(mutations)("refuses %s", (_name, mutate) => {
    const o = base();
    mutate(o);
    expect(() => assertLocked(o, dataDir)).toThrow();
  });

  // What Claude Code 2.1.332 (SDK 0.3.332) lists at init with this config: built-ins only, none reachable with tools: [].
  const init = (over: object = {}) => ({
    type: "system",
    subtype: "init",
    model: "claude-haiku-5-5",
    agents: ["claude", "Explore", "general-purpose", "Plan", "statusline-setup"],
    skills: ["deep-research", "dataviz", "update-config", "debug"],
    slash_commands: ["deep-research", "compact", "context", "clear", "mcp", "model"],
    plugins: [{ name: "cc-plugin-privacy", path: "builtin", source: "cc-plugin-privacy@builtin" }],
    tools: [...WHISPER_TOOLS.map((t) => `mcp__whisper__${t}`), "mcp__browseros__take_snapshot", "mcp__browseros__click"],
    mcp_servers: [
      { name: "browseros", status: "connected" },
      { name: "whisper", status: "connected" },
    ],
    ...over,
  });
  it("accepts the expected init message", () => expect(() => checkInit(init() as never)).not.toThrow());
  it("stops on an extra tool", () => expect(() => checkInit(init({ tools: [...init().tools, "Bash"] }) as never)).toThrow());
  it("stops on an unknown whisper tool", () => expect(() => checkInit(init({ tools: [...init().tools, "mcp__whisper__rm"] }) as never)).toThrow());
  it("stops on an extra MCP server", () =>
    expect(() => checkInit(init({ mcp_servers: [...init().mcp_servers, { name: "x", status: "connected" }] }) as never)).toThrow());
  it("stops on a model outside the allow list", () => expect(() => checkInit(init({ model: "claude-opus-5" }) as never)).toThrow(/model/));
  it("stops on an agent that isn't built in", () => expect(() => checkInit(init({ agents: [...init().agents, "my-agent"] }) as never)).toThrow(/agent/));
  it("stops on a skill that isn't built in", () => expect(() => checkInit(init({ skills: ["my-skill"] }) as never)).toThrow(/skill/));
  it("stops on a slash command that isn't built in", () => expect(() => checkInit(init({ slash_commands: ["my-command"] }) as never)).toThrow(/command/));
  it("stops on a plugin that isn't built in", () =>
    expect(() => checkInit(init({ plugins: [{ name: "x", path: "C:/Users/me/x", source: "x@market" }] }) as never)).toThrow(/plugin/));
  it("says plainly when BrowserOS isn't reachable", () =>
    expect(() =>
      checkInit(init({ mcp_servers: [{ name: "browseros", status: "failed" }, { name: "whisper", status: "connected" }] }) as never),
    ).toThrow(/BrowserOS/));
});

describe("ANTHROPIC_BASE_URL", () => {
  const withUrl = (url: string) => {
    const o = base();
    o.env!.ANTHROPIC_BASE_URL = url;
    return o;
  };
  it("is refused unless unset or the official API", () => {
    expect(() => assertLocked(withUrl("https://api.anthropic.com"), dataDir)).not.toThrow();
    expect(() => assertLocked(withUrl("http://127.0.0.1:5555"), dataDir)).toThrow(/ANTHROPIC_BASE_URL/);
    expect(() => assertLocked(withUrl("https://evil.example"), dataDir)).toThrow(/ANTHROPIC_BASE_URL/);
  });
  it("may be a loopback stub only under the test flag", () => {
    expect(() => assertLocked(withUrl("http://127.0.0.1:5555"), dataDir, true)).not.toThrow();
    expect(() => assertLocked(withUrl("https://evil.example"), dataDir, true)).toThrow(/ANTHROPIC_BASE_URL/);
  });
});

describe("env_is_minimal (unit)", () => {
  it("holds exactly the listed variables", () => {
    const env = buildEnv({ ...sidecarEnv, HOME: "h", USERPROFILE: "u", ANTHROPIC_MODEL: "claude-opus-5", BROWSEROS_MCP_URL: "x" }, dataDir);
    expect(env).toEqual({
      PATH: "p",
      SYSTEMROOT: "C:\\Windows",
      ANTHROPIC_API_KEY: "sk-test-123",
      CLAUDE_CONFIG_DIR: join(dataDir, "agent", "config"),
      // Only Anthropic's program gets this environment: its logs go here, not into the user's profile.
      LOCALAPPDATA: join(dataDir, "agent", "config", "local"),
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      CLAUDE_CODE_DISABLE_AUTO_MEMORY: "1",
      CLAUDE_CODE_DISABLE_ATTACHMENTS: "1",
      WHISPER_MCP_TOKEN: TOKEN,
    });
  });
  it("passes ANTHROPIC_BASE_URL only when set (tests use it for the stub)", () => {
    expect(buildEnv({ ...sidecarEnv, ANTHROPIC_BASE_URL: "http://127.0.0.1:1" }, dataDir).ANTHROPIC_BASE_URL).toBe("http://127.0.0.1:1");
  });
});

describe("whisper_mcp_locked_down (config)", () => {
  it("puts the token in the env, never in the MCP config that goes on argv", () => {
    const o = base();
    expect(JSON.stringify(o.mcpServers)).not.toContain(TOKEN);
    expect((o.mcpServers!.whisper as { headers: Record<string, string> }).headers.Authorization).toBe("Bearer ${WHISPER_MCP_TOKEN}");
    expect(o.env!.WHISPER_MCP_TOKEN).toBe(TOKEN);
  });
});

// The program is not in the installer: the app fetches it and says where it is.
describe("the fetched agent program", () => {
  const program = join("C:", "models", "agent-program", "0.3.332", "claude.exe");
  const withProgram = () =>
    lockedOptions({
      dataDir,
      env: buildEnv(sidecarEnv, dataDir),
      browserosUrl: "http://127.0.0.1:9239/mcp",
      whisperUrl: "http://127.0.0.1:5555/mcp",
      model: HAIKU,
      systemPrompt: "x",
      canUseTool: async () => ({ behavior: "deny", message: "no" }),
      hook: async () => ({}),
      program,
    });
  const check = (o: ReturnType<typeof base>, expected?: string) => () => assertLocked(o, dataDir, false, undefined, undefined, expected);
  it("is driven by the SDK fetched beside it", async () => {
    const dir = mkdtempSync(join(tmpdir(), "whisper-sdk-"));
    try {
      writeFileSync(join(dir, "sdk.mjs"), 'export const query = "the fetched one";');
      expect((await loadSdk(join(dir, "claude.exe"))).query).toBe("the fetched one");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
    expect(typeof (await loadSdk(undefined)).query).toBe("function");
  });

  it("is what the SDK runs, and nothing else may be", () => {
    expect(withProgram().pathToClaudeCodeExecutable).toBe(program);
    expect(check(withProgram(), program)).not.toThrow();
    expect(check(withProgram())).toThrow(/program/);
    expect(check(base(), program)).toThrow(/program/);
    expect("pathToClaudeCodeExecutable" in base()).toBe(false);
  });
});
