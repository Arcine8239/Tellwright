// node --test scripts/release/build.test.mjs
// The workflow runs build.ps1 with Windows PowerShell 5.1, so its pieces are tried with that.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";

const script = readFileSync(new URL("./build.ps1", import.meta.url), "utf8");

test("finds Microsoft's C++ runtime DLLs in Visual Studio's folders", { skip: process.platform !== "win32" }, (t) => {
  // The script's own lines: from the search up to the copying of what it found.
  const search = script.match(/^ *\$runtime = [\s\S]*?(?=^ *\$runtime \|)/m)[0];
  const redist = mkdtempSync(join(tmpdir(), "redist-"));
  t.after(() => rmSync(redist, { recursive: true, force: true }));
  for (const file of [
    "x64/Microsoft.VC143.CRT/msvcp140.dll",
    "x64/Microsoft.VC143.CRT/vcruntime140.dll",
    "x64/Microsoft.VC143.CRT/vcruntime140_1.dll",
    "x64/Microsoft.VC143.OpenMP/vcomp140.dll",
    "x64/Microsoft.VC143.OpenMP/notes.txt",
    "x64/Microsoft.VC143.MFC/mfc140.dll",
  ]) {
    mkdirSync(dirname(join(redist, file)), { recursive: true });
    writeFileSync(join(redist, file), "");
  }
  const code = `$ErrorActionPreference = 'Stop'; $redist = @{ FullName = $env:REDIST }\n${search}\n$runtime.Name`;
  const encoded = Buffer.from(code, "utf16le").toString("base64");
  const run = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-EncodedCommand", encoded], {
    encoding: "utf8",
    env: { ...process.env, REDIST: redist },
  });
  assert.equal(run.status, 0, run.stderr);
  const found = run.stdout.split(/\r?\n/).filter(Boolean).sort();
  assert.deepEqual(found, ["msvcp140.dll", "vcomp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"]);
});
