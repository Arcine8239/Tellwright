import type { JobStep } from "./jobModel";
import { shown } from "./text";

/**
 * BrowserOS wraps what it reads from a page in markers for the model ("[UNTRUSTED_PAGE_CONTENT nonce=…
 * origin=…] Untrusted page content follows. …", and a closing one). They are not the page's words, so
 * the UI drops every marker line (#11 live test F6); everything else stays as it was.
 */
// A line that starts with the marker, its closing bracket or not (the core cuts a preview short).
const MARKER = /^\s*\[(?:\/|END_)?UNTRUSTED_PAGE_CONTENT(?:_END)?\b.*$/;

export function stripUntrusted(text: string): string {
  const lines = text.split(/\r?\n/);
  if (!lines.some((l) => MARKER.test(l))) return text;
  return lines
    .filter((l) => !MARKER.test(l))
    .join("\n")
    .trim();
}

/** A step as the timeline shows it: no marker in its preview or its full result. */
export function cleanStep(s: JobStep): JobStep {
  // vc-dfp-L3: no hidden or direction controls in any of a step's words (page text or the agent's).
  // Only strings are cleaned: a field an older core leaves out passes as it was.
  const plain = <T,>(v: T): T => (typeof v === "string" ? (shown(v) as T) : v);
  const full = typeof s.result_full === "string" ? stripUntrusted(shown(s.result_full)) : s.result_full;
  let summary = typeof s.result_summary === "string" ? stripUntrusted(shown(s.result_summary)) : s.result_summary;
  // A preview that was only the marker (the core cuts the first line short) reads the page's first line.
  if (summary === "" && full) summary = full.split("\n").find((l) => l.trim())?.trim() ?? null;
  const title = plain(s.title);
  const thinking = plain(s.thinking);
  const input = plain(s.input);
  if (summary === s.result_summary && full === s.result_full && title === s.title && thinking === s.thinking && input === s.input) return s;
  return { ...s, title, thinking, input, result_summary: summary || null, result_full: full || null };
}
