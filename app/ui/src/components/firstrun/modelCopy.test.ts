// The setup and Dictation pages name the model that drafts, as the launch settings record it.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "vitest";
import en from "@/i18n/locales/en/translation.json";

const recorded = readFileSync(resolve(__dirname, "../../../../ai/models/recorded.toml"), "utf8");
const role = (name: string) => {
  // The header at a line's start: the file's comments name the roles too.
  const model = recorded.match(new RegExp(`^\\[${name}\\][^[]*?^model = "gemma-4-(e\\db)`, "m"))![1];
  return `Gemma 4 ${model.toUpperCase()}`;
};

test("the writing model named is the one dictation drafts with", () => {
  expect(role("dictation")).not.toBe(role("meeting"));
  expect(en.firstrun.models.writingTitle).toBe(`Writing model: ${role("dictation")}`);
  expect(en.firstrun.done.modelsBody).toContain(role("dictation"));
  expect(en.firstrun.done.modelsBody).not.toContain(role("meeting"));
});

test("meeting summaries are put down to the meeting model", () => {
  expect(en.firstrun.models.writingBody).toContain(`Meeting summaries use the larger ${role("meeting")}`);
  expect(en.dictationSettings.models.writerAbout).toContain(`${role("dictation")} rewrites drafts`);
});
