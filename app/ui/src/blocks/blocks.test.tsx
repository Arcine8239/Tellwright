import { beforeAll, describe, expect, it, vi } from "vitest";
import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";
import { renderToStaticMarkup } from "react-dom/server";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import { Block } from "./Block";
import { BLOCKS, BLOCK_BY_TYPE, parseBlock } from "./catalogue";
import { RENDERERS } from "./registry";
import type { BlockHostActions, BlockVariant } from "./types";

vi.mock("./blocks.css", () => ({}));

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "en",
    resources: { en: { translation: en } },
    interpolation: { escapeValue: false },
  });
});

const NOW = Date.parse("2026-11-29T18:05:00+09:00");
const actions: BlockHostActions = { sendJob: vi.fn(), openUrl: vi.fn(), copyText: vi.fn(), revealFile: vi.fn() };

const render = (type: string, fields: unknown, variant: BlockVariant = "app", editable = true) =>
  renderToStaticMarkup(
    <Block type={type} fields={fields} variant={variant} actions={actions} now={NOW} onChange={editable ? () => {} : undefined} />,
  );
const stateOf = (html: string) => /data-state="([a-z]+)"/.exec(html)?.[1];

/** An empty but valid version of each block that has an empty state. */
const EMPTY: Record<string, Record<string, unknown>> = {
  kanban: { columns: [{ name: "To do", cards: [] }] },
  line_chart: { series: [{ name: "x", points: [] }] },
  matrix: {
    quadrants: [0, 1, 2, 3].map((i) => ({ title: `Q${i}`, items: [] })),
  },
};
function emptyFixture(type: string): Record<string, unknown> | undefined {
  const b = BLOCK_BY_TYPE.get(type)!;
  if (!b.isEmpty) return undefined;
  if (EMPTY[type]) return EMPTY[type];
  // Empty one field at a time until the block counts as empty and still validates.
  for (const [k, v] of Object.entries(b.example)) {
    const out = { ...b.example, [k]: Array.isArray(v) ? [] : typeof v === "string" ? "" : v };
    const r = parseBlock(type, out);
    if (r.ok && b.isEmpty(r.fields)) return out;
  }
  throw new Error(`no empty fixture for ${type}`);
}

describe("renderer registry", () => {
  it("has exactly one renderer per catalogue type", () => {
    expect(Object.keys(RENDERERS).sort()).toEqual(BLOCKS.map((b) => b.type).sort());
  });
});

describe.each(BLOCKS.map((b) => [b.type] as const))("%s", (type) => {
  const b = BLOCK_BY_TYPE.get(type)!;

  it.each(["app", "hud"] as const)("renders its example (%s)", (variant) => {
    const html = render(type, b.example, variant);
    expect(stateOf(html)).toBe("ready");
    expect(html).not.toMatch(/blocks\.[a-z]/); // no untranslated keys
    expect(html).toContain(`wb--${variant}`);
  });

  it("renders read-only without edit controls crashing", () => {
    expect(stateOf(render(type, b.example, "app", false))).toBe("ready");
  });

  it("shows loading and error states", () => {
    const loading = render(type, { ...b.example, title: "T", status: { state: "loading", message: "Fetching" } });
    expect(stateOf(loading)).toBe("loading");
    expect(loading).toContain("Fetching");
    const error = render(type, { ...b.example, status: { state: "error" } });
    expect(stateOf(error)).toBe("error");
    expect(error).toContain("Couldn&#x27;t load this");
    expect(stateOf(render(type, { ...b.example, status: { state: "error" } }, "hud"))).toBe("error");
  });

  it("shows invalid data as a state, not a crash", () => {
    expect(stateOf(render(type, { ...b.example, not_a_field: 1 }))).toBe("invalid");
    expect(stateOf(render(type, null, "hud"))).toBe("invalid");
  });

  const empty = emptyFixture(type);
  if (empty) {
    it("shows its empty state", () => {
      expect(parseBlock(type, empty).ok, JSON.stringify(parseBlock(type, empty))).toBe(true);
      const html = render(type, empty, "app", false); // read-only: editable fill-in blocks show their add control instead
      expect(stateOf(html)).toBe("empty");
      expect(html).not.toMatch(/blocks\.[a-z]/);
      expect(stateOf(render(type, empty, "hud"))).toBe("empty");
    });
  }
});

