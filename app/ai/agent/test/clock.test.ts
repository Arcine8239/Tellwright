// t6-26 G4: the agent knows the time. A scheduled "add a row with the current time" job read the
// time from the browser, then asked the user. The `now` tool gives the user's local time, IANA zone
// (from the OS) and weekday; each run's system prompt states it too. Fixed clocks and zones here.
import { afterEach, describe, expect, it } from "vitest";
import { localNow, systemTimeZone } from "../src/clock.ts";
import { systemPrompt } from "../src/prompt.ts";
import { WHISPER_TOOLS } from "../src/tools.ts";
import { kind, newCtx } from "../src/gate.ts";
import { start, world, isType, type Sidecar, type World } from "./harness.ts";
import { text, toolUse } from "./stub-anthropic.ts";

// Tuesday 1 December 2026, 05:12:30 in Tokyo (UTC+9, no DST).
const T = Date.parse("2026-11-30T20:12:30Z");

describe("the local time", () => {
  it("in the user's zone, with its weekday and offset", () => {
    expect(localNow(T, "Asia/Tokyo")).toEqual({
      local: "2026-12-01T05:12:30+09:00",
      timezone: "Asia/Tokyo",
      weekday: "Tuesday",
      utc_offset: "+09:00",
      text: "Tuesday 1 December 2026, 05:12 (Asia/Tokyo, UTC+09:00)",
    });
  });
  it("follows the zone's own rules: Santiago is on daylight time in December", () => {
    expect(localNow(T, "America/Santiago").local).toBe("2026-11-30T17:12:30-03:00");
    expect(localNow(T, "UTC").utc_offset).toBe("+00:00");
    expect(localNow(Date.parse("2026-07-01T00:00:00Z"), "America/New_York").local).toBe("2026-06-30T20:00:00-04:00");
  });
  it("the zone comes from the OS", () => {
    expect(systemTimeZone()).toBe(Intl.DateTimeFormat().resolvedOptions().timeZone);
  });
});

describe("the agent is told the time", () => {
  it("the system prompt states it", () => {
    const p = systemPrompt([], localNow(T, "Asia/Tokyo").text);
    expect(p).toContain("It is now Tuesday 1 December 2026, 05:12 (Asia/Tokyo, UTC+09:00).");
    expect(p).toContain("`now`");
  });
  it("`now` is a whisper tool that needs no yes", async () => {
    expect(WHISPER_TOOLS).toContain("now");
    expect(await kind("mcp__whisper__now", {}, newCtx("what time is it?", []), async () => undefined)).toBe("free");
  });
});

describe("a job asks for the time", () => {
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done.catch(() => {});
    await w?.close();
    sc = undefined;
    w = undefined;
  });

  it("gets the user's local time from `now`, and the prompt already has it", async () => {
    w = await world([toolUse("mcp__whisper__now", {}), text("It's 5:12.")]);
    sc = start({ env: w.env, dataDir: w.dataDir, now: () => T, timeZone: "Asia/Tokyo" });
    sc.send({ type: "job", id: "j1", text: "what time is it?", shortcuts: [] });
    await sc.waitFor(isType("done"));
    expect(JSON.stringify(w.stub.turns[0].system)).toContain("05:12 (Asia/Tokyo, UTC+09:00)");
    const result = JSON.stringify(w.stub.turns.at(-1)?.messages);
    expect(result).toContain("2026-12-01T05:12:30+09:00");
    expect(result).toContain("Tuesday");
  }, 60_000);
});
