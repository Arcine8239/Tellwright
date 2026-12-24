import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

// Overhaul "One line": colour means live. On the agent's surfaces and the dashboard page, flare shows
// only where something is happening now; voice colours never stand for a state; no raw colours.
const FILES = ["agent.css", "chat/chat.css", "../app/dashboard/dashboard.css"];
const css = (f: string) => readFileSync(resolve(__dirname, f), "utf8").replace(/\/\*[\s\S]*?\*\//g, "").replace(/@import[^;]*;/g, "");

type Declaration = { file: string; selector: string; text: string };
const declarations: Declaration[] = FILES.flatMap((file) =>
  [...css(file).matchAll(/([^{}]+)\{([^{}]*)\}/g)].flatMap(([, selector, body]) =>
    body
      .split(";")
      .map((d) => d.trim())
      .filter(Boolean)
      .map((text) => ({ file, selector: selector.trim().replace(/\s+/g, " "), text })),
  ),
);
const offending = (bad: (d: Declaration) => boolean) => declarations.filter(bad).map((d) => `${d.file}: ${d.selector} { ${d.text} }`);

// The states in which something is happening now.
const LIVE = [/\[data-state="busy"\]/, /\[data-status="running"\]/, /\[data-live\]/, /\[data-tone="working"\]/, /\.aj-spin\b/, /\.th-working\b/];
const FLARE = /var\(--(w-flare[a-z-]*|w-live|agent-live)\b/;

describe("colour means live", () => {
  it("reads the three files", () => {
    for (const file of FILES) expect(declarations.filter((d) => d.file === file).length, file).toBeGreaterThan(20);
  });

  it("flare shows only in a live state", () => {
    const alias = (d: Declaration) => d.selector === ":root" && d.text.startsWith("--agent-live:");
    expect(offending((d) => FLARE.test(d.text) && !alias(d) && !d.selector.split(",").every((s) => LIVE.some((l) => l.test(s))))).toEqual([]);
  });

  it("a running job and a busy agent do show it", () => {
    expect(declarations.some((d) => d.selector.includes('[data-state="busy"]') && FLARE.test(d.text))).toBe(true);
    expect(declarations.some((d) => d.selector.includes('[data-status="running"]') && FLARE.test(d.text))).toBe(true);
  });

  it("no voice colour stands for a state", () => {
    expect(offending((d) => /var\(--w-(ai|lilac|coral|aqua)(-[a-z]+)?\)/.test(d.text))).toEqual([]);
  });

  it("no raw colour: every colour is a token", () => {
    // A mask's black is coverage, not a colour anyone sees.
    expect(offending((d) => !d.text.startsWith("mask") && !d.text.startsWith("-webkit-mask") && /#[0-9a-fA-F]{3,8}\b|\b(rgba?|hsla?|oklch|oklab)\(/.test(d.text))).toEqual([]);
  });
});
