// t7-vf-23: a transition's length comes from the motion tokens (--w-dur-*), which reduced motion cuts
// to 1 ms (tokens.css); a raw duration-150 or 150ms does not follow it. And the meeting's flag
// timeline stays inside its track.
import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const src = resolve(__dirname, "..");
const read = (...p: string[]) => readFileSync(resolve(src, ...p), "utf8").replace(/\r\n/g, "\n");
const filesIn = (dir: string, ext: RegExp) =>
  readdirSync(resolve(src, dir))
    .filter((f) => ext.test(f) && !/\.test\./.test(f))
    .map((f) => `${dir}/${f}`);

describe("t7-vf-23: motion and the timeline", () => {
  it("shared controls and the Meetings tab take their transition lengths from the tokens", () => {
    const raw = [...filesIn("components/ui", /\.tsx$/), ...filesIn("app/meetings", /\.(tsx|css)$/)].flatMap((f) =>
      read(f)
        .split("\n")
        .flatMap((line, i) => [...line.matchAll(/\bduration-\d+\b|\b\d+(?:\.\d+)?ms\b/g)].map((m) => `${f}:${i + 1} ${m[0]}`)),
    );
    expect(raw).toEqual([]);
  });

  it("the reduced-motion rule really does cut the token", () => {
    const tokens = read("design/tokens.css");
    const at = tokens.indexOf("@media (prefers-reduced-motion: reduce)");
    expect(at).toBeGreaterThan(0);
    expect(tokens.slice(at)).toMatch(/--w-dur-quick:\s*1ms/);
  });

  it("a flag at the very end of the meeting can't stick out of the timeline track", () => {
    const css = read("app/meetings/meetings.css");
    const track = css.split("\n").slice(css.split("\n").findIndex((l) => l.startsWith(".meeting-timeline {")));
    const rule = track.slice(0, track.findIndex((l) => l.startsWith("}")) + 1).join("\n");
    expect(rule).toContain("overflow: hidden");
  });
});
