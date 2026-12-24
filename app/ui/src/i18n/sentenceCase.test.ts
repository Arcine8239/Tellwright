// Design pass item 8 (the CoS's ruling): Settings reads in sentence case, as the rest of the app does.
// Cross-screen pass A (CoS): the same for EVERY key, not only settings.* and the sidebar (notice
// titles, the language and theme titles, the footer were still title case). Every short label, title
// or option capitalises the first word of each sentence only, apart from names (Whisper, Windows,
// GitHub, OpenAI, the app's own page names and the like) and key names.
import { describe, expect, test } from "vitest";
import en from "./locales/en/translation.json";

const NAMES = new Set([
  "Whisper", "Tellwright",
  "Windows",
  "Claude",
  "GitHub",
  "OpenAI",
  "Anthropic",
  "Ollama",
  "Groq",
  // LM Studio and vLLM
  "Studio",
  "vLLM",
  "Messages",
  "Chat",
  "Completions",
  "English",
  "Silero",
  "Vulkan",
  "CUDA",
  "DirectML",
  "Ctrl",
  "Alt",
  "Shift",
  "Insert",
  "Enter",
  "Esc",
  "Live",
  "About",
  "General",
  "Dashboard",
  // d264 zoom-5: the call card's "Open Meetings" names the Meetings page, as Dashboard and General do.
  "Meetings",
  "I",
  "Claude’s",
  "Google",
  "Meet",
  "Gemma",
  // d165: the accuracy and meeting transcription models are Parakeet, named like Gemma.
  "Parakeet",
  "BrowserOS",
  "Sam",
  "Thursday's",
]);

/** Names spelled as their makers spell them: the "Stop all" button's name. */
const NAMED = new Set([
  "agent.jobs.deniedByStopAll",
  // Daylight: the back button names the Settings page it goes to.
  "sidebar.backToSettings",
  // d217: the button names the "Your words" page.
  "errors.learnedWordsPausedOpen",
]);

function strings(o: unknown, path: string[], out: [string, string][]) {
  if (typeof o === "string") out.push([path.join("."), o]);
  else if (o && typeof o === "object") for (const [k, v] of Object.entries(o)) strings(v, [...path, k], out);
  return out;
}

/** In each sentence, words after the first that start with a capital and aren't names or acronyms. */
const titleCased = (s: string) =>
  s
    .split(/[.?!…]\s+/)
    .flatMap((part) => (part.match(/[A-Za-z][A-Za-z’'-]*/g) ?? []).slice(1))
    .filter((w) => /^[A-Z][a-z]/.test(w) && !NAMES.has(w));

describe("The app's copy is in sentence case", () => {
  test("labels, titles and options in every key capitalise only their first word and names", () => {
    const all = strings(en, [], []).filter(([k]) => !NAMED.has(k));
    // Short UI labels only: sentences (ending in a stop, or long) follow their own grammar.
    const labels = all.filter(([, s]) => s.length <= 40 && !/[.?!]$/.test(s));
    const bad = labels.filter(([, s]) => titleCased(s).length > 0).map(([k, s]) => `${k} = ${s}`);
    expect(bad).toEqual([]);
  });
});
