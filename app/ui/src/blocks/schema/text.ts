import { z } from "zod/v4";
import { def, fields, Markdown, Short, Tone, DateTime } from "./common";

export const emptyList =
  (key: string) =>
  (f: Record<string, unknown>): boolean =>
    !Array.isArray(f[key]) || (f[key] as unknown[]).length === 0;
export const emptyText =
  (key: string) =>
  (f: Record<string, unknown>): boolean =>
    typeof f[key] !== "string" || (f[key] as string).trim() === "";

export const textBlocks = [
  def({
    type: "text",
    title: "Text",
    category: "text",
    summary: "A block of formatted text (Markdown).",
    use_when: "Free-form writing, a summary, an answer the user asked you to keep.",
    size: "m",
    schema: fields({ body: Markdown }),
    example: {
      title: "Trip summary",
      body: "Flights are **booked**. Hotel check-in from 2pm.\n\n- Pack charger\n- Print tickets",
    },
    isEmpty: emptyText("body"),
  }),
  def({
    type: "heading",
    title: "Section heading",
    category: "text",
    summary: "A heading that starts a new section of the dashboard.",
    use_when: "Grouping the blocks below it under one name.",
    size: "wide",
    schema: fields({
      text: Short(80),
      caption: z.string().max(160).optional(),
    }),
    example: { text: "This week", caption: "Everything due before Sunday" },
  }),
  def({
    type: "note",
    title: "Sticky note",
    category: "text",
    summary: "A short sticky note in a soft colour.",
    use_when: "Something to remember at a glance: a reminder, an idea, a code.",
    size: "s",
    schema: fields({
      body: Markdown.max(2000),
      color: z.enum(["yellow", "pink", "green", "blue", "purple", "grey"]).optional(),
      updated_at: DateTime.optional(),
    }),
    example: { body: "Framer moved to **Tuesday 3pm**", color: "yellow" },
    isEmpty: emptyText("body"),
  }),
  def({
    type: "quote",
    title: "Quote",
    category: "text",
    summary: "A quotation with who said it.",
    use_when: "A line worth keeping word for word: a quote, a key sentence from a page.",
    size: "m",
    schema: fields({
      text: Short(1000),
      author: z.string().max(120).optional(),
      source: z.string().max(200).optional(),
    }),
    example: { text: "Measure twice, cut once.", source: "Proverb" },
  }),
  def({
    type: "callout",
    title: "Callout",
    category: "text",
    summary: "A highlighted message: info, tip, success, warning or danger.",
    use_when: "Something the user must notice: a deadline, a warning, a tip.",
    size: "m",
    schema: fields({
      tone: z.enum(["info", "tip", "success", "warning", "danger"]),
      body: Markdown.max(2000),
    }),
    example: { tone: "warning", title: "Report due", body: "The site report is due **tomorrow 9am**." },
    isEmpty: emptyText("body"),
  }),
  def({
    type: "code",
    title: "Code snippet",
    category: "text",
    summary: "Code or a command in monospace, with a copy button.",
    use_when: "A command, a config snippet, any text that must be copied exactly.",
    size: "m",
    schema: fields({
      code: z.string().max(20000),
      language: z.string().max(30).optional(),
      filename: z.string().max(200).optional(),
    }),
    example: { code: "git pull --rebase\nnpm test", language: "bash", filename: "update.sh" },
    isEmpty: emptyText("code"),
  }),
  def({
    type: "divider",
    title: "Divider",
    category: "layout",
    summary: "A thin line to separate groups, with an optional label.",
    use_when: "Breaking a long tab into parts without a full heading.",
    size: "wide",
    schema: fields({ label: z.string().max(60).optional() }),
    example: { label: "Later" },
  }),
  def({
    type: "tags",
    title: "Tags",
    category: "lists",
    summary: "A set of small labelled chips.",
    use_when: "Topics, categories, keywords, people involved.",
    size: "s",
    schema: fields({
      tags: z.array(z.strictObject({ label: Short(40), tone: Tone.optional() })).max(60),
    }),
    example: { tags: [{ label: "garden" }, { label: "urgent", tone: "danger" }, { label: "teamwork" }] },
    isEmpty: emptyList("tags"),
  }),
];