describe("frame", () => {
  it("unknown types say unsupported", () => {
    const html = render("iframe", { src: "https://x" });
    expect(stateOf(html)).toBe("unsupported");
    expect(html).toContain("iframe");
  });

  it("shows the title and subtitle in the app, only the title in the HUD", () => {
    const f = { title: "Groceries", subtitle: "Aldi run", items: ["Milk"] };
    expect(render("list", f)).toContain("Aldi run");
    const hud = render("list", f, "hud");
    expect(hud).toContain("Groceries");
    expect(hud).not.toContain("Aldi run");
  });

  it("HUD clips long lists and says how many more", () => {
    const items = Array.from({ length: 12 }, (_, i) => `Item ${i}`);
    const hud = render("list", { items }, "hud");
    expect(hud).toContain("Item 4");
    expect(hud).not.toContain("Item 5");
    expect(hud).toContain("+7 more");
  });

  it("never renders HTML from fields", () => {
    const html = render("text", { body: "<img src=x onerror=alert(1)> **bold**" });
    expect(html).not.toContain("<img");
    expect(html).toContain("<strong>bold</strong>");
  });

  it("markdown links that are not http(s) render as text", () => {
    const html = render("text", { body: "[x](javascript:alert(1)) [y](https://example.com)" });
    expect(html).not.toContain("javascript:");
    // Links carry no real href, so a middle-click can't open them inside the app (SM3).
    expect(html).not.toContain("href=");
    expect(html).toContain('data-url="https://example.com"');
    expect(html).toContain('role="link"');
  });
});

describe("remote content (t8-blocks ruling 2)", () => {
  it.each(["embed", "image", "gallery", "weather", "headlines", "link", "bookmarks"])(
    "%s has no frame and leaks no referrer",
    (type) => {
      const ex = BLOCK_BY_TYPE.get(type)!.example;
      const fields = type === "embed" ? { ...ex, thumbnail: "https://example.com/t.jpg" } : ex;
      for (const v of ["app", "hud"] as const) {
        const html = render(type, fields, v);
        expect(html).not.toMatch(/<(iframe|frame|object|embed|script|video|audio)\b/i);
        for (const img of html.match(/<img\b[^>]*>/gi) ?? []) expect(img).toMatch(/referrerpolicy="no-referrer"/i);
      }
    },
  );

  // d237: the picture itself comes only after a click (remoteImage.dom.test.tsx).
  it("image and gallery render a placeholder, not an <img>", () => {
    for (const type of ["image", "gallery"]) {
      const html = render(type, BLOCK_BY_TYPE.get(type)!.example);
      expect(html).not.toMatch(/<img\b/i);
      expect(html).toContain("wb-img-load");
    }
  });

  it("a file card links nowhere: its only action is show-in-folder", () => {
    const html = render("file", BLOCK_BY_TYPE.get("file")!.example);
    expect(html).not.toMatch(/<a\b|href=/i);
    expect(html).toContain("Show in folder");
  });
});

