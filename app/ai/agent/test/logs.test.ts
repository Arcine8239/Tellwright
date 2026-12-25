// Anthropic's program writes debug logs where LOCALAPPDATA points. The app points it inside its own
// data folder, under agent\config, which "Delete the application data" removes, and clears old ones.
import { afterEach, describe, expect, it } from "vitest";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { text } from "./stub-anthropic.ts";
import { isType, start, world, type Sidecar, type World } from "./harness.ts";

let w: World | undefined;
let sc: Sidecar | undefined;
afterEach(async () => {
  sc?.end();
  await sc?.done;
  await w?.close();
  sc = w = undefined;
});

const logs = (dataDir: string) => join(dataDir, "agent", "config", "local", "claude-cli-nodejs");
const files = (dir: string): string[] =>
  existsSync(dir) ? readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? files(join(dir, e.name)) : [join(dir, e.name)])) : [];
const put = (path: string, daysOld: number) => {
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, "{}");
  const at = new Date(Date.now() - daysOld * 86_400_000);
  utimesSync(path, at, at);
  return path;
};

describe("the program's own logs", () => {
  it("are written under the app's data folder", async () => {
    w = await world([text("Hi.")]);
    sc = start({ env: w.env, dataDir: w.dataDir });
    sc.send({ type: "job", id: "j1", text: "hi", shortcuts: [] });
    await sc.waitFor(isType("done"));
    expect(files(logs(w.dataDir)).filter((f) => f.endsWith(".jsonl"))).not.toEqual([]);
  }, 60_000);

  it("are cleared after 14 days at a start, and nothing else is", async () => {
    w = await world();
    const outside = mkdtempSync(join(tmpdir(), "whisper-agent-outside-"));
    const project = join(logs(w.dataDir), "Cache", "p");
    const old = put(join(project, "mcp-logs-whisper", "old.jsonl"), 15);
    const gone = put(join(logs(w.dataDir), "Cache", "q", "mcp-logs-whisper", "old.jsonl"), 40);
    const recent = put(join(project, "mcp-logs-whisper", "recent.jsonl"), 13);
    const theirs = put(join(outside, "theirs.jsonl"), 400);
    symlinkSync(outside, join(project, "a-junction"), "junction");
    const beside = put(join(w.dataDir, "agent", "config", "local", "other", "old.txt"), 400);
    try {
      sc = start({ env: w.env, dataDir: w.dataDir });
      sc.end();
      await sc.done;
      expect([old, gone].filter(existsSync)).toEqual([]);
      expect(existsSync(join(logs(w.dataDir), "Cache", "q"))).toBe(false);
      expect([recent, theirs, beside].filter((f) => !existsSync(f))).toEqual([]);
    } finally {
      rmSync(outside, { recursive: true, force: true });
    }
  });

  // A link in the folder's place would lead the clearing into someone else's logs.
  it.each([
    ["the log folder itself", ["claude-cli-nodejs"], []],
    ["a folder above it", [], ["claude-cli-nodejs"]],
  ])("are not cleared through a link: %s", async (_what, linked, below) => {
    w = await world();
    const theirs = mkdtempSync(join(tmpdir(), "whisper-agent-theirs-"));
    const old = put(join(theirs, ...below, "Cache", "p", "old.jsonl"), 400);
    const link = join(w.dataDir, "agent", "config", "local", ...linked);
    mkdirSync(join(link, ".."), { recursive: true });
    symlinkSync(theirs, link, "junction");
    try {
      sc = start({ env: w.env, dataDir: w.dataDir });
      sc.end();
      await sc.done;
      expect(existsSync(old)).toBe(true);
    } finally {
      rmSync(theirs, { recursive: true, force: true });
    }
  });
});
