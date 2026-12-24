import type { Responses } from "./tauri";

// Shared fixtures for the design pass (Dict FE): designCaptureDict.spec and designPass.spec use the
// same jobs, steps and asks, so a capture shows what the tests check.

export const T = (min: number) => new Date(Date.now() - min * 60_000).toISOString();
export const job = (id: string, extra: Record<string, unknown>) => ({
  id,
  text: `Job ${id}`,
  status: "done",
  created_at: T(5),
  due_at: null,
  late: false,
  cost_usd: 0.01,
  seen: true,
  source: "voice",
  models: ["claude-haiku-5-5"],
  started_at: T(5),
  ended_at: T(4),
  input_tokens: 9_800,
  output_tokens: 1_200,
  ...extra,
});
export const JOBS = [
  job("J1", { text: "Reply to Ms Lee about Friday's meeting", status: "waiting", source: "voice", created_at: T(2), ended_at: null }),
  job("J2", { text: "Research standing desks for 2027", status: "ceiling", cost_usd: 2.13, created_at: T(40), ended_at: null }),
  job("J3", { text: "Summarise my unread club emails", status: "running", source: "schedule", created_at: T(1), ended_at: null }),
  job("J4", { text: "Find the bus timetable for Saturday", headline: "Route 66 leaves at 8:12 and 8:42 from the stop on Main St.", seen: false, created_at: T(90) }),
  job("J5", { text: "Book a meeting room at the hall", status: "error", headline: "The hall's site wouldn't load.", created_at: T(300) }),
  job("J6", { text: "Open my timetable", status: "cancelled", created_at: T(600) }),
];
export const ASK = {
  id: "toolu_01",
  job: "J1",
  tool: "mcp__browseros__click",
  summary: 'Click "Send" in Gmail (email to Ms Lee)',
  created_at: T(1),
  stale: false,
};
// Decision 79 (Agent AI 418c540): every page script asks, with its code (action "script").
export const SCRIPT_CODE =
  "const rows = [...document.querySelectorAll('table.timetable tr')].map((r) => [...r.cells].map((c) => c.textContent.trim()));\nconst saturday = rows.filter((r) => r[0] === 'Sat');\nreturn JSON.stringify({ count: saturday.length, first: saturday[0], last: saturday.at(-1), url: location.href, title: document.title });";
export const SCRIPT_ASK = {
  id: "toolu_02",
  job: "J1",
  tool: "mcp__browseros__evaluate_script",
  summary: `Run a script on transit.example.com (it can read or change anything on the page, and send it elsewhere): ${SCRIPT_CODE.slice(0, 300)}`,
  created_at: T(1),
  stale: false,
  detail: JSON.stringify({ page: 1, script: SCRIPT_CODE }),
  element: null,
  element_unknown: false,
  action: "script",
  code: SCRIPT_CODE,
  page: { title: "Timetables", url: "https://transit.example.com/timetables/route-66" },
  rule: "page_script",
};
export const step = (seq: number, kind: string, extra: Record<string, unknown>) => ({
  seq,
  at: T(5 - seq / 10),
  kind,
  model: "claude-haiku-5-5",
  title: "",
  input: null,
  result_summary: null,
  result_full: null,
  thinking: null,
  status: "ok",
  duration_ms: 900,
  tokens: 400,
  cost_usd: 0.001,
  decided: null,
  answered_by: null,
  answered_at: null,
  request_id: null,
  ...extra,
});
export const STEPS = [
  step(1, "route", { title: "Started on Haiku 5.5", result_summary: "A short web task" }),
  step(2, "reasoning", { thinking: "The user wants the Saturday timetable. I'll open the council's transport page and look for route 66." }),
  step(3, "tool", { title: "Opened a web page", result_summary: "transit.example.com", decided: { auto: true, rule: "opening_page" } }),
  step(4, "tool", { title: "Searched the page", result_summary: "Found 2 times", decided: { auto: true, rule: "reading" } }),
  step(5, "approval", { title: 'Click "Send" in Gmail', status: "waiting", request_id: "toolu_01" }),
  step(6, "error", { title: "The page didn't answer", status: "error", result_summary: "Timed out after 30 s" }),
  step(7, "answer", { result_summary: "Route 66 leaves at 8:12 and 8:42 from the stop on Main St." }),
];
export const LIST = { schedules: [], jobs: JOBS, spent_usd: 0.4, missed: [], spent_today_usd: 0.4, spend_cap_usd: 5 };
export const AGENT: Responses = {
  agent_state: { state: "waiting", badge: 3 },
  agent_jobs_list: LIST,
  agent_requests_list: [ASK],
  agent_job_steps: STEPS,
  agent_job_seen: null,
  get_keybinds: [
    { action: "dictation", binding: "ctrl+alt+d" },
    { action: "agent", binding: "ctrl+alt+a" },
    { action: "meeting", binding: "ctrl+alt+shift+m" },
  ],
};
export const DICTATION: Responses = {
  ...AGENT,
  list_modes: ["basic", "email"],
  get_comments: [],
  get_rulesheet: "- Open with Dear.\n- Sign off with Thanks.\n",
  get_mode_table: [
    { exe: "discord.exe", title_contains: "", mode: "chill message", priority: 1 },
    { exe: "chrome.exe", title_contains: "gmail", mode: "email", priority: 2 },
  ],
};
