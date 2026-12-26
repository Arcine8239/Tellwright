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

test("from_run and old_run are optional, and only read access is added for them", () => {
  assert.match(inputs, /\n      from_run:\n(        .*\n)*        required: false(\n|$)/);
  assert.match(inputs, /\n      old_run:\n(        .*\n)*        required: false(\n|$)/);
  assert.match(yml, /\npermissions:\n  contents: read\n  actions: read\njobs:/);
});

test("with from_run nothing is built; the test job still runs, and not after a failed build", () => {
  assert.match(build, /\n    if: \$\{\{ inputs\.from_run == '' \}\}\n/);
  assert.match(
    tests,
    /\n    if: \$\{\{ !cancelled\(\) && \(needs\.build\.result == 'success' \|\| \(needs\.build\.result == 'skipped' && inputs\.from_run != ''\)\) \}\}\n/,
  );
});

test("the installers come from the named runs, and from this one without them", () => {
  const downloads = tests.split("actions/download-artifact@").slice(1);
  assert.equal(downloads.length, 2);
  const runs = [
    /name: installer\n[^]*run-id: \$\{\{ inputs\.from_run \|\| github\.run_id \}\}\n/,
    /name: old-installer\n[^]*run-id: \$\{\{ \(inputs\.from_run != '' && inputs\.old_run\) \|\| inputs\.from_run \|\| github\.run_id \}\}\n/,
  ];
  for (const [i, d] of downloads.entries()) {
    const step = d.split("\n      - ")[0];
    assert.match(step, runs[i]);
    assert.match(step, /github-token: \$\{\{ inputs\.from_run != '' && github\.token \|\| '' \}\}/);
  }
});

test("the inputs reach a script through env only, and must be run numbers", () => {
  const expressions = yml.split("\n").filter((line) => /inputs\.(from|old)_run/.test(line));
  for (const line of expressions) assert.match(line, /^\s*(if|run-id|github-token|FROM_RUN|OLD_RUN):/);
  assert.match(tests, /FROM_RUN: \$\{\{ inputs\.from_run \}\}/);
  assert.match(tests, /\$env:FROM_RUN -notmatch '\^\[0-9\]\+\$'/);
  assert.match(tests, /OLD_RUN: \$\{\{ inputs\.old_run \}\}/);
  assert.match(tests, /\$env:OLD_RUN -and \$env:OLD_RUN -notmatch '\^\[0-9\]\+\$'/);
});

test("the checksum check of the tested installer stays", () => {
  assert.match(tests, /Get-FileHash \$new -Algorithm SHA256\)\.Hash -ne \$want\) \{ throw/);
});
