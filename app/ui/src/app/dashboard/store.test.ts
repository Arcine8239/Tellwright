// The dashboard host's data layer (t8 Task 4, G3-BLOCKS): tabs and blocks from the core, the user's
// edits, pins and removals as typed ops, and live refresh. Pure: the core's IPC is injected.
import { describe, expect, it, vi } from "vitest";
import type { BlockRow, Dashboard, DashboardOp, TabRow } from "@/bindings";
import { DashboardStore, gridSpan, loadPinned, type DashboardApi } from "./store";

const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const err = (error: string) => ({ status: "error" as const, error });

const NOTES: TabRow = { id: 1, name: "Notes", position: 0 };
const ACTIONS: TabRow = { id: 2, name: "Actions", position: 1 };
const block = (id: number, tab: number, extra: Partial<BlockRow> = {}): BlockRow => ({
  id,
  tab,
  block_type: "text",
  fields: { body: `block ${id}` },
  pinned: false,
  origin: "agent",
  user_edited: false,
  version: 1,
  ...extra,
});

/** A fake core: the dashboard as data, ops recorded, answers overridable. */
function fakeCore(tabs: TabRow[], blocks: BlockRow[]) {
  const ops: DashboardOp[] = [];
  const api: DashboardApi & { ops: DashboardOp[]; failNext?: string; getError?: string } = {
    ops,
    get: vi.fn(async (tab: number | null) => {
      if (api.getError) return err(api.getError);
      const d: Dashboard = { tabs, blocks: tab == null ? [] : blocks.filter((b) => b.tab === tab) };
      return ok(structuredClone(d));
    }),
    apply: vi.fn(async (op: DashboardOp) => {
      ops.push(op);
      if (api.failNext) {
        const e = api.failNext;
        api.failNext = undefined;
        return err(e);
      }
      return ok(null);
    }),
  };
  return api;
}

