// Bundles the sidecar for the installer (t6-22). tauri.windows.conf.json ships dist/ as <install>\agent:
//   main.mjs        the sidecar and every JS package it imports, in one file
//   prompts/        the system prompt, read at run time beside main.mjs
//   node_modules/@anthropic-ai/claude-agent-sdk-win32-x64/
//                   the SDK's native CLI (claude.exe). The SDK finds it by resolving this package
//                   next to its own module, so it keeps its package layout.
//   NOTICES.md      each bundled package's name, version, licence and licence text, generated from
//                   esbuild's own list of what went into main.mjs, so it can't drift.
// Run: npm run bundle (the app's beforeBuildCommand runs it before tauri bundles the installer).
import { build } from "esbuild";
import { closeSync, cpSync, existsSync, linkSync, mkdirSync, openSync, readFileSync, readSync, readdirSync, rmSync, statSync, utimesSync, writeFileSync, copyFileSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

export const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
export const NATIVE = "@anthropic-ai/claude-agent-sdk-win32-x64";
const NATIVE_FILES = ["package.json", "LICENSE.md", "README.md"];
const LICENCE_NAMES = /^(licen[cs]e|copying)(\.(md|txt|markdown))?$/i;
const NOTICE_NAMES = /^notice(\.(md|txt))?$/i;
// VB's SB-L2: packages whose published build carries another package's code inside it, so the metafile
// names only the outer one. tldts's dist inlines tldts-core.
const INLINED: Record<string, string[]> = { tldts: ["tldts-core"] };

// The package a bundled file belongs to: the path after its last node_modules/, with a scope if any.
export function packageOf(input: string): { name: string; dir: string } | undefined {
  const parts = input.split(/[\\/]/);
  const at = parts.lastIndexOf("node_modules");
  if (at < 0) return undefined;
  const name = parts[at + 1]?.startsWith("@") ? `${parts[at + 1]}/${parts[at + 2]}` : parts[at + 1];
  return { name, dir: parts.slice(0, at + 1).join("/") + "/" + name };
}

// The package's licence text, then its NOTICE file if it has one (Apache-2.0 4(d)).
function licenceText(dir: string): string | undefined {
  const files = readdirSync(dir);
  const licence = files.find((f) => LICENCE_NAMES.test(f));
  if (!licence) return undefined;
  const notice = files.find((f) => NOTICE_NAMES.test(f));
  return [licence, notice].flatMap((f) => (f ? [readFileSync(join(dir, f), "utf8").trim()] : [])).join("\n\n");
}

// One section per package; a package with no licence text of its own fails the bundle, so the
// installer never ships code whose notice is missing.
export function notices(dirs: Iterable<string>): string {
  const missing: string[] = [];
  const sections = [...dirs]
    .map((dir) => ({ dir, pkg: JSON.parse(readFileSync(join(dir, "package.json"), "utf8")) as { name: string; version: string; license?: unknown; licenses?: unknown } }))
    .sort((a, b) => a.pkg.name.localeCompare(b.pkg.name))
    .map(({ dir, pkg }) => {
      const text = licenceText(dir);
      if (!text) missing.push(pkg.name);
      const licence = typeof pkg.license === "string" ? pkg.license : JSON.stringify(pkg.license ?? pkg.licenses ?? "unknown");
      return `## ${pkg.name} ${pkg.version}\n\nLicence: ${licence}\n\n\`\`\`text\n${text ?? ""}\n\`\`\`\n`;
    });
  if (missing.length) throw new Error(`no licence text found for: ${missing.join(", ")}`);
  return [
    "# Third-party notices for Whisper's agent",
    "",
    "The agent (this folder) bundles the packages below into main.mjs and ships the Claude Agent SDK's",
    "native CLI beside it. Each package's licence text follows, as it ships with the package.",
    "",
    ...sections,
  ].join("\n");
}

export type NativePlaced = "kept" | "linked" | "copied";

// Whether two files hold the same bytes, read a chunk at a time (claude.exe is 403 MB).
function sameBytes(a: string, b: string): boolean {
  const [fa, fb] = [openSync(a, "r"), openSync(b, "r")];
  try {
    const [ba, bb] = [Buffer.alloc(1 << 20), Buffer.alloc(1 << 20)];
    for (;;) {
      const na = readSync(fa, ba, 0, ba.length, null);
      const nb = readSync(fb, bb, 0, bb.length, null);
      if (na !== nb || !ba.subarray(0, na).equals(bb.subarray(0, nb))) return false;
      if (na === 0) return true;
    }
  } finally {
    closeSync(fa);
    closeSync(fb);
  }
}

/**
 * Puts the 403 MB claude.exe at `to` without copying it again on a repeat run (vc-t6-22-M2): a link
 * to the source itself is kept; so is a copy with the source's size and modified time whose bytes
 * match too (vc-t6-22-L4: npm stamps every installed file with one fixed time, so size and time
 * alone can't tell a new claude.exe from the old one). Anything else is replaced: hard-linked, or,
 * only when linking is impossible (another volume), copied with the source's times.
 */
export function placeNative(from: string, to: string, link: (from: string, to: string) => void = linkSync): NativePlaced {
  const src = statSync(from);
  if (existsSync(to)) {
    const [s, d] = [statSync(from, { bigint: true }), statSync(to, { bigint: true })];
    const sameFile = s.ino !== 0n && s.dev === d.dev && s.ino === d.ino;
    // Within a millisecond: file systems keep modified times at different precisions.
    const sameStamp = d.size === s.size && Math.abs(statSync(to).mtimeMs - src.mtimeMs) < 1;
    if (sameFile || (sameStamp && sameBytes(from, to))) return "kept";
    rmSync(to, { force: true });
  }
  try {
    link(from, to);
    return "linked";
  } catch {
    copyFileSync(from, to);
    // Seconds with their fraction: a Date would round to the millisecond.
    utimesSync(to, src.atimeMs / 1000, src.mtimeMs / 1000);
    return "copied";
  }
}

/**
 * Builds the bundle into `outDir` (default dist/). Everything is written fresh except the native
 * CLI, which placeNative keeps, links or (failing that) copies.
 */
export async function bundle({ outDir = join(ROOT, "dist") }: { outDir?: string } = {}): Promise<{ outDir: string; packages: string[]; native: NativePlaced }> {
  mkdirSync(outDir, { recursive: true });
  // A fresh bundle around the native CLI: every other file goes.
  for (const entry of readdirSync(outDir)) if (entry !== "node_modules") rmSync(join(outDir, entry), { recursive: true, force: true });
  const result = await build({
    absWorkingDir: ROOT,
    entryPoints: [join(ROOT, "src", "main.ts")],
    outfile: join(outDir, "main.mjs"),
    bundle: true,
    platform: "node",
    format: "esm",
    target: "node22",
    // CommonJS packages inside an ES module bundle call require() for Node's own modules.
    banner: { js: 'import { createRequire as __whisperRequire } from "node:module"; const require = __whisperRequire(import.meta.url);' },
    legalComments: "eof",
    metafile: true,
    logLevel: "warning",
  });

  cpSync(join(ROOT, "src", "prompts"), join(outDir, "prompts"), { recursive: true });

  const nativeFrom = join(ROOT, "node_modules", ...NATIVE.split("/"));
  const nativeTo = join(outDir, "node_modules", ...NATIVE.split("/"));
  mkdirSync(nativeTo, { recursive: true });
  for (const f of NATIVE_FILES) copyFileSync(join(nativeFrom, f), join(nativeTo, f));
  const exe = join(nativeFrom, "claude.exe");
  if (!existsSync(exe)) throw new Error(`${exe} is missing: run npm ci in app/ai/agent (with optional dependencies)`);
  const native = placeNative(exe, join(nativeTo, "claude.exe"));

  const dirs = new Set([nativeFrom.split(sep).join("/")]);
  for (const input of Object.keys(result.metafile.inputs)) {
    const p = packageOf(input);
    if (p) dirs.add(join(ROOT, p.dir).split(sep).join("/"));
    for (const inner of p ? (INLINED[p.name] ?? []) : []) dirs.add(join(ROOT, "node_modules", inner).split(sep).join("/"));
  }
  writeFileSync(join(outDir, "NOTICES.md"), notices(dirs));
  return { outDir, packages: [...dirs].map((d) => relative(ROOT, d).split(sep).join("/")), native };
}

if (import.meta.main) {
  bundle().then(
    ({ outDir, packages, native }) => console.log(`agent bundle: ${outDir} (${packages.length} packages; claude.exe ${native})`),
    (e: unknown) => {
      console.error(e instanceof Error ? e.message : String(e));
      process.exit(1);
    },
  );
}
