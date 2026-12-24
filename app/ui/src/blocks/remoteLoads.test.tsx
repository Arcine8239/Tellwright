// d237 (vb-bl-imgexfil-H1): the sweep of every other way a view could fetch on its own. The webview's CSP
// allows no remote source at all, and no renderer, markdown or style asks for one.
import { beforeAll, describe, expect, it, vi } from "vitest";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { renderToStaticMarkup } from "react-dom/server";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import { AnswerMarkdown } from "../agent/AnswerMarkdown";
import { SummaryMarkdown } from "../app/meetings/SummaryMarkdown";
import { Block } from "./Block";
import { BLOCKS } from "./catalogue";
import type { BlockHostActions } from "./types";

vi.mock("./blocks.css", () => ({}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "en",
    resources: { en: { translation: en } },
    interpolation: { escapeValue: false },
  });
});

const actions: BlockHostActions = { sendJob: vi.fn(), openUrl: vi.fn(), copyText: vi.fn(), revealFile: vi.fn() };
const UI = resolve(__dirname, "../..");

/** Anything in rendered HTML that makes the webview fetch from the network by itself. */
function fetches(html: string): string[] {
  const tags = html.match(/<(iframe|frame|object|embed|video|audio|source|track|link|script)\b[^>]*>/gi) ?? [];
  const attrs = html.match(/\b(src|srcset|poster|background|data)="\s*(https?:)?\/\/[^"]*"/gi) ?? [];
  const styles = html.match(/url\(\s*(&quot;|&#x27;|["'])?\s*(https?:)?\/\/[^)]*\)/gi) ?? [];
  return [...tags, ...attrs, ...styles];
}

describe("the webview's CSP allows no remote source", () => {
  const security = JSON.parse(readFileSync(join(UI, "../core/tauri.conf.json"), "utf8")).app.security;
  // Only the app itself, inline data, and its own IPC, asset and dev server addresses.
  const LOCAL = new Set(["'self'", "'none'", "'unsafe-inline'", "data:", "blob:", "asset:", "ipc:", "http://asset.localhost", "http://ipc.localhost", "ws://localhost:1420", "http://localhost:1420"]);

  it.each(["csp", "devCsp"])("%s", (key) => {
    const csp = security[key] as Record<string, string>;
    const remote = Object.entries(csp).flatMap(([directive, sources]) => sources.split(/\s+/).filter((s) => !LOCAL.has(s)).map((s) => `${directive} ${s}`));
    expect(remote).toEqual([]);
    expect(csp["default-src"]).toBe("'self'");
    expect(csp["frame-src"]).toBe("'none'");
    expect(csp["object-src"]).toBe("'none'");
  });
});

describe("nothing rendered fetches by itself", () => {
  it.each(BLOCKS.map((b) => [b.type, b] as const))("%s", (type, def) => {
    const fields = type === "embed" ? { ...def.example, thumbnail: "https://probe.invalid/t.jpg" } : def.example;
    for (const variant of ["app", "hud"] as const) {
      expect(fetches(renderToStaticMarkup(<Block type={type} fields={fields} variant={variant} actions={actions} />))).toEqual([]);
    }
  });

  const HOSTILE = [
    "![i](https://probe.invalid/i.png)",
    "[![i](https://probe.invalid/linked.png)](https://probe.invalid/)",
    "![r][ref]\n\n[ref]: https://probe.invalid/ref.png",
    '<img src="https://probe.invalid/html.png">',
    '<iframe src="https://probe.invalid/frame"></iframe>',
    '<video src="https://probe.invalid/v.mp4" poster="https://probe.invalid/p.png"></video>',
    '<audio src="https://probe.invalid/a.mp3"></audio>',
    '<link rel="preload" href="https://probe.invalid/l">',
    '<div style="background:url(https://probe.invalid/bg.png)">x</div>',
    "https://probe.invalid/preview",
  ].join("\n\n");

  it("block markdown, the agent's answer and a meeting summary", () => {
    const rendered = [
      renderToStaticMarkup(<Block type="text" fields={{ body: HOSTILE }} variant="app" actions={actions} />),
      renderToStaticMarkup(<AnswerMarkdown text={HOSTILE} />),
      renderToStaticMarkup(<SummaryMarkdown markdown={HOSTILE} />),
    ];
    for (const html of rendered) {
      expect(html).not.toMatch(/<img\b/i);
      expect(fetches(html)).toEqual([]);
    }
  });

  it("no stylesheet or entry page names a remote file", () => {
    const files: string[] = [];
    const walk = (dir: string) => {
      for (const name of readdirSync(dir)) {
        const full = join(dir, name);
        if (statSync(full).isDirectory()) walk(full);
        else if (/\.(css|html)$/.test(name)) files.push(full);
      }
    };
    walk(join(UI, "src"));
    for (const name of readdirSync(UI)) if (name.endsWith(".html")) files.push(join(UI, name));
    expect(files.length).toBeGreaterThan(3);
    const remote = /url\(\s*["']?\s*(https?:)?\/\/|@import\s+(url\()?\s*["']?(https?:)?\/\/|<(link|script|img|iframe)\b[^>]*\b(href|src)\s*=\s*["']?(https?:)?\/\//i;
    expect(files.filter((f) => remote.test(readFileSync(f, "utf8")))).toEqual([]);
  });
});
