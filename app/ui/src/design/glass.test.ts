// Words on glass and on a banner, measured: 4.5:1 over the worst thing behind them.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const read = (p: string) => readFileSync(fileURLToPath(new URL(p, import.meta.url)), "utf8").replace(/\r\n/g, "\n");
const tokens = read("./tokens.css");
const vars = (re: RegExp) => {
  const at = tokens.search(re);
  const body = tokens.slice(at, tokens.indexOf("}", at));
  return Object.fromEntries([...body.matchAll(/--w-([a-z0-9-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
};
const light = vars(/^:root \{/m);
const dark = { ...light, ...vars(/^:root\[data-theme="dark"\] \{/m) };

/** An oklch() token as sRGB (0 to 1) and its alpha. */
function colour(theme: Record<string, string>, name: string): { rgb: number[]; a: number } {
  let v = theme[name];
  while (v?.startsWith("var(--w-")) v = theme[v.slice(8, -1)];
  const m = /^oklch\(([\d.]+) ([\d.]+) ([\d.]+)(?: \/ ([\d.]+))?\)$/.exec(v ?? "");
  if (!m) throw new Error(`--w-${name} is not an oklch(): ${v}`);
  const [L, C, H] = m.slice(1, 4).map(Number);
  const h = (H * Math.PI) / 180, a = C * Math.cos(h), b = C * Math.sin(h);
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const mm = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const encode = (x: number) => {
    const c = Math.min(1, Math.max(0, x));
    return c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055;
  };
  const rgb = [
    4.0767416621 * l - 3.3077115913 * mm + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * mm - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * mm + 1.707614701 * s,
  ].map(encode);
  return { rgb, a: m[4] === undefined ? 1 : Number(m[4]) };
}
const lum = (rgb: number[]) => {
  const [r, g, b] = rgb.map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const ratio = (x: number[], y: number[]) => (Math.max(lum(x), lum(y)) + 0.05) / (Math.min(lum(x), lum(y)) + 0.05);

/** The text colour on a glass lying over the colour furthest from it: black, or white in dark. */
function onGlass(theme: Record<string, string>, ink: string, glass: string, behind: number) {
  const top = colour(theme, glass);
  return ratio(colour(theme, ink).rgb, top.rgb.map((v) => v * top.a + behind * (1 - top.a)));
}

const themes = [["light", light, 0], ["dark", dark, 1]] as const;
const inks = Object.keys(light).filter((n) => n === "ink" || n === "ink-soft" || n === "ink-faint" || n.endsWith("-ink"));

describe("words on glass", () => {
  it.each(themes)("%s: every text colour on the windows' glass, which is 94% or more", (_, theme, behind) => {
    expect(colour(theme, "glass").a).toBeGreaterThanOrEqual(0.94);
    expect(inks.length).toBeGreaterThan(8);
    const short = inks.filter((ink) => onGlass(theme, ink, "glass", behind) < 4.5);
    expect(short).toEqual([]);
  });

  it.each(themes)("%s: the menu's text on its own, clearer glass", (_, theme, behind) => {
    for (const ink of ["ink", "ink-soft"]) expect(onGlass(theme, ink, "side-glass", behind)).toBeGreaterThanOrEqual(4.5);
  });
});

describe("words on a banner", () => {
  const banner = /\n\.w-banner \{([^}]*)\}/.exec(read("./primitives.css"))![1];

  it("flat yellow and one lighter circle, with ink words", () => {
    expect(banner).toMatch(/color: var\(--w-on-yellow\);/);
    expect(banner).toMatch(/var\(--w-yellow-light\)[^;]*var\(--w-yellow\)/);
    for (const [, theme] of themes)
      for (const ground of ["yellow", "yellow-light"])
        expect(ratio(colour(theme, "on-yellow").rgb, colour(theme, ground).rgb)).toBeGreaterThanOrEqual(4.5);
  });
});
