import { z } from "zod/v4";
import { def, fields, Short, Tone, DateOnly, DateTime, HttpUrl, Icon } from "./common";
import { emptyList } from "./text";

const Cell = z.union([z.string().max(2000), z.number(), z.boolean(), z.null()]);

export const listBlocks = [
  def({
    type: "list",
    append: "items",
    title: "List",
    category: "lists",
    summary: "A plain bulleted or numbered list.",
    use_when: "Items with no state to tick off: ideas, facts, steps to read.",
    size: "s",
    schema: fields({
      items: z.array(Short(500)).max(200),
      ordered: z.boolean().optional(),
    }),
    example: { title: "Gift ideas", items: ["Book light", "Hiking socks", "Cooking class"] },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "checklist",
    append: "items",
    title: "Checklist",
    category: "lists",
    summary: "Items the user ticks off, with optional due dates.",
    use_when: "To-dos, shopping lists, packing lists: anything done one item at a time.",
    size: "s",
    schema: fields({
      items: z
        .array(
          z.strictObject({
            text: Short(300),
            done: z.boolean().default(false),
            due: DateOnly.optional(),
          }),
        )
        .max(200),
      hide_done: z.boolean().optional().describe("Hide ticked items."),
    }),
    example: {
      title: "Shopping",
      items: [
        { text: "Milk", done: true },
        { text: "Eggs", done: false },
        { text: "Bread", done: false, due: "2026-11-30" },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "kanban",
    append: "columns[].cards",
    title: "Kanban board",
    category: "lists",
    summary: "Cards in columns, like To do / Doing / Done.",
    use_when: "Work moving through stages; the user drags cards between columns.",
    size: "wide",
    schema: fields({
      columns: z
        .array(
          z.strictObject({
            name: Short(40),
            cards: z
              .array(
                z.strictObject({
                  title: Short(200),
                  note: z.string().max(500).optional(),
                  tags: z.array(Short(30)).max(6).optional(),
                  due: DateOnly.optional(),
                }),
              )
              .max(100),
          }),
        )
        .min(1)
        .max(8),
    }),
    example: {
      title: "Projects",
      columns: [
        { name: "To do", cards: [{ title: "Garden plan write-up", due: "2026-12-02" }] },
        { name: "Doing", cards: [{ title: "Brochure draft", tags: ["print"] }] },
        { name: "Done", cards: [{ title: "Logo sketches" }] },
      ],
    },
    isEmpty: (f) =>
      !Array.isArray(f.columns) ||
      (f.columns as { cards: unknown[] }[]).every((c) => c.cards.length === 0),
  }),
  def({
    type: "rich_list",
    title: "Rich list",
    category: "lists",
    summary: "Rows with an icon, a title, a quiet second line and a value on the right.",
    use_when: "Items that each need more than one line: messages, files, people, results with a detail.",
    size: "m",
    append: "items",
    schema: fields({
      items: z
        .array(
          z.strictObject({
            title: Short(200),
            detail: z.string().max(300).optional(),
            meta: z.string().max(40).optional().describe("Short right-hand text: a time, price or count."),
            icon: Icon.optional(),
            tone: Tone.optional(),
            url: HttpUrl.optional(),
          }),
        )
        .max(200),
    }),
    example: {
      title: "Unread",
      items: [
        { title: "Tomas", detail: "Site visit moved to 5pm", meta: "16:05", icon: "mail" },
        { title: "Mira Lowell", detail: "Plan comments are up", meta: "Fri", icon: "file", tone: "info" },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "key_value",
    title: "Key / value list",
    category: "lists",
    summary: "Labelled facts in two columns, with optional copy buttons.",
    use_when: "Details of one thing: a booking, an account number, specs, addresses.",
    size: "s",
    schema: fields({
      items: z
        .array(
          z.strictObject({
            key: Short(60),
            value: z.string().max(500),
            copyable: z.boolean().optional(),
          }),
        )
        .max(60),
    }),
    example: {
      title: "Flight",
      items: [
        { key: "Flight", value: "EX 204" },
        { key: "Departs", value: "Mon 07:10, gate 8" },
        { key: "Booking ref", value: "X7K2PQ", copyable: true },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "ranked_list",
    title: "Ranked list",
    category: "lists",
    summary: "A numbered top-N with a value per row, like a leaderboard.",
    use_when: "Ordered results: top picks, scores, prices from cheapest.",
    size: "s",
    schema: fields({
      items: z
        .array(
          z.strictObject({
            label: Short(120),
            value: z.union([z.string().max(40), z.number()]).optional(),
            note: z.string().max(200).optional(),
            url: HttpUrl.optional(),
          }),
        )
        .max(50),
    }),
    example: {
      title: "Cheapest flights",
      items: [
        { label: "Northwind 810", value: "$129" },
        { label: "Bluebird 920", value: "$154" },
        { label: "Example Air 204", value: "$188" },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "steps",
    title: "Steps",
    category: "lists",
    summary: "A sequence of steps with the current one highlighted.",
    use_when: "A process the user is partway through: a recipe, an application, a setup.",
    size: "s",
    schema: fields({
      steps: z
        .array(z.strictObject({ label: Short(160), note: z.string().max(400).optional() }))
        .max(30),
      current: z.int().min(0).default(0).describe("0-based index of the step in progress."),
    }),
    example: {
      title: "Visa application",
      steps: [{ label: "Fill the form" }, { label: "Upload passport photo" }, { label: "Pay fee" }],
      current: 1,
    },
    isEmpty: emptyList("steps"),
  }),
  def({
    type: "table",
    append: "rows",
    title: "Table",
    category: "tables",
    summary: "Rows and typed columns (text, number, date, link, status, progress, check), sortable.",
    use_when: "Comparing several things across the same attributes.",
    size: "wide",
    schema: fields({
      columns: z
        .array(
          z.strictObject({
            key: Short(40),
            label: Short(60),
            type: z
              .enum(["text", "number", "date", "link", "status", "progress", "check"])
              .default("text")
              .describe("progress expects 0-100; status expects a short word; link expects a URL."),
            align: z.enum(["start", "end"]).optional(),
          }),
        )
        .min(1)
        .max(12),
      rows: z.array(z.record(z.string().max(40), Cell)).max(500).describe("Objects keyed by column key."),
      sort: z.strictObject({ key: Short(40), dir: z.enum(["asc", "desc"]) }).optional(),
    }),
    example: {
      title: "Laptops",
      columns: [
        { key: "name", label: "Model" },
        { key: "price", label: "Price", type: "number", align: "end" },
        { key: "stock", label: "Stock", type: "status" },
        { key: "url", label: "Shop", type: "link" },
      ],
      rows: [
        { name: "Aero 14", price: 1899, stock: "in stock", url: "https://example.com/aero" },
        { name: "Slate 13", price: 1499, stock: "low", url: "https://example.com/slate" },
      ],
    },
    isEmpty: emptyList("rows"),
  }),
  def({
    type: "notes_table",
    append: "rows",
    title: "Notes table",
    category: "tables",
    summary: "A simple editable grid of text cells. The user can edit any cell.",
    use_when: "Notes the user asked you to remember, as rows (what, when, where).",
    size: "m",
    schema: fields({
      columns: z.array(Short(60)).min(1).max(12),
      rows: z.array(z.array(z.string().max(2000)).max(12)).max(500),
    }),
    example: {
      title: "Remembered",
      columns: ["What", "When"],
      rows: [
        ["Framer", "Tue 3pm"],
        ["Lena's birthday", "12 Dec"],
      ],
    },
    isEmpty: emptyList("rows"),
  }),
  def({
    type: "matrix",
    title: "2x2 matrix",
    category: "layout",
    summary: "Four quadrants of items, like urgent/important.",
    use_when: "Sorting items by two yes/no questions (priority matrix, pros and cons by size).",
    size: "l",
    schema: fields({
      x_label: z.string().max(40).optional(),
      y_label: z.string().max(40).optional(),
      quadrants: z
        .array(z.strictObject({ title: Short(40), items: z.array(Short(160)).max(30), tone: Tone.optional() }))
        .length(4)
        .describe("Order: top-left, top-right, bottom-left, bottom-right."),
    }),
    example: {
      title: "Priorities",
      x_label: "Urgent",
      y_label: "Important",
      quadrants: [
        { title: "Do now", items: ["Site report"], tone: "danger" },
        { title: "Plan", items: ["Orchard project"] },
        { title: "Quick wins", items: ["Reply to Tomas"] },
        { title: "Drop", items: ["Re-sort photos"] },
      ],
    },
    isEmpty: (f) =>
      !Array.isArray(f.quadrants) ||
      (f.quadrants as { items: unknown[] }[]).every((q) => q.items.length === 0),
  }),
];
