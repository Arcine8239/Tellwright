export interface TimeSpan {
  from: number;
  to: number;
  /** The speaker's place in the meeting's speaker list. */
  voice: number;
}

/** The segments as stretches of voices, in ms, merged so no two start closer than `minMs`: a long
 *  meeting stays a few hundred marks however often the voices change. */
export function timelineSpans(
  segments: readonly { label: string; start_ms: number; end_ms: number }[],
  speakers: readonly { label: string }[],
  lengthMs: number,
  minMs: number,
): TimeSpan[] {
  if (lengthMs <= 0) return [];
  const clamp = (ms: number) => Math.min(lengthMs, Math.max(0, ms));
  const out: TimeSpan[] = [];
  for (const s of [...segments].sort((a, b) => a.start_ms - b.start_ms)) {
    const from = clamp(s.start_ms);
    const to = clamp(s.end_ms);
    const voice = Math.max(0, speakers.findIndex((p) => p.label === s.label));
    const last = out[out.length - 1];
    if (last && (from - last.from < minMs || (last.voice === voice && from - last.to < minMs))) last.to = Math.max(last.to, to);
    else out.push({ from, to, voice });
  }
  return out;
}
