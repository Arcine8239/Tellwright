// t6-26 G9 (live A6): the agent said there were "no photosynthesis flashcards" because it only
// looked at note files; they were a table on the Dashboard's Notes tab. search_dashboard finds
// Dashboard blocks by their words, reading only.
import { afterEach, describe, expect, it } from "vitest";
import { searchBlocks } from "../src/dashboard-search.ts";
import { WHISPER_TOOLS } from "../src/tools.ts";
import { kind, newCtx } from "../src/gate.ts";
import { systemPrompt } from "../src/prompt.ts";
import { start, world, isType, type Sidecar, type World } from "./harness.ts";
import { text, toolUse } from "./stub-anthropic.ts";

const FLASHCARDS = {
  id: 7,
  tab: 1,
  block_type: "table",
  origin: "agent" as const,
  user_edited: false,
  fields: { title: "Photosynthesis flashcards", columns: ["Question", "Answer"], rows: [{ Question: "What makes glucose?", Answer: "Chloroplasts" }] },
};
const TIMER = { id: 8, tab: 2, block_type: "timer", origin: "agent" as const, user_edited: false, fields: { label: "Garden", seconds: 1500 } };
const TABS = [
  { id: 1, name: "Notes", blocks: [FLASHCARDS] },
  { id: 2, name: "Actions", blocks: [TIMER] },
];

describe("searching the Dashboard", () => {
  it("finds a block by any of its words, any case, with where it is", () => {
    const r = searchBlocks(TABS, "PHOTOSYNTHESIS");
    expect(r.matches).toEqual([
      expect.objectContaining({ tab: "Notes", tab_id: 1, block_id: 7, block_type: "table", title: "Photosynthesis flashcards" }),
    ]);
    expect(r.matches[0].snippet).toMatch(/photosynthesis/i);
  });
  it("every word must be there, in any field", () => {
    expect(searchBlocks(TABS, "glucose chloroplasts").matches.map((m) => m.block_id)).toEqual([7]);
    expect(searchBlocks(TABS, "glucose timer").matches).toEqual([]);
  });
  it("an empty query lists every block", () => {
    expect(searchBlocks(TABS, "").matches.map((m) => m.block_id)).toEqual([7, 8]);
  });
  it("is a free read", async () => {
    expect(WHISPER_TOOLS).toContain("search_dashboard");
    expect(await kind("mcp__whisper__search_dashboard", { query: "x" }, newCtx("find my notes", []), async () => undefined)).toBe("free");
  });
  it("the prompt says notes are note files and the Dashboard", () => {
    const p = systemPrompt([]);
    expect(p).toMatch(/"notes"[^.]*both/i);
    expect(p).toContain("search_dashboard");
  });
});

describe("a job finds Dashboard notes", () => {
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done.catch(() => {});
    await w?.close();
    sc = undefined;
    w = undefined;
  });

  it("search_dashboard reaches the table on the Notes tab", async () => {
    w = await world([toolUse("mcp__whisper__search_dashboard", { query: "photosynthesis" }), text("Found them.")]);
    sc = start({ env: w.env, dataDir: w.dataDir, core: { tabs: [{ id: 1, name: "Notes" }, { id: 2, name: "Actions" }], blocks: [FLASHCARDS, TIMER] } });
    sc.send({ type: "job", id: "j1", text: "quiz me on my photosynthesis flashcards", shortcuts: [] });
    await sc.waitFor(isType("done"));
    const seen = JSON.stringify(w.stub.turns.at(-1)?.messages);
    expect(seen).toContain("Photosynthesis flashcards");
    expect(seen).toContain("Notes");
    expect(sc.lines.filter((m) => m.type === "approval_request")).toEqual([]);
  }, 60_000);
});
