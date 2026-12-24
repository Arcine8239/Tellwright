import { readFileSync } from "node:fs";
import type { Shortcut } from "./gate.ts";

const BASE = readFileSync(new URL("./prompts/system.md", import.meta.url), "utf8").trim();

// The user's shortcuts are named in the prompt; their steps are the user's own words. `now` is the
// user's local time when the run starts (t6-26 G4: clock.ts localNow().text).
export function systemPrompt(shortcuts: Shortcut[], now?: string): string {
  const base = now ? `${BASE}\n\n## Now\n\nIt is now ${now}. For the exact time later in the job, call \`now\`.` : BASE;
  if (shortcuts.length === 0) return base;
  return `${base}\n\n## The user's shortcuts\n\nWhen the job uses one of these names, follow its steps.\n\n${shortcuts.map((s) => `- "${s.name}": ${s.steps}`).join("\n")}\n`;
}
