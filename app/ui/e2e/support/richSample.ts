// The rest of the shared rich sample set (look review 1, item 13): 25 words, 6 styles, 5 agent chats
// with tables and an approval, and a full dashboard. The meetings are in richMeetings.ts. Made up;
// nothing here is from a real person, message or account.
import type { Page } from "@playwright/test";
import catalogue from "../../src/blocks/catalogue.json" with { type: "json" };
import { AGENT } from "./designFixtures";
import type { Responses } from "./tauri";

/* ---- 25 words ------------------------------------------------------------------------------- */

export const word = (over: Record<string, unknown>) => ({
  id: 1,
  text: "Oriven",
  heard: [] as string[],
  pending: [] as string[],
  off: [] as string[],
  kind: "replacement",
  source: "manual",
  state: "active",
  pinned: false,
  hits: 0,
  created: "2026-11-28T10:00:00Z",
  last_used: null as string | null,
  ...over,
});

type W = [text: string, heard: string[], over?: Record<string, unknown>];
const used = (hits: number, day: number) => ({ hits, last_used: `2026-12-${String(day).padStart(2, "0")}T09:00:00Z` });
const LEARNED = { source: "draft" };
const REVIEW = { source: "draft", state: "suggested" };

const WORD_ROWS: W[] = [
  ["Oriven", ["Orivan", "Arriven", "O rivin"], { ...LEARNED, ...used(14, 23), pending: ["O rivin"] }],
  ["Tauri", ["Tori", "Torai"], { pinned: true, ...used(6, 22) }],
  ["sherpa-onnx", ["sherpa on x", "sherpa onyx", "shirpa onnx"], { source: "import", ...used(1, 14) }],
  ["Whisper Flow", ["wisper flow"], used(2, 23)],
  ["Kubernetes", ["cooper netties", "kuber netes"], { ...LEARNED, ...used(9, 21) }],
  ["PostgreSQL", ["post gres cue ell"], used(4, 20)],
  ["Gemma", ["Jemma"], { ...LEARNED, ...used(3, 19) }],
  ["llama.cpp", ["lama see plus plus", "llama c p p"], used(5, 18)],
  ["Ms Lee", ["miss lee", "misley"], { pinned: true, ...used(11, 24) }],
  ["Northwind", ["north wind"], used(8, 17)],
  ["OAuth", ["oh auth", "O auth"], { ...LEARNED, ...used(2, 16) }],
  ["idempotency key", ["item potency key"], used(3, 15)],
  ["retrospective", ["retro spective"], LEARNED],
  ["Figma", ["fig ma"], used(7, 22)],
  ["SQLite", ["sequel light", "S Q light"], used(12, 23)],
  ["DPAPI", ["D papi"], LEARNED],
  ["Route 66", ["root sixty six"], used(1, 12)],
  ["the Friday launch review with the regional finance leads", ["the friday lunch review"], used(1, 11)],
  ["Ångström", ["angstrom"], { source: "import" }],
  ["مشروع النور", ["mashroo al noor"], { source: "import" }],
  ["Wispr", ["whisper", "wisp her"], { ...REVIEW, pending: ["whisper", "wisp her"] }],
  ["Anthropic", ["an tropic"], REVIEW],
  ["Playwright", ["play right"], REVIEW],
  ["okay", [], { ...LEARNED, state: "removed" }],
  ["basically", [], { ...LEARNED, state: "removed" }],
];
export const RICH_WORDS = WORD_ROWS.map(([text, heard, over], i) => word({ id: i + 1, text, heard, ...over }));

/* ---- 6 styles ------------------------------------------------------------------------------- */

