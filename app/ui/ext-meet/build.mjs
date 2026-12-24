// Builds the unpacked extension into ext-meet/dist, zips it to ext-meet/whisper-meeting-names.zip, and copies it to
// app/core/resources/meet-extension, which the installer carries (d281: an installed user loads that folder).
// Run from app/ui: `npm run build:ext`.
// shortcut: esbuild comes with vite; add it as a direct devDependency if vite ever drops it.
import { build } from "esbuild";
import { cpSync, mkdirSync, rmSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const dist = join(root, "dist");
rmSync(dist, { recursive: true, force: true });
mkdirSync(dist);

await build({
  entryPoints: ["background", "meet", "zoom", "options"].map((n) => join(root, "src", `${n}.ts`)),
  outdir: dist,
  bundle: true,
  format: "iife",
  target: "chrome116",
  logLevel: "warning",
});
// The pairing page's CSS: Whisper's design tokens and primitives, bundled into one file.
await build({ entryPoints: [join(root, "options.css")], outdir: dist, bundle: true, logLevel: "warning", loader: { ".woff2": "file" } });
for (const f of ["manifest.json", "options.html"]) cpSync(join(root, f), join(dist, f));

const zip = join(root, "whisper-meeting-names.zip");
rmSync(zip, { force: true });
// Windows 10+ ships bsdtar as System32\tar.exe, which writes a zip with -a. Named in full, because
// Git Bash puts GNU tar (no zip) first on the PATH.
const tar = process.platform === "win32" ? join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe") : "tar";
execFileSync(tar, ["-a", "-c", "-f", zip, "-C", dist, "."], { stdio: "inherit" });
// Replaced whole, so a file the extension no longer has can't ride along into the installer.
const shipped = join(root, "..", "..", "core", "resources", "meet-extension");
rmSync(shipped, { recursive: true, force: true });
cpSync(dist, shipped, { recursive: true });
console.log(`built ${dist}, ${zip} and ${shipped}`);
