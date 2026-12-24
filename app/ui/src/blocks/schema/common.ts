// Shared pieces of every block schema. The catalogue the agent reads is generated from these
// (see ../catalogue.ts); keep every `.describe()` short and written for the model.
import { z } from "zod/v4";
import { isPublicHost } from "../logic";

export const CATEGORIES = [
  "text",
  "lists",
  "tables",
  "time",
  "data",
  "status",
  "media",
  "info",
  "inputs",
  "layout",
] as const;
export type Category = (typeof CATEGORIES)[number];

/** Grid footprint hint for the dashboard: s = 1 cell, m = 2 wide, l = 2x2, wide = full row. */
export const SIZES = ["s", "m", "l", "wide"] as const;
export type Size = (typeof SIZES)[number];

/** Palette roles a block may lean on. Names, not colours: the theme maps them. */
export const Accent = z
  .enum(["neutral", "foam", "aqua", "cobalt", "lilac", "amber", "coral"])
  .describe("Sea-glass hue for the block's highlight. Default neutral.");

export const Tone = z
  .enum(["neutral", "info", "success", "warning", "danger"])
  .describe("Meaning of a small highlight.");

/** Icons the agent may name. Each maps to one drawn icon in ../icons.tsx. */
export const ICON_NAMES = [
  "star",
  "heart",
  "flag",
  "bell",
  "calendar",
  "clock",
  "timer",
  "check",
  "alert",
  "info",
  "lightbulb",
  "book",
  "bookmark",
  "file",
  "folder",
  "link",
  "mail",
  "phone",
  "user",
  "users",
  "home",
  "map_pin",
  "globe",
  "cart",
  "wallet",
  "chart",
  "trending_up",
  "trending_down",
  "zap",
  "coffee",
  "music",
  "camera",
  "code",
  "terminal",
  "graduation",
  "briefcase",
  "plane",
  "car",
  "sun",
  "moon",
  "cloud",
  "rain",
  "snow",
  "wind",
  "thermometer",
  "dumbbell",
  "pill",
  "utensils",
  "gift",
  "target",
  "sparkles",
  "search",
  "play",
  "copy",
  "external",
] as const;
export const Icon = z.enum(ICON_NAMES).describe("Icon name from the fixed icon set.");

export const DateTime = z.iso
  .datetime({ offset: true })
  .describe("RFC 3339 date-time with offset, e.g. 2026-11-30T15:00:00+09:00");
export const DateOnly = z.iso.date().describe("Calendar date, YYYY-MM-DD");
export const HttpUrl = z
  .url({ protocol: /^https?$/ })
  .regex(/^https?:\/\//)
  .max(2048)
  .describe("http or https URL (a link the user opens in their browser).");
/** Images load as soon as a block renders, so they must be https: an http request would leak in plain text (#16). */
export const HttpsUrl = z
  .url({ protocol: /^https$/ })
  .regex(/^https:\/\//)
  .max(2048)
  .refine(isPublicHost, "must be a public host, not localhost or an IP address")
  .describe("https URL on a public host (http, localhost and IP addresses are refused).");

export const Short = (max = 120) => z.string().min(1).max(max);
export const Markdown = z
  .string()
  .max(20000)
  .describe("Markdown text (headings, lists, bold, links). No HTML.");

/** Fields every block accepts, merged into each block's own fields. */
export const common = {
  title: z.string().max(80).optional().describe("Heading shown on top of the block."),
  subtitle: z.string().max(160).optional().describe("One quiet line under the title."),
  status: z
    .strictObject({
      state: z.enum(["loading", "error"]),
      message: z.string().max(240).optional(),
      job_id: z
        .string()
        .regex(/^[A-Za-z0-9_-]{1,100}$/)
        .optional()
        .describe("For an error: the id of the job that failed. Retry re-runs that job by id; it never carries job text."),
    })
    .optional()
    .describe(
      "Set state loading while you fetch the data, then update_block with the data and status: null to clear it. Set error with a message if fetching failed.",
    ),
  accent: Accent.optional(),
  size: z
    .enum(SIZES)
    .optional()
    .describe("Footprint on the dashboard grid. Leave out to use the block's default."),
};

/** Builds a block's fields schema: its own fields plus the common ones. */
export const fields = <T extends z.ZodRawShape>(shape: T) =>
  z.strictObject({ ...common, ...shape });

export type BlockDef = {
  type: string;
  title: string;
  category: Category;
  /** One line: what it shows. Goes in the agent's index. */
  summary: string;
  /** When to pick it over its neighbours. */
  use_when: string;
  size: Size;
  /** True when the block keeps running on its own (timers, clocks): worth pinning as a HUD. */
  live?: boolean;
  schema: z.ZodObject;
  /** The array field the core's additive `append_*` ops add to without asking ("columns[].cards" = per column). */
  append?: string;
  /** A filled example; tests render and validate every one. */
  example: Record<string, unknown>;
  /** Fields that are empty means the block shows its empty state. */
  isEmpty?: (f: Record<string, unknown>) => boolean;
};

export const def = (d: BlockDef) => d;
