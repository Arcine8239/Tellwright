import { expect, test } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { INSERTED_VIAS } from "./reducer";
import { events, overlayCommands, type OverlayEvent } from "./events";

// Every OverlayEvent variant in t6.md "Shared interfaces", plus DraftReplace (runtime-2, R-M6). The
// Record type fails `tsc` if the generated bindings add or drop a variant; "| DraftReplace" lets it
// compile both before and after runtime-2's regenerated bindings reach this branch (vf-87).
const PLAN_VARIANTS: Record<OverlayEvent["type"] | "DraftReplace" | "Inserted" | "NoClickNeeded", true> = {
  Show: true,
  Hide: true,
  Mode: true,
  Live: true,
  ContextStart: true,
  Context: true,
  ContextConfirmed: true,
  ContextCancelled: true,
  Loading: true,
  DraftChunk: true,
  DraftDone: true,
  Commenting: true,
  CommentText: true,
  WorkPrompt: true,
  AgentStart: true,
  AgentText: true,
  AgentSent: true,
  // t6-31 (Dict Backend): "Stopped N agent jobs" after the voice agent's Stop all.
  AgentStopped: true,
  // d204 (Agent AI): "Stopping agent jobs…" at Shift+Esc; the count follows as AgentStopped.
  AgentStopping: true,
  Error: true,
  DraftReplace: true,
  Inserted: true,
  NeedsClick: true,
  // t6-vf-183 (Dict Backend): the hook re-armed after a refused foreground.
  NoClickNeeded: true,
  // t10 W5 (Dict Backend t10-3): one per word a draft fix taught.
  Learned: true,
  // d192 (Operator): "Press Esc again to cancel" on a long take, and its end.
  EscPending: true,
  // t6-vf-185 (Operator): the Enter hook is off for this piece, or back.
  Fallback: true,
  // d264 (Operator zoom-3): a detected call's card, the start notice, its failure, and the call ending.
  CallPrompt: true,
  CallStarted: true,
  CallFailed: true,
  CallGone: true,
  // The light edit's time limit: the offer of the words as said, and the edit given up on.
  Offer: true,
  Untidied: true,
};

test("events_match_bindings", () => {
  // d192 added EscPending, t6-vf-185 added Fallback, d264 the four call events and the edit's limit two.
  expect(Object.keys(PLAN_VARIANTS)).toHaveLength(33);
  expect(typeof events.overlay.listen).toBe("function");
  // The interface pack's six, runtime-2's end_comment and use_my_words, and D1-FLOW's overlay_retry and
  // overlay_open_settings (the error card's Try again and Open settings), and t10 W5's
  // accept_draft_edited, start_draft_edit and end_draft_edit; nothing else.
  expect(Object.keys(overlayCommands).sort()).toEqual(
    [
      "acceptDraft",
      "overlayOfferDrawn",
      "acceptDraftEdited",
      "startDraftEdit",
      "endDraftEdit",
      // t6-31: the voice agent overlay's Stop all button.
      "agentOverlayStopAll",
      "acceptPlain",
      "answerWorkPrompt",
      "cancel",
      "endComment",
      "overlayOpenSettings",
      "overlayRetry",
      // d192 (vb-d192-M1): the overlay's own Esc on a plain take, down the hook's path.
      "overlayEsc",
      "startComment",
      "submitComment",
      "useMyWords",
    ].sort(),
  );
  for (const fn of Object.values(overlayCommands)) expect(typeof fn).toBe("function");
});

// vf-133: the reducer reads Inserted.via defensively, so tsc can't see a via it doesn't know. The
// regenerated bindings' InsertedVia union must be exactly the vias the reducer handles. Fails until
// Dict Backend's partly_typed (86016f9) reaches main and main is merged here (the branch's gate).
test("inserted_vias_match_bindings", () => {
  const src = readFileSync(resolve(__dirname, "../../../core/bindings/bindings.ts"), "utf-8");
  // The union can span lines with a doc comment on each member: take everything up to the next
  // export and drop the comments, so a word quoted in a comment is never read as a member.
  const at = src.indexOf("export type InsertedVia =");
  expect(at, "InsertedVia in bindings.ts").toBeGreaterThan(-1);
  const end = src.indexOf("export ", at + 1);
  const body = src.slice(at, end < 0 ? undefined : end).replace(/\/\*[^]*?\*\//g, "");
  const vias = [...body.matchAll(/"([a-z_]+)"/g)].map((m) => m[1]).sort();
  expect(vias).toEqual([...INSERTED_VIAS].sort());
});
