// What the look promises: yellow is only ever a fill with ink beside it, a status is always words, every word is
// big enough and reads on its ground, and only a clock that runs or a job that works moves.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { renderToStaticMarkup } from "react-dom/server";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { beforeAll, describe, expect, it } from "vitest";
import en from "../i18n/locales/en/translation.json";
import { source, THEMES, tokens, type Theme } from "../design/tokenContrast";
import { Block } from "./Block";
import { BLOCKS } from "./catalogue";
import { gaugeMarks } from "./logic";
import { SPRING } from "./motion";

const actions = { sendJob() {}, openUrl() {}, copyText() {}, revealFile() {} };
const css = readFileSync(resolve(__dirname, "blocks.css"), "utf8").replace(/\r\n/g, "\n");
const hud = readFileSync(resolve(__dirname, "../app/dashboard/hud.css"), "utf8");
const show = (type: string, fields: Record<string, unknown>, variant: "app" | "hud" = "app") =>
  renderToStaticMarkup(<Block type={type} fields={fields} variant={variant} actions={actions} onChange={() => {}} />);
const code = css.replace(/\/\*[\s\S]*?\*\//g, "");
/** [selector, body] of every rule whose body holds no other rule, @media and @layer wrappers left out. */
const rules = [...code.matchAll(/([^{};]+)\{([^{}]*)\}/g)].map((m) => [m[1]!.trim().replace(/\s+/g, " "), m[2]!] as const);
const bodyOf = (selector: string) => rules.find(([s]) => s === selector)?.[1] ?? "";
const count = (html: string, s: string | RegExp) => html.split(s).length - 1;

beforeAll(async () => {
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } }, interpolation: { escapeValue: false } });
});

describe("a clock that runs glides, and nothing else does", () => {
  const started = () => new Date(Date.now() - 60_000).toISOString();
  it("a running timer's bar is live; a paused one stands still", () => {
    expect(show("timer", { label: "Tea", seconds: 600, started_at: started() })).toContain("wb-bar is-live");
    expect(show("timer", { label: "Tea", seconds: 600, paused_remaining: 300 })).not.toContain("is-live");
  });
  it("goals, counters and checklists are never live", () => {
    for (const html of [
      show("progress", { items: [{ label: "Fund", value: 3, max: 10 }] }),
      show("counter", { label: "Water", value: 5, target: 8 }),
      show("checklist", { items: [{ text: "a", done: true }, { text: "b", done: false }] }),
      show("gauge", { label: "Disk", value: 78, warn_at: 75, bad_at: 90 }),
    ]) {
      expect(count(html, 'class="wb-bar')).toBeGreaterThan(0);
      expect(html).not.toContain("is-live");
    }
  });
  it("only today's bar is marked", () => {
    const today = new Intl.DateTimeFormat("en", { weekday: "short" }).format(new Date());
    const other = today === "Mon" ? "Tue" : "Mon";
    const html = show("bar_chart", { bars: [{ label: other, value: 3 }, { label: today, value: 4 }] });
    expect(count(html, "is-now")).toBe(1);
    expect(count(show("bar_chart", { bars: [{ label: "Food", value: 3 }, { label: "Fun", value: 4 }] }), "is-now")).toBe(0);
  });
});

describe("a tone is a shape and words before it is a colour", () => {
  it.each([["warn_at", 80, "Needs a look"], ["bad_at", 95, "Problem"]])("a gauge past %s says so", (_n, value, words) => {
    const html = show("gauge", { label: "Disk", value, warn_at: 75, bad_at: 90 });
    expect(html).toContain(words);
    expect(html).toMatch(/<svg[^>]*wb-mark/);
  });
  it("every toned status has a mark", () => {
    const html = show("status_list", { items: ["ok", "warn", "error"].map((state) => ({ label: state, state })) });
    expect(count(html, /class="[^"]*wb-mark/)).toBe(3);
  });
  it("a tag's words stand beside its mark", () => {
    expect(show("tags", { tags: [{ label: "urgent", tone: "danger" }] })).toMatch(/wb-mark[\s\S]*<span>urgent<\/span>/);
  });
});

