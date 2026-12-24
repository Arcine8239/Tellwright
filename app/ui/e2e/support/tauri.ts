import type { Page } from "@playwright/test";

/** A canned answer per command; `{ __error: "..." }` makes the command fail with that text. */
export type Responses = Record<string, unknown>;

export type Call = { cmd: string; args: Record<string, unknown> };

/**
 * Mocks Tauri's IPC for a page: commands answer from `responses` (else an empty list), every call
 * is recorded, and `emit(page, event, payload)` fires an event at the page's listeners.
 */
export async function mockTauri(
  page: Page,
  responses: Responses = {},
  label = "main",
): Promise<void> {
  await page.addInitScript(
    ({ responses, label }) => {
      const w = window as unknown as Record<string, any>;
      const TAKEN = "__mock_take_main_section_taken";
      let nextId = 1;
      const listeners: Record<string, number[]> = {};
      w.__mock = { responses, calls: [] as unknown[], listeners };
      // eventId → handler, so an unlisten takes its listener away as the core does.
      const byEventId: Record<number, number> = {};
      w.__TAURI_OS_PLUGIN_INTERNALS__ = {
        platform: "windows",
        os_type: "windows",
        family: "windows",
        arch: "x86_64",
        eol: "\r\n",
        version: "10.0.26200",
        exe_extension: "exe",
      };
      w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
      w.__TAURI_INTERNALS__ = {
        metadata: {
          currentWindow: { label },
          currentWebview: { windowLabel: label, label },
        },
        transformCallback: (cb: unknown) => {
          const id = nextId++;
          w[`_${id}`] = cb;
          return id;
        },
        unregisterCallback: (id: number) => {
          delete w[`_${id}`];
        },
        convertFileSrc: (path: string) => path,
        invoke: async (cmd: string, args: Record<string, any> = {}) => {
          w.__mock.calls.push({ cmd, args: JSON.parse(JSON.stringify(args)) });
          if (cmd === "plugin:event|listen") {
            (listeners[args.event] ??= []).push(args.handler);
            const eventId = nextId++;
            byEventId[eventId] = args.handler;
            return eventId;
          }
          if (cmd === "plugin:event|unlisten") {
            const handler = byEventId[args.eventId];
            if (handler !== undefined)
              listeners[args.event] = (listeners[args.event] ?? []).filter((h) => h !== handler);
            return null;
          }
          if (cmd === "plugin:event|emit") return null;
          // The core's take consumes the tray's ask: answered once, then null, also after a reload
          // (vb-clapp-L1). respond() for it asks again.
          if (cmd === "take_main_section") {
            if (sessionStorage.getItem(TAKEN)) return null;
            sessionStorage.setItem(TAKEN, "1");
            const r = w.__mock.responses[cmd];
            return r === undefined ? null : structuredClone(r);
          }
          if (cmd in w.__mock.responses) {
            const r = w.__mock.responses[cmd];
            if (r && typeof r === "object" && "__error" in r) throw r.__error;
            return structuredClone(r);
          }
          if (cmd === "get_app_settings") {
            return {
              onboarding_completed: true,
              selected_model: "",
              bindings: {},
              debug_mode: false,
              post_process_enabled: false,
            };
          }
          // The core always answers with every key: its defaults (ipc/settings.rs DEFAULT_KEYBINDS)
          // until the user changes one.
          if (cmd === "get_keybinds") {
            return [
              { action: "dictation", binding: "ctrl+alt+d" },
              { action: "agent", binding: "ctrl+alt+a" },
              { action: "meeting", binding: "ctrl+alt+shift+m" },
              { action: "flag", binding: "ctrl+alt+f" },
            ];
          }
          // d191: General reads both places of the old dictation history; the core always answers.
          if (cmd === "old_history_get") {
            const none = { history_files: 0, history_bytes: 0, recordings: 0, recording_bytes: 0 };
            return { current: none, earlier: { ...none } };
          }
          return [];
        },
      };
      w.__emit = (event: string, payload: unknown) => {
        for (const h of listeners[event] ?? [])
          w[`_${h}`]?.({ event, id: 0, payload });
      };
    },
    { responses, label },
  );
}

export const calls = (page: Page, cmd?: string): Promise<Call[]> =>
  page.evaluate(
    (cmd) =>
      ((window as any).__mock.calls as Call[]).filter(
        (c) => !cmd || c.cmd === cmd,
      ),
    cmd,
  );

export const emit = (page: Page, event: string, payload: unknown) =>
  page.evaluate(([e, p]) => (window as any).__emit(e, p), [event, payload]);

/** Changes a canned answer after the page has loaded. */
export const respond = (page: Page, cmd: string, value: unknown) =>
  page.evaluate(
    ([c, v]) => {
      (window as any).__mock.responses[c as string] = v;
      // A new tray ask is there to take again.
      if (c === "take_main_section")
        sessionStorage.removeItem("__mock_take_main_section_taken");
    },
    [cmd, value],
  );
