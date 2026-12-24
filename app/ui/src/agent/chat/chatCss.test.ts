// vb-chat5-ctclass-L1: the chat components share one stylesheet, so two components that use the same
// class root (the table's `ct` and the thread's `ct`) silently share rules: the later one wins and
// neither jsdom nor a snapshot can see it. This reads the sources: each class prefix in chat.css is used
// by exactly one component file, and no selector is defined twice outside a media query.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const dir = new URL("./", import.meta.url);
const read = (name: string) => readFileSync(new URL(name, dir), "utf8").replace(/\r\n/g, "\n");
const css = read("chat.css");
const COMPONENTS = ["ChatTable.tsx", "ChatThread.tsx", "ChatList.tsx", "Composer.tsx", "SaveCard.tsx"];

/** The two-or-three letter prefixes chat.css gives its classes: `.cl-row` is `cl`. */
function cssPrefixes(): Set<string> {
  const out = new Set<string>();
  for (const m of css.matchAll(/\.([a-z]{2,3})(?:-[a-z0-9_-]+)?(?=[\s{:,.[>+~)]|$)/gm)) out.add(m[1]);
  return out;
}

/** Which of those prefixes each component's className strings use. */
function usedBy(prefixes: Set<string>): Map<string, string[]> {
  const owners = new Map<string, string[]>();
  for (const file of COMPONENTS) {
    const src = read(file);
    const used = new Set<string>();
    for (const m of src.matchAll(/className=(?:"([^"]*)"|\{`([^`]*)`\})/g)) {
      for (const token of (m[1] ?? m[2]).split(/\s+/)) {
        const p = /^([a-z]{2,3})(?:-|$)/.exec(token)?.[1];
        if (p && prefixes.has(p)) used.add(p);
      }
    }
    for (const p of used) owners.set(p, [...(owners.get(p) ?? []), file]);
  }
  return owners;
}

describe("chat.css class roots", () => {
  it("finds the prefixes it is meant to police", () => {
    const p = cssPrefixes();
    for (const want of ["ct", "cl", "cs", "cc"]) expect(p.has(want), want).toBe(true);
  });

  it("each class prefix belongs to one component file, so no two components share a rule", () => {
    const shared = [...usedBy(cssPrefixes())].filter(([, files]) => files.length > 1);
    expect(shared, `prefixes used by more than one component: ${JSON.stringify(shared)}`).toEqual([]);
  });

  it("a selector is not defined twice outside a media query", () => {
    const top = css.replace(/@media[^{]*\{(?:[^{}]*\{[^{}]*\})*\s*\}/g, "");
    const seen = new Map<string, number>();
    for (const m of top.matchAll(/(^|\})\s*([^{}@/][^{}]*)\{/g)) {
      const sel = m[2].trim().replace(/\s+/g, " ");
      seen.set(sel, (seen.get(sel) ?? 0) + 1);
    }
    const dups = [...seen].filter(([, n]) => n > 1).map(([s]) => s);
    expect(dups).toEqual([]);
  });
});
