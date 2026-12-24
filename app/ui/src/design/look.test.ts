// "One line" surfaces the CSS has to keep: quiet chips, hairline controls, and the two bundled fonts
// exactly as their authors published them.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const src = resolve(__dirname, "..");
const read = (p: string) => readFileSync(resolve(src, p), "utf8").replace(/\r\n/g, "\n");
const css = read("design/primitives.css").replace(/\/\*[\s\S]*?\*\//g, "");
const tokens = read("design/tokens.css");
/** The body of the first rule whose selector list is exactly this, at column 0. */
const rule = (selector: string) => {
  const at = css.indexOf(`\n${selector} {`);
  expect(at, selector).toBeGreaterThanOrEqual(0);
  return css.slice(at, css.indexOf("\n}", at));
};

describe("chips are a dot and a word, not tinted boxes", () => {
  it("a chip has no fill and ink words", () => {
    expect(rule(".w-chip")).toMatch(/background: transparent;/);
    expect(rule(".w-chip")).toMatch(/color: var\(--w-ink\);/);
    expect(rule(".w-chip")).not.toMatch(/--h-tint/);
  });
  it("only a pressable chip has a hairline box", () => {
    expect(rule("button.w-chip")).toMatch(/border: 1px solid var\(--w-edge\);/);
    expect(rule(".w-chip")).not.toMatch(/border:/);
  });
  it("only live and danger are tinted", () => {
    expect(rule('.w-chip[data-hue="live"],\n.w-chip[data-hue="danger"]')).toMatch(/background: var\(--h-tint\);/);
  });
});

describe("a live dot still marked coral stays the live colour", () => {
  it("recording is not drawn as an error until its owner says live", () => {
    expect(rule('.w-status--live[data-hue="coral"]')).toMatch(/--h: var\(--w-live\);/);
  });
});

describe("tabs are words with an ink line under the one you are on", () => {
  it("no box, and a 2px underline", () => {
    expect(rule(".w-tab")).toMatch(/border-bottom: 2px solid transparent;/);
    expect(rule(".w-tab")).toMatch(/border-radius: 0;/);
    const on = rule('.w-tab[aria-selected="true"],\n.w-tab[aria-current="page"]');
    expect(on).toMatch(/border-bottom-color: var\(--w-ink\);/);
    expect(on).not.toMatch(/background|box-shadow/);
  });
  it("high contrast underlines only that one", () => {
    expect(css).toMatch(/@media \(forced-colors: active\)[\s\S]*\.w-tab \{\s*border-bottom-color: Canvas;/);
  });
});

describe("controls are hairlines", () => {
  it("the secondary button is a soft fill, with a clear border for High Contrast to paint", () => {
    expect(rule(".w-btn--secondary")).toMatch(/background: color-mix\(in oklch, var\(--w-ink\) 6%, transparent\);/);
    expect(rule(".w-btn")).toMatch(/border: 1px solid transparent;/);
  });
  it("the segmented control rings only the selected item", () => {
    expect(rule(".w-segmented")).not.toMatch(/border:/);
  });
  it("the switch knob stretches by scale, never by width", () => {
    const knob = [...css.matchAll(/(\.w-switch[^{}]*::after)\s*\{([^}]*)\}/g)];
    expect(knob.map((m) => m[2]).join("")).toMatch(/scale var\(--w-dur-base\)/);
    expect(rule(".w-switch:active:not(:disabled)::after")).toMatch(/scale: 1\.25 1;/);
    expect(knob.filter((m) => m[1].includes(":active")).map((m) => m[2]).join("")).not.toMatch(/width/);
    expect(knob.map((m) => m[2]).join("")).not.toMatch(/transition:[^;]*width/);
  });

  it("fields, switches and checkboxes keep their 3:1 edge", () => {
    expect(rule(".w-input,\n.w-textarea")).toMatch(/border: 1px solid var\(--w-edge-strong\);/);
    expect(rule(".w-switch")).toMatch(/background: var\(--w-switch-off\);/);
  });
});

describe("the bundled fonts, and the stacks that name them", () => {
  const dir = resolve(src, "assets/fonts");

  it("the font files are the published ones, byte for byte", () => {
    const sums = readFileSync(resolve(dir, "SHA256SUMS"), "utf8").trim().split(/\r?\n/);
    // Inter and Newsreader (latin, latin-ext, upright and italic) and Geist Mono.
    expect(sums.length).toBe(10);
    for (const line of sums) {
      const [hash, name] = line.split(/\s+\*?/);
      expect(createHash("sha256").update(readFileSync(resolve(dir, name!))).digest("hex"), name).toBe(hash);
    }
  });

  it("tokens.css loads them, first in line with the Windows fonts behind", () => {
    expect(tokens).toContain('@import "../assets/fonts/fonts.css";');
    expect(tokens).toMatch(/--w-font-ui: "Inter Variable", "Inter", "Segoe UI Variable Text"/);
    expect(tokens).toMatch(/--w-font-display: "Newsreader Variable", "Newsreader", Georgia/);
    expect(tokens).toMatch(/--w-font-mono: "Geist Mono Variable", "Cascadia Mono"/);
  });

  it("titles are not stretched: neither bundled face has a width to stretch", () => {
    expect(rule(".w-title")).not.toMatch(/font-stretch/);
    expect(rule(".w-display")).not.toMatch(/font-stretch/);
    expect(tokens).not.toMatch(/Mona/);
  });

  it("nothing still asks for Figtree", () => {
    for (const p of [
      "design/index.css",
      "design/tokens.css",
      "agent/agent.css",
      "app/dictation/dictation.css",
      "overlay/Overlay.css",
      "../package.json",
      "../package-lock.json",
    ])
      expect(read(p), p).not.toMatch(/figtree/i);
  });
});

describe("the menu fits a zoomed window and the page keeps its width", () => {
  const shell = read("components/shell/shell.css");
  it("the open menu never outgrows the window", () => {
    expect(shell).toMatch(/\.shell-menu\[data-open="true"\] \{[^}]*max-width: calc\(100vw - 36px\);/);
    expect(shell).toMatch(/\.shell-menu\[data-open="true"\] \{[^}]*max-height: calc\(100vh - 36px\);/);
  });
  it("narrow, the page still starts below the pill", () => {
    const narrow = shell.slice(shell.indexOf("@media (max-width: 639px)"));
    expect(narrow).toMatch(/--w-page-top: 80px;/);
    expect(narrow.slice(0, narrow.indexOf("forced-colors"))).not.toMatch(/\.sidebar-item[^{]*\{[^}]*display: none/);
  });
});