export const RICH_STYLES = ["basic", "email", "chill message", "work chat", "meeting notes", "code review"];
export const RICH_RULESHEET = [
  "- Open with Dear and the person's title and family name.",
  "- One idea per paragraph, three short paragraphs at most.",
  "- Ask for one thing, and say by when.",
  "- No exclamation marks.",
  "- Sign off with Thanks, then Oriven.",
  "",
].join("\n");
export const RICH_COMMENTS = [
  { id: 1, text: "Shorter. One ask per email.", draft: "Dear Alex, I wanted to reach out about a number of things that have come up this week…" },
  { id: 2, text: "Don't say 'I hope this finds you well'.", draft: "Dear Ms Lee, I hope this finds you well. Could we move Friday's meeting?" },
  { id: 3, text: "Put the date in the first line.", draft: "Dear Mr Okafor, about the site visit we discussed…" },
];
export const RICH_MODE_TABLE = [
  { exe: "discord.exe", title_contains: "", mode: "chill message", priority: 1 },
  { exe: "chrome.exe", title_contains: "gmail", mode: "email", priority: 2 },
  { exe: "slack.exe", title_contains: "", mode: "work chat", priority: 3 },
  { exe: "onenote.exe", title_contains: "agenda", mode: "meeting notes", priority: 4 },
  { exe: "code.exe", title_contains: "pull request", mode: "code review", priority: 5 },
];

/* ---- 5 agent chats, with tables and an approval --------------------------------------------- */

const at = (min: number) => new Date(Date.now() - min * 60_000).toISOString();
const chatStep = (seq: number, over: Record<string, unknown>) => ({
  seq, at: at(20 - seq), kind: "tool", model: null, title: "Step", input: null, result_summary: null,
  result_full: null, thinking: null, status: "ok", duration_ms: 900, input_tokens: 1200, output_tokens: 180, cost_usd: 0.002,
  decided: null, answered_by: null, answered_at: null, request_id: null, ...over,
});
const answer = (seq: number, text: string) => chatStep(seq, { kind: "answer", title: "Answer", result_full: text });
const thread = (id: string, title: string, min: number, messages: number, over: Record<string, unknown> = {}) => ({
  id, title, created_at: at(min + 30), updated_at: at(min), busy: false, waiting: false, messages, ...over,
});
const message = (job: string, text: string, min: number, status = "done") => ({ job, text, status, created_at: at(min), headline: null });

export const RICH_THREADS = [
  thread("t1", "Monitor prices", 2, 2, { busy: true, waiting: true }),
  thread("t2", "Standing desks for 2027", 70, 1),
  thread("t3", "Saturday bus times", 200, 1),
  thread("t4", "Unread club emails", 1500, 1),
  thread("t5", "Which room is free on Thursday afternoon for the whole project group", 3000, 1),
];
const MESSAGES: Record<string, ReturnType<typeof message>[]> = {
  t1: [message("c1", "Compare these three monitors.", 9), message("c2", "Email that table to Sam.", 3, "waiting")],
  t2: [message("c3", "Find standing desks on sale before March.", 72)],
  t3: [message("c4", "When is the next route 66 on Saturday morning?", 201)],
  t4: [message("c5", "Summarise my unread club emails.", 1501)],
  t5: [message("c6", "Is any meeting room free on Thursday afternoon?", 3001)],
};
export const RICH_STEPS: Record<string, unknown[]> = {
  c1: [
    chatStep(1, { title: "Opened three product pages" }),
    chatStep(2, { title: "Read prices, sizes and refresh rates", result_summary: "3 pages read" }),
    answer(3, "The 27 inch one is the best value.\n\n| Monitor | Size | Refresh | Price |\n|---|---|---|---|\n| Dell S2725DS | 27 in | 100 Hz | $289 |\n| LG 27UP600 | 27 in | 60 Hz | $319 |\n| AOC Q24G4 | 24 in | 180 Hz | $249 |\n\nPrices were read today and can change."),
  ],
  c2: [
    chatStep(1, { title: "Opened Gmail" }),
    chatStep(2, { title: "Wrote the email to Sam" }),
    chatStep(3, { kind: "approval", title: 'Wants to: Click "Send" in Gmail', status: "waiting", duration_ms: null, request_id: "r1" }),
  ],
  c3: [answer(1, "Three sales end before March.\n\n| Desk | Price | Sale ends |\n|---|---|---|\n| Bamboo, 140 cm | $449 | 15 January |\n| Steel frame, 120 cm | $329 | 2 February |\n| Corner, 160 cm | $599 | 28 February |")],
  c4: [answer(1, "Route 66 leaves at 8:12 and 8:42 from the stop on Main St.")],
  c5: [answer(1, "Four emails:\n\n- **Ms Lee** moved Friday's meeting to 2 pm.\n- **The hall** confirmed Monday's booking.\n- **Rosters** published the new dates.\n- **Sport** needs the consent form back.")],
  c6: [answer(1, "Room 3.14 is free from 2 pm to 5 pm.\n\n| Room | Seats | Free |\n|---|---|---|\n| 3.14 | 8 | 2–5 pm |\n| 2.02 | 4 | 3–4 pm |")],
};
export const RICH_ASK = {
  id: "r1", job: "c2", tool: "mcp__browseros__click", summary: 'Click "Send" in Gmail (email to Sam, with the monitor table)', created_at: at(3), stale: false,
  detail: null, element: null, element_unknown: false, page: null, risky: false, action: "click", code: null, rule: null, save: null,
};

