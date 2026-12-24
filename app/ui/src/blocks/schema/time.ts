import { z } from "zod/v4";
import { def, fields, Short, Tone, DateOnly, DateTime } from "./common";
import { emptyList } from "./text";

const Clock = z
  .string()
  .regex(/^([01]\d|2[0-3]):[0-5]\d$/)
  .describe("24-hour time, HH:MM");

export const timeBlocks = [
  def({
    type: "timer",
    title: "Timer",
    category: "time",
    summary: "Counts down a duration (e.g. 10 minutes) and chimes at zero.",
    use_when: "'Start a 10 minute timer'. Set started_at to now to start it running.",
    size: "s",
    live: true,
    schema: fields({
      label: Short(60),
      seconds: z.int().min(1).max(86400 * 7).describe("Total duration in seconds."),
      started_at: DateTime.optional().describe("When it was started. Missing = not started."),
      paused_remaining: z
        .int()
        .min(0)
        .optional()
        .describe("Seconds left when paused. Set by the user's pause button."),
    }),
    example: { label: "Pasta", seconds: 600, started_at: "2026-11-29T18:00:00+09:00" },
  }),
  def({
    type: "reminder",
    title: "Reminders",
    category: "time",
    summary: "Things to do at a time; shows only what is due or overdue, plus the next one.",
    use_when: "'Remind me to ...' at a time. Not for a long to-do list (use checklist).",
    size: "s",
    live: true,
    append: "items",
    schema: fields({
      items: z
        .array(
          z.strictObject({
            text: Short(300),
            due: DateTime,
            done: z.boolean().default(false),
          }),
        )
        .max(200),
    }),
    example: {
      items: [
        { text: "Take the bins out", due: "2026-11-29T19:00:00+09:00" },
        { text: "Email Mira", due: "2026-11-30T08:30:00+09:00" },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "stopwatch",
    title: "Stopwatch",
    category: "time",
    summary: "Counts up from zero, with laps.",
    use_when: "Timing how long something takes.",
    size: "s",
    live: true,
    schema: fields({
      label: z.string().max(60).optional(),
      started_at: DateTime.optional().describe("Set while running."),
      elapsed_ms: z.int().min(0).default(0).describe("Time banked before the current run."),
      laps: z.array(z.int().min(0)).max(100).optional().describe("Lap times in ms."),
    }),
    example: { label: "Run", elapsed_ms: 754000, laps: [372000, 382000] },
  }),
  def({
    type: "countdown",
    title: "Countdown",
    category: "time",
    summary: "Days, hours and minutes until a date and time.",
    use_when: "Time left until an event: a launch, a trip, a deadline.",
    size: "s",
    live: true,
    schema: fields({ label: Short(80), target: DateTime }),
    example: { label: "Open studio week", target: "2026-12-08T09:00:00+09:00" },
  }),
  def({
    type: "pomodoro",
    title: "Focus timer",
    category: "time",
    summary: "Focus and break rounds (Pomodoro).",
    use_when: "The user wants to focus in timed rounds with breaks.",
    size: "s",
    live: true,
    schema: fields({
      focus_minutes: z.int().min(1).max(180).default(25),
      break_minutes: z.int().min(1).max(60).default(5),
      rounds: z.int().min(1).max(12).default(4),
      round: z.int().min(1).default(1).describe("Current round, 1-based."),
      phase: z.enum(["focus", "break"]).default("focus"),
      started_at: DateTime.optional().describe("When the current phase started. Missing = paused."),
      paused_remaining: z.int().min(0).max(10800).optional().describe("Seconds left in the phase when paused. Set by the user's pause button."),
    }),
    example: { focus_minutes: 25, break_minutes: 5, rounds: 4, round: 2, phase: "focus" },
  }),
  def({
    type: "clock",
    title: "World clock",
    category: "time",
    summary: "The current time in one or more time zones.",
    use_when: "Keeping an eye on the time somewhere else.",
    size: "s",
    live: true,
    schema: fields({
      zones: z
        .array(
          z.strictObject({
            label: Short(40),
            tz: Short(60).describe("IANA time zone, e.g. Europe/London"),
          }),
        )
        .min(1)
        .max(8),
    }),
    example: {
      zones: [
        { label: "Tokyo", tz: "Asia/Tokyo" },
        { label: "London", tz: "Europe/London" },
      ],
    },
  }),
  def({
    type: "calendar",
    title: "Month calendar",
    category: "time",
    summary: "One month grid with events marked on their days.",
    use_when: "Seeing a month at a glance: due dates, birthdays, trips.",
    size: "l",
    schema: fields({
      month: z
        .string()
        .regex(/^\d{4}-(0[1-9]|1[0-2])$/)
        .describe("YYYY-MM"),
      events: z
        .array(
          z.strictObject({
            date: DateOnly,
            title: Short(120),
            time: Clock.optional(),
            tone: Tone.optional(),
          }),
        )
        .max(200),
    }),
    example: {
      month: "2026-12",
      events: [
        { date: "2026-12-02", title: "Garden plan due", tone: "warning" },
        { date: "2026-12-08", title: "Open studio week", time: "09:00", tone: "danger" },
        { date: "2026-12-12", title: "Lena's birthday" },
      ],
    },
  }),
  def({
    type: "agenda",
    title: "Agenda",
    category: "time",
    summary: "Upcoming events in time order, grouped by day.",
    use_when: "What's next today or this week.",
    size: "m",
    schema: fields({
      events: z
        .array(
          z.strictObject({
            title: Short(160),
            start: DateTime,
            end: DateTime.optional(),
            all_day: z.boolean().optional(),
            location: z.string().max(200).optional(),
            note: z.string().max(400).optional(),
          }),
        )
        .max(200),
    }),
    example: {
      events: [
        { title: "Garden plan", start: "2026-11-30T09:00:00+09:00", end: "2026-11-30T10:10:00+09:00", location: "S2" },
        { title: "Climbing club", start: "2026-11-30T16:30:00+09:00" },
        { title: "Open studio week", start: "2026-12-08T00:00:00+09:00", all_day: true },
      ],
    },
    isEmpty: emptyList("events"),
  }),
  def({
    type: "timeline",
    append: "items",
    title: "Timeline",
    category: "time",
    summary: "Dated milestones on a line, done ones ticked.",
    use_when: "A plan or history over weeks or months.",
    size: "m",
    schema: fields({
      items: z
        .array(
          z.strictObject({
            date: Short(40).describe("Date or label, e.g. 2026-12-01 or 'Week 3'"),
            title: Short(160),
            note: z.string().max(400).optional(),
            done: z.boolean().optional(),
          }),
        )
        .max(100),
    }),
    example: {
      title: "Orchard project",
      items: [
        { date: "2026-11-20", title: "Shortlist sites", done: true },
        { date: "2026-12-05", title: "Site drawings" },
        { date: "2027-01-10", title: "Submit" },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "habit_tracker",
    title: "Habit tracker",
    category: "time",
    summary: "Habits with a dot for each day done, and the current streak.",
    use_when: "Daily habits: reading, exercise, practice.",
    size: "m",
    schema: fields({
      habits: z
        .array(
          z.strictObject({
            name: Short(60),
            days: z.array(DateOnly).max(400).describe("Dates the habit was done."),
          }),
        )
        .max(12),
      range_days: z.int().min(7).max(60).default(14).describe("How many days to show, ending today."),
    }),
    example: {
      habits: [
        { name: "Read 20 min", days: ["2026-11-27", "2026-11-28", "2026-11-29"] },
        { name: "Guitar", days: ["2026-11-25", "2026-11-28"] },
      ],
    },
    isEmpty: emptyList("habits"),
  }),
];
