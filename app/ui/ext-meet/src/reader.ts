import type { ReaderEvent, ReaderKind } from "./events";
import type { SelectorTable } from "./selectors/table";

function firstAll(root: ParentNode, selectors: string[] | undefined): Element[] {
  for (const sel of selectors ?? []) {
    const found = root.querySelectorAll(sel);
    if (found.length) return [...found];
  }
  return [];
}

function valueOf(el: Element, selectors: string[] | undefined, read: (n: Element) => string | null): string {
  for (const sel of selectors ?? []) {
    let value: string | null | undefined;
    if (sel.startsWith("@")) value = el.getAttribute(sel.slice(1));
    else {
      const node = sel === "" ? el : el.querySelector(sel);
      value = node && read(node);
    }
    const clean = value?.replace(/\s+/g, " ").trim();
    if (clean) return clean;
  }
  return "";
}

const textOf = (el: Element, selectors: string[] | undefined) => valueOf(el, selectors, (n) => n.textContent);
const srcOf = (el: Element, selectors: string[] | undefined) => valueOf(el, selectors, (n) => n.getAttribute("src"));

const ROLE = "(?:host|co-host|you|me|guest|presentation|presenting)";
const ROLE_SUFFIX = new RegExp(`\\s*(?:\\(\\s*${ROLE}(?:\\s*,\\s*${ROLE})*\\s*\\)|,\\s*(?:host|co-host))\\s*$`, "i");
// Meet shows these for devices and dial-ins it can't name; they are ids, not people.
const NOT_A_NAME = /spaces\/|devices\/|^Google Participant \(/;

/** A display name without the page's role labels ("Tom (Host)" -> "Tom"); "" for ids. */
export function cleanName(raw: string): string {
  let name = raw.replace(/\s+/g, " ").trim();
  if (NOT_A_NAME.test(name)) return "";
  while (ROLE_SUFFIX.test(name)) name = name.replace(ROLE_SUFFIX, "").trim();
  return name;
}

export function readParticipants(doc: ParentNode, table: SelectorTable): string[] {
  const names = firstAll(doc, table.participant.item)
    .map((el) => cleanName(textOf(el, table.participant.name)))
    .filter(Boolean);
  return [...new Set(names)].sort((a, b) => a.localeCompare(b));
}

/** Avatar image src -> name, from the participant list (Zoom captions carry only the avatar). */
type Avatars = Map<string, string | null>;

/** Remembers `name` for `src`; a src seen with two names (a shared default avatar) names no one. */
function remember(avatars: Avatars, src: string, name: string | null) {
  const known = avatars.get(src);
  avatars.set(src, known === undefined || known === name ? name : null);
}

function readAvatars(doc: ParentNode, table: SelectorTable): Avatars {
  const avatars: Avatars = new Map();
  if (!table.participant.avatar) return avatars;
  for (const el of firstAll(doc, table.participant.item)) {
    const src = srcOf(el, table.participant.avatar);
    const name = cleanName(textOf(el, table.participant.name));
    if (src && name) remember(avatars, src, name);
  }
  return avatars;
}

/** The first speaking tile that has a name, trying every hit of each selector in turn. */
export function readSpeaking(doc: ParentNode, table: SelectorTable): string | null {
  for (const sel of table.speaking.item) {
    for (const hit of doc.querySelectorAll(sel)) {
      const tile = table.speaking.within ? (hit.closest(table.speaking.within) ?? hit) : hit;
      const name = cleanName(textOf(tile, table.speaking.name));
      if (name) return name;
    }
  }
  return null;
}

export interface CaptionBlock {
  el: Element;
  name: string;
  text: string;
}

function captionRegion(doc: ParentNode, table: SelectorTable): Element | undefined {
  return firstAll(doc, table.caption.region)[0];
}

export function readCaptions(doc: ParentNode, table: SelectorTable, avatars: Avatars = new Map()): CaptionBlock[] {
  const region = captionRegion(doc, table);
  if (!region) return [];
  return firstAll(region, table.caption.block)
    .map((el) => ({
      el,
      name: cleanName(textOf(el, table.caption.name)) || avatars.get(srcOf(el, table.caption.avatar)) || "",
      text: textOf(el, table.caption.text),
    }))
    .filter((b) => b.text);
}

const words = (s: string) => s.split(" ").filter(Boolean);
const norm = (w: string) => w.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

/** A cut start is matched on at least this many words: one shared word is too often chance (vb-n1). */
const MIN_OVERLAP = 2;

/**
 * The words of `now` not already sent as `before`, for a caption line the page keeps rewriting:
 * - the line grew: the words past the old ones;
 * - the page corrected words already sent (the first two words kept, or the first word and most
 *   of the old words still there): only the words past the old length;
 * - the page cut its start off (and maybe grew): matched on an overlap of 2 words or more, the
 *   words after it;
 * - otherwise the page reused the line for new words, so all of them.
 */
export function newWords(before: string, now: string): string {
  const b = words(before);
  const n = words(now);
  const same = (x: string, y: string | undefined) => y !== undefined && norm(x) === norm(y);
  let prefix = 0;
  while (prefix < b.length && same(b[prefix], n[prefix])) prefix++;
  if (prefix === b.length) return n.slice(b.length).join(" ");
  // vb-n1: a correction is checked before the overlap search, which would otherwise match a
  // corrected line on one late word and resend nearly all of it.
  if (prefix >= 2) return n.slice(b.length).join(" ");
  for (let o = 1; b.length - o >= MIN_OVERLAP; o++) {
    const tail = b.slice(o);
    if (tail.length <= n.length && tail.every((w, i) => same(w, n[i]))) return n.slice(tail.length).join(" ");
  }
  // One shared first word: a correction only when most of the old words are still there; else a
  // new sentence that happens to start the same way, whose words must all go (vb-n1).
  const kept = new Set(n.map(norm));
  if (prefix === 1 && b.filter((w) => kept.has(norm(w))).length * 2 >= b.length) return n.slice(b.length).join(" ");
  return n.join(" ");
}

export interface ReaderTiming {
  /** A caption line is final once the page stops rewriting it for this long. */
  settleMs: number;
  /** Status is re-sent this often even when nothing changed, so core knows the readers are alive. */
  heartbeatMs: number;
  /** In a call but nothing readable for this long means the page markup changed. */
  lostAfterMs: number;
}

export const DEFAULT_TIMING: ReaderTiming = { settleMs: 1500, heartbeatMs: 15000, lostAfterMs: 10000 };

/** Turns page snapshots into reader events. Call `tick` on DOM changes and on a timer. */
export class Reader {
  private participantsKey = "";
  private speaker: string | null = null;
  private avatars: Avatars = new Map();
  private inCall = false;
  private participantsAt = 0;
  private pending: (CaptionBlock & { changedAt: number }) | null = null;
  private sent = new WeakMap<Element, string>();
  private status: { key: string; at: number } | null = null;
  private lastMatchAt: number | null = null;

  constructor(
    private doc: ParentNode,
    private table: SelectorTable,
    private emit: (e: ReaderEvent) => void,
    private timing: ReaderTiming = DEFAULT_TIMING,
  ) {}

  tick(now: number): void {
    if (firstAll(this.doc, this.table.deferTo).length) return;
    const send = (kind: ReaderKind) => this.emit({ t_ms: now, platform: this.table.platform, kind });

    if (!firstAll(this.doc, this.table.inCall).length) {
      // A tab that was never in a call (home, lobby) says nothing. Leaving a call says so once, then
      // nothing, so an old tab never contradicts the live call.
      if (this.inCall) {
        this.flushPending(send);
        send({ type: "Status", readers: "lost", reason: "not-in-call" });
        this.leave();
      }
      return;
    }
    this.inCall = true;

    const names = readParticipants(this.doc, this.table);
    // An empty list means the panel is closed or hidden, not that everyone left: keep the last one.
    // Resent with the heartbeat: notes often start after joining, and unanswered posts are dropped.
    // shortcut: Zoom's list is virtualised and Meet's tiles show only some people in big calls, so a
    // list scrolled away or a closed People panel reads as people leaving; make the list cumulative
    // per call if CR2 shows that hurts naming.
    const key = names.join("\n");
    if (names.length && (key !== this.participantsKey || now - this.participantsAt >= this.timing.heartbeatMs)) {
      this.participantsKey = key;
      this.participantsAt = now;
      send({ type: "Participants", names });
    }
    for (const [src, name] of readAvatars(this.doc, this.table)) remember(this.avatars, src, name);

    const speaker = readSpeaking(this.doc, this.table);
    // Kept through silences, so the indicator flickering between words doesn't repeat the event.
    if (speaker && speaker !== this.speaker) {
      this.speaker = speaker;
      send({ type: "Speaking", name: speaker });
    }

    this.trackCaptions(readCaptions(this.doc, this.table, this.avatars), now, send);

    const readable = [names.length && "participants", captionRegion(this.doc, this.table) && "captions"].filter(Boolean);
    if (!readable.length && speaker) readable.push("speaking");
    if (readable.length) {
      this.lastMatchAt = now;
      this.sendStatus(now, "ok", readable.join(","), send);
    } else {
      this.lastMatchAt ??= now;
      if (now - this.lastMatchAt >= this.timing.lostAfterMs) this.sendStatus(now, "lost", "no-match", send);
    }
  }

  /** Forgets the call, so rejoining in this tab sends everything again. */
  private leave(): void {
    this.inCall = false;
    this.participantsKey = "";
    this.participantsAt = 0;
    this.speaker = null;
    this.avatars = new Map();
    this.status = null;
    this.lastMatchAt = null;
  }

  private trackCaptions(blocks: CaptionBlock[], now: number, send: (k: ReaderKind) => void): void {
    const last = blocks[blocks.length - 1];
    // Blocks above the last one are finished lines.
    for (const b of blocks.slice(0, -1)) this.flush(b, send);
    if (this.pending && this.pending.el !== last?.el) {
      // Still on the page: it was just flushed above with its latest text.
      if (blocks.some((b) => b.el === this.pending!.el)) this.pending = null;
      else this.flushPending(send);
    }
    if (!last) return;
    let line = last;
    if (this.pending && this.pending.name !== line.name) {
      if (this.pending.name && line.name) {
        // The page reused the line for another speaker: the old speaker's words go out first.
        this.flushPending(send);
        this.sent.delete(line.el);
      } else if (line.name) {
        // vb-n3: the name resolved mid-line (Zoom's avatar joined the list): the same line, named.
        this.pending.name = line.name;
      } else {
        // vb-n3: the name dropped out for a moment: the line keeps it.
        line = { ...line, name: this.pending.name };
      }
    }
    if (!this.pending || this.pending.text !== line.text) {
      this.pending = { ...line, changedAt: now };
    } else if (now - this.pending.changedAt >= this.timing.settleMs) {
      this.flush(line, send);
    }
  }

  private flushPending(send: (k: ReaderKind) => void): void {
    if (this.pending) this.flush(this.pending, send);
    this.pending = null;
  }

  private flush(b: CaptionBlock, send: (k: ReaderKind) => void): void {
    const before = this.sent.get(b.el) ?? "";
    if (before === b.text) return;
    this.sent.set(b.el, b.text);
    const text = newWords(before, b.text);
    if (text) send({ type: "Caption", name: b.name, text });
  }

  private sendStatus(now: number, readers: "ok" | "lost", reason: string, send: (k: ReaderKind) => void): void {
    const key = `${readers}|${reason}`;
    if (this.status && this.status.key === key && now - this.status.at < this.timing.heartbeatMs) return;
    this.status = { key, at: now };
    send({ type: "Status", readers, reason });
  }
}
