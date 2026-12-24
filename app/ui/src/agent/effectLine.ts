/**
 * An ask's effect line, said once (#11 live test F2): the core titles an approval step "Wants to:
 * <summary>", and the UI adds its own "Wants to:", so the core's is dropped. Raw JSON arguments at the
 * end of the line (a tool the gate has no words for) are dropped too, but only when the detail
 * carries the arguments: they are then shown there (whole on the card, or behind Show all, which
 * gates Allow; vf-63), never in the line as well. With no detail nothing is hidden.
 */
export function effectLine(text: string, detail: string | null | undefined): string {
  const line = text.replace(/^\s*wants to:\s*/i, "").trim();
  if (!detail) return line;
  // The last " {" or " [" whose rest is a whole JSON object or array.
  for (let i = line.length - 1; i > 0; i--) {
    const c = line[i];
    if ((c !== "{" && c !== "[") || line[i - 1] !== " ") continue;
    const rest = line.slice(i);
    try {
      const v: unknown = JSON.parse(rest);
      if (v !== null && typeof v === "object") return line.slice(0, i).trim() || line;
    } catch {
      // not JSON: try an earlier brace
    }
  }
  return line;
}
