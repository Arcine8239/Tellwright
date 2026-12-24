import { describe, expect, test } from "vitest";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import en from "./locales/en/translation.json";

// M23 (decision 179, VC's ruling: option b, English only): Whisper's text is English, so every i18n
// key app/ui asks for must exist in en/translation.json. A missing key shows on screen as the raw
// key ("settings.foo.title"). This is a static check over the source, not a render: it reads every
// non-test .ts/.tsx file under src and finds
//   - t("a.b") / i18n.t("a.b") with a literal key,
//   - i18nKey="a.b" on <Trans>,
//   - title: "a.b" style key props (title, explanation, labelKey, titleKey, key, i18nKey) with a
//     dotted key,
//   - t(`a.b.${x}`) template keys: the part before the first ${ up to its last dot ("a.b") must be a
//     group of keys in en (the rest is chosen at run time and cannot be read statically).
// i18next plurals count: "a.b" is there when en has "a.b_one" / "a.b_other".
// The tray menu half of decision 179 is already English (the Rust side has no translations).

type Source = { path: string; text: string };
type Tree = { [key: string]: string | Tree };

const SRC = resolve(__dirname, "..");

function sourceFiles(dir: string, out: Source[] = []): Source[] {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    if (statSync(full).isDirectory()) {
      sourceFiles(full, out);
    } else if (/\.(ts|tsx)$/.test(name) && !name.includes(".test.")) {
      out.push({ path: relative(SRC, full).replace(/\\/g, "/"), text: readFileSync(full, "utf8") });
    }
  }
  return out;
}

function leafKeys(tree: Tree, prefix = "", out = new Set<string>()): Set<string> {
  for (const [k, v] of Object.entries(tree)) {
    if (typeof v === "string") out.add(prefix + k);
    else leafKeys(v, `${prefix}${k}.`, out);
  }
  return out;
}

function isGroup(tree: Tree, path: string): boolean {
  let node: string | Tree = tree;
  for (const part of path.split(".")) {
    if (typeof node === "string" || !(part in node)) return false;
    node = node[part];
  }
  return typeof node !== "string";
}

const LITERAL = [
  /\b(?:t|i18n\.t)\(\s*(["'])([A-Za-z0-9_.-]+)\1/g,
  /\bi18nKey=(["'])([A-Za-z0-9_.-]+)\1/g,
  /\b(?:title|explanation|labelKey|titleKey|key|i18nKey)\s*:\s*(["'])([a-z][A-Za-z0-9_]*\.[A-Za-z0-9_.]+)\1/g,
];
const TEMPLATE = /\b(?:t|i18n\.t)\(\s*`([^`$]*)\$\{/g;
const PLURAL = /_(zero|one|two|few|many|other)$/;

type Report = { missing: string[]; used: number; templates: number };

// The check itself, kept pure so the self-test below can run it on a damaged copy of en.
function checkEnKeys(sources: Source[], tree: Tree): Report {
  const leaves = leafKeys(tree);
  const plurals = new Set([...leaves].map((k) => k.replace(PLURAL, "")));
  const missing = new Set<string>();
  const used = new Set<string>();
  let templates = 0;
  for (const { path, text } of sources) {
    for (const rx of LITERAL) {
      for (const m of text.matchAll(rx)) {
        const key = m[2];
        if (!key.includes(".")) continue;
        used.add(key);
        if (!leaves.has(key) && !plurals.has(key)) missing.add(`${key} (${path})`);
      }
    }
    for (const m of text.matchAll(TEMPLATE)) {
      templates += 1;
      const head = m[1];
      if (!head.includes(".")) continue;
      const group = head.slice(0, head.lastIndexOf("."));
      if (!isGroup(tree, group)) missing.add(`${group}.* (${path})`);
    }
  }
  return { missing: [...missing].sort(), used: used.size, templates };
}

function without(tree: Tree, path: string): Tree {
  const copy: Tree = JSON.parse(JSON.stringify(tree));
  const parts = path.split(".");
  let node = copy;
  for (const part of parts.slice(0, -1)) node = node[part] as Tree;
  delete node[parts[parts.length - 1]];
  return copy;
}

const sources = sourceFiles(SRC);
const EN = en as unknown as Tree;

describe("every i18n key app/ui uses is in en/translation.json (M23, decision 179)", () => {
  test("no key is missing from en", () => {
    const report = checkEnKeys(sources, EN);
    // The scan must see the app's keys, or an empty pass would mean nothing.
    expect(report.used, "the scan found the app's literal keys").toBeGreaterThan(500);
    expect(report.templates, "the scan found the app's template keys").toBeGreaterThan(20);
    expect(report.missing, "i18n keys the app uses that en/translation.json lacks").toEqual([]);
  });
});

describe("the en key check catches what it is for (self-test)", () => {
  test("a used key taken out of en is reported", () => {
    const m = sources
      .map((s) => ({ s, m: /\bt\(\s*"([a-z][A-Za-z0-9_]*\.[A-Za-z0-9_.]+)"/.exec(s.text) }))
      .find(({ m }) => m && leafKeys(EN).has(m[1]));
    expect(m, "a source file asks for a literal en key").toBeDefined();
    const key = m!.m![1];
    const report = checkEnKeys(sources, without(EN, key));
    expect(report.missing).toContain(`${key} (${m!.s.path})`);
  });

  test("a template key's group taken out of en is reported", () => {
    const src: Source = { path: "x.tsx", text: "t(`agent.badge.${k}`)" };
    expect(checkEnKeys([src], EN).missing).toEqual([]);
    const report = checkEnKeys([src], without(EN, "agent.badge"));
    expect(report.missing).toEqual(["agent.badge.* (x.tsx)"]);
  });

  test("each way of naming a key is read", () => {
    const tree: Tree = { a: { here: "Here" } };
    const src: Source = {
      path: "y.tsx",
      text: [
        't("a.gone1")',
        "i18n.t('a.gone2')",
        '<Trans i18nKey="a.gone3" />',
        'const n = { title: "a.gone4", explanation: "a.here" };',
        't("a.here")',
      ].join("\n"),
    };
    expect(checkEnKeys([src], tree).missing).toEqual([
      "a.gone1 (y.tsx)",
      "a.gone2 (y.tsx)",
      "a.gone3 (y.tsx)",
      "a.gone4 (y.tsx)",
    ]);
  });

  test("a plural key counts as there, a plain word is not a key", () => {
    const tree: Tree = { a: { item_one: "{{count}} item", item_other: "{{count}} items" } };
    const src: Source = { path: "z.tsx", text: 't("a.item", { count })\nt("plain")' };
    expect(checkEnKeys([src], tree).missing).toEqual([]);
  });
});
