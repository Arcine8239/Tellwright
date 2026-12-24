// Which tasks of a meeting are ticked, in this PC's web storage. Only a number made from each task's
// text is kept, never the text: deleting a meeting leaves none of its words behind here.

const keyOf = (meeting: number) => `whisper.meeting.ticks.${meeting}`;

/** A short number for a task's text (FNV-1a). "(context: ...)" and "(owner unsure)" are left out,
 *  as the core's marks leave them out: a remade summary may word or mark them differently, and
 *  the task keeps its tick. */
export const hashTask = (line: string) => {
  const text = line.split(" (context:")[0]!.replace(" (owner unsure)", "").trim();
  let hash = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) hash = Math.imul(hash ^ text.charCodeAt(i), 0x01000193);
  return (hash >>> 0).toString(36);
};

export const readTicks = (meeting: number): Set<string> => {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(keyOf(meeting)) ?? "[]");
    return new Set(Array.isArray(stored) ? stored.filter((k): k is string => typeof k === "string") : []);
  } catch {
    return new Set();
  }
};

/** Storage that is full or off keeps the ticks for this visit alone. */
export const writeTicks = (meeting: number, ticked: ReadonlySet<string>) => {
  try {
    if (ticked.size) localStorage.setItem(keyOf(meeting), JSON.stringify([...ticked]));
    else localStorage.removeItem(keyOf(meeting));
  } catch {
    // Nothing to tell the user: the tick still shows.
  }
};
