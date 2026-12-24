// Plain logic behind the Meetings tab and the notepad, kept out of the components so it is unit tested.
import type { Segment, SpeakerRow } from "@/bindings";

export interface TranscriptLine {
  /** The speaker label, for renaming; null when the line has no known speaker. */
  label: string | null;
  name: string;
  at_ms: number | null;
  text: string;
}

export function newestFirst<T extends { started_at: string }>(rows: T[]): T[] {
  return [...rows].sort((a, b) => Date.parse(b.started_at) - Date.parse(a.started_at));
}

/** A transcript row: a line (with its index) or a flag at its press time (M3). */
export type TranscriptItem = { kind: "line"; line: TranscriptLine; i: number } | { kind: "flag"; at_ms: number };

/** The transcript with each flag at its own press time (M3): after the lines said before it, in
 *  press order. A line with no time stays where it is. */
export function withFlagMarks(lines: TranscriptLine[], flags: number[]): TranscriptItem[] {
  const pending = [...flags].sort((a, b) => a - b);
  const items: TranscriptItem[] = [];
  lines.forEach((line, i) => {
    while (line.at_ms !== null && pending.length && pending[0] < line.at_ms) items.push({ kind: "flag", at_ms: pending.shift()! });
    items.push({ kind: "line", line, i });
  });
  for (const at_ms of pending) items.push({ kind: "flag", at_ms });
  return items;
}

/** Meeting time as m:ss, or h:mm:ss from an hour on. */
export function clock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/** The span a flag marks: the 30 s before the click as important, the 30 s before that as context. */
export function flagSpan(at_ms: number): { important: [number, number]; context: [number, number] } {
  const important: [number, number] = [Math.max(0, at_ms - 30_000), at_ms];
  return { important, context: [Math.max(0, at_ms - 60_000), important[0]] };
}

const LINE = /^\[(?:(\d+):)?(\d{1,2}):(\d{2})\]\s+\*\*(.+?)\*\*:\s*(.*)$/;

/** The transcript as lines with speaker labels, from the core's segments or, failing those, its Markdown. */
export function transcriptLines(detail: { transcript: string; speakers: SpeakerRow[]; segments?: Segment[] }): TranscriptLine[] {
  const nameOf = new Map(detail.speakers.map((s) => [s.label, s.name]));
  if (detail.segments?.length) {
    return detail.segments.map((s) => ({ label: s.label, name: nameOf.get(s.label) ?? s.label, at_ms: s.start_ms, text: s.text }));
  }
  const labelOf = new Map(detail.speakers.map((s) => [s.name, s.label]));
  return detail.transcript
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l && !l.startsWith("#"))
    .map((l) => {
      const m = LINE.exec(l);
      if (!m) return { label: null, name: "", at_ms: null, text: l };
      const [, h, min, s, name, text] = m;
      const at_ms = ((Number(h ?? 0) * 60 + Number(min)) * 60 + Number(s)) * 1000;
      return { label: labelOf.get(name) ?? null, name, at_ms, text };
    });
}

export type SaveState = "saving" | "saved" | "retrying" | "failed";

const RETRY_FIRST_MS = 2000;
const MAX_TRIES = 4;
/** After the notes were left (a tab closed, the next meeting began), a failed last save is retried this long. */
const LEAVE_GRACE_MS = 10_000;

/**
 * Saves notes 1 s after typing stops; `flush` saves at once. A failed save is kept and retried after
 * 2 s, 4 s and 8 s; after 4 failed tries it reports `failed` and waits for new typing or a flush.
 * `leave` is the way out: it saves at once and, if that fails, keeps retrying quietly for a grace
 * (t7-vf-26) so the last words typed aren't lost to one bad write.
 */
export function notesSaver(save: (text: string) => Promise<void>, onState: (s: SaveState) => void = () => {}, delayMs = 1000) {
  let pending: string | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let tries = 0;
  let disposed = false;
  // Left: the notes on screen belong to someone else now, so no state reports and no new typing.
  let left = false;
  // Saves that are out: leaving must not end the saver under them, or a failure could not be retried.
  let inflight = 0;
  // Bumped by `discard`: a save that was out then and fails afterwards must not bring its text back.
  let generation = 0;
  let grace: ReturnType<typeof setTimeout> | undefined;
  const report = (s: SaveState) => {
    if (!disposed && !left) onState(s);
  };
  const end = () => {
    disposed = true;
    clearTimeout(timer);
    clearTimeout(grace);
  };

  const schedule = (ms: number) => {
    if (disposed) return;
    clearTimeout(timer);
    timer = setTimeout(() => void flush(), ms);
  };

  async function flush(): Promise<void> {
    clearTimeout(timer);
    timer = undefined;
    if (pending === null || disposed) return;
    const text = pending;
    pending = null;
    const mine = generation;
    report("saving");
    inflight += 1;
    try {
      await save(text);
      tries = 0;
      report("saved");
    } catch {
      // Newer typing wins over the failed text; otherwise keep it for the next try (unless the
      // field took newer notes since: then it is stale).
      if (mine === generation) pending ??= text;
      tries += 1;
      if (tries < MAX_TRIES) {
        report("retrying");
        schedule(RETRY_FIRST_MS * 2 ** (tries - 1));
      } else {
        report("failed");
      }
    } finally {
      inflight -= 1;
    }
    // Left and nothing more to do: done. A failed text waits for its retry, or for the grace.
    if (left && inflight === 0 && pending === null) end();
  }

  return {
    update(text: string) {
      if (disposed || left) return;
      pending = text;
      tries = 0;
      schedule(delayMs);
    },
    flush,
    /** Forgets what is waiting to be saved (the field took newer notes from the core, t7-vf-32). */
    discard() {
      generation += 1;
      pending = null;
      tries = 0;
      clearTimeout(timer);
      timer = undefined;
    },
    /**
     * The notes are left (t7-vf-26): saves what is pending at once and, if that fails, retries on the
     * usual 2 s, 4 s, 8 s schedule until it lands, the tries run out or `graceMs` is over. Says
     * nothing and takes no more typing; ends by itself.
     */
    async leave(graceMs = LEAVE_GRACE_MS): Promise<void> {
      if (disposed || left) return;
      left = true;
      grace = setTimeout(end, graceMs);
      await flush();
      if (pending === null && inflight === 0) end();
    },
    /** Stops for good: no more saves, retries or state reports (the meeting moved on). */
    dispose: end,
  };
}
