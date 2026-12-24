// d250 (cl-sweep-nontext-contrast.md): the controls whose look carries state or position must read at
// 3:1 (WCAG 1.4.11) against what is next to them, in Light and in Dark. Each describe is one control,
// and reads the token the control actually uses from its source, so changing the source back
// (or to a paler token) fails here. The palette is not touched: every colour below is an existing token.
import { describe, expect, it } from "vitest";
import { classToken, legacyToken, osDark, ratio, source, THEMES, tokens, type Theme } from "./tokenContrast";

const MIN = 3;
const atLeast3 = (what: string, fg: string, bg: string, theme: Theme) =>
  expect(ratio(fg, bg, theme), `${what}: ${fg} on ${bg} in ${theme}`).toBeGreaterThanOrEqual(MIN);

describe("the contrast helper", () => {
  it("refuses a translucent token, as the colour or as what it sits on (a browser blends alpha in gamma space)", () => {
    expect(() => ratio("scrim", "ground", "light")).toThrow(/has alpha/);
    expect(() => ratio("ink", "scrim", "light")).toThrow(/has alpha/);
    expect(ratio("ink", "ground", "light")).toBeGreaterThan(10);
  });
});

describe("the dark blocks agree", () => {
  it("the OS-following dark block gives every colour the forced dark block does", () => {
    for (const [name, value] of Object.entries(tokens("dark"))) {
      if (/oklch/.test(value) && !/shadow/.test(name)) expect(osDark[name], name).toBe(value);
    }
  });
});

describe("cl-nt-segmented-L1: the selected segment", () => {
  const css = source("design/primitives.css");
  const at = css.indexOf('.w-segmented__item[aria-checked="true"] {');
  const rule = at < 0 ? "" : css.slice(at, css.indexOf("}", at));
  // The selected one draws a ring in a design token (an inset box-shadow), beside the lifted fill.
  const ring = /inset 0 0 0 (\d(?:\.\d+)?)px var\(--w-([\w-]+)\)/.exec(rule);

  it("has a ring, at least 1px wide", () => {
    expect(ring, 'the .w-segmented__item[aria-checked="true"] rule draws no inset ring').not.toBeNull();
    expect(Number(ring![1])).toBeGreaterThanOrEqual(1);
  });

  for (const theme of THEMES) {
    it(`${theme}: the ring reads against the well around it and the lifted fill inside it`, () => {
      expect(ring).not.toBeNull();
      atLeast3("the ring against the well", ring![2]!, "sunken", theme);
      atLeast3("the ring against the selected fill", ring![2]!, "surface", theme);
    });
  }
});

describe("cl-nt-steps-L1: the step marks", () => {
  const shell = source("components/onboarding/OnboardingShell.tsx");
  const marks = /i === progress\.index\s*\?\s*"w-\[28px\] (bg-[\w-]+)"\s*:\s*i < progress\.index\s*\?\s*"w-\[14px\] (bg-[\w-]+)"\s*:\s*"w-\[14px\] (bg-[\w-]+)"/.exec(
    shell,
  );

  it("the shell's three marks (this step, done, still to come) are found", () => {
    expect(marks, "OnboardingShell's progress marks changed shape; update this test with it").not.toBeNull();
  });

  for (const theme of THEMES) {
    it(`${theme}: every progress mark reads against the page`, () => {
      expect(marks).not.toBeNull();
      const [now, done, todo] = [1, 2, 3].map((i) => classToken(marks![i]!));
      atLeast3("this step", now!, "ground", theme);
      atLeast3("a done step", done!, "ground", theme);
      atLeast3("a step still to come", todo!, "ground", theme);
    });
  }

  const fr = source("components/firstrun/firstrun.css");
  const knot = /\.fr-knot::after \{[^}]*border: [\d.]+px solid var\(--w-([\w-]+)\)/.exec(fr);
  for (const theme of THEMES) {
    it(`${theme}: the live first-run rail's open knot reads against the rail`, () => {
      expect(knot, ".fr-knot::after has no token border").not.toBeNull();
      atLeast3("a step still to come", knot![1]!, "rail", theme);
    });
  }
});

describe("cl-nt-scrollbar-L1: the scrollbar thumb", () => {
  const app = source("App.css");
  const thumbToken = (name: string) => {
    const m = new RegExp(`${name}:\\s*var\\(--color-([\\w-]+)\\)\\s*;`).exec(app);
    return m ? legacyToken(m[1]!) : null;
  };
  const rest = thumbToken("--scrollbar-thumb");
  const hover = thumbToken("--scrollbar-thumb-hover");

  it("is a design colour at rest and on hover, not a tint of the text colour", () => {
    expect(rest, "--scrollbar-thumb is not a plain colour token").not.toBeNull();
    expect(hover, "--scrollbar-thumb-hover is not a plain colour token").not.toBeNull();
  });

  for (const theme of THEMES) {
    it(`${theme}: the thumb reads against the page, a card and the sunken well, at rest and on hover`, () => {
      expect(rest).not.toBeNull();
      expect(hover).not.toBeNull();
      for (const bg of ["ground", "surface", "sunken"]) {
        atLeast3("the thumb at rest", rest!, bg, theme);
        atLeast3("the thumb on hover", hover!, bg, theme);
      }
    });
  }
});

describe("cl-nt-slider-L1: the slider", () => {
  const slider = source("components/ui/Slider.tsx");
  // The range input's own element text: its classes, and the gradient that paints fill and empty track.
  const input = /<input\s+type="range"[\s\S]*?\/>/.exec(slider)?.[0] ?? "";
  const track = /className="[^"]*border-([\w-]+)[^"]*"/.exec(input);
  // The two colours the gradient paints: the fill (first stop) and the empty track (second).
  const paint = /linear-gradient\(to right,\s*var\(--color-([\w-]+)\)[^,]*,\s*var\(--color-([\w-]+)\)/.exec(input);

  it("outlines its track in a design colour", () => {
    expect(track, "the slider's track has no border-<colour> class").not.toBeNull();
  });

  for (const theme of THEMES) {
    it(`${theme}: the track outline reads against a card and the page; the fill reads against the empty track`, () => {
      expect(track).not.toBeNull();
      const outline = classToken(`border-${track![1]!}`);
      atLeast3("the track outline", outline, "surface", theme);
      atLeast3("the track outline", outline, "ground", theme);
      expect(paint, "the slider's gradient is not two --color-* stops").not.toBeNull();
      atLeast3("the fill against the empty track", legacyToken(paint![1]!), legacyToken(paint![2]!), theme);
    });
  }
});
