// The dashboard host's data layer (t8 Task 4, G3-BLOCKS). It reads tabs and blocks from the core and
// sends the user's own edits, pins and removals as typed ops; the core sets `user_edited` on edits.
// No React here, so it is tested without a DOM; the view subscribes to it.
import type { BlockRow, Dashboard, DashboardOp, TabRow } from "@/bindings";
import { BLOCK_BY_TYPE } from "@/blocks/catalogue";

type Result<T> = { status: "ok"; data: T } | { status: "error"; error: string };

/** The two core commands the dashboard needs (agent_dashboard_get / agent_dashboard_apply). */
export interface DashboardApi {
  get(tab: number | null): Promise<Result<Dashboard>>;
  apply(op: DashboardOp): Promise<Result<number | null>>;
}

/**
 * The core merges update_block into the block's latest fields (a top-level JSON merge patch), so an
 * edit is sent as `next` plus null for every field it removed.
 */
export function mergePatchOf(base: Record<string, unknown>, next: Record<string, unknown>): Record<string, unknown> {
  const patch: Record<string, unknown> = { ...next };
  for (const k of Object.keys(base)) if (!(k in next)) patch[k] = null;
  return patch;
}

export type Size = "s" | "m" | "l" | "wide";
const SIZES = new Set<string>(["s", "m", "l", "wide"]);

/** A block's footprint on the grid: its own `size`, else its type's default, else medium. */
export function gridSpan(type: string, fields: unknown): Size {
  const own = (fields as { size?: unknown } | null)?.size;
  if (typeof own === "string" && SIZES.has(own)) return own as Size;
  const def = BLOCK_BY_TYPE.get(type)?.size;
  return def && SIZES.has(def) ? (def as Size) : "m";
}

/**
 * Why a notice shows next to a block: an op the core refused (save, pin, remove) or a host action
 * that failed (send, open, copy, reveal, retry, refresh). The view words each one with its fix.
 */
export type NoticeKind = "save" | "pin" | "remove" | "send" | "open" | "copy" | "reveal" | "retry" | "refresh";

export type DashboardState = {
  /** "error" only when the tab list itself can't be read; one tab failing is `tabError`. */
  phase: "loading" | "ready" | "error";
  error?: string;
  /** The open tab couldn't be read: shown inside its panel, the other tabs stay usable. */
  tabError?: string;
  tabs: TabRow[];
  /** The open tab; null when there are no tabs yet. */
  tab: number | null;
  blocks: BlockRow[];
  /** The last thing that failed on a block, shown next to it until dismissed; `error` is the detail. */
  notice?: { block: number; kind: NoticeKind; error?: string };
};

export class DashboardStore {
  state: DashboardState = { phase: "loading", tabs: [], tab: null, blocks: [] };
  private listeners = new Set<() => void>();
  // Each read gets a number; an answer that isn't the latest is dropped (tabs switched meanwhile).
  private seq = 0;

