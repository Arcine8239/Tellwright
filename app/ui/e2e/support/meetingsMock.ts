import { expect, type Page } from "@playwright/test";
import { goSection } from "./menu";

// The Meetings tab and the notepad against the Vite dev server, with Tauri's IPC mocked by a small
// in-page fake of the meeting commands. Every call is recorded in window.__calls, and
// window.__emit(event, payload) plays a core event to the page.
export interface MockState {
  meetings: Record<string, unknown>[];
  details: Record<number, Record<string, unknown>>;
}

export const DETAIL_TRANSCRIPT = [
  "# Transcript",
  "[0:05] **Ada Lovelace**: Welcome everyone.",
  "[0:40] **Speaker 2**: Thanks, the budget is fine.",
  "[1:10] **Sam**: Let's ship on Friday.",
].join("\n");

export function baseState(): MockState {
  return {
    meetings: [
      { id: 1, started_at: "2026-11-27T09:00:00Z", ended_at: "2026-11-27T09:30:00Z", platform: "zoom", title: "Monday sync", status: "ready" },
      { id: 3, started_at: "2026-11-29T09:00:00Z", ended_at: "2026-11-29T09:45:00Z", platform: "meet", title: "Budget review", status: "ready" },
      { id: 2, started_at: "2026-11-28T09:00:00Z", ended_at: "2026-11-28T09:20:00Z", platform: null, title: "", status: "ready" },
    ],
    details: {
      3: {
        speakers: [
          { label: "S1", name: "Ada Lovelace", source: "page" },
          { label: "S2", name: "Speaker 2", source: "voice" },
          { label: "mic", name: "Sam", source: "user" },
        ],
        flags: [45_000],
        notes: "1. budget\n2. hiring",
        transcript: DETAIL_TRANSCRIPT,
        summary: "## Budget\n\nThe budget is **fine**.\n\n## Tasks\n\n- Sam: ship (Friday)",
      },
    },
  };
}

export async function mockIpc(page: Page, state: MockState) {
  await page.addInitScript((initial: MockState) => {
    const w = window as unknown as Record<string, any>;
    const state = structuredClone(initial);
    const listeners: { event: string; id: number; eventId: number }[] = [];
    let nextId = 1;
    w.__calls = [] as { cmd: string; args: unknown }[];
    w.__TAURI_OS_PLUGIN_INTERNALS__ = {
      platform: "windows",
      os_type: "windows",
      family: "windows",
      arch: "x86_64",
      eol: "\r\n",
      version: "10.0.26200",
      exe_extension: "exe",
    };
    // Tauri's unlisten calls this before invoking plugin:event|unlisten (React StrictMode listens twice).
    w.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener: (_event: string, eventId: number) => {
        const i = listeners.findIndex((l) => l.eventId === eventId);
        if (i >= 0) listeners.splice(i, 1);
      },
    };
    w.__emit = (event: string, payload: unknown) => {
      for (const l of listeners) if (l.event === event) w[`_${l.id}`]?.({ event, id: 0, payload });
    };
    const detail = (id: number) => {
      const meeting = state.meetings.find((m: any) => m.id === id);
      if (!meeting) throw "no such meeting";
      return {
        meeting,
        speakers: [],
        flags: [],
        segments: [],
        notes: "",
        transcript: "",
        summary: "",
        dropped_frames: 0,
        capture: "browser",
        capture_app: "Chrome",
        echo_cancelled: true,
        mic_recorded: true,
        call_silent: false,
        ...state.details[id],
      };
    };
    w.__TAURI_INTERNALS__ = {
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { windowLabel: "main", label: "main" },
      },
      transformCallback: (cb: unknown) => {
        const id = nextId++;
        w[`_${id}`] = cb;
        return id;
      },
      unregisterCallback: () => {},
      convertFileSrc: (path: string) => path,
      invoke: async (cmd: string, args: any) => {
        w.__calls.push({ cmd, args });
        switch (cmd) {
          case "get_app_settings":
            return { onboarding_completed: true, selected_model: "", bindings: {}, debug_mode: false, post_process_enabled: false };
          case "plugin:event|listen": {
            const eventId = nextId++;
            listeners.push({ event: args.event, id: args.handler, eventId });
            return eventId;
          }
          case "plugin:event|unlisten": {
            const i = listeners.findIndex((l) => l.eventId === args.eventId);
            if (i >= 0) listeners.splice(i, 1);
            return null;
          }
          case "meeting_list":
            return state.meetings;
          case "meeting_get":
            return detail(args.id);
          // Like the core: start and stop also send the `meeting` event (after the reply).
          case "meeting_start": {
            const id = 10;
            state.meetings.push({ id, started_at: new Date().toISOString(), ended_at: null, platform: null, title: "", status: "recording" });
            setTimeout(() => w.__emit("meeting", { type: "Started", id }));
            return id;
          }
          case "meeting_stop": {
            const live = state.meetings.find((m: any) => m.status === "recording") as any;
            live.ended_at = new Date().toISOString();
            live.status = "processing";
            setTimeout(() => w.__emit("meeting", { type: "Stopped", id: live.id }));
            return live.id;
          }
          case "meeting_flag":
          case "meeting_notes_save":
          case "meeting_notes_set":
          case "meeting_summary_retry":
          case "meeting_rename":
          case "meeting_user_name_set":
          case "meeting_keep_audio_set":
            return null;
          case "meeting_speaker_rename": {
            const s = (state.details[args.meeting].speakers as any[]).find((x) => x.label === args.label);
            s.name = args.name;
            s.source = "rename";
            return null;
          }
          case "meeting_user_name_get":
            return "Sam";
          case "meeting_keep_audio_get":
            return false;
          case "meeting_pairing_get":
            return { port: 47821, token: "pair-7f3a" };
          case "meeting_extension_get":
            return "Off";
          case "meeting_extension_set":
            return null;
          // d191: General reads both places of the old dictation history; the core always answers.
          case "old_history_get": {
            const none = { history_files: 0, history_bytes: 0, recordings: 0, recording_bytes: 0 };
            return { current: none, earlier: { ...none } };
          }
          default:
            return [];
        }
      },
    };
  }, state);
}

export const calls = (page: Page, cmd: string) =>
  page.evaluate((c) => (window as any).__calls.filter((x: any) => x.cmd === c).map((x: any) => x.args), cmd);

/** The Meetings tab, then one meeting's page: the newest, or the row that says `title`. */
export async function openMeeting(page: Page, title?: string | RegExp) {
  await openMeetings(page);
  const rows = page.getByRole("navigation", { name: "Your meetings" }).getByRole("button");
  await (title ? rows.filter({ hasText: title }) : rows).first().click();
}

export async function openMeetings(page: Page) {
  await page.goto("/");
  await goSection(page, "Meetings");
  await expect(page.getByTestId("route-meetings")).toBeVisible();
}