describe("round-1 verification fixes", () => {
  it("an action button shows the exact job it sends (#14)", () => {
    const ex = BLOCK_BY_TYPE.get("actions")!.example as { buttons: { job: string }[] };
    for (const v of ["app", "hud"] as const) {
      const html = render("actions", ex, v);
      for (const b of ex.buttons) expect(html).toContain(b.job);
    }
  });

  it("retry is a structured refresh, shown only when the host offers one (SM2)", () => {
    const f = { ...BLOCK_BY_TYPE.get("weather")!.example, status: { state: "error" } };
    expect(render("weather", f)).not.toContain(en.blocks.state.retry);
    const withRefresh = renderToStaticMarkup(
      <Block type="weather" fields={f} variant="app" actions={{ ...actions, refreshBlock: vi.fn() }} now={NOW} />,
    );
    expect(withRefresh).toContain(en.blocks.state.retry);
  });

  it("a stored date that isn't real shows as text instead of crashing (SM4)", () => {
    const table = render("table", {
      columns: [{ key: "d", label: "Due", type: "date" }],
      rows: [{ d: "2026-13-45" }],
    });
    expect(stateOf(table)).toBe("ready");
    expect(table).toContain("2026-13-45");
    const tl = render("timeline", { items: [{ date: "2026-13-45", title: "Odd" }] });
    expect(tl).toContain("2026-13-45");
  });

  it("an empty checklist you can edit still offers 'Add an item' (CR4)", () => {
    const html = render("checklist", { items: [] });
    expect(html).toContain("Add an item");
    expect(render("checklist", { items: [] }, "app", false)).not.toContain("Add an item");
  });

  it("an empty notes table you can edit still offers 'Add row' (CR4)", () => {
    expect(render("notes_table", { columns: ["What", "When"], rows: [] })).toContain("Add row");
  });
});

describe("#19 job text and Retry", () => {
  it("a form shows the exact job text it will send, with the user's values filled in", () => {
    const ex = BLOCK_BY_TYPE.get("form")!.example as Record<string, unknown>;
    const html = render("form", { ...ex, values: { kind: "Run", minutes: 30 } });
    expect(html).toContain("Add a Run workout of 30 minutes to my workouts table.");
  });
  it("Retry on a failed job re-runs that job by id, never with text from the block", () => {
    const retryJob = vi.fn();
    const f = { ...BLOCK_BY_TYPE.get("weather")!.example, status: { state: "error", job_id: "job_42" } };
    const html = renderToStaticMarkup(<Block type="weather" fields={f} variant="app" actions={{ ...actions, retryJob }} now={NOW} />);
    expect(html).toContain(en.blocks.state.retry);
    // Without a job id and without refreshBlock there is nothing safe to retry.
    expect(render("weather", { ...f, status: { state: "error" } })).not.toContain(en.blocks.state.retry);
  });
});

