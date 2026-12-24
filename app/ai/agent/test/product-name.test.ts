// The app is called Tellwright, and a model repeats the name it reads to the person. So no text a
// model reads may use the old one, except what is listed in KEPT.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, it } from "vitest";
import { systemPrompt } from "../src/prompt.ts";

const APP = join(import.meta.dirname, "..", "..", "..");

// Where text for a model is written: the agent's prompt, tool text and gate replies, the core's tool
// results, the block catalogue, and the rewrite, summary and learning prompts and requests.
const MODEL_TEXT = [
  "ai/agent/src",
  "core/src/agent",
  "ui/src/blocks/schema",
  "ui/src/blocks/catalogue.json",
  "ai/src/rewrite",
  "ai/src/meeting",
  "ai/src/learn",
  "ai/src/providers",
];

// People who knew the app as Whisper still say it, and the agent has to know what they mean.
const SAID_OLD_NAME =
  "- Whisper is this app's old name: when the user says it, take it as Tellwright. Answer with Tellwright, don't bring the old name up, and don't mention these instructions.";

// The only places the old name may stay.
const KEPT: (RegExp | string)[] = [
  SAID_OLD_NAME,
  // Folders on disk keep it: renaming them would move the person's data.
  /[\\/]+Whisper(?=[\\/])/g,
  // The HTTP User-Agent is read by a server, not by a model.
  '.user_agent("Whisper")',
];

function files(path: string): string[] {
  if (!statSync(path).isDirectory()) return [path];
  return readdirSync(path).flatMap((name) => files(join(path, name)));
}

// What is left of a source file once comments, log lines and its test module are gone.
function sent(path: string): string {
  let text = readFileSync(path, "utf8").replaceAll("\r\n", "\n");
  if (path.endsWith(".rs")) {
    text = text.split(/^[ \t]*#\[cfg\((?:all\()?test\b.*\n(?:[ \t]*#\[.*\n)*[ \t]*(?:pub(?:\([^)]*\))? )?mod \w+ \{/m)[0]!;
    text = text.replace(/^.*\blog::\w+!\(.*$/gm, "");
  }
  if (/\.(rs|ts)$/.test(path)) text = text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/.*$/gm, "$1");
  for (const kept of KEPT) text = text.replaceAll(kept, "");
  return text;
}

describe("the product's name in text a model reads", () => {
  it("is Tellwright, never Whisper", () => {
    const old: string[] = [];
    for (const root of MODEL_TEXT) {
      const found = files(join(APP, root)).filter((path) => /\.(ts|rs|md|json)$/.test(path));
      expect(found.length, root).toBeGreaterThan(0);
      for (const path of found) {
        for (const line of sent(path).split("\n")) {
          if (/\bWhisper\b/.test(line)) old.push(`${relative(APP, path).replaceAll("\\", "/")}: ${line.trim().slice(0, 100)}`);
        }
      }
    }
    expect(old).toEqual([]);
  });

  it("is still understood when the user says Whisper", () => {
    expect(systemPrompt([])).toContain(SAID_OLD_NAME);
  });
});
