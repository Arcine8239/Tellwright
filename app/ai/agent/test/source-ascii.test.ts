// The sidecar's own source stays printable ASCII (chief of staff, room-wide hazard): tools that write files
// can turn an escape into the raw character, so a test could hold an invisible bidi or zero-width
// character a reviewer can't see. Any other character is written as an escape or built with
// String.fromCharCode / String.fromCodePoint.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const ROOT = join(import.meta.dirname, "..");
const DIRS = ["src", "test", "protocol", "scripts"];
const TEXT = /\.(ts|mts|mjs|js|json)$/;

function files(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = join(dir, e.name);
    return e.isDirectory() ? files(p) : TEXT.test(e.name) ? [p] : [];
  });
}

// Tab, line feed, carriage return and 0x20..0x7e only.
const printable = (c: number) => c === 9 || c === 10 || c === 13 || (c >= 0x20 && c <= 0x7e);

describe("source", () => {
  it("every source, test and protocol file is printable ASCII", () => {
    const found: string[] = [];
    for (const f of DIRS.flatMap((d) => files(join(ROOT, d)))) {
      readFileSync(f, "utf8")
        .split("\n")
        .forEach((line, i) => {
          for (const ch of line) {
            const c = ch.codePointAt(0)!;
            if (!printable(c)) found.push(`${f.slice(ROOT.length + 1)}:${i + 1} U+${c.toString(16).toUpperCase().padStart(4, "0")}`);
          }
        });
    }
    expect(found).toEqual([]);
  });

  it("the check finds a hidden character", () => {
    const hidden = `a${String.fromCharCode(0x202e)}b`;
    expect([...hidden].every((ch) => printable(ch.codePointAt(0)!))).toBe(false);
  });
});
