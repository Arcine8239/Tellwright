// t6-27 G13 (HIGH; live: the agent "can add scheduled jobs but can't list or cancel them"):
// list_schedules is a free read; cancel_schedule waits for the user's yes, worded
// 'Cancel the repeating job "<what>" (<when>)'. G15: a page script's request says it is one and
// carries its code. Stub API, fake BrowserOS, scripted core.
import { afterEach, describe, expect, it } from "vitest";
import { WHISPER_TOOLS } from "../src/tools.ts";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { kind, newCtx, summarize } from "../src/gate.ts";
import { describeEvery } from "../src/schedule.ts";
import { systemPrompt } from "../src/prompt.ts";
import { start, world, isType, type Msg, type Sidecar, type World } from "./harness.ts";
import { toolUse } from "./stub-anthropic.ts";

const W = (t: string) => `mcp__whisper__${t}`;
const SCHEDULES = [{ id: 3, text: "stretch", every: "30m", next_run: "2026-12-01T10:30:00+00:00" }];

describe("the agent's repeating-job tools", () => {
  it("list_schedules is free; cancel_schedule asks", async () => {
    expect(WHISPER_TOOLS).toEqual(expect.arrayContaining(["list_schedules", "cancel_schedule"]));
    const ctx = newCtx("stop my stretch reminder", []);
    const none = async () => undefined;
    expect(await kind(W("list_schedules"), {}, ctx, none)).toBe("free");
    expect(await kind(W("cancel_schedule"), { id: 3 }, ctx, none)).toBe("ask");
  });
  it.each([
    ["30m", "every 30 minutes"],
    ["1h", "every hour"],
    ["2h", "every 2 hours"],
    ["1d", "every day"],
    ["1w", "every week"],
    ["daily@07:00", "every day at 07:00"],
    ["weekdays@07:00", "weekdays at 07:00"],
    ["weekends@09:30", "weekends at 09:30"],
    ["mon,wed,fri@18:00", "Mon, Wed, Fri at 18:00"],
  ])("%s reads %j", (every, words) => {
    expect(describeEvery(every)).toBe(words);
  });
  it("the prompt names both tools", () => {
    const p = systemPrompt([]);
    expect(p).toContain("list_schedules");
    expect(p).toContain("cancel_schedule");
  });
});

describe("requests", () => {
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done.catch(() => {});
    await w?.close();
    sc = undefined;
    w = undefined;
  });

  it("cancelling a repeating job asks in plain words", async () => {
    w = await world([toolUse(W("cancel_schedule"), { id: 3 })]);
    sc = start({
      env: w.env,
      dataDir: w.dataDir,
      core: { tool: (m: Msg) => (m.tool === "list_schedules" ? { ok: true, data: SCHEDULES } : { ok: true }) },
    });
    sc.send({ type: "job", id: "j1", text: "stop my stretch reminder", shortcuts: [] });
    const req = await sc.waitFor(isType("approval_request"));
    expect(req.summary).toBe('Cancel the repeating job "stretch" (every 30 minutes)');
  }, 60_000);

  // vb-hunt-a-M2: Stop all (a cancel) while the ask is still being prepared: no ask goes out, so the
  // stopped job can't come back waiting with it shown; the job just ends.
  it("a job cancelled while its ask is prepared never asks", async () => {
    w = await world([toolUse(W("cancel_schedule"), { id: 3 })]);
    sc = start({
      env: w.env,
      dataDir: w.dataDir,
      core: {
        tool: (m: Msg) => {
          if (m.tool !== "list_schedules") return { ok: true };
          // The cancel reaches the sidecar while it looks the repeating job up for the ask's words.
          sc!.send({ type: "cancel", id: "j1" });
          return { ok: true, data: SCHEDULES };
        },
      },
    });
    sc.send({ type: "job", id: "j1", text: "stop my stretch reminder", shortcuts: [] });
    const done = await sc.waitFor(isType("done"));
    expect(done.result).toBe("Cancelled.");
    expect(sc.lines.filter((m) => m.type === "tool_call" && m.tool === "list_schedules")).toHaveLength(1);
    expect(sc.lines.filter((m) => m.type === "approval_request")).toEqual([]);
  }, 60_000);

  it("a page script says it is one, with its code, and is risky", async () => {
    w = await world([toolUse("mcp__browseros__evaluate_script", { page: 1, expression: "document.querySelector('#send').click()" })]);
    w.fb.page.snapshot = '[1] RootWebArea "Mail"';
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ type: "job", id: "j1", text: "tidy the page", shortcuts: [] });
    const req = await sc.waitFor(isType("approval_request"));
    expect(req.action).toBe("script");
    expect(req.code).toBe("document.querySelector('#send').click()");
    expect(req.element).toBeUndefined();
    expect(req.risky).toBe(true);
    expect(req.summary).toContain("Run a script on");
  }, 60_000);
});

// t6-30 (decision 66, item 5): the yes for a new repeating job says what and when in plain words; the
// Agent page adds when it runs under it (not repeated here), and the core's result carries the note
// that the agent passes on.
describe("scheduling a repeating job", () => {
  it("asks in plain words, without the page's note", () => {
    const s = summarize(W("schedule_job"), { text: "stretch", every: "weekdays@07:00" });
    expect(s).toBe('Schedule the repeating job "stretch" (weekdays at 07:00)');
    expect(s).not.toContain("Runs while Tellwright is open");
  });
  it("the core's result carries the note", () => {
    const core = readFileSync(fileURLToPath(new URL("../../../core/src/agent/tools.rs", import.meta.url)), "utf8");
    expect(core).toContain(
      `pub const SCHEDULE_NOTE: &str = "Runs while Tellwright is open (even with work mode off). If Tellwright is closed or the PC is asleep, you'll get a notice to run it.";`,
    );
    expect(core).toContain('"note": SCHEDULE_NOTE');
  });
  it("the prompt passes the note on", () => {
    expect(systemPrompt([])).toContain("When `schedule_job` saves a job, tell the user its `note` as it is.");
  });
});
