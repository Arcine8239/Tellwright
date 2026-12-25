# Tellwright agent sidecar (G3-AGENT)

A Node sidecar that runs the user's small agent jobs through the Claude Agent SDK, behind a deny-by-default approval gate. The core (`app/core/src/agent`, t8 Task 2) starts it with work mode and talks to it over newline-delimited JSON on stdin and stdout.

- Run: `node src/main.ts --data <data_dir>` (Node 26 runs the TypeScript directly).
- `npm run bundle` writes `dist/` for packaging only (the installer and the staged E2E build). It holds nothing of Anthropic's (no SDK JavaScript, no `claude.exe`): the app fetches both on the user's click, the versions pinned in `program.toml`, and hands the sidecar the program's path (`WHISPER_AGENT_PROGRAM`; `sdk.mjs` sits beside it). The app hashes both at every start against `program.toml` (built into it) and holds them open while the agent runs; anything else in their folder sets the folder aside and asks for the download again, and the sidecar lists the folder before every job. The release build sets `TELLWRIGHT_PACK_NODE=1`, which downloads the pinned Node, checks its hash and puts `node.exe` in `dist/`; the app runs that one before any on PATH. A debug app run from cargo's target folder uses `src/`, not the copy of `dist/` that tauri puts there; `WHISPER_AGENT_DIR` overrides both.
- Environment the core sets: `ANTHROPIC_API_KEY` (from `WHISPER_ANTHROPIC_API_KEY`), `WHISPER_MCP_TOKEN` (at least 128 random bits, new each run; the sidecar refuses to start without it), `PATH`, `SYSTEMROOT`, and optionally `BROWSEROS_MCP_URL` (default `http://127.0.0.1:9239/mcp`).
- Protocol: `protocol/schema.json`, with one fixture per message in `protocol/fixtures/`. The core's tests read the fixtures and never edit them.
- Tests: `npm test` (vitest). They run the real SDK and its bundled Claude Code against a local stub of the Messages API (`test/stub-anthropic.ts`, streaming included) and a fake BrowserOS (`test/fake-browseros.ts`). No test reaches the real API.

## How a job runs

