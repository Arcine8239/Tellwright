// The contract between the block library (this folder) and the dashboard host (t8 G3-BLOCKS).

/** "app" = on the dashboard grid; "hud" = pinned as a small floating window. */
export type BlockVariant = "app" | "hud";

/** Side effects a block may ask for. The host wires them to IPC and plugins. */
/**
 * What a host action gives back: a promise of true when it worked and false when it didn't (the host
 * has already told the user why), or nothing from a host that doesn't report (the gallery). A block
 * that shows an outcome ("Sent") waits for true; undefined counts as done.
 */
export type HostResult = void | Promise<boolean>;

export interface BlockHostActions {
  /** Sends a job to the agent (agent_job_send). The agent's approvals still apply. */
  sendJob(text: string): HostResult;
  /** Opens an http(s) URL in the default browser. Blocks never pass anything else. */
  openUrl(url: string): HostResult;
  copyText(text: string): HostResult;
  /** Shows a local file in its folder. Never opens or runs it. */
  revealFile(path: string): HostResult;
  /**
   * The remote picture at an https address, as a data: URL; undefined when it couldn't be loaded. A block
   * calls it only from the user's click (d237): nothing remote loads by itself.
   */
  loadImage?(url: string): Promise<string | undefined>;
  /** Asks the agent to refresh THIS block (the host knows its id). */
  refreshBlock?(): HostResult;
  /** Re-runs a failed job by its id: the core replays that job's original text (#19). */
  retryJob?(jobId: string): HostResult;
}

export interface BlockProps {
  /** block_type as stored. Unknown types render an "unsupported" note, never a crash. */
  type: string;
  /** fields_json as stored. Checked against the catalogue schema before rendering. */
  fields: unknown;
  variant: BlockVariant;
  /**
   * A user edit (tick, move, timer start, form value), as an updater: apply it to the block's LATEST stored
   * fields (not the ones this render had), then send update_block with the result. It is schema-checked and
   * returns its input unchanged when the edit would make the block invalid. Absent = read-only.
   */
  onChange?: (update: (latest: Record<string, unknown>) => Record<string, unknown>) => void;
  actions: BlockHostActions;
  /** Test clock in ms; live blocks use Date.now() when absent. */
  now?: number;
}
