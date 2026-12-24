import { expect, test } from "vitest";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

// One tidy pass for dead code (Operator, from the t6 and t9 sweeps): each of these was found with no
// reader, and a re-added copy would be dead again. Source reads, as legacyAudioRemoval.test.ts does.
const SRC = resolve(__dirname, "..");
const read = (rel: string) => readFileSync(resolve(SRC, rel), "utf8");

test("t9-vf-112: the spoken-language catalog module nobody reads is gone", () => {
  expect(existsSync(resolve(SRC, "lib/constants/languages.ts"))).toBe(false);
});

test("t9-vf-99: TextLogo takes only a class, since the wordmark sizes to its content", () => {
  expect(read("components/icons/TextLogo.tsx")).not.toMatch(/\b(width|height)\??:/);
});

test("t9-vf-113: the Debug page has no run-onboarding prop that nothing renders", () => {
  for (const file of ["components/settings/debug/DebugSettings.tsx", "App.tsx"]) {
    expect(read(file), file).not.toMatch(/onRunOnboarding|runOnboarding/);
  }
});

test("t6-vf-165: the hidden-settings test mocks no file that was deleted", () => {
  expect(read("components/settings/languageSettingsHidden.dom.test.tsx")).not.toContain("UpdateChecksToggle");
});