  constructor(private api: DashboardApi) {}

  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => void this.listeners.delete(fn);
  };

  private set(patch: Partial<DashboardState>) {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach((f) => f());
  }

  /** Reads the tabs, then the open tab's blocks (the first tab if the open one is gone). */
  async load(opts: { quiet?: boolean } = {}) {
    const n = ++this.seq;
    if (!opts.quiet) this.set({ phase: "loading", error: undefined });
    const all = await this.api.get(null);
    if (n !== this.seq) return;
    if (all.status === "error") {
      // A quiet reload that fails keeps what's on screen; the next change or a retry reads again.
      if (opts.quiet && this.state.phase === "ready") return;
      return this.set({ phase: "error", error: String(all.error) });
    }
    const tabs = all.data.tabs;
    const keep = tabs.some((t) => t.id === this.state.tab) ? this.state.tab : (tabs[0]?.id ?? null);
    if (keep == null) return this.set({ phase: "ready", tabs, tab: null, blocks: [], tabError: undefined });
    const one = await this.api.get(keep);
    if (n !== this.seq) return;
    if (one.status === "error") {
      // One tab failing never takes down the dashboard: the tabs stay, the error sits in this tab.
      if (opts.quiet && this.state.tab === keep && this.state.blocks.length) return this.set({ tabs });
      return this.set({ phase: "ready", error: undefined, tabs, tab: keep, blocks: [], tabError: String(one.error) });
    }
    this.set({ phase: "ready", error: undefined, tabError: undefined, tabs, tab: keep, blocks: one.data.blocks });
  }

  async select(tab: number) {
    if (tab === this.state.tab && this.state.phase === "ready") return;
    this.set({ tab, blocks: [], notice: undefined, tabError: undefined });
    await this.load();
  }

  /** The core's `TabChanged` event: reload the open tab without a loading flash; else just the tab list. */
  async tabChanged(id: number) {
    if (id === this.state.tab || this.state.tab == null) return this.load({ quiet: true });
    const n = ++this.seq;
    const all = await this.api.get(null);
    if (n !== this.seq || all.status === "error") return;
    if (!all.data.tabs.some((t) => t.id === this.state.tab)) return this.load({ quiet: true });
    this.set({ tabs: all.data.tabs });
  }

  private patch(id: number, change: Partial<BlockRow>) {
    this.set({ blocks: this.state.blocks.map((b) => (b.id === id ? { ...b, ...change } : b)) });
  }

  private refused(id: number, kind: NoticeKind, error: string, undo: BlockRow | undefined) {
    if (undo) this.patch(id, undo);
    this.set({ notice: { block: id, kind, error } });
  }

  /** A host action a block asked for failed (send, open, copy…): say so next to that block. */
  actionFailed(id: number, kind: NoticeKind) {
    this.set({ notice: { block: id, kind } });
  }

  /**
   * The user changed a block (a tick, a cell, a timer start), as an updater applied to the block's
   * latest fields here, so quick edits build on each other (complib's contract). Shown at once; if the
   * core refuses, the tab is read again for the truth and the reason shown.
   */
  async edit(id: number, update: (latest: Record<string, unknown>) => Record<string, unknown>) {
    const send = (base: BlockRow) => {
      const latest = (base.fields ?? {}) as Record<string, unknown>;
      const next = update(latest);
      const fields = mergePatchOf(latest, next) as BlockRow["fields"];
      this.patch(id, { fields: next as BlockRow["fields"], user_edited: true });
      // Compare-and-swap: the core refuses the write ("stale") if the block changed since `base`.
      return this.api.apply({ op: "update_block", block_id: id, fields, base_version: base.version });
    };
    const current = this.state.blocks.find((b) => b.id === id);
    if (!current) return;
    let r = await send(current);
    if (r.status === "error" && String(r.error) === "stale") {
      // Something else changed the block first (an agent append): read it again and re-apply once.
      await this.load({ quiet: true });
      const fresh = this.state.blocks.find((b) => b.id === id);
      if (fresh) r = await send(fresh);
    }
    if (r.status === "error") {
      await this.load({ quiet: true });
      this.set({ notice: { block: id, kind: "save", error: String(r.error) } });
    }
  }

  /** Pins a block to the HUD or unpins it. Not an edit. True when the core agreed. */
  async setPinned(id: number, pinned: boolean): Promise<boolean> {
    const before = this.state.blocks.find((b) => b.id === id);
    if (!before) return false;
    this.patch(id, { pinned });
    const r = await this.api.apply({ op: "pin_block", block_id: id, pinned });
    if (r.status === "ok") return true;
    this.refused(id, "pin", String(r.error), before);
    return false;
  }

  /** Removes a block once the core agrees (no undo to offer, so nothing is hidden early). */
  async remove(id: number) {
    const r = await this.api.apply({ op: "remove_block", block_id: id });
    if (r.status === "error") return this.refused(id, "remove", String(r.error), undefined);
    this.set({ blocks: this.state.blocks.filter((b) => b.id !== id), notice: undefined });
  }

  dismiss() {
    this.set({ notice: undefined });
  }
}

/**
 * Every pinned block, across all tabs, for the HUD window. `failed` when any read failed: the HUD
 * then shows what it could read plus a compact error with Try again, never a silent empty window.
 */
export async function loadPinned(api: DashboardApi): Promise<{ blocks: BlockRow[]; failed: boolean }> {
  const all = await api.get(null);
  if (all.status === "error") return { blocks: [], failed: true };
  const per = await Promise.all(all.data.tabs.map((t) => api.get(t.id)));
  return {
    blocks: per.flatMap((r) => (r.status === "ok" ? r.data.blocks.filter((b) => b.pinned) : [])),
    failed: per.some((r) => r.status === "error"),
  };
}
