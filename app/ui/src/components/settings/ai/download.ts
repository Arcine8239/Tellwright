// The model download's commands and event, with the core's own types. A command that fails throws.
import { commands, events, type ModelSet, type ModelsDownload, type ModelsPlan } from "@/bindings";

export type { ModelSet, ModelsDownload, ModelsPlan };

async function done<T>(call: Promise<{ status: "ok"; data: T } | { status: "error"; error: string }>): Promise<T> {
  const r = await call;
  if (r.status === "error") throw new Error(r.error);
  return r.data;
}

// Every one is async, so a window with no core there gets a failed promise, which the panels catch.
export const downloadApi = {
  plan: async (set: ModelSet) => done(commands.modelsPlan(set)),
  /** Also resumes one that was paused or failed. */
  start: async (set: ModelSet) => done(commands.modelsDownloadStart(set)),
  pause: async () => done(commands.modelsDownloadPause()),
  onChanged: async (f: (d: ModelsDownload) => void) => events.modelsDownload.listen((e) => f(e.payload)),
};
