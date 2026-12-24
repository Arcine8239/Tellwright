// Bundles the installed third-party notices into the app as `virtual:third-party-notices` (decision
// t9-vf-40): the About page's "Open-source licences" renders them. A virtual module, read here in Node,
// so neither the dev server nor the tests need to serve files from outside app/ui.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import type { Plugin } from "vite";

const ID = "virtual:third-party-notices";
const RESOLVED = "\0" + ID;
/**
 * The notices the installer puts beside whisper.exe (t6-vf-213, CoS ruling): written for users and complete
 * (sherpa-onnx, ONNX Runtime, the VC++ runtime, the assets), with every licence text.
 * The repo-root THIRD-PARTY-NOTICES.md is the room's record and is not shown in the app.
 */
export const NOTICES_PATH = resolve(__dirname, "../core/THIRD-PARTY-NOTICES.md");

/**
 * What the app shows: the file from its first section on. Its own title and intro speak about "this
 * installer" and "this file", so the licences page gives its own title and description instead (t6-19).
 */
export function appNotices(markdown: string): string {
  const lines = markdown.replace(/\r\n/g, "\n").split("\n");
  let inFence = false;
  let start = -1;
  for (let i = 0; i < lines.length && start < 0; i += 1) {
    const l = lines[i];
    if (/^ {0,3}```/.test(l)) inFence = !inFence;
    if (inFence) continue;
    // A "## " heading, or a section written underlined (t6-vf-216): a text line over a "---" line.
    // A "---" after a blank line is a rule, and a "===" underline is a title, so neither starts it.
    if (/^##\s/.test(l)) start = i;
    else if (l.trim() && !/^ {0,3}([-=]{3,}|#)/.test(l) && /^ {0,3}-+\s*$/.test(lines[i + 1] ?? "")) start = i;
  }
  // No section means the file changed shape; showing all of it would put its installer title and
  // intro on the page, so the build stops and says so (t6-vf-221).
  if (start < 0) throw new Error(`${NOTICES_PATH}: no "## " section to show on the licences page`);
  return lines.slice(start).join("\n").trim() + "\n";
}

/**
 * The dev server's watch: it skips the Rust core (its builds churn there), except the notices file
 * this plugin reads, so editing it reloads the licences page (t6-vf-221).
 */
export function watchIgnored(path: string): boolean {
  const p = path.replace(/\\/g, "/");
  if (p.toLowerCase() === NOTICES_PATH.replace(/\\/g, "/").toLowerCase()) return false;
  return /(^|\/)core\//.test(p);
}

export function thirdPartyNotices(): Plugin {
  return {
    name: "whisper-third-party-notices",
    resolveId: (id) => (id === ID ? RESOLVED : null),
    load(id) {
      if (id !== RESOLVED) return null;
      this.addWatchFile(NOTICES_PATH);
      return `export default ${JSON.stringify(appNotices(readFileSync(NOTICES_PATH, "utf8")))};`;
    },
  };
}
