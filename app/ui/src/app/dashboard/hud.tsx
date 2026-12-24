// The pinned-HUD window ("hud" in tauri.conf.json): every pinned block, compact, over any app.
// It follows the core's TabChanged events and hides itself when nothing is pinned.
import { useCallback, useEffect, useMemo, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { BlockRow, DashboardOp } from "@/bindings";
import { events } from "@/bindings";
import { loadPinned, mergePatchOf, type NoticeKind } from "./store";
import { HudView, type DashboardHandlers } from "./view";
import { coreApi, hostActions, refreshBlock, retryJob } from "./host";
import "./hud.css";

export function HudRoute() {
  const [blocks, setBlocks] = useState<BlockRow[] | null>(null);
  // A failed read or action: one compact line with Try again, instead of a silently hidden window.
  const [problem, setProblem] = useState<NoticeKind | "hud" | undefined>();
  const reload = useCallback(
    () =>
      loadPinned(coreApi).then(({ blocks, failed }) => {
        setBlocks(blocks);
        setProblem(failed ? "hud" : undefined);
      }),
    [],
  );

  useEffect(() => {
    void reload();
    const unlisten = events.agent.listen(({ payload }) => {
      if (payload.type === "TabChanged") void reload();
    });
    return () => void unlisten.then((f) => f()).catch(() => {});
  }, [reload]);

  useEffect(() => {
    if (blocks && blocks.length === 0 && !problem) void getCurrentWindow().hide().catch(() => {});
  }, [blocks, problem]);

  const h: DashboardHandlers = useMemo(
    () => ({
      select: () => {},
      retry: () => void reload(),
      // A tick or a timer start in the HUD is the user's edit, like on the dashboard.
      // The updater applies to the latest fields this window has (complib's contract).
      edit: (id, update) => {
        const blk = blocks?.find((b) => b.id === id);
        const latest = (blk?.fields ?? {}) as Record<string, unknown>;
        // Compare-and-swap: a stale write is refused by the core and the HUD reloads.
        const base_version = blk?.version;
        const fields = mergePatchOf(latest, update(latest)) as BlockRow["fields"];
        void coreApi
          .apply({ op: "update_block", block_id: id, fields, base_version })
          .then((r) => reload().then(() => r.status === "error" && setProblem("save")))
          .catch(() => setProblem("save"));
      },
      refresh: (id) => refreshBlock(id),
      retryJob: (id, jobId) => retryJob(id, jobId),
      setPinned: (id, pinned) =>
        void coreApi
          .apply({ op: "pin_block", block_id: id, pinned })
          .then((r) => reload().then(() => r.status === "error" && setProblem("pin")))
          .catch(() => setProblem("pin")),
      failed: (_id, kind) => setProblem(kind),
      remove: () => {},
      dismiss: () => {},
      openAgent: () => {},
      actions: hostActions,
    }),
    [reload, blocks],
  );

  return <HudView blocks={blocks ?? []} h={h} problem={problem} onRetry={() => void reload()} />;
}