/** Answers a chat and its jobs' steps by id (the mock alone answers per command). Call after mockTauri. */
export async function answerChats(page: Page) {
  await page.addInitScript(
    ({ threads, messages, steps }) => {
      const w = window as unknown as Record<string, any>;
      const invoke = w.__TAURI_INTERNALS__.invoke;
      w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: any = {}) => {
        if (cmd === "agent_thread_get") {
          const found = threads.find((t: any) => t.id === args.thread);
          if (found) return { thread: found, messages: messages[args.thread] };
        }
        if (cmd === "agent_job_steps" && steps[args.job]) return steps[args.job];
        return invoke(cmd, args);
      };
    },
    { threads: RICH_THREADS, messages: MESSAGES, steps: RICH_STEPS },
  );
}

/** What the app's Agent and Dictation pages are mocked with. */
export const RICH: Responses = {
  ...AGENT,
  agent_requests_list: [...(AGENT.agent_requests_list as unknown[]), RICH_ASK],
  agent_threads_list: RICH_THREADS,
  list_modes: RICH_STYLES,
  get_comments: RICH_COMMENTS,
  get_rulesheet: RICH_RULESHEET,
  get_mode_table: RICH_MODE_TABLE,
  words_list: RICH_WORDS,
  words_learning_get: { from_drafts: true, after_paste: null },
};

/* ---- A full dashboard ----------------------------------------------------------------------- */

export type Row = { id: number; tab: number; block_type: string; fields: unknown; pinned: boolean; origin: "agent" | "user"; user_edited: boolean };
export const row = (id: number, tab: number, block_type: string, fields: unknown, extra: Partial<Row> = {}): Row => ({
  id, tab, block_type, fields, pinned: false, origin: "agent", user_edited: false, ...extra,
});
export const RICH_TABS = [
  { id: 1, name: "Today", position: 0 },
  { id: 2, name: "Every block", position: 1 },
  { id: 3, name: "Garden", position: 2 },
  { id: 4, name: "Money", position: 3 },
];
export const RICH_TODAY = [
  row(10, 1, "notes_table", { title: "Running notes", columns: ["Note", "When"], rows: [["Call the bank about the card", "Mon"], ["Book the dentist", "Tue"], ["Send Sam the draft", "Wed"], ["Return the hedge trimmer", "Thu"], ["Pay the delivery fee", "Fri"]] }),
  row(11, 1, "timer", { label: "Tea", seconds: 600, started_at: new Date(Date.now() - 65_000).toISOString() }, { pinned: true }),
  row(12, 1, "list", { title: "Shopping", items: ["Eggs", "Oat milk", "Coffee beans", "Rice", "Washing powder"] }),
];
const EXAMPLES = catalogue.blocks as { type: string; example: unknown }[];
export const RICH_BLOCKS: Row[] = [
  ...RICH_TODAY,
  // Today also gets a spread of the catalogue, so the first screen is a full one.
  ...EXAMPLES.filter((_, i) => i % 9 === 0).map((b, i) => row(20 + i, 1, b.type, b.example)),
  ...EXAMPLES.map((b, i) => row(100 + i, 2, b.type, b.example)),
  ...EXAMPLES.filter((_, i) => i % 7 === 3).map((b, i) => row(300 + i, 3, b.type, b.example)),
  ...EXAMPLES.filter((_, i) => i % 11 === 5).map((b, i) => row(400 + i, 4, b.type, b.example)),
];
export const RICH_BOARD = { tabs: RICH_TABS, blocks: RICH_BLOCKS };
