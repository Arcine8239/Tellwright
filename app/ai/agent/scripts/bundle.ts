// Bundles the sidecar for the installer (t6-22). tauri.windows.conf.json ships dist/ as <install>\agent:
//   main.mjs        the sidecar and every JS package it imports, in one file
//   prompts/        the system prompt, read at run time beside main.mjs
//   node.exe        the pinned Node, only with TELLWRIGHT_PACK_NODE set (the release build): it is a
//                   download, so no other build makes one.
//   NOTICES.md      each bundled package's name, version, licence and licence text, generated from
//                   esbuild's own list of what went into main.mjs, so it can't drift; Node's too.
// The SDK and its native program (claude.exe) are Anthropic's and are not bundled: the app fetches
// both on the user's click (program.toml).
// Run: npm run bundle (the app's beforeBuildCommand runs it before tauri bundles the installer).
import { build } from "esbuild";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

export const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
export const NATIVE = "@anthropic-ai/claude-agent-sdk-win32-x64";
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
    "# Third-party notices for Tellwright's agent",
    "",
    "The agent (this folder) bundles the packages below into main.mjs. Each package's licence text",
    "follows, as it ships with the package.",
    "",
    ...sections,
  ].join("\n");
}

export interface NodePin {
  version: string;
  url: string;
  sha256: string;
}
// The hash is nodejs.org's own, from that version's SHASUMS256.txt.
const NODE_VERSION = "24.24.0";
export const NODE: NodePin = {
  version: NODE_VERSION,
  url: `https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-win-x64.zip`,
  sha256: "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc",
};

/** Fetches the pinned Node, checks its hash, puts node.exe in `outDir` and returns its licence. */
export async function packNode(outDir: string, pin: NodePin): Promise<string> {
  const reply = await fetch(pin.url);
  if (!reply.ok) throw new Error(`Node ${pin.version}: ${pin.url} answered ${reply.status}`);
  const bytes = Buffer.from(await reply.arrayBuffer());
  const hash = createHash("sha256").update(bytes).digest("hex");
  if (hash !== pin.sha256) throw new Error(`Node ${pin.version}: the download's hash is ${hash}, not the pinned one`);
  const work = mkdtempSync(join(tmpdir(), "whisper-node-unpack-"));
  try {
    const zip = join(work, "node.zip");
    writeFileSync(zip, bytes);
    const folder = `node-v${pin.version}-win-x64`;
    // Windows' own tar reads zips; a tar found on PATH may not.
    execFileSync(join(process.env.SystemRoot!, "System32", "tar.exe"), ["-xf", zip, `${folder}/node.exe`, `${folder}/LICENSE`], { cwd: work });
    copyFileSync(join(work, folder, "node.exe"), join(outDir, "node.exe"));
    return readFileSync(join(work, folder, "LICENSE"), "utf8");
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

/** Builds the bundle into `outDir` (default dist/), written fresh; with `node`, Node is packed too. */
export async function bundle({ outDir = join(ROOT, "dist"), node }: { outDir?: string; node?: NodePin } = {}): Promise<{ outDir: string; packages: string[] }> {
  rmSync(outDir, { recursive: true, force: true });
  mkdirSync(outDir, { recursive: true });
  const result = await build({
    absWorkingDir: ROOT,
    entryPoints: [join(ROOT, "src", "main.ts")],
    outfile: join(outDir, "main.mjs"),
    bundle: true,
    // Loaded at run time from where the app fetched it (main.ts loadSdk).
    external: ["@anthropic-ai/claude-agent-sdk"],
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

  const dirs = new Set<string>();
  for (const input of Object.keys(result.metafile.inputs)) {
    const p = packageOf(input);
    if (p) dirs.add(join(ROOT, p.dir).split(sep).join("/"));
    for (const inner of p ? (INLINED[p.name] ?? []) : []) dirs.add(join(ROOT, "node_modules", inner).split(sep).join("/"));
  }
  const nodeLicence = node ? `\n## Node.js ${node.version}\n\n\`\`\`text\n${(await packNode(outDir, node)).trim()}\n\`\`\`\n` : "";
  writeFileSync(join(outDir, "NOTICES.md"), notices(dirs) + nodeLicence);
  return { outDir, packages: [...dirs].map((d) => relative(ROOT, d).split(sep).join("/")) };
}

if (import.meta.main) {
  bundle({ node: process.env.TELLWRIGHT_PACK_NODE ? NODE : undefined }).then(
    ({ outDir, packages }) => console.log(`agent bundle: ${outDir} (${packages.length} packages)`),
    (e: unknown) => {
      console.error(e instanceof Error ? e.message : String(e));
      process.exit(1);
    },
  );
}
