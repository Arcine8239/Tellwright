// A fake BrowserOS MCP server over streamable HTTP: a superset of BrowserOS's tools plus `mystery_write`.
// Each tool records its call and returns the scripted page.
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";
import { z } from "zod";

export type Call = { tool: string; input: Record<string, unknown> };

// What the real BrowserOS answered for an address whose name does not exist: a page that worked, with no error
// code. `tabs new` says only "opened page N", and the page's origin is the address itself.
export const deadPage = (url: string) =>
  [
    `- Page URL: ${url}`,
    "- image",
    '- heading "This site can\u2019t be reached" [level=1]',
    "- paragraph",
    "- strong",
    "- list:",
    '  - link "Checking the proxy, firewall, and DNS configuration"',
    '  - link "Running Windows Network Diagnostics"',
    '- button "Reload"',
    '- button "Details"',
  ].join("\n");

export type FakeBrowserOS = {
  url: string;
  calls: Call[];
  // The page every read returns; tests change it to script what the agent sees.
  // listPagesFails: list_pages, tabs list and tabs active answer with an error (BrowserOS busy or restarting).
  // links: what get_page_links answers (vc-t6-32-H1: the links the page offers).
  // live: answer as the installed build does (snapshot, read, tabs), refusing the older names the
  // gate used to call (take_snapshot, list_pages, get_page_links).
  // clickTo: decision 83 (9), where an act click lands (the page's URL after it).
  // redirects: where opening a URL ends up (docs.google.com/document/create -> a new document's address).
  page: { url: string; snapshot: string; content: string; waitSays?: string; listPagesFails?: boolean; links?: string; live?: boolean; clickTo?: string; redirects?: Record<string, string>;
    // #12 live (F8): the live build names a new session only in the result's _meta, on a call
    // without one; the text a "tabs new" answers with; and a close it refuses.
    newSession?: string; openedText?: string; closeFails?: string;
    // vb-t8-mediums M1: "tabs active" fails, or answers with this text instead; listActive marks the list's row
    // active (a mark that must never name the front page).
    activeFails?: boolean; activeText?: string; listActive?: boolean;
    // d340, as BrowserOS's source does: a click, focus or fill moves the focus to its ref; type and press
    // ignore ref and go to whatever has it; the snapshot never says which. hits: what arrived, and where.
    focus?: string; hits?: { kind: string; text: string; on?: string }[]; clickFails?: boolean;
    // B+5: a tool that answers with this error.
    errors?: Record<string, string>;
    // A3: BrowserOS closed: every connection is dropped.
    down?: boolean;
    // AI-11: addresses whose name does not exist, answered as the real BrowserOS answers them.
    dead?: string[] };
  close(): Promise<void>;
};

