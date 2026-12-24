// Every control on the Settings pages writes a value the app reads (dead-settings removal,
// condition 4): a control nothing reads does nothing, so it fails here instead of reaching a page.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const HERE = dirname(fileURLToPath(import.meta.url));
const CORE = resolve(HERE, "../../../../core/src");
const PAGES = ["general/GeneralSettings", "debug/DebugSettings", "about/AboutSettings"];

// A read here doesn't make a control do anything.
const NOT_A_USE = [
  "settings.rs", // loads, repairs and saves every field
  "commands/", // hand values back to the page
  "audio_feedback.rs", // only the sound preview calls it: the app plays no start or stop sound
  "shortcut/", // the old shortcut pipeline: may_register allows nothing
  "secure_input.rs", // macOS, the same pipeline
];

// Read somewhere the scan can't see. Keep this short, and say where.
const EXCEPTIONS: Record<string, string> = {
  start_hidden: "AppSettings::starts_hidden, which lib.rs calls at launch",
  show_whats_new_on_update: "the UI: whats-new/WhatsNewGate.tsx",
};

const tsx = (path: string) => [`${path}.tsx`, `${path}.ts`].find((f) => existsSync(f));

/** The page files and every component under components/settings they import. */
const controls = () => {
  const seen = new Set<string>();
  const queue = PAGES.map((p) => tsx(join(HERE, p))!);
  while (queue.length) {
    const file = queue.pop()!;
    if (seen.has(file)) continue;
    seen.add(file);
    for (const [, spec] of readFileSync(file, "utf8").matchAll(/from "(\.[^"]+)"/g)) {
      const found = tsx(resolve(dirname(file), spec));
      if (found && !relative(HERE, found).startsWith("..")) queue.push(found);
    }
  }
  return [...seen];
};

const written = () => {
  const keys = new Set<string>();
  for (const file of controls()) {
    const src = readFileSync(file, "utf8");
    for (const [, key] of src.matchAll(/(?:updateSetting|resetSetting)\(\s*"(\w+)"/g)) keys.add(key);
    for (const [, key] of src.matchAll(/settingKey\s*=\s*"(\w+)"/g)) keys.add(key);
    for (const [, name] of src.matchAll(/commands\.change(\w+)Setting/g)) {
      keys.add(name.replace(/(?!^)[A-Z]/g, "_$&").toLowerCase());
    }
  }
  return [...keys].sort();
};

const coreSources = () =>
  (readdirSync(CORE, { recursive: true }) as string[])
    .map((f) => f.replace(/\\/g, "/"))
    .filter((f) => f.endsWith(".rs") && !NOT_A_USE.some((skip) => f.startsWith(skip)))
    .map((f) =>
      readFileSync(join(CORE, f), "utf8")
        .split(/#\[cfg\(test\)\]\r?\nmod /)[0]
        .replace(/^\s*\/\/.*$/gm, ""),
    );

describe("Settings controls", () => {
  it("each writes a value the app reads", () => {
    const keys = written();
    expect(keys).toContain("selected_microphone"); // the scan reached the controls
    const sources = coreSources();
    const unread = keys.filter((key) => {
      const read = new RegExp(`\\.${key}\\b(?!\\s*=[^=])`);
      return !(key in EXCEPTIONS) && !sources.some((src) => read.test(src));
    });
    expect(unread).toEqual([]);
  });

  it("the exceptions are all still controls", () => {
    const keys = written();
    expect(Object.keys(EXCEPTIONS).filter((key) => !keys.includes(key))).toEqual([]);
  });
});
