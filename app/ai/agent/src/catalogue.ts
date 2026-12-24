// The block catalogue v2: the Component Library's app/ui/src/blocks/catalogue.json (generated from its zod; never edited here).
// The sidecar checks add_block and appends against it before an op leaves, so the model gets a clear error; the core checks again.
import { readFileSync } from "node:fs";
import { Ajv2020, type ValidateFunction } from "ajv/dist/2020.js";
// Imported, not read from a path at run time, so the installer's one-file bundle carries it (t6-22).
import BUNDLED from "../../../ui/src/blocks/catalogue.json" with { type: "json" };

export type Entry = {
  type: string;
  title: string;
  category: string;
  summary: string;
  use_when: string;
  size: string;
  live: boolean;
  append: string | null;
  fields: Record<string, any>;
  example: Record<string, unknown>;
};


// Ruling 2's limits (Agent Lead), applied to any fields as defence in depth; the catalogue's own limits are mostly tighter.
const MAX_ITEMS = 500;
const MAX_POINTS = 1000;
const MAX_COLUMNS = 12;
const MAX_STRING = 2000;
const MAX_URL = 2048;
const MAX_BODY = 20000;
const MAX_BLOCK_BYTES = 256 * 1024;
const LONG_KEYS = new Set(["body", "code"]);
const URL_KEYS = /^(url|src|link|thumbnail|maps_url|image_url|.*_url)$/;

export function limits(value: unknown): string | undefined {
  if (Buffer.byteLength(JSON.stringify(value ?? null)) > MAX_BLOCK_BYTES) return "too_large: the block is over 256 KB.";
  const walk = (v: unknown, key: string, path: string): string | undefined => {
    if (typeof v === "string") {
      const max = LONG_KEYS.has(key) ? MAX_BODY : URL_KEYS.test(key) ? MAX_URL : MAX_STRING;
      return v.length > max ? `too_large: ${path} is over ${max} characters.` : undefined;
    }
    if (Array.isArray(v)) {
      const points = v.every((x) => typeof x === "number" || x === null);
      const max = key === "columns" ? MAX_COLUMNS : points ? MAX_POINTS : MAX_ITEMS;
      if (v.length > max) return `too_large: ${path} has more than ${max} entries.`;
      for (let i = 0; i < v.length; i++) {
        const e = walk(v[i], key, `${path}[${i}]`);
        if (e) return e;
      }
      return undefined;
    }
    if (v && typeof v === "object")
      for (const [k, x] of Object.entries(v)) {
        const e = walk(x, k, `${path}.${k}`);
        if (e) return e;
      }
    return undefined;
  };
  return walk(value, "", "fields");
}

// Decision 19: fields holding job text a click runs later carry `job_text: true` in the catalogue.

// Every property path in a schema marked job_text, like "submit_job" or "buttons[].job".
function markedPaths(s: Record<string, any> | undefined, path = ""): string[] {
  if (!s || typeof s !== "object") return [];
  const out: string[] = [];
  for (const [k, v] of Object.entries((s.properties ?? {}) as Record<string, any>)) {
    const p = path ? `${path}.${k}` : k;
    if (v?.job_text === true) out.push(p);
    out.push(...markedPaths(v, p));
    if (v?.items) out.push(...markedPaths(v.items, `${p}[]`));
  }
  return out;
}

// The string values at a path like "buttons[].job" inside some fields.
function valuesAt(v: unknown, parts: string[]): string[] {
  if (parts.length === 0) return typeof v === "string" && v.length > 0 ? [v] : [];
  const [head, ...rest] = parts;
  const many = head.endsWith("[]");
  const next = (v as Record<string, unknown> | null)?.[many ? head.slice(0, -2) : head];
  if (!many) return valuesAt(next, rest);
  return Array.isArray(next) ? next.flatMap((x) => valuesAt(x, rest)) : [];
}

// The JSON Schema at an append path such as "items", "rows" or "columns[].cards": the schema of one appended entry.
function itemSchema(fields: Record<string, any>, path: string): Record<string, any> | undefined {
  let s: Record<string, any> | undefined = fields;
  for (const part of path.split(".")) {
    s = s?.properties?.[part.replace(/\[\]$/, "")];
    if (part.endsWith("[]")) s = s?.items;
  }
  return s?.items;
}

