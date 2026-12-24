// The overlay's Error event carries a code the core sets, optionally with a detail:
// "mic_permission", "model_missing: gemma-4-e4b-q4". Each code has its own problem-and-fix copy
// (overlay.errors.<kind>.title / .fix); any other text is shown only as a small detail.
export type ErrorKind = "micPermission" | "micMissing" | "micSilent" | "modelMissing" | "modelFailed" | "jobTooLong" | "unknown";

// `retry`: whether the card offers Try again. Every code says so outright, so none inherits a default (d194).
const CODES: Record<string, { kind: ErrorKind; settings: boolean; retry: boolean }> = {
  mic_permission: { kind: "micPermission", settings: true, retry: true },
  mic_missing: { kind: "micMissing", settings: false, retry: true },
  // d150: a take of pure zeros, a muted mic or a privacy denial that feeds silence.
  mic_silent: { kind: "micSilent", settings: true, retry: true },
  model_missing: { kind: "modelMissing", settings: true, retry: true },
  model_failed: { kind: "modelFailed", settings: false, retry: true },
  // d194: a spoken agent job over 16,000 characters is never sent; Try again would only show this card again.
  job_too_long: { kind: "jobTooLong", settings: false, retry: false },
};

/** The codes this overlay maps; pinned to the core's list in bindings/raw-events.json (vf-20b). */
export const ERROR_CODES: readonly string[] = Object.keys(CODES);

export function describeError(message: string): { kind: ErrorKind; detail: string | null; settings: boolean; retry: boolean } {
  const m = /^([a-z_]+)(?::\s*(.*))?$/s.exec(message.trim());
  const known = m ? CODES[m[1]] : undefined;
  if (!m || !known) return { kind: "unknown", detail: message, settings: false, retry: true };
  return { ...known, detail: m[2] || null };
}
