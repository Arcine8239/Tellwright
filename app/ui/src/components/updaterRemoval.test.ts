// t9-vf-75b: the core has no updater (acadc52c). What the UI kept for it goes too: the strings for
// checking, downloading and installing an update, and the store's always-locked flag. The stored
// update_checks_enabled field stays in the core, so old settings files load.
import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "vitest";

const src = resolve(__dirname, "..");
const read = (path: string) => readFileSync(resolve(src, path), "utf8");

test("no locale carries an updater string", () => {
  for (const code of readdirSync(resolve(src, "i18n/locales"))) {
    const json = JSON.parse(read(`i18n/locales/${code}/translation.json`));
    expect(json.settings?.debug?.updateChecks, code).toBeUndefined();
    expect(Object.keys(json.footer ?? {}).filter((k) => k !== "keepDictations"), code).toEqual([]);
  }
});

test("the store keeps no update-check state", () => {
  for (const path of ["stores/settingsStore.ts", "hooks/useSettings.ts"]) {
    expect(read(path), path).not.toMatch(/updateChecks|UpdateChecks|update_checks_enabled|WHISPER_DISABLE_UPDATER/);
  }
});
