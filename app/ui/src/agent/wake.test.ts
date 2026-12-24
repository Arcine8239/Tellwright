// t6-30 (decision 66, G16): scheduled jobs run with work mode off. The missed-run notice reads
// AgentJobs.missed; several misses of the same job collapse into one.
import { describe, expect, test } from "vitest";
import { missedWhen, readMissed, runsLineKey } from "./wake";

describe("readMissed", () => {
  test("no missed list, or not a list, is no notices", () => {
    expect(readMissed({ schedules: [], jobs: [] })).toEqual([]);
    expect(readMissed({ missed: null })).toEqual([]);
    expect(readMissed(null)).toEqual([]);
  });

  test("one notice per job: the newest miss wins, oldest job first", () => {
    expect(
      readMissed({
        missed: [
          { schedule_id: 8, text: "Check my timetable", due_at: "2026-12-01T06:30:00Z" },
          { schedule_id: 7, text: "Stretch break", due_at: "2026-12-01T05:00:00Z" },
          { schedule_id: 7, text: "Stretch break", due_at: "2026-12-01T06:00:00Z" },
        ],
      }),
    ).toEqual([
      { id: 7, text: "Stretch break", dueAt: "2026-12-01T06:00:00Z" },
      { id: 8, text: "Check my timetable", dueAt: "2026-12-01T06:30:00Z" },
    ]);
  });

  test("rows without a numeric id or a readable time are left out", () => {
    expect(
      readMissed({
        missed: [
          { schedule_id: "7", text: "x", due_at: "2026-12-01T06:00:00Z" },
          { schedule_id: 9, text: "y", due_at: "not a time" },
          { schedule_id: 10, text: "z", due_at: "2026-12-01T06:00:00Z" },
        ],
      }),
    ).toEqual([{ id: 10, text: "z", dueAt: "2026-12-01T06:00:00Z" }]);
  });

  // Agent AI's MissedRow.reason: why the run was missed, when the core knows.
  test("a known reason comes along; an unknown or absent one doesn't", () => {
    const at = "2026-12-01T06:00:00Z";
    expect(readMissed({ missed: [{ schedule_id: 1, text: "a", due_at: at, reason: "work_mode_off" }] })[0].reason).toBe("work_mode_off");
    expect(readMissed({ missed: [{ schedule_id: 1, text: "a", due_at: at, reason: "whisper_closed" }] })[0].reason).toBe("whisper_closed");
    expect(readMissed({ missed: [{ schedule_id: 1, text: "a", due_at: at, reason: "power_cut" }] })[0]).not.toHaveProperty("reason");
    expect(readMissed({ missed: [{ schedule_id: 1, text: "a", due_at: at }] })[0]).not.toHaveProperty("reason");
  });

  test("hidden characters in a job's text are removed", () => {
    expect(readMissed({ missed: [{ schedule_id: 1, text: "Stre\u202Etch", due_at: "2026-12-01T06:00:00Z" }] })[0].text).toBe(
      "Stretch",
    );
  });
});

describe("runsLineKey", () => {
  test("says jobs run with work mode off only when the setting is known to be on (vc-t6-30fe-L1)", () => {
    expect(runsLineKey(true)).toBe("agent.wake.runsWhileOpen");
    expect(runsLineKey(false)).toBe("agent.wake.runsOnlyInWorkMode");
    // Unknown (no core answer): the conservative line, never a promise.
    expect(runsLineKey(null)).toBe("agent.wake.runsOnlyInWorkMode");
  });
});

describe("missedWhen (vc-t6-30fe-L2)", () => {
  const now = new Date(2026, 11, 1, 9, 30);
  const time = (d: Date) => new Intl.DateTimeFormat("en-US", { hour: "numeric", minute: "2-digit" }).format(d);
  const day = (d: Date) =>
    new Intl.DateTimeFormat("en-US", { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).format(d);

  test("a miss today shows its time only", () => {
    const d = new Date(2026, 11, 1, 7, 0);
    expect(missedWhen(d.toISOString(), now, "en-US")).toBe(time(d));
  });

  test("a miss before today shows its day too", () => {
    const d = new Date(2026, 10, 30, 7, 0);
    expect(missedWhen(d.toISOString(), now, "en-US")).toBe(day(d));
    expect(missedWhen(d.toISOString(), now, "en-US")).toContain("Nov");
  });
});
