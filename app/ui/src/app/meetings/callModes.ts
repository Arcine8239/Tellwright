// d264 zoom-5: the call settings' commands, by name until zoom-0's regenerated bindings carry them (one place to
// rename). Operator zoom-0/3: callDetectGet/Set (boolean), callAppsList [{id, display, mode}], callAppModeSet(id, mode). `get` resolves null when this
// core has no call detection at all (the Calls section is then not shown).
import { invoke } from "@tauri-apps/api/core";

export type CallMode = "ask" | "always" | "never";

export interface CallSettingsState {
  /** Detect calls: the core looks for a call app in a call only while this is on. */
  detect: boolean;
  /** Each call app the core knows, with its fixed display name and what happens when its call starts. */
  apps: { id: string; name: string; mode: CallMode }[];
}

const missing = (e: unknown) => /not found|unknown command|no such command|not allowed/i.test(String(e));

export const callSettings = {
  async get(): Promise<CallSettingsState | null> {
    try {
      const detect = (await invoke("call_detect_get")) as boolean;
      // The core lists its call apps (browsers excluded; Zoom today) with their fixed display names and modes.
      const list = (await invoke("call_apps_list")) as { id: string; display: string; mode: CallMode }[];
      return { detect, apps: list.map((a) => ({ id: a.id, name: a.display, mode: a.mode })) };
    } catch (e) {
      if (missing(e)) return null;
      throw e;
    }
  },
  setDetect: (on: boolean) => invoke("call_detect_set", { on }),
  setApp: (id: string, mode: CallMode) => invoke("call_app_mode_set", { id, mode }),
};