describe("chart series", () => {
  it("go ink, yellow, then the tiles' colours, all different, and none is the live colour", () => {
    const drawn = [1, 2, 3, 4, 5, 6].map((n) => new RegExp(`--wb-s${n}: var\\(--w-([\\w-]+)\\);`).exec(css)?.[1]);
    expect(drawn.slice(0, 2)).toEqual(["ink", "yellow"]);
    expect(new Set(drawn).size).toBe(6);
    expect(drawn).not.toContain("flare");
  });
  it("a yellow line always has an ink one under it", () => {
    const points = [{ x: "a", y: 1 }, { x: "b", y: 2 }];
    const html = show("line_chart", { series: ["One", "Two", "Three"].map((name) => ({ name, points })) });
    expect(html).toMatch(/wb-series-s2"><path[^>]*wb-line-under[^>]*><\/path><path[^>]*"wb-line"/);
    expect(count(html, "wb-line-under")).toBe(1);
    const width = (sel: string) => Number(/stroke-width: ([\d.]+)/.exec(bodyOf(sel))![1]);
    expect(width(".wb-line-under")).toBeGreaterThan(width(".wb-series-s2 .wb-line"));
  });
  it("one series alone is ink; several each have a name at the line's end", () => {
    const points = [{ x: "a", y: 1 }, { x: "b", y: 2 }];
    expect(show("line_chart", { series: [{ name: "Rate", points }] })).toContain("wb-series-one");
    const two = show("line_chart", { series: [{ name: "Garden", points }, { name: "Sport", points }] });
    expect(two).toMatch(/wb-line-labels[\s\S]*Garden[\s\S]*Sport/);
    expect(two).not.toContain("wb-series-one");
  });
});

describe("a goal counted out", () => {
  it("is one short bar each up to twelve, and one long bar past that", () => {
    const stretches = (target: number) => count(show("counter", { label: "x", value: 1, target }), 'class="wb-bar');
    expect([stretches(8), stretches(12), stretches(13), stretches(10_000)]).toEqual([8, 12, 1, 1]);
  });
});

describe("yellow is the highlighter", () => {
  const yellow = /var\(--(wb-hue|w-yellow|w-yellow-light)\)/;
  it("is never words, and never a line thinner than 3.5px", () => {
    const words = rules.filter(([, b]) => new RegExp(`(^|[;\\s])color:[^;]*${yellow.source}`).test(b)).map(([s]) => s);
    expect(words).toEqual([]);
    const strokes = rules.flatMap(([s, b]) => [...b.matchAll(/(?:border[\w-]*|outline|box-shadow): ([^;]*)/g)].filter((m) => yellow.test(m[1]!)).map((m) => [s, m[1]!] as const));
    for (const [s, v] of strokes) expect(Number(/([\d.]+)px/.exec(v)?.[1] ?? 0), s).toBeGreaterThanOrEqual(3.5);
  });
  it("is the one colour of every kind of block; an accent only tints the card", () => {
    expect(rules.filter(([, b]) => b.includes("--wb-hue:")).map(([s]) => s)).toEqual([".wb", ".wb:has(.wb-timer.is-finished)"]);
    const accents = rules.filter(([s]) => /^\.wb-accent-\w+$/.test(s));
    expect(accents).toHaveLength(6);
    for (const [s, b] of accents) expect(b.trim(), s).toMatch(/^--wb-tint: var\(--w-[\w-]+\);$/);
  });
});

describe("the ink tick", () => {
  it("is written only on a ticked row, and is already dry on one that came up ticked", () => {
    const html = show("checklist", { items: [{ text: "a", done: true }, { text: "b", done: false }] });
    expect(count(html, "w-inktick")).toBe(1);
    expect(count(html, "wb-check is-dry")).toBe(1);
    expect(bodyOf(".wb-check.is-dry > .w-inktick")).toContain("animation: none");
  });
});

describe("the skin", () => {
  it("holds no raw colour", () => {
    expect(code).not.toMatch(/#[0-9a-f]{3,8}\b|\boklch\(|\brgba?\(|\bhsla?\(/i);
    expect(hud.replace(/\/\*[\s\S]*?\*\//g, "")).not.toMatch(/#[0-9a-f]{3,8}\b|\boklch\(|\brgba?\(/i);
  });
  it("no gradient crosses from one colour to another: only a colour's own tones, or a plain fill's edge", () => {
    const gradients = rules.filter(([, b]) => b.includes("gradient("));
    expect(gradients.length).toBeGreaterThan(2);
    for (const [sel, b] of gradients) {
      const families = new Set([...b.matchAll(/--w-(yellow|meetings|dictation|teal|pink|lilac|aqua|cobalt|foam|amber|tile-\w+)/g)].map((m) => m[1]!));
      expect(families.size, sel).toBeLessThanOrEqual(1);
    }
  });
  it("says the layer order before it opens a layer, so the reset can never outrank a block", () => {
    const order = css.indexOf("@layer theme, base, components, utilities;");
    expect(order).toBeGreaterThan(0);
    expect(order).toBeLessThan(css.indexOf("@layer components {"));
  });
  it("gives a card its own padding, and no outline or shadow", () => {
    expect(bodyOf(".wb--app")).toMatch(/padding: var\(--wb-pad-y\) var\(--wb-pad\)/);
    expect(bodyOf(".wb")).toMatch(/--wb-pad-y: 24px;[\s\S]*--wb-pad: 26px;/);
    expect(bodyOf(".wb--app")).not.toMatch(/box-shadow|border:|outline/);
  });
  it("keeps a number on one line over the app's own unlayered wrapping rule", () => {
    const unlayered = css.slice(css.lastIndexOf("\n}\n"));
    expect(unlayered).toMatch(/\.wb \.wb-fit > \.wb-stat-value \{ text-wrap: nowrap; \}/);
  });
  it("beside its date the number takes its own width, or the two stack", () => {
    expect(bodyOf(".wb-readout .wb-fit")).toContain("container-type: normal");
  });
  it("writes nothing smaller than 13px", () => {
    expect(code + hud).not.toMatch(/--w-text-(label|micro)/);
    const px = [...(code + hud).matchAll(/font-size:[^;]*?(\d+(?:\.\d+)?)px/g)].map((m) => Number(m[1]));
    expect(px.filter((n) => n < 13)).toEqual([]);
    // A size that depends on its parent has a floor.
    const relative = [...code.matchAll(/font-size: ([^;]*\dem[^;]*);/g)].map((m) => m[1]!);
    expect(relative.filter((v) => !v.startsWith("max(") && parseFloat(v) < 1)).toEqual([]);
  });
  it("a pinned window is a near-solid sheet: a blur there has nothing to blur", () => {
    expect(bodyOf(".wb--hud")).toContain("background: var(--w-glass-strong)");
    expect(code).not.toContain("backdrop-filter");
  });
});

describe("motion", () => {
  /** Each @keyframes with its frames. */
  const frames = [...code.matchAll(/@keyframes ([\w-]+) \{((?:[^{}]*\{[^{}]*\})*)/g)].map((m) => [m[1]!, m[2]!] as const);
  it("moves only what costs no layout", () => {
    expect(frames.length).toBeGreaterThan(5);
    for (const [name, body] of frames) {
      const props = [...body.matchAll(/([\w-]+):/g)].map((m) => m[1]!);
      expect(props.filter((p) => !["opacity", "transform", "clip-path", "stroke-dashoffset"].includes(p)), name).toEqual([]);
    }
  });
  it("repeats only on the mark of something running now", () => {
    const loops = rules.filter(([, b]) => /\binfinite\b/.test(b)).map(([s]) => s);
    expect(loops).toEqual([".is-busy .wb-status-mark i"]);
  });
  it("draws a block in only while it says it is entering, so every other visit is simply there", () => {
    const starts = rules.filter(([, b]) => /(^|[;\s])animation:(?! none)/.test(b)).map(([s]) => s);
    expect(starts.length).toBeGreaterThan(8);
    expect(starts.filter((s) => !s.includes("[data-enter]") && !s.includes(".wb-roll") && !s.includes(".is-busy"))).toEqual([]);
    // Drawn on the server, or in a window nobody sees, it never enters.
    expect(show("stat", { label: "a", value: 1 })).not.toContain("data-enter");
  });
  it("with less motion everything is at its end at once", () => {
    const calm = code.slice(code.indexOf("@media (prefers-reduced-motion: reduce)"), code.indexOf("@media (forced-colors: active)"));
    expect(calm).toMatch(/\.wb \*, \.wb \*::before, \.wb \*::after \{[^}]*transition-duration: 1ms !important;[^}]*animation: none !important;/);
  });
  it("the script's spring is the token's", () => {
    const flat = (s: string) => s.replace(/\s+/g, "");
    expect(flat(tokens("light")["--w-spring"]!)).toBe(flat(SPRING));
    expect(source("design/tokens.css")).toContain("--w-dur-spring: 550ms;");
  });
});

describe("a gauge's numbers", () => {
  const at = (limits: number[], ends = [0, 100], unit = "%") => {
    const m = (v: number) => ({ at: v / 100, text: `${v}${unit}` });
    return gaugeMarks(limits.map(m), ends.map(m));
  };
  it("the limits always show, and no two numbers touch in the narrowest card", () => {
    for (const [a, b] of [[75, 90], [88, 90], [2, 5], [50, 51], [97, 99], [0.5, 99.5]] as const)
      for (const unit of ["%", " GB", " km/h"]) {
        const out = at([a, b], [0, 100], unit);
        expect(out.map((m) => m.text)).toEqual(expect.arrayContaining([`${a}${unit}`, `${b}${unit}`]));
        const half = (s: string) => (s.length + 1.7) / 56;
        out.forEach((m, i) => {
          if (i) expect(m.x - out[i - 1]!.x, `${a}, ${b}${unit}`).toBeGreaterThanOrEqual(half(m.text) + half(out[i - 1]!.text) - 1e-9);
          expect(m.x - half(m.text)).toBeGreaterThan(-0.01);
          expect(m.x + half(m.text)).toBeLessThan(1.01);
        });
      }
  });
  it("an end steps aside for a limit beside it", () => {
    expect(at([75, 90]).map((m) => m.text)).toEqual(["0%", "75%", "90%"]);
    expect(at([]).map((m) => m.text)).toEqual(["0%", "100%"]);
  });
  it("the limits stand under the bar, never in it, and the dial has them too", () => {
    const html = show("gauge", { label: "Disk", value: 78, warn_at: 75, bad_at: 90 });
    expect(html).toMatch(/class="wb-bar[^"]*"[^>]*><i><\/i><\/span><div class="wb-scale-notches"><i style="left:75%"><\/i><i style="left:90%">/);
    expect(html.match(/class="wb-dial-notch"/g)).toHaveLength(2);
  });
});

describe("red and orange", () => {
  it("only an error is red: notes, accents, pictures and pins never use it", () => {
    expect(css + hud).not.toMatch(/--w-coral/);
    expect(rules.filter(([, b]) => /var\(--w-danger\)/.test(b)).map(([s]) => s.split(",")[0])).toEqual([".wb-field.is-invalid input"]);
    const words = rules.filter(([, b]) => /var\(--wb-danger-ink\)/.test(b)).map(([s]) => s);
    expect(words.length).toBeGreaterThan(3);
    expect(words.filter((s) => !/danger|error/.test(s))).toEqual([]);
  });
  it("the live colour is only on something running", () => {
    expect(rules.filter(([, b]) => /var\(--w-(live|flare)/.test(b)).map(([s]) => s)).toEqual([".is-busy .wb-status-mark i"]);
  });
});

/* ---------- contrast ---------- */
type Lab = readonly [number, number, number];

/** A colour as OKLab: a token, a block variable or an oklab mix, over `ground` where it lets that through. */
function lab(value: string, env: Record<string, string>, ground?: Lab): Lab {
  const v = value.trim();
  const ref = /^var\((--[\w-]+)\)$/.exec(v);
  if (ref) return lab(env[ref[1]!]!, env, ground);
  const plain = /^oklch\(([\d.]+) ([\d.]+) ([\d.]+)\)$/.exec(v);
  if (plain) {
    const [L, C, h] = [Number(plain[1]), Number(plain[2]), (Number(plain[3]) * Math.PI) / 180];
    return [L, C * Math.cos(h), C * Math.sin(h)];
  }
  const mix = /^color-mix\(in oklab, (var\(--[\w-]+\)) ([\d.]+)%, (var\(--[\w-]+\)|transparent)\)$/.exec(v);
  if (!mix) throw new Error(`not a colour this can work out: ${v}`);
  const a = lab(mix[1]!, env);
  const b = mix[3] === "transparent" ? ground! : lab(mix[3]!, env);
  const p = Number(mix[2]) / 100;
  return [a[0] * p + b[0] * (1 - p), a[1] * p + b[1] * (1 - p), a[2] * p + b[2] * (1 - p)];
}
function luminance([L, a, b]: Lab): number {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const c = (x: number) => Math.min(1, Math.max(0, x));
  return (
    0.2126 * c(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s) +
    0.7152 * c(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s) +
    0.0722 * c(-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s)
  );
}
const ratio = (a: Lab, b: Lab) => {
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
};
const vars = (body: string) => Object.fromEntries([...body.matchAll(/(--wb-[\w-]+):\s*([^;]+);/g)].map((m) => [m[1]!, m[2]!.trim()]));

describe("every block's colour reads on its card, light and dark", () => {
  const cards = rules.filter(([s]) => s === ".wb" || /^\.wb-accent-\w+$/.test(s));
  const tinted = vars(rules.find(([s]) => s.startsWith('.wb--app[class*="wb-accent-"]'))![1]);
  const envOf = (theme: Theme, ...bodies: Record<string, string>[]) => Object.assign({}, tokens(theme), vars(bodyOf(".wb")), ...bodies) as Record<string, string>;
  it("finds the plain card and six accents", () => expect(cards).toHaveLength(7));
  for (const theme of THEMES) {
    it.each(cards)(`${theme}: %s`, (selector, body) => {
      const env = envOf(theme, vars(body), selector === ".wb" ? {} : tinted);
      const c = (name: string) => lab(`var(--${name})`, env);
      const card = c("wb-card");
      for (const word of ["wb-ink", "wb-ink-soft", "wb-danger-ink"]) expect(ratio(c(word), card), word).toBeGreaterThanOrEqual(4.5);
      for (const mark of ["wb-edge-strong", "wb-action"]) expect(ratio(c(mark), card), mark).toBeGreaterThanOrEqual(3);
      expect(ratio(c("wb-on-hue"), c("wb-hue")), "ink on yellow").toBeGreaterThanOrEqual(4.5);
      expect(ratio(c("wb-on-main"), c("wb-main")), "the main button").toBeGreaterThanOrEqual(4.5);
      // Yellow is not in this list: a yellow series always has ink under it or round it.
      for (const n of [1, 3, 4, 5, 6]) expect(ratio(c(`wb-s${n}`), card), `series ${n}`).toBeGreaterThanOrEqual(3);
    });
    it(`${theme}: the weather's words on its sky and its sun`, () => {
      const skies = rules.filter(([s, b]) => s.includes(".wb-weather") && b.includes("--wb-sky:"));
      expect(skies).toHaveLength(2);
      for (const [sel, b] of skies) {
        const env = envOf(theme, vars(b));
        for (const word of ["--wb-ink", "--wb-ink-soft"])
          for (const ground of ["--wb-sky", "--wb-light"]) expect(ratio(lab(`var(${word})`, env), lab(`var(${ground})`, env)), `${sel} ${word} on ${ground}`).toBeGreaterThanOrEqual(4.5);
      }
    });
    it(`${theme}: a finished timer`, () => {
      const env = envOf(theme, vars(bodyOf(".wb:has(.wb-timer.is-finished)")));
      for (const ground of ["--w-yellow", "--w-yellow-light"]) expect(ratio(lab("var(--wb-ink)", env), lab(`var(${ground})`, env)), ground).toBeGreaterThanOrEqual(4.5);
      expect(ratio(lab("var(--wb-on-main)", env), lab("var(--wb-main)", env))).toBeGreaterThanOrEqual(4.5);
    });
    it(`${theme}: words on every note`, () => {
      const papers = [...code.matchAll(/--wb-n: (var\(--w-[\w-]+\));/g)].map((m) => m[1]!);
      expect(papers).toHaveLength(6);
      for (const n of papers) {
        const paper = lab(`color-mix(in oklab, ${n} 24%, var(--w-surface))`, tokens(theme));
        expect(bodyOf(".wb--app:has(.wb-note)")).toContain("var(--wb-n) 24%, var(--w-surface)");
        for (const word of ["--w-ink", "--w-ink-soft"]) expect(ratio(lab(`var(${word})`, tokens(theme)), paper), `${word} on ${n}`).toBeGreaterThanOrEqual(4.5);
      }
    });
    it(`${theme}: the picked tab has words and an edge that read`, () => {
      const env = envOf(theme);
      expect(bodyOf(".wb-tab-pill")).toMatch(/border: 1\.5px solid var\(--wb-ink\)/);
      expect(bodyOf('.wb-tablist button[aria-selected="true"]')).toContain("color: var(--wb-on-hue)");
      expect(ratio(lab("var(--wb-ink)", env), lab("var(--w-pill)", env))).toBeGreaterThanOrEqual(3);
    });
    it(`${theme}: a yellow note is full yellow with ink on it`, () => {
      const b = bodyOf(".wb--app:has(.wb-note-yellow)");
      expect(b).toContain("background: var(--w-yellow)");
      const env = envOf(theme, vars(b));
      expect(ratio(lab("var(--wb-ink-soft)", env), lab("var(--w-yellow)", env))).toBeGreaterThanOrEqual(4.5);
    });
  }
});

describe("a narrow calendar", () => {
  it("lists the month's events for everyone and counts the ones it leaves out", () => {
    const events = Array.from({ length: 10 }, (_, i) => ({ date: `2026-12-${String(i + 1).padStart(2, "0")}`, title: `Event ${i + 1}` }));
    const list = /<ul class="wb-cal-list">([\s\S]*?)<\/ul>/.exec(show("calendar", { month: "2026-12", events }))?.[1] ?? "";
    expect(count(list, "Event ")).toBe(8);
    expect(list).toContain("+2 more");
  });
});

describe("numbers", () => {
  it("puts the minus before the currency, and keeps a number and its unit on one line", () => {
    const html = show("stat", { label: "Balance", value: -180, unit: "$" });
    expect(html.replace(/<[^>]+>/g, "")).toContain("-$180");
    expect(html).toContain('class="wb-fit"');
  });
  it("lets words wrap", () => {
    expect(show("stat", { label: "Status", value: "Waiting for the bank" })).not.toContain("wb-fit");
  });
});