describe("DashboardStore", () => {
  it("loads the first tab and its blocks", async () => {
    const core = fakeCore([NOTES, ACTIONS], [block(10, 1), block(20, 2)]);
    const s = new DashboardStore(core);
    expect(s.state.phase).toBe("loading");
    await s.load();
    expect(s.state).toMatchObject({ phase: "ready", tab: 1, tabs: [NOTES, ACTIONS] });
    expect(s.state.blocks.map((b) => b.id)).toEqual([10]);
  });

  it("an empty dashboard is ready, with no tab", async () => {
    const s = new DashboardStore(fakeCore([], []));
    await s.load();
    expect(s.state).toMatchObject({ phase: "ready", tab: null, tabs: [], blocks: [] });
  });

  it("a failed read is an error state, and load again recovers", async () => {
    const core = fakeCore([NOTES], [block(10, 1)]);
    core.getError = "Work mode is off";
    const s = new DashboardStore(core);
    await s.load();
    expect(s.state).toMatchObject({ phase: "error", error: "Work mode is off" });
    core.getError = undefined;
    await s.load();
    expect(s.state.phase).toBe("ready");
    expect(s.state.blocks).toHaveLength(1);
  });

  it("select shows another tab; a late answer for the old tab is ignored", async () => {
    const core = fakeCore([NOTES, ACTIONS], [block(10, 1), block(20, 2)]);
    const s = new DashboardStore(core);
    await s.load();
    let release!: () => void;
    const slow = new Promise<void>((r) => (release = r));
    const realGet = core.get;
    core.get = vi.fn(async (tab: number | null) => {
      if (tab === 1) await slow;
      return realGet(tab);
    });
    const first = s.select(1);
    await s.select(2);
    release();
    await first;
    expect(s.state.tab).toBe(2);
    expect(s.state.blocks.map((b) => b.id)).toEqual([20]);
  });

  it("an edit is shown at once, sent as update_block with the whole fields, and marks the block edited", async () => {
    const core = fakeCore([NOTES], [block(10, 1)]);
    const s = new DashboardStore(core);
    await s.load();
    const seen: unknown[] = [];
    s.subscribe(() => seen.push(s.state.blocks[0].fields));
    const done = s.edit(10, () => ({ body: "mine now" }));
    expect(s.state.blocks[0]).toMatchObject({ fields: { body: "mine now" }, user_edited: true });
    await done;
    expect(core.ops).toEqual([{ op: "update_block", block_id: 10, base_version: 1, fields: { body: "mine now" } }]);
    expect(seen.length).toBeGreaterThan(0);
    expect(s.state.notice).toBeUndefined();
  });

  it("a refused edit is undone, with a notice naming the block", async () => {
    const core = fakeCore([NOTES], [block(10, 1)]);
    core.failNext = "invalid_fields: /body too long";
    const s = new DashboardStore(core);
    await s.load();
    await s.edit(10, () => ({ body: "x" }));
    expect(s.state.blocks[0]).toMatchObject({ fields: { body: "block 10" }, user_edited: false });
    expect(s.state.notice).toMatchObject({ block: 10, kind: "save", error: "invalid_fields: /body too long" });
    s.dismiss();
    expect(s.state.notice).toBeUndefined();
  });

  // Complib round 2 (CR1): an edit is an updater applied to the block's latest fields, so two quick
  // edits both land instead of the second overwriting the first.
  it("two quick edits both land: each applies to the latest fields", async () => {
    const core = fakeCore([NOTES], [block(10, 1, { block_type: "checklist", fields: { items: [{ text: "a", done: false }, { text: "b", done: false }] } })]);
    const s = new DashboardStore(core);
    await s.load();
    const tick = (i: number) => (f: Record<string, unknown>) => ({
      ...f,
      items: (f.items as { text: string; done: boolean }[]).map((it, j) => (j === i ? { ...it, done: true } : it)),
    });
    const both = Promise.all([s.edit(10, tick(0)), s.edit(10, tick(1))]);
    await both;
    expect((s.state.blocks[0].fields as any).items.map((i: any) => i.done)).toEqual([true, true]);
    const last = core.ops[core.ops.length - 1] as any;
    expect(last.fields.items.map((i: any) => i.done)).toEqual([true, true]);
  });

  // Compare-and-swap (core 19e505f): an edit names the block version it was based on; if the core says
  // "stale" (an agent append landed meanwhile), the store reads the block again and re-applies the updater once.
  it("an edit sends its base version, and a stale one is re-applied to the fresh fields", async () => {
    const stored = block(10, 1, { block_type: "list", fields: { items: ["milk"] }, version: 3 } as Partial<BlockRow>);
    const core = fakeCore([NOTES], [stored]);
    const s = new DashboardStore(core);
    await s.load();
    // Meanwhile the agent appended "bread": the core is at version 4 and says this edit is stale.
    stored.fields = { items: ["milk", "bread"] };
    (stored as any).version = 4;
    core.failNext = "stale";
    await s.edit(10, (f) => ({ ...f, items: [...(f.items as string[]), "eggs"] }));
    const [first, second] = core.ops as any[];
    expect(first).toMatchObject({ op: "update_block", block_id: 10, base_version: 3, fields: { items: ["milk", "eggs"] } });
    expect(second).toMatchObject({ op: "update_block", block_id: 10, base_version: 4, fields: { items: ["milk", "bread", "eggs"] } });
    expect(s.state.notice).toBeUndefined();
  });

  // update_block is a partial merge in the core (t8-vf-21): the store sends a merge patch, null for any
  // field the edit removed, so a removal (a cleared status, say) isn't kept by the merge.
  it("an edit that removes a field sends it as null", async () => {
    const core = fakeCore([NOTES], [block(10, 1, { fields: { body: "x", status: { state: "error", message: "boom" } } })]);
    const s = new DashboardStore(core);
    await s.load();
    await s.edit(10, (f) => {
      const { status: _drop, ...rest } = f;
      return { ...rest, body: "y" };
    });
    expect(core.ops[0]).toMatchObject({ op: "update_block", block_id: 10, fields: { body: "y", status: null } });
    expect(s.state.blocks[0].fields).toEqual({ body: "y" });
  });

  it("pin and unpin send pin_block; a refusal is undone", async () => {
    const core = fakeCore([NOTES], [block(10, 1)]);
    const s = new DashboardStore(core);
    await s.load();
    expect(await s.setPinned(10, true)).toBe(true);
    expect(s.state.blocks[0].pinned).toBe(true);
    expect(s.state.blocks[0].user_edited).toBe(false);
    core.failNext = "storage: busy";
    expect(await s.setPinned(10, false)).toBe(false);
    expect(s.state.blocks[0].pinned).toBe(true);
    expect(core.ops).toEqual([
      { op: "pin_block", block_id: 10, pinned: true },
      { op: "pin_block", block_id: 10, pinned: false },
    ]);
  });

  it("remove sends remove_block and drops the block once the core agrees", async () => {
    const core = fakeCore([NOTES], [block(10, 1), block(11, 1)]);
    const s = new DashboardStore(core);
    await s.load();
    core.failNext = "storage: busy";
    await s.remove(10);
    expect(s.state.blocks.map((b) => b.id)).toEqual([10, 11]);
    expect(s.state.notice).toMatchObject({ block: 10, kind: "remove" });
    await s.remove(10);
    expect(s.state.blocks.map((b) => b.id)).toEqual([11]);
    expect(core.ops[core.ops.length - 1]).toEqual({ op: "remove_block", block_id: 10 });
  });

  it("TabChanged for the open tab reloads it quietly; another tab only refreshes the tab list", async () => {
    const blocks = [block(10, 1)];
    const core = fakeCore([NOTES, ACTIONS], blocks);
    const s = new DashboardStore(core);
    await s.load();
    blocks.push(block(12, 1, { block_type: "list", fields: { items: ["milk"] } }));
    const phases: string[] = [];
    s.subscribe(() => phases.push(s.state.phase));
    await s.tabChanged(1);
    expect(s.state.blocks.map((b) => b.id)).toEqual([10, 12]);
    expect(phases).not.toContain("loading");
    (core.get as ReturnType<typeof vi.fn>).mockClear();
    await s.tabChanged(2);
    expect(core.get).toHaveBeenCalledWith(null);
    expect(core.get).not.toHaveBeenCalledWith(2);
  });

  it("a tab that disappears falls back to the first tab", async () => {
    const tabs = [NOTES, ACTIONS];
    const core = fakeCore(tabs, [block(10, 1), block(20, 2)]);
    const s = new DashboardStore(core);
    await s.load();
    await s.select(2);
    tabs.splice(1, 1);
    await s.tabChanged(2);
    expect(s.state.tab).toBe(1);
  });
});

