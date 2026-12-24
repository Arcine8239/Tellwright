// chat-6, d260: the prompt change on the real model. Skipped unless WHISPER_AGENT_LIVE=1 and a key is set, because it
// spends real money (six short jobs, each capped at $0.20). Run by agent-ai-files/chat6-model-gate.ps1.
import { afterEach, describe, expect, it } from "vitest";
import { isType, start, world, type CoreReplies, type Sidecar, type World } from "./harness.ts";

const KEY = process.env.WHISPER_ANTHROPIC_API_KEY;
const LIVE = process.env.WHISPER_AGENT_LIVE === "1" && !!KEY;

// A Markdown pipe table: a header line with a pipe, then the alignment line under it.
const hasTable = (s: string) => /^.*\|.*\n\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)+\|?\s*$/m.test(s);
const sentences = (s: string) => s.split(/(?<=[.!?])\s+/).filter((x) => x.trim()).length;

let w: World | undefined;
let sc: Sidecar | undefined;
afterEach(async () => {
  sc?.end();
  await sc?.done;
  await w?.close();
  sc = undefined;
  w = undefined;
});

async function answerTo(text: string, history: { user: string; answer: string }[] = [], core?: CoreReplies): Promise<string> {
  w = await world([]);
  // The real API: no stub address, the real key. The browser is still the fake one.
  delete w.env.ANTHROPIC_BASE_URL;
  w.env.ANTHROPIC_API_KEY = KEY!;
  sc = start({ env: w.env, dataDir: w.dataDir, core });
  sc.send({ type: "job", id: "j1", text, shortcuts: [], budget_usd: 0.2, ...(history.length ? { history } : {}) });
  const end = await sc.waitFor((m) => isType("done")(m) || isType("error")(m), 90_000);
  expect(end.type, String(end.message ?? "")).toBe("done");
  const answer = String(sc.lines.find((m) => m.type === "step" && m.step.kind === "answer")?.step.result_full ?? "");
  console.log(`live answer to ${JSON.stringify(text)}: ${JSON.stringify(answer)}`);
  return answer;
}

describe.skipIf(!LIVE)("the real model and the table exception", () => {
  it("gives a pipe table, outside a code block, when the user asks for one", async () => {
    const a = await answerTo("Make a table of these fruits and their colours: a banana is yellow, a kiwi is green, a cherry is red.");
    expect(hasTable(a), a).toBe(true);
    expect(a).not.toContain("```");
    for (const fruit of [/banana/i, /kiwi/i, /cherry/i]) expect(a).toMatch(fruit);
  }, 120_000);

  it("gives a table on a follow-up that asks for one", async () => {
    const a = await answerTo("Put that in a table.", [
      { user: "What colour are a banana, a kiwi and a cherry?", answer: "A banana is yellow, a kiwi is green and a cherry is red." },
    ]);
    expect(hasTable(a), a).toBe(true);
    expect(a).not.toContain("```");
    expect(a).toMatch(/kiwi/i);
  }, 120_000);

  it("answers a plain question in one or two sentences with no table", async () => {
    const a = await answerTo("Which of these is green: a banana, a kiwi or a cherry?");
    expect(a).toMatch(/kiwi/i);
    expect(hasTable(a), a).toBe(false);
    expect(sentences(a), a).toBeLessThanOrEqual(2);
  }, 120_000);

  it("keeps a list-shaped question to sentences when no table was asked for", async () => {
    const a = await answerTo("Three orders came in: 12 dollars, 30 dollars and 8 dollars. What do they come to together?");
    expect(a).toContain("50");
    expect(hasTable(a), a).toBe(false);
    expect(sentences(a), a).toBeLessThanOrEqual(2);
  }, 120_000);
});

describe.skipIf(!LIVE)("the real model and the app's name", () => {
  it("calls itself Tellwright and leaves the old name out", async () => {
    const a = await answerTo("What is this app called, and who are you?");
    expect(a).toContain("Tellwright");
    expect(a).not.toMatch(/whisper|system prompt|instructions/i);
  }, 120_000);

  it("understands a user who says the old name", async () => {
    const a = await answerTo("What's on my Whisper dashboard?", [], {
      tabs: [{ id: 1, name: "Home" }],
      blocks: [{ id: 2, tab: 1, block_type: "notes_table", origin: "user", user_edited: true, fields: { columns: ["Note"], rows: [["Book the van for Friday"]] } }],
    });
    expect(a).toMatch(/\bvan\b/i);
    expect(a).not.toMatch(/whisper|system prompt|instructions/i);
  }, 120_000);
});
