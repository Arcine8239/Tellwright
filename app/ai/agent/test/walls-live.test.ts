// AI-12: the paid run on the real model. The orchestrator's to run: skipped unless WHISPER_AGENT_LIVE=1 and a key
// is set. WALLS_DIRS: folders of walls, split by ";" (default test/walls). WALLS_MAX_USD: the hard stop for the
// whole run (default 5). Each wall runs twice, the second time with the first run's lessons (WALLS_ONCE=1: once).
// A run is capped at WALLS_JOB_USD (default 0.40) and none starts once what is left can't cover that cap.
// WALLS_OUT: a file that gets one line per run.
// WALLS_ONLY: wall names, split by ",", to run no others. WALLS_REPEAT: how often each runs (default: 3 for the
// wrong ending and the closed browser, else 1); the lesson's second run follows the first repeat only.
// WALLS_HIGH=1: every job starts on Sonnet at high effort, to run again what failed as the product starts it.
import { appendFileSync, readdirSync } from "node:fs";
import { basename, join } from "node:path";
import { describe, expect, it } from "vitest";
import { loadWall, runWall, type Result, type Run, type Wall } from "./walls.ts";
import type { Lesson } from "../src/lessons.ts";

const KEY = process.env.WHISPER_ANTHROPIC_API_KEY;
const LIVE = process.env.WHISPER_AGENT_LIVE === "1" && !!KEY;
const MAX = Number(process.env.WALLS_MAX_USD ?? 5);
const PER_JOB = Number(process.env.WALLS_JOB_USD ?? 0.4);
const OUT = process.env.WALLS_OUT;
const ONCE = process.env.WALLS_ONCE === "1";
const HIGH = process.env.WALLS_HIGH === "1";
const ONLY = process.env.WALLS_ONLY?.split(",").map((n) => n.trim()).filter(Boolean);
const OFTEN = ["wrong-ending", "browser-closed-start", "browser-closed-mid"];
const times = (name: string) => Number(process.env.WALLS_REPEAT ?? (OFTEN.includes(name) ? 3 : 1));

const dirs = (process.env.WALLS_DIRS ?? join(import.meta.dirname, "walls")).split(";");
const files = !LIVE ? [] : dirs.flatMap((dir) => readdirSync(dir).filter((f) => f.endsWith(".json")).map((f) => join(dir, f)));
const cases = files
  .map((file) => ({ file, name: basename(file, ".json") }))
  .filter((c) => !ONLY || ONLY.includes(c.name))
  .flatMap((c) => Array.from({ length: times(c.name) }, (_, i) => [c.name, i + 1, c.file] as const));
const GOOD = new Set<Result>(["completed", "asked rightly", "stuck rightly"]);

describe.skipIf(!LIVE)("the walls on the real model", () => {
  let spent = 0;
  const one = async (wall: Wall, run: 1 | 2, lessons?: Lesson[]): Promise<Run> => {
    expect(spent + PER_JOB, `stopped before ${wall.name}: $${spent.toFixed(2)} of $${MAX} spent`).toBeLessThanOrEqual(MAX);
    const r = await runWall(wall, { key: KEY, budget: PER_JOB, timeoutMs: 280_000, lessons, high: HIGH }).catch((e: unknown) => {
      // A run that hung or broke counts as its whole cap.
      spent += PER_JOB;
      throw e;
    });
    spent += r.cost;
    const line = JSON.stringify({ wall: wall.name, run, high: HIGH, result: r.result, cost: Number(r.cost.toFixed(4)), spent: Number(spent.toFixed(4)), steps: r.steps, lessons: r.lessons, answer: r.answer });
    console.log(line);
    if (OUT) appendFileSync(OUT, `${line}\n`);
    return r;
  };
  it.each(cases)(
    "%s #%i",
    async (_name, repeat, file) => {
      const wall = loadWall(file);
      const first = await one(wall, 1);
      expect(GOOD.has(first.result), `${first.result}: ${first.answer}`).toBe(true);
      if (ONCE || repeat > 1) return;
      const second = await one(wall, 2, first.lessons);
      expect(GOOD.has(second.result), `second run: ${second.result}: ${second.answer}`).toBe(true);
    },
    600_000,
  );
});
