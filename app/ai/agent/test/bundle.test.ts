// t6-22: the installer's agent is one bundled file (scripts/bundle.ts). Built into a temp folder
// (claude.exe hard-linked, not copied), then checked: its layout and notices, that it starts as the
// app starts it from another working folder, and that its code completes a job against the stub API
// (Fake API only).
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { PassThrough } from "node:stream";
import { pathToFileURL } from "node:url";
import { bundle, NATIVE, ROOT } from "../scripts/bundle.ts";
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
  it("is one JS file plus the prompt, the SDK's native CLI and the notices", () => {
    expect(readdirSync(out).sort()).toEqual(["NOTICES.md", "main.mjs", "node_modules", "prompts"]);
    expect(existsSync(join(out, "prompts", "system.md"))).toBe(true);
    expect(readdirSync(join(out, "node_modules", "@anthropic-ai"))).toEqual([NATIVE.split("/")[1]]);
    expect(existsSync(join(out, "node_modules", ...NATIVE.split("/"), "claude.exe"))).toBe(true);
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
    for (const name of ["@anthropic-ai/claude-agent-sdk", NATIVE, "@modelcontextprotocol/sdk", "ajv", "zod", "tldts", "tldts-core"]) expect(n, name).toContain(`## ${name} `);
    expect(n).toContain("Use is subject to the Legal Agreements");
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

  // The bundled code itself (catalogue inside, prompt beside it, claude.exe found by the SDK in the
  // bundle's node_modules), run in this process as the harness runs src/main.ts, against the stub.
  it("completes a job against the stub API", async () => {
    w = await world([text("Hello from the bundle.")]);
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
    expect(m).toMatchObject({ type: "done", job: "j1" });
    expect(m.result).toContain("Hello from the bundle.");
    expect(w.stub.turns.length).toBeGreaterThan(0);
    input.end();
    await run;
  }, T);
});