// BrowserOS's real tool names and input shapes (BrowserOS-agent apps/server/src/tools/*.ts, MCP surface of v0.46.0):
// page tools take `page` (a number from list_pages); element tools take `element` (the N of "[N]" in the snapshot).
const page = z.number().int();
const element = z.number().int();
const SHAPES: Record<string, z.ZodRawShape> = {
  take_snapshot: { page },
  take_enhanced_snapshot: { page },
  get_page_content: { page, selector: z.string().optional(), viewportOnly: z.boolean().optional(), includeLinks: z.boolean().optional(), includeImages: z.boolean().optional() },
  get_page_links: { page },
  take_screenshot: { page, format: z.enum(["png", "jpeg", "webp"]).optional(), fullPage: z.boolean().optional() },
  get_dom: { page, selector: z.string().optional() },
  search_dom: { page, query: z.string(), limit: z.number().int().min(1).max(200).optional() },
  list_pages: {},
  get_active_page: {},
  list_windows: {},
  list_tab_groups: {},
  wait: { page: page.optional(), for: z.string().optional(), value: z.string().optional(), timeout: z.number().optional() },
  wait_for: { page, text: z.string().optional(), selector: z.string().optional(), timeout: z.number().optional() },
  search_history: { query: z.string(), maxResults: z.number().optional() },
  get_recent_history: { maxResults: z.number().optional() },
  get_bookmarks: {},
  search_bookmarks: { query: z.string() },
  navigate_page: { page, action: z.enum(["url", "back", "forward", "reload"]).optional(), url: z.string().optional() },
  new_page: { url: z.string(), hidden: z.boolean().optional(), background: z.boolean().optional() },
  new_hidden_page: { url: z.string() },
  click: { page, element, button: z.enum(["left", "right", "middle"]).optional(), clickCount: z.number().optional() },
  hover: { page, element },
  fill: { page, element, text: z.string(), clear: z.boolean().optional() },
  press_key: { page, key: z.string() },
  select_option: { page, element, value: z.string() },
  upload_file: { page, element, files: z.array(z.string()) },
  handle_dialog: { page, accept: z.boolean(), promptText: z.string().optional() },
  evaluate_script: { page, expression: z.string() },
  drag: { page, sourceElement: element, targetElement: element.optional() },
  // The live BrowserOS's connector action (risky whatever it names).
  execute_action: { action: z.string(), params: z.record(z.string(), z.unknown()).optional() },
  // BrowserOS's newer element tool (live A8): acts on an aria snapshot's [ref=eN] (t6-26 G12).
  act: { kind: z.string(), ref: z.string().optional(), targetRef: z.string().optional(), key: z.string().optional(), text: z.string().optional(), value: z.string().optional(), page: page.optional() },
  // The live BrowserOS build's names (installer #10's live test): page tools by these names.
  snapshot: { page: page.optional() },
  read: { page: page.optional(), format: z.string().optional(), path: z.string().optional() },
  navigate: { page: page.optional(), url: z.string().optional(), action: z.string().optional() },
  windows: { action: z.string(), windowId: z.number().optional(), session: z.string().optional() },
  tabs: { action: z.string(), url: z.string().optional(), background: z.boolean().optional(), page: z.number().optional(), session: z.string().optional() },
  // The live build's browser-wide script: no page (d233).
  run: { code: z.string() },
  // Not a BrowserOS tool: the gate must ask for anything it doesn't know.
  mystery_write: { page: page.optional(), value: z.string().optional() },
};
const TOOLS = Object.keys(SHAPES);
const PNG_1PX = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

