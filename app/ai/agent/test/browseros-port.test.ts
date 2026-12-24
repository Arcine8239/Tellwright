// BrowserOS's MCP port (t6-22 follow-up: the orchestrator's live install listens on
// 127.0.0.1:9000/mcp, not the 9239 the sidecar assumed). BROWSEROS_MCP_URL stays the override;
// without it the sidecar tries 9000 then 9239 and takes the first that answers as BrowserOS.
// Stub servers only: every test injects its candidates, so none reaches the user's real BrowserOS.
import { afterEach, describe, expect, it } from "vitest";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { BROWSEROS_CANDIDATES, browserosStart, findBrowserOS, looksLikeBrowserOS } from "../src/main.ts";
import { startFakeBrowserOS, type FakeBrowserOS } from "./fake-browseros.ts";
import { isType, start, tools, world, type Sidecar, type World } from "./harness.ts";
import { text, toolUse } from "./stub-anthropic.ts";

const T = 60_000;
// The discard port: nothing listens there.
const DEAD = "http://127.0.0.1:9/mcp";
let fb: FakeBrowserOS | undefined;
let other: Server | undefined;
let w: World | undefined;
let sc: Sidecar | undefined;

afterEach(async () => {
  sc?.end();
  await sc?.done.catch(() => {});
  sc = undefined;
  await w?.close();
  w = undefined;
  await fb?.close();
  fb = undefined;
  await new Promise<void>((r) => (other ? other.close(() => r()) : r()));
  other = undefined;
});

describe("finding BrowserOS's MCP port", () => {
  it("tries BrowserOS's current port 9000 before the older 9239", () => {
    expect(BROWSEROS_CANDIDATES).toEqual(["http://127.0.0.1:9000/mcp", "http://127.0.0.1:9239/mcp"]);
  });

  it("takes the first candidate that answers as BrowserOS", async () => {
    fb = await startFakeBrowserOS();
    expect(await findBrowserOS([DEAD, fb.url])).toBe(fb.url);
  });

  it("skips a port where something else answers", async () => {
    other = createServer((_req, res) => {
      res.statusCode = 404;
      res.end("not an MCP server");
    });
    await new Promise<void>((r) => other!.listen(0, "127.0.0.1", () => r()));
    const otherUrl = `http://127.0.0.1:${(other.address() as AddressInfo).port}/mcp`;
    fb = await startFakeBrowserOS();
    expect(await findBrowserOS([otherUrl, fb.url])).toBe(fb.url);
  });

  // The live BrowserOS (orchestrator's read) names its page tool `snapshot`; older builds `take_snapshot`.
  it("knows BrowserOS by either snapshot tool", () => {
    expect(looksLikeBrowserOS(["tabs", "navigate", "snapshot", "act"])).toBe(true);
    expect(looksLikeBrowserOS(["list_pages", "take_snapshot", "click"])).toBe(true);
    expect(looksLikeBrowserOS(["read_file", "write_file"])).toBe(false);
    expect(looksLikeBrowserOS(["snapshot"])).toBe(false);
  });

  // vc-t6-22-L3: until BrowserOS is found, calls go to the first candidate GIVEN, so a test's own list
  // (or none at all) never sends a job's claude.exe to the user's real port 9000.
  it("before one is found, the URL is the first candidate given, never a port nobody gave", () => {
    expect(browserosStart(undefined, [DEAD, "http://127.0.0.1:1234/mcp"])).toBe(DEAD);
    expect(browserosStart(undefined, [])).toBe(DEAD);
    expect(browserosStart("http://127.0.0.1:5555/mcp", [DEAD])).toBe("http://127.0.0.1:5555/mcp");
    expect(browserosStart(undefined, BROWSEROS_CANDIDATES)).toBe(BROWSEROS_CANDIDATES[0]);
  });

  it("finds nothing when no candidate is BrowserOS", async () => {
    expect(await findBrowserOS([DEAD])).toBeUndefined();
  });

  it("a job with no BROWSEROS_MCP_URL uses the BrowserOS it found", async () => {
    w = await world([toolUse("mcp__browseros__take_snapshot", { page: 1 }), text("Done.")]);
    delete w.env.BROWSEROS_MCP_URL;
    sc = start({ env: w.env, dataDir: w.dataDir, browserosCandidates: [DEAD, w.fb.url] });
    sc.send({ type: "job", id: "j1", text: "look at the page", shortcuts: [] });
    await sc.waitFor(isType("done"));
    expect(tools(w.fb)).toContain("take_snapshot");
  }, T);
});
