// The dashboard's ties to the app: the core's dashboard commands, and what a block may ask the host to do.
import { commands } from "@/bindings";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { invoke } from "@tauri-apps/api/core";
import type { BlockHostActions } from "@/blocks/types";
import type { DashboardApi } from "./store";

export const coreApi: DashboardApi = {
  get: (tab) => commands.agentDashboardGet(tab),
  apply: (op) => commands.agentDashboardApply(op),
};

const report = (what: string) => (e: unknown) => console.warn(`dashboard: ${what} failed`, e);

/** A binding's `{status: "error"}` is a failure too, not only a thrown error. */
const succeeded = (r: unknown) =>
  !(r && typeof r === "object" && "status" in r && (r as { status: unknown }).status === "error");

/**
 * Runs one host action. True when it worked. A failure is logged and returned as false, so the
 * dashboard can tell the user next to the block that asked (view.tsx), never just the console.
 */
export async function attempt(what: string, run: () => Promise<unknown>): Promise<boolean> {
  try {
    const r = await run();
    if (succeeded(r)) return true;
    report(what)((r as { error?: unknown }).error);
    return false;
  } catch (e) {
    report(what)(e);
    return false;
  }
}

export const hostActions: BlockHostActions = {
  // The agent's own approvals still apply to whatever the job does.
  // As a block job: the block holds the text, so it is never taken for words the user typed.
  sendJob: (text) => attempt("send job", () => commands.agentBlockJobSend(text)),
  // Blocks only pass http(s) links; anything else is refused here as well.
  openUrl: (url) =>
    /^https?:\/\//i.test(url) ? attempt("open link", () => openUrl(url)) : Promise.resolve(false),
  copyText: (text) => attempt("copy", () => writeText(text)),
  // Shows the file in its folder; never opens or runs it.
  revealFile: (path) => attempt("show file", () => revealItemInDir(path)),
  // The core fetches it: the webview's CSP allows no remote source (d237).
  loadImage: async (url) => {
    try {
      const r = await commands.blockImageLoad(url);
      if (r.status === "ok") return r.data;
      report("load picture")(r.error);
    } catch (e) {
      report("load picture")(e);
    }
    return undefined;
  },
};

/**
 * Retry on a failed block (decision 19): the core re-runs the job this block failed on, by its id and
 * the block's, never text from the block. The core checks the block names that job and that it failed.
 */
// shortcut: invoke by name until the regenerated bindings (core 19e505f's cargo run) carry agentJobRetry.
export function retryJob(blockId: number, jobId: string): Promise<boolean> {
  return attempt("retry job", () => invoke("agent_job_retry", { blockId, jobId }));
}

/** Asks the agent to fetch a block's data again, naming the block by id (no text taken from the block). */
export function refreshBlock(id: number): Promise<boolean> {
  return attempt("refresh block", () =>
    commands.agentBlockJobSend(`Refresh dashboard block ${id}: fetch its data again and update the block.`),
  );
}

/** Shows the pinned-HUD window (it hides itself when nothing is pinned). */
export async function showHud() {
  try {
    const hud = await WebviewWindow.getByLabel("hud");
    await hud?.show();
  } catch (e) {
    report("show HUD")(e);
  }
}