// The app's catalogue by default; a file (tests) is read as given.
export function loadCatalogue(file?: URL | string) {
  const json = (file === undefined ? BUNDLED : JSON.parse(readFileSync(file, "utf8"))) as { version: number; blocks: Entry[] };
  if (json.version !== 2) throw new Error(`block catalogue version ${json.version}; the sidecar reads version 2`);
  const byType = new Map(json.blocks.map((b) => [b.type, b]));
  // Formats (date, date-time, email) are annotations here: the catalogue pins each with a pattern, which is enforced.
  const ajv = new Ajv2020({ allErrors: true, validateFormats: false, strict: false });
  const cache = new Map<string, ValidateFunction>();
  const compile = (key: string, schema: object) => {
    let v = cache.get(key);
    if (!v) cache.set(key, (v = ajv.compile(schema)));
    return v;
  };
  const errors = (v: ValidateFunction) =>
    (v.errors ?? [])
      .slice(0, 5)
      .map((e) => {
        const extra = (e.params as { additionalProperty?: string }).additionalProperty;
        return `${e.instancePath || "fields"} ${e.message}${extra ? ` (${extra})` : ""}`;
      })
      .join("; ")
      .slice(0, 900);
  const unknown = (type: string) => `Unknown block type "${type}". Use one of the types add_block lists.`;
  const jobText = (type: string): string[] =>
    byType.has(type) ? markedPaths(byType.get(type)!.fields) : [];

  return {
    /** Decision 19: the paths in a type's fields that hold job text a click runs later. */
    jobText,
    /** The job texts these fields set (the values at the type's job_text paths). */
    jobTexts: (type: string, fields: unknown): string[] => jobText(type).flatMap((p) => valuesAt(fields, p.split("."))),
    version: json.version,
    types: json.blocks.map((b) => b.type),
    describe: (type: string): Entry | undefined => byType.get(type),
    // add_block's description carries only this; describe_block gives one type's fields.
    index(): string {
      const groups = new Map<string, string[]>();
      for (const b of json.blocks) groups.set(b.category, [...(groups.get(b.category) ?? []), b.type]);
      return [...groups].map(([c, ts]) => `${c}: ${ts.join(", ")}`).join("\n");
    },
    // undefined when the fields are right for the type and within ruling 2's limits; otherwise why not.
    check(type: string, fields: unknown): string | undefined {
      const b = byType.get(type);
      if (!b) return unknown(type);
      // Size first, so an oversized block says too_large rather than a schema detail.
      const big = limits(fields);
      if (big) return big;
      const v = compile(type, b.fields);
      if (!v(fields)) return `Fields don't fit a ${type} block: ${errors(v)}. Call describe_block("${type}") for its fields.`;
      return undefined;
    },
    checkAppend(type: string, op: "append_rows" | "append_items", entries: unknown[], column?: string): string | undefined {
      const b = byType.get(type);
      if (!b) return unknown(type);
      if (!b.append) return `wrong_block_type: a ${type} block takes no appends. Use update_block.`;
      const want = b.append === "rows" ? "append_rows" : "append_items";
      if (op !== want) return `wrong_block_type: a ${type} block takes ${want}, not ${op}.`;
      if (entries.length > MAX_ITEMS) return `too_large: more than ${MAX_ITEMS} entries at once.`;
      if (b.append.includes("[]") && !column) return `A ${type} append needs column: the name of the column to add to.`;
      const item = itemSchema(b.fields, b.append);
      if (!item) return `The catalogue has no entry shape for ${type}'s ${b.append}.`;
      const v = compile(`${type}#append`, { type: "array", items: item });
      if (!v(entries)) return `These don't fit a ${type} block's ${b.append}: ${errors(v)}. Call describe_block("${type}").`;
      return limits(entries);
    },
  };
}

export type Catalogue = ReturnType<typeof loadCatalogue>;
export const CATALOGUE = loadCatalogue();