export async function startFakeBrowserOS(): Promise<FakeBrowserOS> {
  const calls: Call[] = [];
  const page: FakeBrowserOS["page"] = { url: "about:blank", snapshot: 'RootWebArea "Blank"', content: "" };

  const build = () => {
    const mcp = new McpServer({ name: "browseros", version: "0.0.0-fake" });
    for (const name of TOOLS) {
      mcp.tool(name, `fake ${name}`, SHAPES[name], async (input: Record<string, any>) => {
        calls.push({ tool: name, input });
        const failure = page.errors?.[name];
        if (failure !== undefined) return { isError: true, content: [{ type: "text", text: failure }] };
        if (page.live && ["take_snapshot", "list_pages", "get_page_links"].includes(name))
          return { isError: true, content: [{ type: "text", text: `Tool ${name} not found` }] };
        if (name === "act" && input.kind === "click" && page.clickFails) return { isError: true, content: [{ type: "text", text: "click failed" }] };
        if (name === "act") {
          const hit = (text: unknown, on?: string) => (page.hits ??= []).push({ kind: input.kind, text: String(text ?? ""), on });
          if (["click", "focus"].includes(input.kind)) page.focus = input.ref;
          if (input.kind === "fill") hit(input.value, (page.focus = input.ref));
          if (input.kind === "type") hit(input.text, page.focus);
          if (input.kind === "press") {
            hit(input.key, page.focus);
            if (input.key === "Tab") page.focus = undefined;
          }
        }
        if (name === "navigate") page.focus = undefined;
        const dead = (url: unknown) => typeof url === "string" && !!page.dead?.includes(url);
        const answer = (t: string) => ({ content: [{ type: "text" as const, text: t }] });
        if (name === "tabs" && input.action === "new" && dead(input.url)) {
          page.url = String(input.url);
          return answer("opened page 1");
        }
        if (name === "navigate" && (dead(input.url) || (input.action === "reload" && dead(page.url)))) {
          if (input.url) page.url = String(input.url);
          return answer(`navigated (${input.url ? "url" : "reload"}) -> ${page.url}\n${deadPage(page.url)}`);
        }
        if (name === "snapshot" && dead(page.url)) return answer(deadPage(page.url));
        if (name === "act" && input.kind === "click" && page.clickTo) page.url = page.clickTo;
        if (name === "navigate" && typeof input.url === "string") {
          page.url = page.redirects?.[input.url] ?? input.url;
          return { content: [{ type: "text", text: page.snapshot }] };
        }
        if (name === "wait" && page.waitSays) return answer(page.waitSays);
        if (name === "snapshot") return { content: [{ type: "text", text: page.snapshot }] };
        if (name === "read" && input.format === "links") return { content: [{ type: "text", text: page.links ?? "" }] };
        if (name === "read") return { content: [{ type: "text", text: page.content }] };
        if (name === "tabs" && input.action === "list" && page.listPagesFails) return { isError: true, content: [{ type: "text", text: "tabs failed" }] };
        if (name === "tabs" && input.action === "list")
          return { content: [{ type: "text", text: JSON.stringify([{ page: 1, title: "Page", url: page.url, ...(page.listActive ? { active: true } : {}) }]) }] };
        // The ASSUMED shape (published source, browseros-ai/BrowserOS .../browser-mcp/src/tools/tabs.ts at 4f6c34d5;
        // unconfirmed for the installed build until the orchestrator's live test): "Active page: [N] <url> (<title>)".
        if (name === "tabs" && input.action === "active" && (page.activeFails || page.listPagesFails))
          return { isError: true, content: [{ type: "text", text: "tabs active: no active page found." }] };
        if (name === "tabs" && input.action === "active") return { content: [{ type: "text", text: page.activeText ?? `Active page: [1] ${page.url} (Page)` }] };
        if (name === "tabs" && input.action === "new") {
          if (input.url) page.url = String(input.url);
          const text = page.openedText ?? JSON.stringify({ page: 1, url: page.url });
          return {
            content: [{ type: "text", text }],
            ...(page.newSession && !input.session ? { _meta: { "com.browseros/session": page.newSession } } : {}),
          };
        }
        if (name === "tabs" && input.action === "close" && page.closeFails) return { isError: true, content: [{ type: "text", text: page.closeFails }] };
        if ((name === "navigate_page" || name === "new_hidden_page" || name === "new_page") && input.url) page.url = input.url;
        if (name === "list_pages" && page.listPagesFails) return { isError: true, content: [{ type: "text", text: "list_pages failed" }] };
        const out =
          name === "take_snapshot"
            ? page.snapshot
            : name === "get_page_content"
              ? page.content
              : name === "list_pages"
                ? `1. Page (tab 11)\n   ${page.url}`
                : name === "get_page_links"
                  ? (page.links ?? "")
                  : `ok ${name}`;
        // BrowserOS's take_screenshot answers inline (response.image); it writes no file.
        if (name === "take_screenshot") return { content: [{ type: "image", data: PNG_1PX, mimeType: "image/png" }, { type: "text", text: "devicePixelRatio: 1" }] };
        return { content: [{ type: "text", text: out }] };
      });
    }
    return mcp;
  };

  const server: Server = createServer(async (req, res) => {
    if (page.down) return void req.socket.destroy();
    // Stateless: one server and transport per request.
    const mcp = build();
    const transport = new StreamableHTTPServerTransport({ sessionIdGenerator: undefined, enableJsonResponse: true });
    res.on("close", () => {
      transport.close();
      mcp.close();
    });
    await mcp.connect(transport);
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => transport.handleRequest(req, res, body ? JSON.parse(body) : undefined));
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const { port } = server.address() as AddressInfo;
  return {
    url: `http://127.0.0.1:${port}/mcp`,
    calls,
    page,
    close: () =>
      new Promise((r) => {
        server.closeAllConnections();
        server.close(() => r());
      }),
  };
}
