// The installer carries its own Node: one pinned version, checked by hash before anything is unpacked.
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { NODE, packNode, type NodePin } from "../scripts/bundle.ts";

let dir = "";
let server: Server;
let pin: NodePin;
let asked = 0;

beforeAll(async () => {
  dir = mkdtempSync(join(tmpdir(), "whisper-node-"));
  const folder = join(dir, "node-v1.2.3-win-x64");
  mkdirSync(folder);
  writeFileSync(join(folder, "node.exe"), "the node program");
  writeFileSync(join(folder, "LICENSE"), "Node's licence text");
  writeFileSync(join(folder, "npm.cmd"), "not wanted");
  const zip = join(dir, "node.zip");
  execFileSync(join(process.env.SystemRoot!, "System32", "tar.exe"), ["-a", "-cf", zip, "node-v1.2.3-win-x64"], { cwd: dir });
  const bytes = readFileSync(zip);
  server = createServer((_, res) => {
    asked += 1;
    res.end(bytes);
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const { port } = server.address() as { port: number };
  pin = { version: "1.2.3", url: `http://127.0.0.1:${port}/node-v1.2.3-win-x64.zip`, sha256: createHash("sha256").update(bytes).digest("hex") };
});

afterAll(() => {
  server.close();
  rmSync(dir, { recursive: true, force: true });
});

describe("packing Node into the bundle", () => {
  it("is pinned to nodejs.org over https, with a hash", () => {
    expect(NODE.url).toBe(`https://nodejs.org/dist/v${NODE.version}/node-v${NODE.version}-win-x64.zip`);
    expect(NODE.sha256).toMatch(/^[0-9a-f]{64}$/);
  });

  it("puts node.exe in the bundle and hands back its licence", async () => {
    const out = join(dir, "out");
    mkdirSync(out);
    expect(await packNode(out, pin)).toContain("Node's licence text");
    expect(readFileSync(join(out, "node.exe"), "utf8")).toBe("the node program");
    expect(existsSync(join(out, "npm.cmd"))).toBe(false);
  });

  it("packs nothing from a download whose hash is wrong", async () => {
    const out = join(dir, "bad");
    mkdirSync(out);
    await expect(packNode(out, { ...pin, sha256: "0".repeat(64) })).rejects.toThrow(/hash/);
    expect(existsSync(join(out, "node.exe"))).toBe(false);
  });
});
