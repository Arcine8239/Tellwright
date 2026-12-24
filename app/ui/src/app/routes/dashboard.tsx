import { useEffect, useMemo, useSyncExternalStore } from "react";
import { events } from "@/bindings";
import { openPanel } from "@/agent/actions";
import { HomeTop } from "../dashboard/home";
import { DashboardStore } from "../dashboard/store";
import { DashboardView, type DashboardHandlers } from "../dashboard/view";
import { coreApi, hostActions, refreshBlock, retryJob, showHud } from "../dashboard/host";

/** The dashboard tab (t8 G3-BLOCKS): the agent's blocks, by tab, from the core. */
export const DashboardRoute = () => {
  const store = useMemo(() => new DashboardStore(coreApi), []);
  const state = useSyncExternalStore(store.subscribe, () => store.state);

  useEffect(() => {
    void store.load();
    // The core says which tab an op changed (the agent's or the HUD's); refresh just that.
    const unlisten = events.agent.listen(({ payload }) => {
      if (payload.type === "TabChanged") void store.tabChanged(payload.id);
    });
    return () => void unlisten.then((f) => f()).catch(() => {});
  }, [store]);

  const h: DashboardHandlers = useMemo(
    () => ({
      select: (tab) => void store.select(tab),
      retry: () => void store.load(),
      edit: (id, update) => void store.edit(id, update),
      refresh: (id) => refreshBlock(id),
      retryJob: (id, jobId) => retryJob(id, jobId),
      setPinned: (id, on) =>
        void store.setPinned(id, on).then((ok) => {
          if (ok && on) void showHud();
        }),
      remove: (id) => void store.remove(id),
      dismiss: () => store.dismiss(),
      failed: (id, kind) => store.actionFailed(id, kind),
      openAgent: () => void openPanel(),
      actions: hostActions,
    }),
    [store],
  );

  return <DashboardView state={state} h={h} top={<HomeTop />} />;
};
