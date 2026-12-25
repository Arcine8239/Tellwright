// t6-22: the installer's agent is one bundled file (scripts/bundle.ts). Built into a temp folder, then
// checked: its layout and notices, that it starts as the
// app starts it from another working folder, and that its code completes a job against the stub API
// (Fake API only).
import { afterAll, afterEach, beforeAll, describe, expect, it, onTestFinished } from "vitest";
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { copyFileSync, existsSync, linkSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { PassThrough } from "node:stream";
import { pathToFileURL } from "node:url";
import { bundle, NATIVE, ROOT } from "../scripts/bundle.ts";
// Anthropic's files are fetched by the app, not bundled: here, npm's copies laid out as fetched.
const INSTALLED = {
  program: join(ROOT, "node_modules", ...NATIVE.split("/"), "claude.exe"),
  sdk: join(ROOT, "node_modules", "@anthropic-ai", "claude-agent-sdk", "sdk.mjs"),
};
function fetched(dir: string): string {
  const program = join(dir, "claude.exe");
  linkSync(INSTALLED.program, program);
  copyFileSync(INSTALLED.sdk, join(dir, "sdk.mjs"));
  return program;
}
import { world, type Msg, type World } from "./harness.ts";
import { text } from "./stub-anthropic.ts";

const T = 60_000;
const NL = String.fromCharCode(10);
let out = "";
let packages: string[] = [];
let w: World | undefined;
let child: ChildProcessWithoutNullStreams | undefined;

beforeAll(async () => {
  out = mkdtempSync(join(tmpdir(), "whisper-agent-bundle-"));
  ({ packages } = await bundle({ outDir: out }));
}, 180_000);

afterEach(async () => {
  child?.kill();
  child = undefined;
  await w?.close();
  w = undefined;
});

afterAll(() => rmSync(out, { recursive: true, force: true }));

describe("the installer's agent bundle", () => {
  it("is one JS file plus the prompt and the notices, without Anthropic's files", () => {
    expect(readdirSync(out).sort()).toEqual(["NOTICES.md", "main.mjs", "prompts"]);
    expect(existsSync(join(out, "prompts", "system.md"))).toBe(true);
  });

  it("reads nothing from the repo at run time (the block catalogue is inside main.mjs)", () => {
    const main = readFileSync(join(out, "main.mjs"), "utf8");
    // The source's path to it is gone as a string; esbuild keeps only a path comment above the data.
    expect(main).not.toContain('"../../../ui/src/blocks/catalogue.json"');
    expect(main).toContain("use_when:");
  });

  it("names every bundled package in its notices, with its licence text", () => {
    const n = readFileSync(join(out, "NOTICES.md"), "utf8");
    expect(packages.length).toBeGreaterThan(5);
    for (const dir of packages) {
      const { name, version } = JSON.parse(readFileSync(join(ROOT, dir, "package.json"), "utf8")) as { name: string; version: string };
      expect(n, name).toContain(`## ${name} ${version}`);
    }
    // tldts-core is inlined in tldts's dist (VB's SB-L2), so it is named as well.
    for (const name of ["@modelcontextprotocol/sdk", "ajv", "zod", "tldts", "tldts-core"]) expect(n, name).toContain(`## ${name} `);
    expect(n).not.toContain("## @anthropic-ai/");
    // No code of theirs is inside main.mjs either: esbuild names each bundled file in a comment.
    expect(readFileSync(join(out, "main.mjs"), "utf8")).not.toContain("node_modules/@anthropic-ai/");
    expect(n).toContain('THE SOFTWARE IS PROVIDED "AS IS"');
  });

  // A real process refuses any ANTHROPIC_BASE_URL but Anthropic's, so the stub can't be used there:
  // the spawned bundle is shown to load and start from its own folder, up to that check.
  it("starts as the app starts it, from another folder, up to the API check", async () => {
    w = await world();
    child = spawn(process.execPath, [join(out, "main.mjs"), "--data", w.dataDir], { cwd: tmpdir(), env: w.env, stdio: ["pipe", "pipe", "pipe"] });
    let err = "";
    child.stderr.on("data", (d: Buffer) => (err += d.toString()));
    const code = await new Promise<number | null>((r) => child!.on("exit", r));
    expect(code).toBe(1);
    expect(err).toContain("ANTHROPIC_BASE_URL must be unset or https://api.anthropic.com; refusing to start.");
  }, T);

  // The bundled code itself (catalogue inside, prompt beside it, the SDK and the program where the
  // app says it fetched them), run in this process as the harness runs src/main.ts, against the stub.
  it("completes a job against the stub API", async () => {
    const kept = mkdtempSync(join(tmpdir(), "whisper-agent-fetched-"));
    onTestFinished(() => rmSync(kept, { recursive: true, force: true }));
    w = await world([text("Hello from the bundle.")], { WHISPER_AGENT_PROGRAM: fetched(kept) });
    const { runSidecar } = (await import(pathToFileURL(join(out, "main.mjs")).href)) as typeof import("../src/main.ts");
    const input = new PassThrough();
    const output = new PassThrough();
    const lines = createInterface({ input: output });
    const done = new Promise<Msg>((resolve) =>
      lines.on("line", (l) => {
        const m = JSON.parse(l) as Msg;
        if (m.type === "done" || m.type === "error") resolve(m);
      }),
    );
    const run = runSidecar({ input, output, env: w.env, dataDir: w.dataDir, testStub: true, browserosCandidates: [] });
    input.write(JSON.stringify({ type: "job", id: "j1", text: "say hello", shortcuts: [] }) + NL);
    const m = await done;
    // A failed job says why.
    if (m.type === "error") throw new Error(JSON.stringify(m));
    expect(m).toMatchObject({ type: "done", job: "j1" });
    expect(m.result).toContain("Hello from the bundle.");
    expect(w.stub.turns.length).toBeGreaterThan(0);
    input.end();
    await run;
  }, T);
});
