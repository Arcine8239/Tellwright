// CL-DES (design pass item 9, the deferred "15 px base font"): the app's root is 15 px (App.css :root), so
// Tailwind's rem steps landed on fractions: text-sm 13.125px, text-xs 11.25px, gap-2 7.5px, space-y-6
// 22.5px, rounded-lg 7.5px. App.css's @theme pins every Tailwind step it uses to whole pixels, and the text
// steps onto the design scale (tokens.css --w-text-*), so no size depends on the root any more.
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const read = (rel: string) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
const strip = (css: string) => css.replace(/\/\*[\s\S]*?\*\//g, "");
const app = strip(read("../App.css"));
const tokens = strip(read("./tokens.css"));

/** Every custom property set in App.css's @theme blocks (the ones Tailwind turns into utilities). */
function themeVars(): Map<string, string> {
  const out = new Map<string, string>();
  for (const m of app.matchAll(/@theme(?:\s+inline)?\s*\{([^}]*)\}/g)) {
    for (const v of m[1].matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/g)) out.set(v[1], v[2].trim());
  }
  return out;
}

const SCALE = new Set(
  [...tokens.matchAll(/--w-text-[a-z-]+:\s*(\d+)px;/g)].map((m) => Number(m[1])),
);

describe("Tailwind's steps are whole pixels, not rems of the 15 px root (CL-DES)", () => {
  const vars = themeVars();

  it("the spacing unit is a whole pixel", () => {
    expect(vars.get("--spacing")).toBe("4px");
  });

  it("every text step is a whole pixel on the design scale, in order", () => {
    const steps = ["xs", "sm", "base", "lg", "xl", "2xl", "3xl"];
    const px = steps.map((s) => {
      const v = vars.get(`--text-${s}`);
      expect(v, `--text-${s}`).toMatch(/^\d+px$/);
      return Number.parseInt(v ?? "", 10);
    });
    for (const [i, n] of px.entries()) expect(SCALE.has(n), `--text-${steps[i]} ${n}px is on --w-text-*`).toBe(true);
    for (let i = 1; i < px.length; i++) expect(px[i], `--text-${steps[i]} is larger than --text-${steps[i - 1]}`).toBeGreaterThan(px[i - 1]);
  });

  it("nothing under 14px: text-xs 14px, text-sm 15px, text-base 16px", () => {
    expect([vars.get("--text-xs"), vars.get("--text-sm"), vars.get("--text-base")]).toEqual(["14px", "15px", "16px"]);
  });

  it("every radius step is a whole pixel", () => {
    for (const s of ["xs", "sm", "md", "lg", "xl", "2xl", "3xl", "4xl"]) {
      expect(vars.get(`--radius-${s}`), `--radius-${s}`).toMatch(/^\d+px$/);
    }
  });
});

// Pinning the steps to px must not stop any text growing with the
// user's settings. A rem follows the user's default text size only under a root that doesn't fix
// its own size. Tailwind is compiled into App.css alone (the main window), and that root has always
// been a fixed 15px, so its rems were already fixed pixels: the default text size never reached
// them, and zoom and display scaling grow px and rem alike. Whole-px steps change neither.
describe("Text keeps growing with the user's settings as before (CL-DES)", () => {
  const src = fileURLToPath(new URL("..", import.meta.url));
  const cssFiles: string[] = [];
  const walk = (dir: string) => {
    for (const name of readdirSync(dir)) {
      if (name === "node_modules") continue;
      const p = join(dir, name);
      if (statSync(p).isDirectory()) walk(p);
      else if (name.endsWith(".css")) cssFiles.push(p.slice(src.length).replace(/\\/g, "/").replace(/^\//, ""));
    }
  };
  walk(src);

  it("Tailwind (and so its pinned steps) is in App.css alone", () => {
    // Comments don't count: design/index.css shows the import in its usage note.
    const withTailwind = cssFiles.filter((f) => /@import\s+["']tailwindcss["']/.test(strip(readFileSync(join(src, f), "utf8"))));
    expect(withTailwind).toEqual(["App.css"]);
  });

  it("App.css's root fixes its size in px, so its rems never followed the user's default text size", () => {
    const root = app.match(/:root\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(root).toMatch(/font-size:\s*15px;/);
  });
});

describe("No component sizes itself in rem (CL-DES)", () => {
  const src = fileURLToPath(new URL("..", import.meta.url));
  const files: string[] = [];
  const sheets: string[] = [];
  const walk = (dir: string) => {
    for (const name of readdirSync(dir)) {
      if (name === "node_modules") continue;
      const p = join(dir, name);
      if (statSync(p).isDirectory()) walk(p);
      else if (/\.tsx?$/.test(name) && !/\.(test|d)\.tsx?$/.test(name)) files.push(p);
      else if (name.endsWith(".css")) sheets.push(p);
    }
  };
  walk(src);
  const rel = (f: string) => f.slice(src.length).replace(/\\/g, "/").replace(/^\//, "");

  // Meetings FE's follow-up (CL-DES rem Low): the meetings pages are held to the same rule, so no
  // folder is left out of the three guards below.

  it("no Tailwind arbitrary value in a .tsx is in rem", () => {
    const found = files.flatMap((f) =>
      [...readFileSync(f, "utf8").matchAll(/\[[^\]\s"'`]*\d(?:\.\d+)?rem[^\]\s"'`]*\]/g)].map((m) => `${rel(f)}: ${m[0]}`),
    );
    expect(found).toEqual([]);
  });

  // VB's CL-DES nit (Low): the guard covered only .tsx arbitrary values and agent.css. A rem anywhere in
  // the app's own sources is a size of the 15 px root, so a fraction: every stylesheet, and every string
  // in a .ts or .tsx (style objects such as react-select's), is held to whole px or a token.
  it("no stylesheet under src has a rem", () => {
    expect(sheets.length).toBeGreaterThan(5);
    const found = sheets.flatMap((f) =>
      [...strip(readFileSync(f, "utf8")).matchAll(/[^;{}]*\d(?:\.\d+)?rem\b[^;{}]*/g)].map((m) => `${rel(f)}: ${m[0].trim()}`),
    );
    expect(found).toEqual([]);
  });

  it("no string in a .ts or .tsx source sets a size in rem", () => {
    const found = files.flatMap((f) =>
      [...readFileSync(f, "utf8").matchAll(/["'`][^"'`\n]*?\d(?:\.\d+)?rem\b[^"'`\n]*["'`]/g)].map((m) => `${rel(f)}: ${m[0]}`),
    );
    expect(found).toEqual([]);
  });
});