describe("round-2 verification fixes", () => {
  const form = BLOCK_BY_TYPE.get("form")!.example as Record<string, unknown>;
  it("a form pinned as a HUD can never send: no <form>, no inputs, a pointer to the dashboard (H1)", () => {
    const html = render("form", { ...form, values: { kind: "Run", minutes: 30, notes: "easy" } }, "hud");
    expect(html).not.toMatch(/<form[\s>]/);
    expect(html).not.toMatch(/<(input|select|textarea|button)[\s>]/);
    expect(html).toContain("Open the dashboard to fill this in");
    expect(html).toContain("Run"); // values still readable
  });
  it("the form never reads a value from the object prototype (L-c)", () => {
    const f = { ...form, fields: [{ key: "constructor", label: "Name", kind: "text" }], submit_job: "Hi {constructor}" };
    const html = render("form", f);
    expect(html).not.toMatch(/function Object|\[native code\]/);
  });
  it("HUD form values are clamped to one line (L-f)", () => {
    const html = render("form", { ...form, values: { notes: "a very long note ".repeat(20) } }, "hud");
    expect(html).toMatch(/<dd class="wb-clamp-1"/);
  });
  it("the clamp beats the key-value row's own display, or it does nothing (t9-vf-02)", () => {
    const sheet = readFileSync(resolve(__dirname, "blocks.css"), "utf8");
    // `.wb-kv dd { display: flex }` is more specific than `.wb-clamp-1` alone.
    expect(sheet).toMatch(/\.wb-kv dd\.wb-clamp-1\s*\{[^}]*display:\s*-webkit-box/);
  });
  it("an action's whole job text is readable on the dashboard, not cut off (L2)", () => {
    const long = "x".repeat(480);
    const html = render("actions", { buttons: [{ label: "Long", job: long }] });
    expect(html).toContain(long);
    expect(html).not.toMatch(/wb-action-job[^"]*wb-clamp/);
  });
});

describe("blocks.css (CR8)", () => {
  const css = readFileSync(resolve(__dirname, "blocks.css"), "utf8");
  it("sits in the components layer", () => {
    expect(css).toMatch(/@layer components \{/);
  });
  it("focus is an ink outline and nothing removes the outline outright", () => {
    expect(css).not.toMatch(/outline:\s*none/);
    expect(/\.wb :focus-visible \{([^}]*)\}/.exec(css)?.[1] ?? "").toMatch(/outline:\s*2px solid var\(--wb-action\)/);
  });
  it("an invalid form field keeps a focus ring over its red border", () => {
    expect(css).toMatch(/\.wb-field\.is-invalid input:focus-visible[^{]*\{[^}]*outline:\s*2px solid var\(--wb-action\)/);
  });
});

describe("live blocks", () => {
  it("a running timer shows the time left", () => {
    const html = render("timer", { label: "Tea", seconds: 600, started_at: "2026-11-29T18:00:00+09:00" });
    expect(html).toContain("5:00");
  });
  it("a finished timer says so", () => {
    expect(render("timer", { label: "Tea", seconds: 60, started_at: "2026-11-29T18:00:00+09:00" })).toContain(
      "Time&#x27;s up",
    );
  });
  it("reminders show only what is due plus the next", () => {
    const html = render("reminder", {
      items: [
        { text: "Bins", due: "2026-11-29T18:00:00+09:00" },
        { text: "Email", due: "2026-11-30T08:30:00+09:00" },
        { text: "Later thing", due: "2026-12-30T08:30:00+09:00" },
      ],
    });
    expect(html).toContain("Bins");
    expect(html).toContain("Email");
    expect(html).not.toContain("Later thing");
    expect(html).toContain("1 more later");
  });
});

describe("translations", () => {
  const flat = (o: Record<string, unknown>, p = ""): string[] =>
    Object.entries(o).flatMap(([k, v]) =>
      v && typeof v === "object" ? flat(v as Record<string, unknown>, `${p}${k}.`) : [`${p}${k}`],
    );
  const keys = new Set(flat(en as Record<string, unknown>));
  const has = (k: string) => keys.has(k) || keys.has(`${k}_one`) || keys.has(`${k}_other`);

  it("every literal blocks.* key used in code exists in English", () => {
    const dir = resolve(__dirname);
    const files = [
      ...readdirSync(dir).map((f) => resolve(dir, f)),
      ...readdirSync(resolve(dir, "renderers")).map((f) => resolve(dir, "renderers", f)),
    ].filter((f) => f.endsWith(".tsx") && !f.endsWith(".test.tsx"));
    const used = files.flatMap((f) => [...readFileSync(f, "utf8").matchAll(/t\("(blocks\.[a-zA-Z_.]+)"/g)].map((m) => m[1]));
    expect(used.length).toBeGreaterThan(40);
    expect(used.filter((k) => !has(k))).toEqual([]);
  });

  it("every dynamic key exists", () => {
    const conds = ["clear", "partly_cloudy", "cloudy", "rain", "showers", "storm", "snow", "fog", "wind"];
    const missing = [
      ...conds.map((c) => `blocks.weather.${c}`),
      ...["ok", "warn", "error", "busy", "idle"].map((s) => `blocks.status.${s}`),
      ...["video", "map", "doc", "post", "audio", "other"].map((k) => `blocks.embed.open.${k}`),
    ].filter((k) => !has(k));
    expect(missing).toEqual([]);
  });
});

describe("vb-bl-chart-L1: charts", () => {
  /** Each `d` of the chart's lines, in series order. */
  const lines = (html: string) => [...html.matchAll(/<path d="([^"]*)" class="wb-line"/g)].map((m) => m[1]);
  const point = (x: string, y: number) => ({ x, y });

  it("a line chart puts each series' points at their own x, and labels the axis from all of them", () => {
    const html = render("line_chart", {
      series: [
        { name: "A", points: [point("a", 1), point("b", 2), point("c", 3)] },
        { name: "B", points: [point("b", 1), point("c", 2), point("d", 3)] },
      ],
    });
    // Four places across 300: B starts at the second, not at the first.
    expect(lines(html).map((d) => d.split(" ")[0].split(",")[0])).toEqual(["M0", "M100"]);
    expect(lines(html).map((d) => d.split(" ").slice(-1)[0].split(",")[0])).toEqual(["L200", "L300"]);
    expect(html).toContain('<span class="wb-meta">a</span>');
    expect(html).toContain('<span class="wb-meta">d</span>');
  });

  /** The style of each bar's fill, by its track's class. */
  const fills = (html: string, track: string) =>
    [...html.matchAll(new RegExp(`class="${track}"[^>]*><span style="([^"]*)"`, "g"))].map((m) => m[1]);
  const size = (style: string, prop: "width" | "height") => Number(new RegExp(`(?:^|;)${prop}:([\\d.]+)%`).exec(style)?.[1] ?? 0);

  it("a negative bar draws, beside a positive one, horizontal and vertical", () => {
    const bars = [
      { label: "loss", value: -5 },
      { label: "gain", value: 10 },
    ];
    const across = fills(render("bar_chart", { bars, horizontal: true }), "wb-hbar-track");
    expect(across.map((s) => size(s, "width") > 0)).toEqual([true, true]);
    const up = fills(render("bar_chart", { bars }), "wb-vbar-track");
    expect(up.map((s) => size(s, "height") > 0)).toEqual([true, true]);
    // Both stand on the zero line, a third of the way up. A margin in percent would be measured against the width.
    expect(up.join()).not.toContain("margin");
    const from = (style: string) => Number(/(?:^|;)bottom:([\d.]+)%/.exec(style)?.[1] ?? NaN);
    expect(from(up[0]!) + size(up[0]!, "height")).toBeCloseTo(from(up[1]!));
  });
});

describe("small block items (vb-bl-codecopy-L1, kanbandrag-L1, blockbidi-L1)", () => {
  const css = readFileSync(resolve(__dirname, "blocks.css"), "utf8").replace(/\r\n/g, "\n");
  const rule = (selector: string) => css.split("\n").find((l) => l.startsWith(`${selector} {`)) ?? "";

  it("a code block with no filename or language still has its copy button", () => {
    expect(render("code", { code: "ls -la" })).toContain('aria-label="Copy"');
    expect(render("code", { code: "ls -la", language: "sh" })).toContain('aria-label="Copy"');
  });

  it("kanban cards are not draggable: Tauri keeps drops, so the arrows are the way and show without hover", () => {
    const html = render("kanban", { columns: [{ name: "To do", cards: [{ title: "A" }] }, { name: "Done", cards: [] }] });
    expect(html).not.toContain("draggable");
    expect(html).toContain("wb-kanban-move");
    expect(rule(".wb-kanban-card")).not.toContain("cursor: grab");
    expect(rule(".wb-kanban-move")).not.toContain("opacity: 0");
  });

  it("the job a form or a button sends reads as its own text: isolated from its neighbours, as typed", () => {
    const form = render("form", { fields: [{ key: "k", label: "K", kind: "text" }], values: { k: "x" }, submit_job: "Add {k}" });
    expect(form).toMatch(/class="wb-form-job-text" dir="auto"/);
    expect(rule(".wb-form-job-text")).toContain("unicode-bidi: isolate");
    expect(rule(".wb-form-job-text")).toContain("white-space: pre-wrap");
    const action = render("actions", { buttons: [{ label: "Go", job: "Do it" }] });
    expect(action).toMatch(/class="wb-action-job" dir="auto"/);
    expect(rule(".wb-action-job")).toContain("unicode-bidi: isolate");
  });

  it("a focused form checkbox shows a visible ring: on the drawn box, since the real one is unseen", () => {
    const form = render("form", { fields: [{ key: "k", label: "K", kind: "checkbox" }], values: { k: true } });
    expect(form).toMatch(/<input[^>]*type="checkbox"[^>]*\/><span class="wb-check/);
    expect(rule("input:focus-visible + .wb-check")).toMatch(/outline: 2px solid var\(--wb-action\)/);
  });
});
