import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { CHART_SERIES, CONTROL, DURATION, EASE, HUES, RADIUS, SERIES, SPACE, Z, modeHue } from "./tokens";

const css = readFileSync(fileURLToPath(new URL("./tokens.css", import.meta.url)), "utf8");
const rootBlock = css.slice(css.indexOf(":root {"), css.indexOf("@media (prefers-color-scheme: dark)"));
const cssVar = (name: string) => rootBlock.match(new RegExp(`--w-${name}:\\s*([^;]+);`))?.[1]?.trim();

describe("tokens.ts mirrors tokens.css", () => {
  it("durations", () => {
    for (const [k, v] of Object.entries(DURATION)) expect(cssVar(`dur-${k}`)).toBe(`${v}ms`);
  });
  it("easings", () => {
    for (const [k, v] of Object.entries(EASE)) expect(cssVar(`ease-${k}`)).toBe(v);
  });
  it("radius, space, controls, layers", () => {
    for (const [k, v] of Object.entries(RADIUS)) expect(cssVar(`radius-${k}`)).toBe(`${v}px`);
    for (const [k, v] of Object.entries(SPACE)) expect(cssVar(`space-${k}`)).toBe(`${v}px`);
    expect(cssVar("control-sm")).toBe(`${CONTROL.sm}px`);
    expect(cssVar("overlay-pill")).toBe(`${CONTROL.overlayPill}px`);
    for (const [k, v] of Object.entries(Z)) expect(cssVar(`z-${k}`)).toBe(`${v}`);
  });
  it("T9-10: the two dark blocks (system dark, and dark picked in Settings) are the same", () => {
    const blockAt = (re: RegExp) => {
      const i = css.search(re);
      return css.slice(i, css.indexOf("}", i));
    };
    const all = (b: string) =>
      Object.fromEntries([...b.matchAll(/--w-([a-z0-9-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].replace(/\s+/g, " ").trim()]));
    const system = all(blockAt(/:root:not\(\[data-theme="light"\]\) \{/));
    const picked = all(blockAt(/^:root\[data-theme="dark"\] \{/m));
    expect(Object.keys(system).length).toBeGreaterThan(20);
    expect(picked).toEqual(system);
  });
  it("every hue has base, tint and ink in light and both dark blocks", () => {
    for (const h of HUES) {
      for (const suffix of ["", "-tint", "-ink"]) {
        const n = (css.match(new RegExp(`--w-${h}${suffix}:`, "g")) ?? []).length;
        expect(n, `--w-${h}${suffix}`).toBe(3);
      }
    }
  });
});

describe("modeHue", () => {
  it("gives the named modes fixed hues", () => {
    expect(modeHue("Email")).toBe("cobalt");
    expect(modeHue("chill message")).toBe("foam");
    expect(modeHue("AI prompt")).toBe("lilac");
    expect(modeHue("notes")).toBe("amber");
  });
  it("is stable for new modes", () => {
    expect(modeHue("Cover letter")).toBe(modeHue("cover letter "));
    expect(HUES).toContain(modeHue("tweet thread"));
  });
});

/* ---------- contrast (WCAG 2.2: text 4.5:1, controls and focus 3:1) ---------- */
const block = (startRe: RegExp) => {
  const i = css.search(startRe);
  return css.slice(i, css.indexOf("}", i));
};
const vars = (b: string) => Object.fromEntries([...b.matchAll(/--w-([a-z0-9-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
const light = vars(block(/^:root \{/m));
const dark = { ...light, ...vars(block(/^:root\[data-theme="dark"\] \{/m)) };
function luminance(theme: Record<string, string>, name: string): number {
  let v = theme[name];
  for (let i = 0; i < 8 && v?.startsWith("var(--w-"); i++) v = theme[v.slice(8, -1)];
  const m = /^oklch\(([\d.]+) ([\d.]+) ([\d.]+)\)$/.exec(v ?? "");
  if (!m) throw new Error(`--w-${name} is not a plain oklch(): ${v}`);
  const [L, C, H] = m.slice(1).map(Number);
  const h = (H * Math.PI) / 180, a = C * Math.cos(h), b = C * Math.sin(h);
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3, mm = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3, s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const c = (x: number) => Math.min(1, Math.max(0, x));
  const r = c(4.0767416621 * l - 3.3077115913 * mm + 0.2309699292 * s), g = c(-1.2684380046 * l + 2.6097574011 * mm - 0.3413193965 * s), bl = c(-0.0041960863 * l - 0.7034186147 * mm + 1.707614701 * s);
  return 0.2126 * r + 0.7152 * g + 0.0722 * bl; // shortcut: linear-light approximation of sRGB luminance, fine for a floor check
}
const ratio = (t: Record<string, string>, a: string, b: string) => {
  const [x, y] = [luminance(t, a), luminance(t, b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
};

// t9-vf-70: the switch (design primitive and the inherited settings switch) in both themes:
// knob against its track when off and on, and each track against the card and page it sits on.
describe("switch knob and track, both themes (t9-vf-70)", () => {
  const pairs: [string, string][] = [
    ["knob", "switch-off"], ["knob-on", "switch-on"],
    ["switch-off", "surface"], ["switch-off", "ground"], ["switch-off", "sunken"],
    ["switch-on", "surface"], ["switch-on", "ground"], ["switch-on", "sunken"],
  ];
  for (const [name, t] of [["light", light], ["dark", dark]] as const) {
    it.each(pairs)(`${name}: %s against %s >= 3`, (a, b) => expect(ratio(t, a, b)).toBeGreaterThanOrEqual(3));
  }
});

describe("contrast floors, both themes (T9-03, T9-04)", () => {
  const text: [string, string][] = [
    ["on-danger", "danger"], ["on-danger", "danger-hover"], ["on-tide", "tide"],
    ["ink", "ground"], ["ink", "surface"], ["ink-faint", "surface"], ["ink-faint", "ground"],
    // "One line": the ink button in every state, muted text on wells, and words in the signal colour.
    ["on-action", "action"], ["on-action", "action-hover"], ["on-action", "action-press"],
    ["ink-faint", "sunken"], ["flare-ink", "surface"], ["flare-ink", "ground"], ["flare-ink", "flare-tint"],
    ["danger-ink", "danger-tint"],
  ];
  const controls: [string, string][] = [
    ["edge-strong", "surface"], ["edge-strong", "ground"], ["edge-strong", "sunken"], ["edge-strong", "raised"],
    ["on-tide", "edge-strong"], ["tide", "surface"], ["tide", "ground"],
    // The live line is a graphic that says something is happening: it reads on every plain ground.
    ["flare", "ground"], ["flare", "surface"], ["flare", "sunken"], ["flare", "raised"],
  ];
  for (const [name, t] of [["light", light], ["dark", dark]] as const) {
    it.each(text)(`${name}: %s on %s >= 4.5`, (a, b) => expect(ratio(t, a, b)).toBeGreaterThanOrEqual(4.5));
    it.each(controls)(`${name}: %s against %s >= 3`, (a, b) => expect(ratio(t, a, b)).toBeGreaterThanOrEqual(3));
  }
});

describe("each area's colours read, both themes", () => {
  for (const [name, t] of [["light", light], ["dark", dark]] as const) {
    it.each(["home", "meetings", "dictation", "agent", "settings"])(`${name}: %s text and filled buttons`, (area) => {
      for (const ground of ["ground", "surface", "sunken"]) expect(ratio(t, `${area}-ink`, ground)).toBeGreaterThanOrEqual(4.5);
      if (area === "home") expect(ratio(t, "on-yellow", "home-fill")).toBeGreaterThanOrEqual(4.5);
      else if (area === "agent") expect(ratio(t, "yellow", "agent-fill")).toBeGreaterThanOrEqual(4.5);
      else expect(ratio({ ...t, white: "oklch(1 0 0)" }, "white", `${area}-fill`)).toBeGreaterThanOrEqual(4.5);
    });
  }
});

describe("the focus ring, in its place's colour, both themes", () => {
  for (const [name, t] of [["light", light], ["dark", dark]] as const) {
    it.each(["home", "meetings", "dictation", "agent", "settings"])(`${name}: %s ring >= 3 on every ground`, (area) => {
      for (const ground of ["ground", "surface", "sunken", "raised"]) expect(ratio(t, `${area}-ink`, ground)).toBeGreaterThanOrEqual(3);
    });
  }
});

describe("pink and teal by name, both themes", () => {
  for (const [name, t] of [["light", light], ["dark", dark]] as const) {
    it.each(["pink", "teal"])(`${name}: %s text and filled buttons`, (hue) => {
      for (const ground of ["ground", "surface", "sunken"]) expect(ratio(t, `${hue}-ink`, ground)).toBeGreaterThanOrEqual(4.5);
      expect(ratio({ ...t, white: "oklch(1 0 0)" }, "white", `${hue}-fill`)).toBeGreaterThanOrEqual(4.5);
    });
  }
});

describe("no gradient crosses colour families", () => {
  /** How far apart two oklch() hues are; greys have none. */
  const apart = (a: string, b: string) => {
    const [x, y] = [a, b].map((v) => /oklch\([\d.]+ ([\d.]+) ([\d.]+)/.exec(v)!.slice(1).map(Number));
    if (x[0] < 0.05 && y[0] < 0.05) return 0;
    const d = Math.abs(x[1] - y[1]) % 360;
    return Math.min(d, 360 - d);
  };
  it.each(["home", "meetings", "dictation", "agent", "settings"])("%s: its tones are one colour", (area) => {
    for (const n of [2, 3]) expect(apart(light[area], light[`${area}-${n}`]), `${area}-${n}`).toBeLessThanOrEqual(30);
  });
  it.each(["home", "meetings", "dictation", "agent", "settings", "done", "pink", "teal"])("%s tile: one flat colour", (tile) => {
    expect(light[`tile-${tile}`]).not.toMatch(/gradient/);
    expect(light[`tile-${tile}-on`]).toBeTruthy();
  });
  it("the live line and menu dots are one solid colour: ink, or yellow on dark", () => {
    for (const n of [1, 2, 3]) expect(light[`wave-${n}`]).toBe("var(--w-wave)");
    expect(light.wave).toBe("var(--w-ink)");
    expect(dark.wave).toBe("var(--w-yellow)");
  });
  it.each(["yellow", "yellow-light", "yellow-deep"])("ink words read on %s", (ground) => {
    expect(ratio(light, "on-yellow", ground)).toBeGreaterThanOrEqual(7);
  });
});

describe("chart series", () => {
  it.each([...CHART_SERIES])("--w-%s is a colour in both themes", (name) => {
    expect(light[name]).toBeTruthy();
    expect(dark[name]).toBeTruthy();
  });
});

describe("errors are never the live colour (VC M1)", () => {
  for (const [name, t] of [["light", light], ["dark", dark]] as const) {
    it.each(["", "-tint", "-ink"])(`${name}: --w-coral%s is the danger colour`, (s) =>
      expect(t[`coral${s}`]).toBe(t[`danger${s}`]),
    );
  }
  it("speakers, charts and new modes go ultramarine, moss, orchid, sun, sky, ink: never orange, never red", () => {
    expect([...SERIES]).toEqual(["cobalt", "foam", "lilac", "amber", "aqua", "ink"]);
    expect([...HUES]).toEqual(["cobalt", "foam", "lilac", "amber", "aqua", "ink"]);
  });
});

describe("a voice reads as a line on every page ground (VC L1)", () => {
  for (const [name, t] of [["light", light], ["dark", dark]] as const) {
    for (const h of HUES) {
      it.each(["ground", "surface", "sunken"])(`${name}: ${h} against %s >= 3`, (ground) =>
        expect(ratio(t, h, ground)).toBeGreaterThanOrEqual(3),
      );
    }
  }
});

describe("Daylight: nothing under 13px (VC dl-foundation M1)", () => {
  it("every --w-text-* size is 13px or more", () => {
    const sizes = [...css.matchAll(/--w-text-([a-z-]+):\s*([^;]+);/g)];
    expect(sizes.length).toBeGreaterThan(10);
    for (const [, name, value] of sizes) {
      const px = /^([\d.]+)px$/.exec(value.trim())?.[1];
      expect(Number(px), `--w-text-${name}: ${value}`).toBeGreaterThanOrEqual(13);
    }
  });
});
