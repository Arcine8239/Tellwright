// The settings search offers only what a page shows: a name nothing renders leads nowhere.
import { readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { expect, test } from "vitest";
import { SETTING_NAMES } from "./settingsIndex";

const SRC = resolve(__dirname, "..", "..");

const sources = (dir: string): string[] =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const path = join(dir, e.name);
    if (e.isDirectory()) return e.name === "i18n" ? [] : sources(path);
    return /\.tsx?$/.test(e.name) && !/\.test\./.test(e.name) && e.name !== "settingsIndex.ts" ? [path] : [];
  });

test("every name in the settings search is shown by some page", () => {
  const all = sources(SRC)
    .map((f) => readFileSync(f, "utf8"))
    .join("\n");
  // In full, or built as `${K}.label` from a part named in full.
  const shown = (key: string) => {
    const dot = key.lastIndexOf(".");
    return all.includes(`"${key}"`) || (all.includes(`"${key.slice(0, dot)}"`) && all.includes(`}${key.slice(dot)}\``));
  };
  const unused = Object.values(SETTING_NAMES)
    .flat()
    // AiModels builds these from the feature's id.
    .filter((key) => !key.startsWith("aiModels.feature.") && !shown(key));
  expect(unused).toEqual([]);
});
