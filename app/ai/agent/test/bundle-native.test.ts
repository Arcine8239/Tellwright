// vc-t6-22-M2: the bundle never copies the 403 MB claude.exe on a repeat run. placeNative keeps a
// link to the source, or a copy whose size, modified time and bytes match (vc-t6-22-L4), else
// hard-links, else (linking impossible) copies and stamps the source's times so the next run keeps it.
import { afterEach, describe, expect, it } from "vitest";
import { mkdtempSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { placeNative } from "../scripts/bundle.ts";

let dir = "";
afterEach(() => dir && rmSync(dir, { recursive: true, force: true }));

function files() {
  dir = mkdtempSync(join(tmpdir(), "whisper-native-"));
  const from = join(dir, "claude.exe");
  writeFileSync(from, "native cli");
  return { from, to: join(dir, "out-claude.exe") };
}
const noLink = () => {
  throw new Error("EXDEV: cross-device link not permitted");
};

describe("placing the native CLI in the bundle", () => {
  it("hard-links it, then keeps it on a repeat run", () => {
    const { from, to } = files();
    expect(placeNative(from, to)).toBe("linked");
    expect(readFileSync(to, "utf8")).toBe("native cli");
    expect(placeNative(from, to)).toBe("kept");
  });

  it("copies only when linking is impossible, and a repeat run keeps that copy", () => {
    const { from, to } = files();
    expect(placeNative(from, to, noLink)).toBe("copied");
    expect(readFileSync(to, "utf8")).toBe("native cli");
    expect(Math.abs(statSync(to).mtimeMs - statSync(from).mtimeMs)).toBeLessThan(1);
    expect(placeNative(from, to, noLink)).toBe("kept");
  });

  it("places it again when the source changed", () => {
    const { from, to } = files();
    placeNative(from, to, noLink);
    writeFileSync(from, "a newer native cli");
    const later = new Date(Date.now() + 60_000);
    utimesSync(from, later, later);
    expect(placeNative(from, to, noLink)).toBe("copied");
    expect(readFileSync(to, "utf8")).toBe("a newer native cli");
  });

  // vc-t6-22-L4: npm stamps every installed file with one fixed time, so size and time can't tell a
  // new claude.exe of the same size from the old one.
  const npmTime = new Date("1985-10-26T08:15:00Z");
  it("a new source of the same size and npm's fixed time replaces a link to the old one", () => {
    const { from, to } = files();
    utimesSync(from, npmTime, npmTime);
    expect(placeNative(from, to)).toBe("linked");
    rmSync(from);
    writeFileSync(from, "native CLI");
    utimesSync(from, npmTime, npmTime);
    expect(placeNative(from, to)).toBe("linked");
    expect(readFileSync(to, "utf8")).toBe("native CLI");
  });

  it("a new source of the same size and npm's fixed time replaces a copy of the old one", () => {
    const { from, to } = files();
    utimesSync(from, npmTime, npmTime);
    expect(placeNative(from, to, noLink)).toBe("copied");
    writeFileSync(from, "native CLI");
    utimesSync(from, npmTime, npmTime);
    expect(placeNative(from, to, noLink)).toBe("copied");
    expect(readFileSync(to, "utf8")).toBe("native CLI");
  });
});