describe("loadPinned (the HUD window)", () => {
  it("collects the pinned blocks across every tab", async () => {
    const core = fakeCore([NOTES, ACTIONS], [block(10, 1, { pinned: true }), block(11, 1), block(20, 2, { pinned: true })]);
    const r = await loadPinned(core);
    expect(r.blocks.map((b) => b.id)).toEqual([10, 20]);
    expect(r.failed).toBe(false);
  });
  it("a failed read says so, so the HUD shows an error instead of hiding", async () => {
    const core = fakeCore([NOTES], [block(10, 1, { pinned: true })]);
    core.getError = "Work mode is off";
    expect(await loadPinned(core)).toEqual({ blocks: [], failed: true });
  });
  it("one tab failing keeps the others' pinned blocks and still says so", async () => {
    const core = fakeCore([NOTES, ACTIONS], [block(10, 1, { pinned: true }), block(20, 2, { pinned: true })]);
    const get = core.get;
    core.get = vi.fn(async (tab: number | null) => (tab === 2 ? err("storage: busy") : get(tab)));
    const r = await loadPinned(core);
    expect(r.blocks.map((b) => b.id)).toEqual([10]);
    expect(r.failed).toBe(true);
  });
});

describe("DashboardStore errors stay where they happen", () => {
  it("one tab failing keeps the tab list; the error sits in that tab", async () => {
    const core = fakeCore([NOTES, ACTIONS], [block(10, 1), block(20, 2)]);
    const s = new DashboardStore(core);
    await s.load();
    const get = core.get;
    core.get = vi.fn(async (tab: number | null) => (tab === 2 ? err("storage: busy") : get(tab)));
    await s.select(2);
    expect(s.state).toMatchObject({ phase: "ready", tab: 2, tabs: [NOTES, ACTIONS], blocks: [], tabError: "storage: busy" });
    await s.select(1);
    expect(s.state.tabError).toBeUndefined();
    expect(s.state.blocks.map((b) => b.id)).toEqual([10]);
  });
  it("a quiet reload that fails keeps what's on screen", async () => {
    const core = fakeCore([NOTES], [block(10, 1)]);
    const s = new DashboardStore(core);
    await s.load();
    core.getError = "storage: busy";
    await s.tabChanged(1);
    expect(s.state).toMatchObject({ phase: "ready", tab: 1 });
    expect(s.state.blocks.map((b) => b.id)).toEqual([10]);
    expect(s.state.tabError).toBeUndefined();
  });
  it("switching tabs is loading with no blocks, so the view shows placeholders, not old blocks", async () => {
    const core = fakeCore([NOTES, ACTIONS], [block(10, 1), block(20, 2)]);
    const s = new DashboardStore(core);
    await s.load();
    const seen: Array<{ phase: string; n: number }> = [];
    s.subscribe(() => seen.push({ phase: s.state.phase, n: s.state.blocks.length }));
    await s.select(2);
    expect(seen).toContainEqual({ phase: "loading", n: 0 });
    expect(s.state.blocks.map((b) => b.id)).toEqual([20]);
  });
  it("a failed host action leaves a notice on its block", async () => {
    const core = fakeCore([NOTES], [block(10, 1)]);
    const s = new DashboardStore(core);
    await s.load();
    s.actionFailed(10, "send");
    expect(s.state.notice).toEqual({ block: 10, kind: "send" });
  });
});

describe("gridSpan", () => {
  it("uses the block's own size, else the catalogue's default for its type", () => {
    expect(gridSpan("text", { body: "x", size: "s" })).toBe("s");
    expect(gridSpan("kanban", {})).toBe("wide");
    expect(gridSpan("timer", {})).toBe("s");
    expect(gridSpan("mystery", {})).toBe("m");
    expect(gridSpan("text", { body: "x", size: "huge" })).toBe("m");
  });
});
