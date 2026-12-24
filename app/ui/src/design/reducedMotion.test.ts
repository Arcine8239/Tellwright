// RM1: with "reduce motion" on, nothing keeps spinning, pulsing or scaling. The design tokens already
// shorten the token-driven motion; this guards the two places they can't reach: Tailwind's animate-*
// classes, and keyframe animations that name their own keyframes (first run's fr-settle).
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { expect, test } from "vitest";

const src = resolve(__dirname, "..");
const norm = (s: string) => s.replace(/\r\n/g, "\n");

function files(dir: string, ext: RegExp, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) files(p, ext, out);
    else if (ext.test(name) && !/\.test\./.test(name)) out.push(p);
  }
  return out;
}

// A class that animates by itself: spin, pulse, bounce, ping, with or without a variant prefix
// (hover:animate-pulse counts). motion-reduce:animate-* is the off switch's own prefix, so it does not.
const ANIMATED = /[\w:-]*animate-(?:spin|pulse|bounce|ping)\b/g;
const animatedIn = (line: string) => (line.match(ANIMATED) ?? []).filter((c) => !c.startsWith("motion-reduce:"));

test("every Tailwind animate-* class also says motion-reduce:animate-none on its line", () => {
  const uses: string[] = [];
  const bare: string[] = [];
  for (const file of files(src, /\.tsx$/)) {
    norm(readFileSync(file, "utf8"))
      .split("\n")
      .forEach((line, i) => {
        if (animatedIn(line).length === 0) return;
        const where = `${file.slice(src.length + 1).replace(/\\/g, "/")}:${i + 1}`;
        uses.push(where);
        if (!line.includes("motion-reduce:animate-none")) bare.push(where);
      });
  }
  // The sweep found the spinner and the five spots it is there for (guards against a pattern that matches nothing).
  expect(uses.length).toBeGreaterThanOrEqual(6);
  expect(uses.some((u) => u.startsWith("components/ui/Spinner.tsx"))).toBe(true);
  expect(bare, "these animate-* classes keep moving under reduced motion").toEqual([]);
});

/** Rules of a stylesheet with their place in the source. `reduced` is inside a prefers-reduced-motion block. */
function rules(css: string): { selector: string; body: string; reduced: boolean; at: number }[] {
  const text = norm(css).replace(/\/\*[\s\S]*?\*\//g, "");
  const blocks = [...text.matchAll(/@media([^{]*)\{((?:[^{}]*\{[^{}]*\})*)\s*\}/g)].map((m) => ({
    from: m.index!,
    to: m.index! + m[0].length,
    reduced: /prefers-reduced-motion:\s*reduce/.test(m[1]),
  }));
  const out: { selector: string; body: string; reduced: boolean; at: number }[] = [];
  for (const r of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const at = r.index! + r[0].indexOf(r[1].trim());
    const inside = blocks.find((b) => at >= b.from && at < b.to);
    if (inside && !inside.reduced) continue; // another media query: neither a base rule nor an answer
    out.push({ selector: r[1].trim(), body: r[2], reduced: !!inside, at });
  }
  return out;
}

test("first run: every rule that plays a keyframe animation has a reduced-motion answer", () => {
  const css = readFileSync(resolve(src, "components/firstrun/firstrun.css"), "utf8");
  const all = rules(css);
  const animated = all.filter((r) => !r.reduced && /animation:\s*fr-/.test(r.body));
  // fr-glide on the body, fr-settle on the step knot and on the practice take's mark.
  expect(animated.map((r) => r.selector).sort()).toEqual(
    [
      ".fr-body",
      '.fr-step[data-state="done"] .fr-knot svg',
      '.fr-take li[data-state="done"] .fr-take-mark svg',
    ].sort(),
  );
  for (const r of animated) {
    const answer = all.filter((a) => a.reduced && a.selector === r.selector && /animation:/.test(a.body)).pop();
    expect(answer, `${r.selector} has no animation rule under prefers-reduced-motion`).toBeTruthy();
    // Same selector, same specificity: a media query adds none, so the LATER rule wins. An answer written
    // above its base rule never applies (the practice take's mark kept playing fr-settle that way).
    expect(answer!.at, `${r.selector}: the reduced-motion answer comes before the rule it answers`).toBeGreaterThan(r.at);
    // No scaling or sliding stays: the answer is none, or a plain fade.
    expect(answer!.body).toMatch(/animation:\s*(none|fr-fade\b)/);
  }
});
