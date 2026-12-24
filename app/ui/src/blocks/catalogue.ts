// The block catalogue: every block type the agent may add, with its fields schema and an example.
// catalogue.json is generated from this (`npm run blocks:catalogue`); core and the sidecar read the JSON.
import { z } from "zod/v4";
import type { BlockDef } from "./schema/common";
import { textBlocks } from "./schema/text";
import { listBlocks } from "./schema/lists";
import { timeBlocks } from "./schema/time";
import { dataBlocks } from "./schema/data";
import { mediaBlocks } from "./schema/media";
import { inputBlocks } from "./schema/inputs";

/** Bump when a change would refuse data an older version accepted. */
export const CATALOGUE_VERSION = 2;

export const BLOCKS: BlockDef[] = [
  ...textBlocks,
  ...listBlocks,
  ...timeBlocks,
  ...dataBlocks,
  ...mediaBlocks,
  ...inputBlocks,
];

export const BLOCK_BY_TYPE: ReadonlyMap<string, BlockDef> = new Map(BLOCKS.map((b) => [b.type, b]));

export type ParseResult =
  | { ok: true; def: BlockDef; fields: Record<string, unknown> }
  | { ok: false; reason: "unknown_type" }
  | { ok: false; reason: "invalid"; def: BlockDef; issues: string[] };

/** Checks stored or incoming fields against the block's schema, filling defaults. */
export function parseBlock(blockType: string, fields: unknown): ParseResult {
  const def = BLOCK_BY_TYPE.get(blockType);
  if (!def) return { ok: false, reason: "unknown_type" };
  const r = def.schema.safeParse(fields);
  if (r.success) return { ok: true, def, fields: r.data as Record<string, unknown> };
  return {
    ok: false,
    reason: "invalid",
    def,
    issues: r.error.issues.map((i) => `${i.path.join(".") || "(fields)"}: ${i.message}`),
  };
}

/** The JSON the agent and core read. Deterministic: same input, same bytes. */
export function catalogueJson() {
  return {
    version: CATALOGUE_VERSION,
    note: "Generated from app/ui/src/blocks/schema by `npm run blocks:catalogue`. Do not edit.",
    common_fields: ["title", "subtitle", "status", "accent", "size"],
    blocks: BLOCKS.map((b) => ({
      type: b.type,
      title: b.title,
      category: b.category,
      summary: b.summary,
      use_when: b.use_when,
      size: b.size,
      live: b.live ?? false,
      append: b.append ?? null,
      fields: z.toJSONSchema(b.schema, { target: "draft-2020-12", io: "input" }),
      example: b.example,
    })),
  };
}

/** One line per block, for a prompt that can't hold the full catalogue. */
export function catalogueIndex(): string {
  return BLOCKS.map((b) => `${b.type}: ${b.summary}`).join("\n");
}
