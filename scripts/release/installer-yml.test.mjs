// node --test scripts/release/installer-yml.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";

// The workflow's file here, and where the public copy puts it.
const at = ["../../docs/oss/installer.yml", "../../.github/workflows/installer.yml"]
  .map((path) => new URL(path, import.meta.url))
  .find((url) => existsSync(url));
const yml = readFileSync(at, "utf8").replace(/\r\n/g, "\n");
const part = (from, to) => yml.slice(yml.indexOf(from), to ? yml.indexOf(to) : undefined);
const inputs = part("\non:", "\npermissions:");
const build = part("\n  build:\n", "\n  test:\n");
const tests = part("\n  test:\n");

test("from_run is optional, and only read access is added for it", () => {
  assert.match(inputs, /\n      from_run:\n(        .*\n)*        required: false(\n|$)/);
  assert.match(yml, /\npermissions:\n  contents: read\n  actions: read\njobs:/);
});

test("with from_run nothing is built; the test job still runs, and not after a failed build", () => {
  assert.match(build, /\n    if: \$\{\{ inputs\.from_run == '' \}\}\n/);
  assert.match(
    tests,
    /\n    if: \$\{\{ !cancelled\(\) && \(needs\.build\.result == 'success' \|\| \(needs\.build\.result == 'skipped' && inputs\.from_run != ''\)\) \}\}\n/,
  );
});

test("both installers come from the named run, and from this one without it", () => {
  const downloads = tests.split("actions/download-artifact@").slice(1);
  assert.equal(downloads.length, 2);
  for (const d of downloads) {
    const step = d.split("\n      - ")[0];
    assert.match(step, /run-id: \$\{\{ inputs\.from_run \|\| github\.run_id \}\}\n/);
    assert.match(step, /github-token: \$\{\{ inputs\.from_run != '' && github\.token \|\| '' \}\}/);
  }
});

test("the input reaches a script through env only, and must be a run number", () => {
  const expressions = yml.split("\n").filter((line) => line.includes("inputs.from_run"));
  for (const line of expressions) assert.match(line, /^\s*(if|run-id|github-token|FROM_RUN):/);
  assert.match(tests, /FROM_RUN: \$\{\{ inputs\.from_run \}\}/);
  assert.match(tests, /\$env:FROM_RUN -notmatch '\^\[0-9\]\+\$'/);
});

test("the checksum check of the tested installer stays", () => {
  assert.match(tests, /Get-FileHash \$new -Algorithm SHA256\)\.Hash -ne \$want\) \{ throw/);
});
