// The agent's program (claude.exe) is not in the installer: the app fetches the version pinned in
// program.toml, Anthropic's own npm package, after the user's click.
import { afterEach, describe, expect, it, onTestFinished } from "vitest";
import { createHash } from "node:crypto";
import { createReadStream, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { NATIVE, ROOT } from "../scripts/bundle.ts";
import { IN_PROGRAM_FOLDER, PROGRAM_CHANGED } from "../src/main.ts";
import { isType, start, world, type Sidecar, type World } from "./harness.ts";

const pin = () => {
  const text = readFileSync(join(ROOT, "program.toml"), "utf8");
  const value = (key: string) => {
    const m = new RegExp(`^${key} = "?([^"\\r\\n]+)"?\\r?$`, "m").exec(text);
    if (!m) throw new Error(`program.toml has no ${key}`);
    return m[1];
  };
  return value;
};
const lock = (name: string) => {
  const all = JSON.parse(readFileSync(join(ROOT, "package-lock.json"), "utf8")) as {
    packages: Record<string, { version: string; resolved: string; integrity: string }>;
  };
  return all.packages[`node_modules/${name}`];
};
const SDK = "@anthropic-ai/claude-agent-sdk";
const sha256 = async (path: string) => {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk as Buffer);
  return hash.digest("hex");
};

describe("the agent program's pin", () => {
  it("is the version, address and hash package-lock.json installs", () => {
    const [p, l] = [pin(), lock(NATIVE)];
    expect([p("version"), p("url"), p("integrity")]).toEqual([l.version, l.resolved, l.integrity]);
    expect(p("url")).toMatch(/^https:\/\/registry\.npmjs\.org\//);
  });

  it("names the program inside the package, with its size and hash", async () => {
    const p = pin();
    expect(p("file")).toBe("package/claude.exe");
    const installed = join(ROOT, "node_modules", ...NATIVE.split("/"), "claude.exe");
    expect([Number(p("bytes")), p("sha256")]).toEqual([statSync(installed).size, await sha256(installed)]);
    // The click says the size of what is downloaded and links the source and Anthropic's terms.
    expect(Number(p("download_bytes"))).toBeGreaterThan(100_000_000);
    expect(Number(p("bytes"))).toBeGreaterThan(Number(p("download_bytes")));
    expect(p("source_page")).toMatch(/^https:\/\/www\.npmjs\.com\//);
    expect(p("terms")).toMatch(/^https:\/\/code\.claude\.com\//);
    expect(p("usage_policy")).toBe("https://www.anthropic.com/legal/aup");
  }, 60_000);

  it("pins the SDK's JavaScript the same way: it is Anthropic's too, so it is not shipped", async () => {
    const [p, l] = [pin(), lock(SDK)];
    expect([p("version"), p("sdk_url"), p("sdk_integrity")]).toEqual([l.version, l.resolved, l.integrity]);
    expect(p("sdk_file")).toBe("package/sdk.mjs");
    const installed = join(ROOT, "node_modules", ...SDK.split("/"), "sdk.mjs");
    expect([Number(p("sdk_bytes")), p("sdk_sha256")]).toEqual([statSync(installed).size, await sha256(installed)]);
    expect(Number(p("sdk_download_bytes"))).toBeGreaterThan(1_000_000);
  });
});

// The app hashes the two files at every start and holds them. A file added to their folder afterwards
// would be loaded when the program next starts, so the sidecar looks there before every job.
describe("the fetched program's folder", () => {
  const LINE = "The agent's program didn't pass its check. Download it again";
  let w: World | undefined;
  let sc: Sidecar | undefined;
  afterEach(async () => {
    sc?.end();
    await sc?.done;
    await w?.close();
    [w, sc] = [undefined, undefined];
  });

  it("is looked at before each job: with a stranger in it, nothing is started", async () => {
    const kept = mkdtempSync(join(tmpdir(), "whisper-agent-kept-"));
    onTestFinished(() => rmSync(kept, { recursive: true, force: true }));
    writeFileSync(join(kept, "claude.exe"), "not really");
    writeFileSync(join(kept, "program.tgz"), "left by a download cut short");
    writeFileSync(join(kept, "sdk.mjs"), 'export function query() { throw new Error("query ran"); }\n');
    w = await world([], { WHISPER_AGENT_PROGRAM: join(kept, "claude.exe") });
    sc = start({ env: w.env, dataDir: w.dataDir });
    const failed = async (id: string) => {
      sc!.send({ type: "job", id, text: "say hello", shortcuts: [] });
      return (await sc!.waitFor(isType("error", id))).message as string;
    };
    expect(await failed("j1")).toContain("query ran");
    writeFileSync(join(kept, "version.dll"), "planted");
    expect(await failed("j2")).toBe(LINE);
  }, 60_000);

  it("holds the same files, and says the same line, as the app's own check", () => {
    const rust = readFileSync(join(ROOT, "..", "..", "core", "src", "agent", "sidecar.rs"), "utf8");
    const list = /const IN_PROGRAM_FOLDER: \[&str; \d+\] = \[([^\]]*)\]/.exec(rust)?.[1] ?? "";
    expect(IN_PROGRAM_FOLDER).toEqual([...list.matchAll(/"([^"]+)"/g)].map((m) => m[1]));
    expect(PROGRAM_CHANGED).toBe(LINE);
    expect(rust).toContain(`"${LINE}"`);
  });
});
