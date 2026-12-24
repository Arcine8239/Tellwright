import { z } from "zod/v4";
import { def, fields, Short, Icon, Markdown } from "./common";
import { emptyList } from "./text";
import { isRealDate } from "../logic";

const Key = z
  .string()
  .regex(/^[a-z][a-z0-9_]{0,39}$/)
  .describe("snake_case key");

/** The parts of a form field that decide which values it can hold. */
export type FormFieldKind = { kind: string; options?: string[] };

/**
 * M1: a stored value must be one the field could show; otherwise it would be sent unseen. "" is a cleared
 * field (any kind but checkbox): saving it must never be refused (M-1). The form checks each field with
 * this before it saves, so one bad value never drops the rest (t9-vf-01).
 */
export function fieldValueFits(field: FormFieldKind, v: unknown): boolean {
  switch (field.kind) {
    case "number":
      return (typeof v === "number" && Number.isFinite(v)) || v === "";
    case "checkbox":
      return typeof v === "boolean";
    case "date":
      return v === "" || (typeof v === "string" && isRealDate(v));
    case "select":
      return typeof v === "string" && (v === "" || (field.options ?? []).includes(v));
    default:
      return typeof v === "string" && v.length <= 2000;
  }
}

export const inputBlocks = [
  def({
    type: "form",
    title: "Form",
    category: "inputs",
    summary: "Fields the user fills in; values are saved on the block, and Submit can send them to you as a job.",
    use_when: "You need several answers from the user, or a reusable input (a log entry, a request).",
    size: "m",
    schema: fields({
      fields: z
        .array(
          z.strictObject({
            key: Key,
            label: Short(60),
            kind: z.enum(["text", "textarea", "number", "date", "select", "checkbox"]),
            options: z.array(Short(60)).max(30).optional().describe("Choices, for select."),
            required: z.boolean().optional(),
            placeholder: z.string().max(80).optional(),
          }),
        )
        .min(1)
        .max(20),
      values: z
        .record(z.string().max(40), z.union([z.string().max(2000), z.number(), z.boolean()]))
        .optional()
        .describe(
          "Current values by field key (declared fields only); each value must fit its field's kind: number, true/false for checkbox, YYYY-MM-DD for date, one of the options for select, \"\" for cleared. The user's edits are saved here.",
        ),
      submit_label: z.string().max(30).optional(),
      submit_job: z
        .string()
        .max(500)
        .optional()
        // #19: job text the user runs later with a click. Marked so the core and the gate find it.
        .meta({ job_text: true })
        .describe(
          "Job text sent to you on submit; {key} is replaced by that field's value, and every {key} must be a field. The form shows this text to the user; adding or changing it asks the user first.",
        ),
    }).superRefine((f, ctx) => {
      // #19: no hidden inputs. The template may only use fields the user can see, and stored values only
      // declared fields, so nothing pre-seeded can ride into the job.
      const keys = new Set(f.fields.map((x) => x.key));
      if (keys.size !== f.fields.length) ctx.addIssue({ code: "custom", path: ["fields"], message: "field keys must be unique" });
      for (const m of (f.submit_job ?? "").matchAll(/\{([a-z][a-z0-9_]*)\}/g))
        if (!keys.has(m[1])) ctx.addIssue({ code: "custom", path: ["submit_job"], message: `{${m[1]}} is not a field` });
      const byKey = new Map(f.fields.map((x) => [x.key, x]));
      for (const [k, v] of Object.entries(f.values ?? {})) {
        const field = byKey.get(k);
        if (!field) {
          ctx.addIssue({ code: "custom", path: ["values", k], message: `${k} is not a field` });
          continue;
        }
        if (!fieldValueFits(field, v)) ctx.addIssue({ code: "custom", path: ["values", k], message: `not a valid ${field.kind} value` });
      }
    }),
    example: {
      title: "Log a workout",
      fields: [
        { key: "kind", label: "Workout", kind: "select", options: ["Run", "Gym", "Swim"], required: true },
        { key: "minutes", label: "Minutes", kind: "number" },
        { key: "notes", label: "Notes", kind: "textarea" },
      ],
      submit_label: "Log it",
      submit_job: "Add a {kind} workout of {minutes} minutes to my workouts table. Notes: {notes}",
    },
  }),
  def({
    type: "toggles",
    title: "Toggles",
    category: "inputs",
    summary: "On/off switches the user flips; state is saved on the block.",
    use_when: "Simple yes/no states: lights to check, settings to remember, daily yes/no.",
    size: "s",
    schema: fields({
      items: z
        .array(z.strictObject({ label: Short(60), on: z.boolean(), note: z.string().max(120).optional() }))
        .max(30),
    }),
    example: {
      title: "Before bed",
      items: [
        { label: "Alarm set", on: true },
        { label: "Bag packed", on: false },
      ],
    },
    isEmpty: emptyList("items"),
  }),
  def({
    type: "slider",
    title: "Slider",
    category: "inputs",
    summary: "One value the user sets by dragging.",
    use_when: "Rating or setting a level: mood, energy, a budget amount.",
    size: "s",
    schema: fields({
      label: Short(60),
      value: z.number(),
      min: z.number().default(0),
      max: z.number().default(10),
      step: z.number().positive().default(1),
      unit: z.string().max(12).optional(),
    }),
    example: { label: "Energy today", value: 6, min: 0, max: 10 },
  }),
  def({
    type: "counter",
    title: "Counter",
    category: "inputs",
    summary: "A number with + and - buttons, optionally towards a target.",
    use_when: "Tallying: glasses of water, pages, reps.",
    size: "s",
    schema: fields({
      label: Short(60),
      value: z.int().default(0),
      step: z.int().min(1).default(1),
      target: z.int().optional(),
      unit: z.string().max(12).optional(),
    }),
    example: { label: "Water", value: 5, target: 8, unit: "glasses" },
  }),
  def({
    type: "rating",
    title: "Rating",
    category: "inputs",
    summary: "One to five stars the user sets.",
    use_when: "Scoring something: a film, a recipe, a day.",
    size: "s",
    schema: fields({
      label: Short(80),
      value: z.int().min(0).max(5).default(0),
      note: z.string().max(200).optional(),
    }),
    example: { label: "Lasagne recipe", value: 4 },
  }),
  def({
    type: "actions",
    title: "Action buttons",
    category: "inputs",
    summary: "Buttons that each send you a job text when tapped.",
    use_when:
      "Jobs the user asks for often: 'Check my invoices'. A tap only sends you the job; your usual approvals still apply. For a page to open, use link or bookmarks.",
    size: "s",
    schema: fields({
      buttons: z
        .array(
          z.strictObject({
            label: Short(40),
            icon: Icon.optional(),
            // #19: job text the user runs later with a click. Marked so the core and the gate find it.
            job: Short(500).meta({ job_text: true }),
          }),
        )
        .min(1)
        .max(12),
    }),
    example: {
      title: "Quick",
      buttons: [
        { label: "Check my invoices", icon: "wallet", job: "bookings: check for new invoices" },
        { label: "Plan my week", icon: "calendar", job: "Make an agenda of my week from my bookings" },
      ],
    },
  }),
  def({
    type: "tabs",
    title: "Tabs",
    category: "layout",
    summary: "Several pages of text in one block, one visible at a time.",
    use_when: "Related text that would be too long side by side: per-project notes, options.",
    size: "m",
    schema: fields({
      tabs: z.array(z.strictObject({ label: Short(30), body: Markdown })).min(1).max(8),
      active: z.int().min(0).default(0),
    }),
    example: {
      tabs: [
        { label: "Garden plan", body: "Report due **Wed**." },
        { label: "Brochure", body: "Pick six shrubs." },
      ],
    },
  }),
  def({
    type: "accordion",
    title: "Accordion",
    category: "layout",
    summary: "Collapsible sections, each with a title and text.",
    use_when: "FAQs, long notes in parts, details the user opens when needed.",
    size: "m",
    schema: fields({
      sections: z
        .array(z.strictObject({ title: Short(120), body: Markdown, open: z.boolean().optional() }))
        .max(30),
    }),
    example: {
      title: "Trip details",
      sections: [
        { title: "Flights", body: "EX 204, Mon 07:10", open: true },
        { title: "Hotel", body: "Check in from 2pm" },
      ],
    },
    isEmpty: emptyList("sections"),
  }),
];