1. `{type:"job"}` starts a session on Claude Haiku 5.5 (`claude-haiku-5-5`). The `route_to_sonnet` tool switches the running session to Claude Sonnet 5.5 (`claude-sonnet-5-5`) with `Query.setModel`. Those two ids are the whole allow list.
2. Two HTTP MCP servers: BrowserOS, and "whisper" (`src/whisper-mcp.ts`, `src/tools.ts`), which the sidecar hosts on `127.0.0.1` on a random port. Tellwright's tools hold no data and decide nothing: dashboard changes go to the core as `op`, notes, shortcuts and schedules as `tool_call`.
3. **Defer first.** The `PreToolUse` hook defers, at once, the first gated call with no stored answer (a second one in the same turn is denied: one action at a time). The SDK ends the turn with `stop_reason: "tool_deferred"`; the sidecar sends `approval_request` (its `request_id` is the call's `tool_use_id`) and the job is paused, with its session saved on disk. Nothing waits inside a live process, so work mode off or a restart loses nothing.
4. `{type:"approval"}` stores the answer and resumes the session with no new prompt. The deferred call comes back to the hook, which now lets it through to `canUseTool`. `canUseTool` allows it only if the stored yes matches the tool, the input hash and the `tool_use_id`; a no is a deny. A yes older than 60 s on a BrowserOS action, or one answered after a restart, takes a fresh snapshot first; if the target element changed, the call is denied and the model asks again. Each request's own time, page snapshot and site are kept in `<data>/agent/pending/<request_id>.json`, written whole (a temp file, then a rename), so a restart can't reset them (t8-vf-01, vf-31). After a restart, a yes whose record is missing, corrupt or unreadable has nothing to check the page against, so a browser action is denied and asked again: never applied blind (vf-30). Records hold page snapshots, so every record a job made is deleted when it ends (done, error, cancelled), even in a later process than the one that made it: each record names its job (vf-32b). A startup sweep deletes any over a day old, a request that stale being re-asked anyway; each file on its own, failures logged (vf-32, 32b). Only a request from before the restart is held to its old record (a record an earlier process wrote, an answer the core re-sent, or the resumed job's first pause); a new request after the resume goes through the normal yes flow (vf-38). The summary's element label is the line that starts with the element's own `[N]` (vf-39), with Unicode control, format (zero-width, bidi), line and paragraph separator characters made spaces and capped at 160 code points (vf-33b), and the input it shows is escaped the same way and capped at 300 (vf-40); an element that isn't a number shows no page text (vf-33). If BrowserOS can't say where the page is, the summary says "an unknown site" rather than guessing (vf-34). The request's summary names the element as the page shows it (`[7] button "Send"`) and the site the page is on now, read from BrowserOS itself: `tabs active` for an element action or script with no page number, else the page's row in the tabs list; never the agent's own snapshot (t8-vf-02, 34).
5. A gated write that runs carries its `request_id` to the core, which checks its own stored yes before doing anything.
6. A page with a password or code field stops the job with "needs your sign-in" instead of asking.

Free without asking (ruling R1: adding to Tellwright's own dashboard is free; acting on websites, and changing or deleting what the user made, asks):
- BrowserOS reads (decision 12): `take_snapshot`, `take_enhanced_snapshot`, `get_page_content`, `get_page_links`, `get_dom`, `search_dom`, `take_screenshot`, `list_pages`, `get_active_page`, `list_windows`, `list_tab_groups`, `wait_for`. Each is free only when its parameters match that tool's read-only schema exactly (a strict zod object in `gate.ts`): any other field (a script, an expression, an action, a file path) or a wrong type asks. `wait_for` is free only with an explicit timeout of at most 30 s (BrowserOS's own default isn't relied on). History and bookmark reads (`search_history`, `get_recent_history`, `get_bookmarks`, `search_bookmarks`) ask.
- `navigate_page` and `new_hidden_page` to an origin named in the job or a shortcut, or already open, with no query or fragment the agent built.
- whisper `create_tab`, `add_block` (except one that sets job text: decisions 14 and 19), `start_timer`, `append_rows`, `append_items` (on any block, the user's included, since they change nothing already there; except a block type that holds job text, below), `describe_block`, `get_tab` (decision 13: a read of Tellwright's own dashboard; the core returns `{blocks, truncated}`: each block over its 16 KB cap keeps its newest rows or items (its own `truncated` count), and a tab over 64 KB gives its newest blocks that fit plus `truncated`, the number of blocks left out; there is no error for a big tab), `list_notes`, `read_note`, `list_shortcuts`, `route_to_sonnet`.
- whisper `update_block`, `pin_block` and `remove_block` on a block the agent made (in any job) that the user hasn't edited since. The gate asks the core (`tool_call` `get_block`), never the model's arguments; no such block (`not_found`), or a failed lookup, is a deny. The core checks again on every op and refuses a user block's change without a matching approved `request_id` (`needs_approval`).

Decisions 14 and 19: a field marked `job_text: true` in the catalogue (an `actions` button's `job`, a `form`'s `submit_job`) stores job text that a click runs later. So an `add_block` or `update_block` whose fields set any job text asks (even on the agent's own block: the sidecar can't see the stored text, so the core checks exactly), and so does any append to a block type that has job text. The request's summary lists each button's exact job text, and the approved op carries its `request_id` for the core's re-check. Removing or pinning one adds no job and follows R1.

Everything else asks: every BrowserOS tool that clicks, types, fills, presses keys, selects, uploads, handles dialogs, submits, sends or runs scripts; any tool the gate doesn't know; `write_note`, `delete_note`, `remember_shortcut`, `schedule_job`. An approved whisper tool goes to the core with the exact input the user approved (not the re-parsed arguments), so the core's input hash matches.

## Findings while building (SDK 0.3.332, checked with the stub)

- **A call already waiting in `canUseTool` can't be deferred.** `PreToolUse` runs before `canUseTool`, so at shutdown the hook can no longer defer it. Interrupting rejects the call ("The user doesn't want to proceed…"), and a resume does not bring it back. Hence defer-first (ruled option A).
- **An in-process SDK MCP server can't resume a deferred call.** Resuming ends at once with `stop_reason: "tool_deferred_unavailable"` ("Deferred tool resume: tool … is no longer available"): Claude Code auto-resumes the deferred call before in-process servers connect. `alwaysLoad: true` and `MCP_CONNECTION_NONBLOCKING=false` don't change it. The same flow against an HTTP MCP server works: the same `tool_use_id` goes hook, then `canUseTool`, then the server. Hence the loopback whisper server.
- **Two gated calls in one turn: the docs are wrong for 0.3.332.** The docs say `defer` is then ignored and each call goes to `canUseTool`. Checked: Claude Code kept one deferral and silently dropped the other call; it never reached `canUseTool`, never ran, and vanished from the resumed transcript. So the hook defers the first gated call of a run and gives any further one a real deny ("one action at a time"), which the model sees and can retry. `parallel_gated_call_denied` pins it.
- Claude Code adds an environment block to the conversation (working folder, platform, OS version, date). It can also carry extra lines that look like the host's own managed additions; managed policy still loads with `settingSources: []`, as claim 2 says. Worth a look in G3-VERIFY.
- **`Query.setModel` switches models mid-job.** The next request after `route_to_sonnet` goes out as `claude-sonnet-5-5`, with the history kept.
- **The SDK adds four variables of its own** to the child's environment on top of the explicit `env`: `CLAUDE_CODE_ENTRYPOINT`, `CLAUDE_AGENT_SDK_VERSION`, `CLAUDE_CODE_SDK_READS_SESSION_STATE`, `BUN_ENABLE_CRASH_REPORTING`. None carries a secret or a setting source. `env_is_minimal` pins the exact set.
- **Header env expansion keeps the token off argv.** The whisper server's header is the literal `Bearer ${WHISPER_MCP_TOKEN}`; Claude Code expands it from the child's environment. Claude Code sends the call's id in `_meta["claudecode/toolUseId"]`, which is how whisper's tools know which job and which approved request a call belongs to.
- With `strictMcpConfig: true` Claude Code logs "Artifacts MCP server not added" and "claude.ai connectors disabled"; the init message lists only our two servers and their tools.

## Blocks (catalogue v2)

The block types and their fields come from the Component Library's `app/ui/src/blocks/catalogue.json` (version 2, generated from its zod; never edited here). `src/catalogue.ts` loads it, and:
- `add_block`'s description carries only the type index (by kind); `describe_block(type)` (free, reading only) returns one type's JSON Schema, when to use it and an example.
- `add_block` and `start_timer` are checked against the type's schema before the op leaves; a miss is a tool error naming the field, and nothing reaches the core.
- `append_rows` / `append_items` look up the block's type from the core (`get_block`) and check the entries against that type's own entry schema (`append` path in the catalogue; a kanban append names its `column`). Wrong type: `wrong_block_type`.
- Ruling 2's limits on any fields, as defence in depth: at most 500 rows or items, 12 columns, 1000 points, strings 2000 characters (URLs 2048, `body` and `code` 20000), 256 KB a block (`too_large`). Every `add_block`, `update_block` (a partial merge: the given fields replace those fields, `null` removes one, the rest stay, and the merged block is what is checked) and append is checked against the catalogue before anyone is asked: a call that can never succeed (a bad block, an append the block can't take) is denied with the reason, not put to the user.
- Every URL field in the catalogue is `^https?://` and at most 2048 characters, and every string and list is bounded; `catalogue.test.ts` checks both on each type, plus every type's own example, so a catalogue change that breaks them fails here.

## Known limits for G3-VERIFY

Each is known and accepted for now; the security review should look at each.
- **The program's debug logs** (`claude-cli-nodejs`) go where its `LOCALAPPDATA` points: `<data>/agent/config/local`, so "Delete the application data" removes them and the user's own folder of that name is never touched. Only the program gets that environment. Files older than 14 days are removed when the sidecar starts.
- **Screenshots are on disk while a job is paused** (accepted: decision 17). Claude Code saves each session under `CLAUDE_CONFIG_DIR/projects` (in Tellwright's own data folder): the transcript, with a screenshot inline as base64, plus a `tool-results/*.png`. Defer-first needs that session to resume a paused job, so it can't be avoided while the job waits for a yes. When a job ends (done, error, cancelled while running, or cancelled while paused) the sidecar deletes its whole saved session before it sends `done` or `error`, so nothing of it is left after (`screenshot_not_on_disk`, `cancel_while_paused_forgets`, `cancel_mid_run_forgets_before_done`). A file of it still held open (Windows) doesn't stop the rest going; the session gets a mark in `<data>/agent/forget/` and is deleted again at the next start and at each later job end until nothing of it is left (t8-blocks-vb-r4g3). Not swept yet: a session whose job the core drops without a cancel (for example a paused job never answered and then removed); a startup sweep of sessions with no open job is a follow-up for G3-VERIFY. Claude Code has no documented switch to keep image results off disk.
- **BrowserOS's `get_dom` writes the page's HTML to a file on BrowserOS's side** and returns the path (its own description). Free under decision 12; the file is BrowserOS's, not Tellwright's, and the agent has no tool that reads files (accepted: decision 18).
- **MCP config on Claude Code's command line.** SDK 0.3.332 warns `CLAUDE_SDK_MCP_SERVERS_ARGV_DEPRECATED`: with no `mcpServersDelivery` set, the `mcpServers` config goes on Claude Code's argv, readable by other users of the PC. The whisper token stays off argv (the header is the literal `Bearer ${WHISPER_MCP_TOKEN}`, expanded inside the child; `whisper_mcp_locked_down` scans the command lines), but the BrowserOS URL and the whisper server's loopback URL and port are visible. `mcpServersDelivery` is not in the locked option set yet; `'initialize'` would move the config to stdin.
- **Free navigation checks only the query and fragment.** Data the agent builds into a URL's path (`https://named.example/<notes>`) on a named or open origin still goes out without asking.
- **A job that routed to Sonnet resumes on Haiku after a restart.** Capability, not safety.
- **Claude Code's environment block** (working folder, platform, OS version, date, and on a managed machine some host-managed lines) is sent to the API with every job. The user should know.
- **Slash commands.** A job whose text starts with `/` may run a built-in Claude Code command. The init check pins the built-in list; the job text itself isn't filtered.
- **Appending to the user's blocks is free (R1).** The agent can add rows or items to a block the user made, without asking. It can't change or remove what is already there.
- **`get_tab` lets the model read Tellwright's own dashboard** (decision 13), including blocks the user made, so "remember this" appends to the user's notes table. A big tab or block is trimmed to its newest content (`truncated`). Page text the agent read earlier can steer which blocks it reads, but every change still follows the rules above.
- **BrowserOS's tool names and shapes are from its source, not a live run.** BrowserOS-agent `apps/server/src/tools/*.ts` (MCP surface rebuilt in v0.46.0): page tools take `page` (a number from `list_pages`), element tools take `element` (the N of `[N]` in the snapshot), `fill` takes `text`. The fake BrowserOS uses these shapes. The gate's own snapshot (sign-in check, late yes) is of the page the pending call names; a call with no `page` gets no snapshot, so a late yes on it is refused (fail closed). The snapshot line format beyond `[N]` wasn't read; the sign-in check matches `textbox` plus a password or code word on one line. Check both against the real BrowserOS when it's installed.

---

# Claude Agent SDK (TypeScript): claims checked against the docs

This was read-only research. Nothing was installed or run.

## Version pinned

- Package: `@anthropic-ai/claude-agent-sdk`
- Current `latest` on npm: **`0.3.332`** (source: https://registry.npmjs.org/@anthropic-ai/claude-agent-sdk/latest)
- That release bundles Claude Code `claudeCodeVersion: "2.1.332"`, `engines: { node: ">=18.14.0" }`
- Pin it exactly: `"@anthropic-ai/claude-agent-sdk": "0.3.332"`
- npmjs.com returned 403 to the fetcher, so the version came from the registry JSON. The GitHub changelog was not needed: every claim below is settled by the current docs, and those docs give version gates well below 0.3.332 / 2.1.332.

Main sources:
- TS reference: https://code.claude.com/docs/en/agent-sdk/typescript
- Permissions: https://code.claude.com/docs/en/agent-sdk/permissions
- User input / canUseTool: https://code.claude.com/docs/en/agent-sdk/user-input
- Claude Code features / settingSources: https://code.claude.com/docs/en/agent-sdk/claude-code-features
- MCP: https://code.claude.com/docs/en/agent-sdk/mcp
- Custom tools: https://code.claude.com/docs/en/agent-sdk/custom-tools
- Sessions: https://code.claude.com/docs/en/agent-sdk/sessions
- SDK hooks: https://code.claude.com/docs/en/agent-sdk/hooks
- CLI hooks reference (defer): https://code.claude.com/docs/en/hooks
- Env vars: https://code.claude.com/docs/en/env-vars

## Results

| # | Claim | Verdict | Source | Evidence (quote or paraphrase) |
|---|---|---|---|---|
| 1 | `canUseTool` can stay pending (awaiting the user) with no SDK-side timeout | **TRUE** | user-input; typescript (CanUseTool) | "The callback can stay pending indefinitely. Execution remains paused until your callback returns." The TS reference also says permission prompts "don't time out". |
| 2 | `settingSources: []` disables the user's settings (no ~/.claude settings, CLAUDE.md or project settings) | **TRUE, with caveats** | typescript (Options); claude-code-features | "Pass `[]` to disable user, project, and local settings." CLAUDE.md, rules, skills, commands and agents load only through the `user`/`project`/`local` sources. Still read whatever `settingSources` is set to: managed policy; `~/.claude.json` (moved by `CLAUDE_CONFIG_DIR`); **auto memory at `~/.claude/projects/<project>/memory/`** (turn off with `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` in `env`); claude.ai connectors (turn off with `strictMcpConfig: true`); `sandbox.credentials` entries. |
| 3 | `permissionMode: "default"` sends every tool not in `allowedTools` to `canUseTool` | **FALSE as worded; holds only for t8's locked config** (planner ruling) | permissions ("How permissions are evaluated", modes table) | Default mode: "No mode-based auto-approvals; calls that need approval and match no allow rule trigger your `canUseTool` callback." Not *every* call gets there. Hooks, deny rules and ask rules come first. At the allow step, "A call the tool approves on its own is resolved at this step too, with no rule needed", for example file reads inside the working directories, read-only Bash, and `Agent`. Allow rules from loaded settings files also count. Correct wording: "in `default` mode, any call that needs approval and is not settled by a hook, a deny/ask rule or an allow rule reaches `canUseTool`." With `tools: []` and `settingSources: []` that covers every MCP tool call, because "MCP tools require explicit permission". Our only hook never allows (it defers or passes), so `every_mcp_call_reaches_can_use_tool` holds. |
| 4 | `mcpServers` accepts both an HTTP (streamable-http/SSE) server and an in-process SDK server | **TRUE** | typescript (`McpServerConfig`); mcp | `mcpServers: Record<string, McpServerConfig>`, and `McpServerConfig = McpStdioServerConfig \| McpSSEServerConfig \| McpHttpServerConfig \| McpSdkServerConfigWithInstance`, so one record can mix them. "For the streamable HTTP transport, use `"type": "http"`." Code must use `"http"`: `"streamable-http"` works only as an alias in JSON config files. (t8 now uses two HTTP servers; see the findings above.) |
| 5 | Sessions can be resumed by id (`resume`) | **TRUE** | typescript (Options); sessions | `resume: string`: "Session ID to resume". Transcripts live under `~/.claude/projects/<encoded-cwd>/*.jsonl`, or under `$CLAUDE_CONFIG_DIR/projects/` when that is set. Resume works only on the same machine. |
| 6 | A `PreToolUse` hook can return "defer", and a resumed session re-asks the deferred call | **TRUE, with constraints; for HTTP MCP servers only** (checked on 0.3.332) | SDK hooks; typescript; hooks ("Defer a tool call for later"); user-input | `permissionDecision?: "allow" \| "deny" \| "ask" \| "defer"`. A deferred turn ends with `stop_reason: "tool_deferred"`, and `deferred_tool_use` carries `{ id, name, input }`. To continue, resume with the same `session_id`: "The same tool call fires `PreToolUse` again." Constraints are listed below. |
| 7a | `strictMcpConfig: true` means only the passed MCP config is used | **TRUE** | typescript (Options) | "Use the servers passed in `mcpServers` and ignore project `.mcp.json`, user settings, plugin-provided MCP servers, and claude.ai connectors". |
| 7b | `tools: []` means no built-in tools are available | **TRUE** | custom-tools ("Configure allowed tools") | "`tools: []` … All built-ins are removed. Claude can only use your MCP tools." This also removes `AskUserQuestion`, which is a built-in. |
| 7c | `allowedTools: []` means nothing is auto-allowed | **TRUE (in this config)** | typescript (Options); permissions | `allowedTools` defaults to `[]` and only adds allow rules, so an empty list adds none. Other things can still auto-approve a call, and the planned config turns each of them off: allow rules in settings files (none load with `settingSources: []`), auto-approving modes (`default` has none), and built-in calls that need no approval (`tools: []` removes all built-ins). |
| 7d | An explicit `env` means the child gets only the passed env | **TRUE (TypeScript), plus four SDK variables** | typescript (Options `env`); checked | "When set, this replaces the subprocess environment instead of merging with `process.env`, so pass `{ ...process.env, YOUR_VAR: 'value' }` to keep inherited variables like `PATH`." On Windows, pass `PATH`, `SystemRoot` and similar variables yourself. The SDK adds `CLAUDE_CODE_ENTRYPOINT`, `CLAUDE_AGENT_SDK_VERSION`, `CLAUDE_CODE_SDK_READS_SESSION_STATE` and `BUN_ENABLE_CRASH_REPORTING` (seen through `spawnClaudeCodeProcess` in `env_is_minimal`). |
| 7e | `CLAUDE_CONFIG_DIR` means config is read from that directory | **TRUE** | env-vars; claude-code-features; sessions | "Override the configuration directory (default: `~/.claude`). All settings, session history, and plugins are stored under this path." `~/.claude.json` can be relocated "with `CLAUDE_CONFIG_DIR` in `env`", and sessions go under `$CLAUDE_CONFIG_DIR/projects/`. Credentials are documented separately ("where Claude Code stores credentials"). Managed policy still loads from the host. |
| 8 | `ANTHROPIC_BASE_URL` is honoured, so a stub Anthropic server can be used in tests | **TRUE** | env-vars; typescript (stall handling mentions "a gateway behind `ANTHROPIC_BASE_URL`") | "Override the API endpoint to route requests through a proxy or gateway." Pass it through the `env` option. The docs never mention test stubs, so the stub has to speak the Messages API, including streaming. A non-`api.anthropic.com` base URL turns off Remote Control and changes how long the first turn waits for MCP servers. |

## Constraints on claim 6 (defer)

From https://code.claude.com/docs/en/hooks#defer-a-tool-call-for-later and the SDK hooks page:
- Claude Code honours "defer" only in non-interactive (`-p`) runs, which covers SDK sessions. Both the TS reference and the user-input page document the `tool_deferred` result for `query()`. It also needs **a single tool call in the turn**. If Claude makes "several tool calls at once", "`"defer"` is ignored with a warning and the tool proceeds through the normal permission flow". In our config that means the call goes to `canUseTool`.
- Resume **without a prompt** until the hook returns `allow` or `deny`. If you resume with a prompt while the hook still defers, "Claude answers it without the tool's result and doesn't run the call."
- "There is no timeout or retry limit." The session stays on disk until the `cleanupPeriodDays` sweep removes it (30 days by default).
- If the deferred tool is missing on resume (for example, an SDK MCP server that was not passed again), the result is `stop_reason: "tool_deferred_unavailable"` and `PreToolUse` does not fire. To drop the call, use `CLAUDE_CODE_DROP_UNAVAILABLE_DEFERRED_TOOL=1`. (On 0.3.332 this also happens when the in-process server *is* passed again; see the findings above.)
- `updatedInput` is ignored with `defer`. Return it together with `allow` on the resumed call.
- When hooks disagree, the priority is deny > defer > ask > allow.
- When you resume with `-p`, the stored permission mode is not restored, so pass `permissionMode` again.
- `PreToolUse` hook callbacks **do** time out (they use the command-hook default unless the `HookMatcher` sets `timeout`). On timeout the tool call is blocked. Return `defer` straight away and never wait inside a hook. Only `canUseTool` can wait indefinitely.

## Exact option names and spellings (TS, 0.3.332 docs)

- `canUseTool: (toolName, input, { signal, suggestions, blockedPath, mcpServer, decisionReason, defaultToNo, suppressAlwaysAllowRule, toolUseID, agentID, requestId }) => Promise<PermissionResult | null>`
  - Returns: `{ behavior: "allow", updatedInput, updatedPermissions? }` or `{ behavior: "deny", message, interrupt? }`
  - Returning `null` in an unsupported case leaves the call "blocked indefinitely". Do not return `null`.
- `settingSources: SettingSource[]`, where `SettingSource = "user" | "project" | "local"`. Omitting it is the same as `["user","project","local"]`.
- `permissionMode: "default" | "acceptEdits" | "bypassPermissions" | "plan" | "dontAsk" | "auto"`
- Related: `permissionPrompts: 'none'` (do not set it, because it stops `canUseTool` from being called); `allowDangerouslySkipPermissions`
- `allowedTools: string[]` (default `[]`), `disallowedTools: string[]` (default `[]`; `["*"]` denies every tool)
- `tools: string[] | { type: 'preset'; preset: 'claude_code' }`
- `mcpServers: Record<string, McpServerConfig>`
  - `{ type: "http", url, headers? }`
  - `{ type: "sse", url, headers? }`
  - `{ type?: "stdio", command, args?, env? }`
  - `{ type: "sdk", name, timeout?, tools?, instance }`, which `createSdkMcpServer({ name, version?, instructions?, tools?, alwaysLoad?, timeout? })` returns
- `strictMcpConfig: boolean` (default `false`)
- `resume: string`; related: `continue: boolean`, `forkSession: boolean`, `persistSession: boolean`
- `hooks: Partial<Record<HookEvent, HookCallbackMatcher[]>>`. `HookCallbackMatcher` has `matcher?`, `hooks`, `timeout?` (seconds).
  - `PreToolUse` output: `{ hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision?: "allow" | "deny" | "ask" | "defer", permissionDecisionReason?, updatedInput?, additionalContext? } }`
  - Deferred result: `stop_reason: "tool_deferred"`, `deferred_tool_use: { id, name, input }`, `session_id`
- `env: Record<string, string | undefined>` (default `process.env`; replaces the environment, does not merge)
- Env vars: `CLAUDE_CONFIG_DIR`, `ANTHROPIC_BASE_URL`, `ANTHROPIC_API_KEY`, `CLAUDE_CODE_DISABLE_AUTO_MEMORY`, `CLAUDE_CODE_DROP_UNAVAILABLE_DEFERRED_TOOL`, `CLAUDE_AGENT_SDK_CLIENT_APP` (identifies the app in User-Agent), `MCP_TIMEOUT`
- MCP tool names: `mcp__<server-key>__<tool>`

## Escalation (resolved)

- Claim 3: the planner settled it; it holds only for t8's locked config.
- The defer findings above went to the prod manager (board `t8-t8-ai-agent-20261129T073820Zc3b`), who ruled option A; the planner confirmed it in t8.md.
