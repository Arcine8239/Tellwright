// The wire format of one reader event. Mirrors `ReaderEvent` in app/core/src/ipc/meeting.rs
// (serde: `kind` is tagged by `type`). `t_ms` is Unix milliseconds.

export type Platform = "meet" | "zoom";

export type ReaderKind =
  | { type: "Participants"; names: string[] }
  | { type: "Speaking"; name: string }
  | { type: "Caption"; name: string; text: string }
  // Heartbeat and change signal: "lost" means the page markup no longer matches the selector table
  // (Meet or Zoom changed, or the call ended), so core falls back to remembered voices.
  | { type: "Status"; readers: "ok" | "lost"; reason: string };

export interface ReaderEvent {
  t_ms: number;
  platform: Platform;
  kind: ReaderKind;
  /** The browser tab the event came from, added by the service worker: one tab is one call. */
  tab?: number;
}

export interface Pairing {
  port: number;
  token: string;
}
