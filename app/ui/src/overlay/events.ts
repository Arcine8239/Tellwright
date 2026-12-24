// The overlay's IPC contract, generated from app/core/src/ipc/dictation.rs (t6.md "Shared interfaces").
import { ipc } from "@/ipc";
export type { OverlayEvent, Placement, Rect } from "@/bindings";
export { events } from "@/bindings";

/** The overlay's commands: accept_draft, accept_plain, start_comment, submit_comment, cancel, answer_work_prompt. */
export const overlayCommands = ipc.dictation;

/**
 * Emitted by the overlay so the core makes only these areas clickable (D1-WINDOWS click-through).
 * Payload `{ rects: Rect[] }` in physical px relative to the overlay window's client area; `[]` = nothing clickable.
 */
export const OVERLAY_RECTS_EVENT = "overlay-rects";
