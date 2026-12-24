// Test-only: WCAG contrast between the design tokens, as tokens.css declares them in Light and Dark.
// Imported by the contrast tests only (src/design/nonTextContrast.test.ts), never by the app.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

export type Theme = "light" | "dark";
type Lch = [number, number, number];

/** A source file under src/, with CRLF read as LF. */
export const source = (rel: string): string =>
  readFileSync(resolve(__dirname, "..", rel), "utf8").replace(/\r\n/g, "\n");

/** The text of the first block that opens with `open`, up to its closing brace on its own line. */
function block(text: string, open: string, indent = ""): string {
  const at = text.indexOf(open);
  if (at < 0) throw new Error(`${open} is not in tokens.css`);
  return text.slice(at, text.indexOf(`\n${indent}}\n`, at));
}

const declarations = (b: string): Record<string, string> =>
  Object.fromEntries([...b.matchAll(/(--w-[\w-]+):\s*([^;]+);/g)].map((m) => [m[1]!, m[2]!.trim()]));

const tokenText = source("design/tokens.css");
const light = declarations(block(tokenText, ":root {"));
const dark = { ...light, ...declarations(block(tokenText, ':root[data-theme="dark"] {')) };
// The OS-following dark block must restate the forced one, or the two dark modes drift apart.
const darkOs = { ...light, ...declarations(block(tokenText, '  :root:not([data-theme="light"]) {', "  ")) };
export const tokens = (theme: Theme) => (theme === "light" ? light : dark);
export const osDark = darkOs;

const parse = (value: string, env: Record<string, string>): { lch: Lch; alpha: number } => {
  const ref = /^var\((--[\w-]+)\)$/.exec(value);
  if (ref) return parse(env[ref[1]!]!, env);
  const m = /^oklch\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)\s*(?:\/\s*([\d.]+))?\s*\)$/.exec(value);
  if (!m) throw new Error(`not a plain oklch() colour: ${value}`);
  return { lch: [Number(m[1]), Number(m[2]), Number(m[3])], alpha: Number(m[4] ?? 1) };
};

/** OKLCH to linear sRGB (Bjorn Ottosson), clipped to the gamut. */
const linear = ([L, C, h]: Lch): number[] => {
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
const luminance = (rgb: number[]) => 0.2126 * rgb[0]! + 0.7152 * rgb[1]! + 0.0722 * rgb[2]!;

/** The contrast ratio of token `fg` on token `bg` (names without the --w- prefix), 1 to 21. */
export function ratio(fg: string, bg: string, theme: Theme): number {
  const env = tokens(theme);
  const under = parse(env[`--w-${bg}`]!, env);
  const top = parse(env[`--w-${fg}`]!, env);
  // A browser blends alpha in gamma-encoded sRGB, not in linear light, so a number computed here for a
  // translucent token, on top or underneath, would be off. None of the tokens measured has alpha;
  // measure one in a browser.
  for (const [name, c] of [[fg, top], [bg, under]] as const) {
    if (c.alpha < 1) throw new Error(`--w-${name} has alpha; measure it rendered, not here`);
  }
  const base = linear(under.lch);
  const [a, b] = [luminance(linear(top.lch)), luminance(base)];
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

/** A legacy colour name (line, line-strong, ink-2, ink-3 ...) to the design token behind it (theme.css). */
export function legacyToken(name: string): string {
  const m = new RegExp(`--color-${name}:\\s*var\\(--w-([\\w-]+)`).exec(source("styles/theme.css"));
  if (!m) throw new Error(`--color-${name} does not point at a --w- token in theme.css`);
  return m[1]!;
}

/** A Tailwind colour class (bg-w-edge-strong, bg-line, border-line-strong ...) to its design token. */
export function classToken(cls: string): string {
  const m = /^(?:bg|border|text|outline)-(.+)$/.exec(cls);
  if (!m) throw new Error(`not a colour class: ${cls}`);
  return m[1]!.startsWith("w-") ? m[1]!.slice(2) : legacyToken(m[1]!);
}

export const THEMES: Theme[] = ["light", "dark"];
