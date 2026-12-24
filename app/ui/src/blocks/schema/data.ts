import { z } from "zod/v4";
import { def, fields, Short, Icon, DateOnly, DateTime } from "./common";
import { emptyList } from "./text";

const Num = z.number().finite();
const Unit = z.string().max(12).optional().describe("Unit shown after values, e.g. $, kg, %, h");
const Good = z
  .enum(["up", "down"])
  .optional()
  .describe("Which direction of change is good. Default up.");

export const dataBlocks = [
  def({
    type: "stat",
    title: "Stat",
    category: "data",
    summary: "One big number with its label, change and an optional trend line.",
    use_when: "A single figure that matters: balance, steps today, price.",
    size: "s",
    schema: fields({
      label: Short(60),
      value: z.union([Num, Short(40)]),
      unit: Unit,
      delta: Num.optional().describe("Change since last time, signed."),
      delta_label: z.string().max(40).optional().describe("e.g. 'vs last week'"),
      good: Good,
      trend: z.array(Num).max(120).optional().describe("Recent values, oldest first."),
    }),
    example: { label: "Savings", value: 2340, unit: "$", delta: 120, delta_label: "this month", trend: [1900, 2050, 2110, 2220, 2340] },
  }),
  def({
    type: "stat_group",
    title: "Stat row",
    category: "data",
    summary: "Two to six small stats side by side.",
    use_when: "A few related figures read together.",
    size: "wide",
    schema: fields({
      stats: z
        .array(
          z.strictObject({
            label: Short(40),
            value: z.union([Num, Short(30)]),
            unit: Unit,
            delta: Num.optional(),
            good: Good,
          }),
        )
        .min(1)
        .max(6),
    }),
    example: {
      stats: [
        { label: "Sleep", value: 7.5, unit: "h" },
        { label: "Steps", value: 8412, delta: -900 },
        { label: "Water", value: 1.6, unit: "L" },
      ],
    },
  }),
  def({
    type: "line_chart",
    title: "Line chart",
    category: "data",
    summary: "One or more lines over time or another ordered axis.",
    use_when: "A trend: prices, weight, scores over dates.",
    size: "m",
    schema: fields({
      series: z
        .array(
          z.strictObject({
            name: Short(40),
            points: z
              .array(z.strictObject({ x: z.union([Short(30), Num]), y: Num }))
              .max(500)
              .describe("Ordered points. x is a label (date, week) or a number."),
          }),
        )
        .min(1)
        .max(5),
      unit: Unit,
      area: z.boolean().optional().describe("Fill under a single line."),
    }),
    example: {
      title: "Copper price ($k)",
      series: [
        {
          name: "Price",
          points: [
            { x: "Mon", y: 142 },
            { x: "Tue", y: 145 },
            { x: "Wed", y: 139 },
            { x: "Thu", y: 148 },
            { x: "Fri", y: 151 },
          ],
        },
      ],
      unit: "k",
    },
    isEmpty: (f) =>
      !Array.isArray(f.series) ||
      (f.series as { points: unknown[] }[]).every((s) => s.points.length === 0),
  }),
  def({
    type: "bar_chart",
    title: "Bar chart",
    category: "data",
    summary: "Bars comparing values across categories.",
    use_when: "Comparing amounts: spending by category, hours per project.",
    size: "m",
    schema: fields({
      bars: z.array(z.strictObject({ label: Short(40), value: Num })).max(40),
      unit: Unit,
      horizontal: z.boolean().optional().describe("Use for long labels or many bars."),
    }),
    example: {
      title: "Spending this week",
      bars: [
        { label: "Food", value: 86 },
        { label: "Transport", value: 32 },
        { label: "Fun", value: 54 },
      ],
      unit: "$",
    },
    isEmpty: emptyList("bars"),
  }),
  def({
    type: "donut_chart",
    title: "Donut chart",
    category: "data",
    summary: "Parts of a whole as a ring, with a legend.",
    use_when: "Shares of a total, up to about 6 parts.",
    size: "s",
    schema: fields({
      slices: z.array(z.strictObject({ label: Short(40), value: Num.min(0) })).max(12),
      unit: Unit,
      center_label: z.string().max(20).optional(),
    }),
    example: {
      title: "Time today",
      slices: [
        { label: "Garden", value: 3 },
        { label: "Sport", value: 1.5 },
        { label: "Screens", value: 2 },
      ],
      unit: "h",
    },
    isEmpty: emptyList("slices"),
  }),
  def({
    type: "sparkline",
    title: "Sparkline",
    category: "data",
    summary: "A tiny trend line with the latest value.",
    use_when: "A compact trend where the exact axes don't matter.",
    size: "s",
    schema: fields({
      values: z.array(Num).max(200),
      label: z.string().max(60).optional(),
      value_label: z.string().max(30).optional().describe("Text for the latest value, e.g. '$151k'"),
    }),
    example: { label: "Resting heart rate", values: [62, 61, 63, 60, 59, 60, 58], value_label: "58 bpm" },
    isEmpty: emptyList("values"),
  }),
  def({
    type: "progress",
    title: "Progress",
    category: "data",
    summary: "One or more progress bars towards a target.",
    use_when: "Goals and completion: savings goal, pages read, project progress.",
    size: "s",
    schema: fields({
      items: z
        .array(
          z.strictObject({
            label: Short(60),
            value: Num.min(0),
            max: Num.positive().default(100),
            unit: Unit,
          }),
        )
        .max(20),
    }),
    example: {
      items: [
        { label: "Trip fund", value: 640, max: 1000, unit: "$" },
        { label: "Book", value: 212, max: 380, unit: "pages" },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "gauge",
    title: "Gauge",
    category: "data",
    summary: "A dial showing one value within a range, with warning zones.",
    use_when: "A level that can be too high: storage used, budget used, CPU.",
    size: "s",
    schema: fields({
      value: Num,
      min: Num.default(0),
      max: Num.default(100),
      label: z.string().max(60).optional(),
      unit: Unit,
      warn_at: Num.optional().describe("Value where it turns amber."),
      bad_at: Num.optional().describe("Value where it turns red."),
    }),
    example: { label: "Disk used", value: 78, unit: "%", warn_at: 75, bad_at: 90 },
  }),
  def({
    type: "heatmap",
    title: "Activity heatmap",
    category: "data",
    summary: "A grid of days shaded by how much happened, like a contribution graph.",
    use_when: "Daily intensity over weeks: garden hours, workouts, commits.",
    size: "m",
    schema: fields({
      days: z.array(z.strictObject({ date: DateOnly, value: Num.min(0) })).max(400),
      unit: Unit,
    }),
    example: {
      title: "Garden hours",
      days: [
        { date: "2026-11-23", value: 1 },
        { date: "2026-11-24", value: 3 },
        { date: "2026-11-26", value: 2 },
        { date: "2026-11-28", value: 4 },
      ],
      unit: "h",
    },
    isEmpty: emptyList("days"),
  }),
  def({
    type: "status_list",
    title: "Status list",
    category: "status",
    summary: "Things with a coloured status pill each (ok, warning, error, busy, idle).",
    use_when: "Checking on several things: orders, services, applications, deliveries.",
    size: "s",
    schema: fields({
      items: z
        .array(
          z.strictObject({
            label: Short(80),
            state: z.enum(["ok", "warn", "error", "busy", "idle"]),
            detail: z.string().max(160).optional(),
            updated_at: DateTime.optional(),
          }),
        )
        .max(50),
    }),
    example: {
      title: "Orders",
      items: [
        { label: "Headphones", state: "ok", detail: "Delivered" },
        { label: "Desk lamp", state: "busy", detail: "Out for delivery" },
        { label: "Phone case", state: "warn", detail: "Delayed" },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "activity_feed",
    append: "entries",
    title: "Activity feed",
    category: "status",
    summary: "Recent events, newest first, each with a time and an icon.",
    use_when: "What happened lately: messages checked, changes, updates.",
    size: "m",
    schema: fields({
      entries: z
        .array(
          z.strictObject({
            at: DateTime,
            text: Short(300),
            actor: z.string().max(60).optional(),
            icon: Icon.optional(),
          }),
        )
        .max(200),
    }),
    example: {
      entries: [
        { at: "2026-11-29T17:40:00+09:00", text: "New invoice posted for the garden plan", icon: "wallet" },
        { at: "2026-11-29T16:05:00+09:00", text: "replied about Saturday", actor: "Tomas", icon: "mail" },
      ],
    },
    isEmpty: emptyList("entries"),
  }),
  def({
    type: "log",
    append: "lines",
    title: "Log",
    category: "status",
    summary: "Plain timestamped lines in monospace, with levels.",
    use_when: "Raw output or a running record where exact text matters.",
    size: "m",
    schema: fields({
      lines: z
        .array(
          z.strictObject({
            at: DateTime.optional(),
            level: z.enum(["debug", "info", "warn", "error"]).optional(),
            text: z.string().max(2000),
          }),
        )
        .max(500),
      wrap: z.boolean().optional(),
    }),
    example: {
      lines: [
        { at: "2026-11-29T18:01:00+09:00", level: "info", text: "Opened bookings.example.com" },
        { at: "2026-11-29T18:01:04+09:00", level: "warn", text: "Login page asked for a code" },
      ],
    },
    isEmpty: emptyList("lines"),
  }),
];
