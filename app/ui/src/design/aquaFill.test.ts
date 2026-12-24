// t9-vf-92: a progress bar's fill is a graphic the user reads (WCAG 1.4.11, 3:1). --w-aqua is the
// brand and info colour and measures 1.7:1 against the progress track and 2.1:1 against the page in
// Light, so the fills use --w-aqua-fill: darker in Light, the same as --w-aqua in Dark.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const read = (p: string) => readFileSync(resolve(__dirname, "..", p), "utf8").replace(/\r\n/g, "\n");
const tokens = read("design/tokens.css");

/** The text of the first rule that opens with `selector {`, up to its closing brace at column 0 or 2. */
const rule = (selector: string, indent = "") => {
  const open = `${indent}${selector} {`;
  const at = tokens.indexOf(open);
  expect(at, `${selector} in tokens.css`).toBeGreaterThanOrEqual(0);
  return tokens.slice(at, tokens.indexOf(`\n${indent}}\n`, at));
};
const light = rule(":root");
const dark = rule(':root[data-theme="dark"]');
const darkOs = rule(':root:not([data-theme="light"])', "  ");

type Lch = [number, number, number];
const value = (block: string, name: string, fallbackBlock?: string): Lch => {
  const m = new RegExp(`${name}:\\s*([^;]+);`).exec(block);
  expect(m, `${name} in its block`).not.toBeNull();
  const v = m![1]!.trim();
  const ref = /^var\((--[\w-]+)\)$/.exec(v);
  if (ref) return value(block, ref[1]!, fallbackBlock);
  const o = /^oklch\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)\s*\)$/.exec(v);
  expect(o, `${name} is a plain oklch() here, got ${v}`).not.toBeNull();
  return [Number(o![1]), Number(o![2]), Number(o![3])];
};

/** OKLCH to linear sRGB (Bjorn Ottosson), clipped to the gamut. */
const lin = ([L, C, h]: Lch) => {
  const a = C * Math.cos((h * Math.PI) / 180);
  const b = C * Math.sin((h * Math.PI) / 180);
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ].map((x) => Math.min(1, Math.max(0, x)));
};
const luminance = (c: Lch) => {
  const [r, g, b] = lin(c);
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
};
const contrast = (a: Lch, b: Lch) => {
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
};

describe("t9-vf-92: the progress fill is a graphic that reads at 3:1", () => {
  for (const [name, block] of [
    ["Light", light],
    ["Dark (chosen)", dark],
    ["Dark (follows the OS)", darkOs],
  ] as const) {
    it(`${name}: --w-aqua-fill against the page and against the track`, () => {
      const fill = value(block, "--w-aqua-fill");
      // The dark blocks only restate the tokens they change, so the page and track come from their own block.
      const ground = value(block, "--w-ground");
      const track = value(block, "--w-edge");
      expect(contrast(fill, ground), "against the page").toBeGreaterThanOrEqual(3);
      expect(contrast(fill, track), "against the track").toBeGreaterThanOrEqual(3);
    });
  }

  it("--w-aqua (the sky voice) now reads on the page; fills still use --w-aqua-fill, which also reads on the track", () => {
    expect(contrast(value(light, "--w-aqua"), value(light, "--w-ground"))).toBeGreaterThanOrEqual(3);
  });

  it("the progress fills use it", () => {
    expect(read("components/shared/ProgressBar.tsx")).not.toMatch(/bg-w-aqua(?![\w-])/);
    expect(read("components/shared/ProgressBar.tsx").match(/bg-w-aqua-fill/g)).toHaveLength(2);
    expect(read("components/onboarding/OnboardingShell.tsx")).toContain("w-[28px] bg-w-aqua-fill");
    expect(read("design/index.css")).toContain("--color-w-aqua-fill: var(--w-aqua-fill);");
  });
});
