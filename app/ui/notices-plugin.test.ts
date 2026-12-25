import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { describe, expect, it } from "vitest";
import { NOTICES_PATH, appNotices, watchIgnored } from "./notices-plugin";

const lines = (...l: string[]) => l.join("\n");

/**
 * Wording that belongs to the repo or the room, never to the notices users read. t6-vf-221 closed the
 * gaps: finding and decision ids, room roles and tools, task numbers, Windows-style repo paths.
 */
const INTERNAL = [
  /\broom\b/i,
  /\bt\d+\b/,
  /planner/i,
  /#\d+/,
  /P0-SCAFFOLD/,
  /scripts[\\/]/,
  /\.ps1\b/,
  /\bapp[\\/](core|ui)[\\/]/,
  /\bvf-\d+/,
  /\bvc-[a-z0-9]+-/i,
  /\b(decision|ruling)\s+\d+/i,
  /\bd\d{2,3}\b/,
  /\bCoS\b/,
  /chief of staff/i,
  /orchestrator/i,
  /\bseat\b/i,
  /\bruflo\b/i,
  /\bworktree\b/i,
  /\bTask \d+/,
  /fetch-models/,
];

// t6-19 / t6-vf-213 (CoS ruling): the licences page shows the notices the installer ships
// (app/core/THIRD-PARTY-NOTICES.md), not the repo-root file, which is the room's record.
describe("appNotices", () => {
  const real = appNotices(readFileSync(NOTICES_PATH, "utf8"));

  it("reads the installed notices file", () => {
    expect(NOTICES_PATH.replace(/\\/g, "/")).toMatch(/\/app\/core\/THIRD-PARTY-NOTICES\.md$/);
  });

  it("names everything the installer ships, with the licence texts in full", () => {
    for (const name of ["sherpa-onnx", "ONNX Runtime", "Microsoft Visual C++ runtime", "Parakeet", "Silero VAD", "Noto Sans CJK", "Inter", "Newsreader", "Geist Mono", "SCOWL"]) {
      expect(real).toContain(name);
    }
    // The app shell's MIT notice is its own copyright line, not any other project's MIT line.
    expect(real).toContain("Copyright (c) 2025 CJ Pais");
    expect(real).toContain("Permission is hereby granted");
    expect(real).toContain("SIL Open Font License");
    expect(real).toContain("Apache License");
    // What 1.1 newly ships: llama.cpp with its copyright line and OpenMP runtime, and Node.js.
    for (const name of ["### llama.cpp (", "The ggml authors", "llama\\libomp.dll", "llama\\LICENSE-LLVM-OpenMP", "**Node.js** (`agent\\node.exe`)"]) {
      expect(real).toContain(name);
    }
    // d149: the old speech engine left the installer, so it is not credited as shipped.
    expect(real).not.toMatch(/transcribe\.cpp/i);
  });

  it("drops the file's own title and installer intro; the page has its own title and description", () => {
    expect(real.startsWith("## Software")).toBe(true);
    expect(real).not.toMatch(/^# /m);
    expect(real).not.toMatch(/this installer/i);
  });

  it("carries no repo or room wording", () => {
    for (const re of INTERNAL) expect(real).not.toMatch(re);
  });

  it("a heading inside a code block before the first section isn't taken as the start", () => {
    const md = lines("# Title", "", "Intro.", "```", "## not a heading", "```", "", "## Software", "", "body", "");
    expect(appNotices(md)).toBe(lines("## Software", "", "body", ""));
  });

  // t6-vf-216: Markdown also writes headings underlined ("Title" over "====", "Software" over "----").
  it("an underlined title is dropped and an underlined section is the start", () => {
    const md = lines("Title", "=====", "", "Intro.", "", "Software", "--------", "", "body", "");
    expect(appNotices(md)).toBe(lines("Software", "--------", "", "body", ""));
  });

  it("an underlined title before a '## ' section is dropped too", () => {
    const md = lines("Third-party notices", "===", "", "Intro.", "", "## Software", "", "body", "");
    expect(appNotices(md)).toBe(lines("## Software", "", "body", ""));
  });

  it("a '---' rule after a blank line is a rule, not a section", () => {
    const md = lines("# Title", "", "Intro.", "", "---", "", "## Software", "", "body", "");
    expect(appNotices(md)).toBe(lines("## Software", "", "body", ""));
  });

  // t6-vf-221: with no section the app used to show the whole file, installer title and all, silently.
  it("a file with no section fails loudly instead of showing the whole file", () => {
    expect(() => appNotices(lines("# Title", "", "Only an intro.", ""))).toThrow(/no "## " section/);
  });
});

// t6-vf-221: the dev server's watch ignores the Rust core, which hid the notices file the plugin
// watches; editing it now reloads the licences page in `tauri dev`.
describe("dev watch", () => {
  it("ignores the core except the notices file", () => {
    expect(watchIgnored(NOTICES_PATH)).toBe(false);
    expect(watchIgnored(NOTICES_PATH.replace(/\\/g, "/"))).toBe(false);
    expect(watchIgnored(NOTICES_PATH.replace(/\//g, "\\"))).toBe(false);
    expect(watchIgnored(join(dirname(NOTICES_PATH), "src", "lib.rs"))).toBe(true);
    expect(watchIgnored("C:/repo/app/core/target/debug/whisper.exe")).toBe(true);
    expect(watchIgnored(join(__dirname, "src", "App.tsx"))).toBe(false);
  });

  it("vite.config uses it", () => {
    const vite = readFileSync(join(__dirname, "vite.config.ts"), "utf8");
    expect(vite).toMatch(/ignored:\s*watchIgnored\b/);
    expect(vite).not.toMatch(/ignored:\s*\[\s*"\*\*\/core\/\*\*"\s*\]/);
  });
});
