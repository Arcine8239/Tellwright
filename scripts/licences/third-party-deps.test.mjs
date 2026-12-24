import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { checkOutput, crateEntries, licenceFiles, npmEntries, render } from "./third-party-deps.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

const dirs = [];
after(() => dirs.forEach((d) => rmSync(d, { recursive: true, force: true })));
function tmp() {
  const d = mkdtempSync(join(tmpdir(), "tpd-"));
  dirs.push(d);
  return d;
}

// A cargo metadata shape: the app, a linked crate, a build-only crate, a dev-only crate, a crate
// linked only through another, and a workspace sibling (the app's own code, not third-party).
function metadata(root) {
  const pkg = (name, version, license, source = "registry+https://github.com/rust-lang/crates.io-index") => ({
    id: `${name} ${version}`,
    name,
    version,
    license,
    source,
    manifest_path: join(root, name, "Cargo.toml"),
  });
  const node = (id, deps) => ({ id, deps: deps.map(([pkgId, kind]) => ({ pkg: pkgId, dep_kinds: [{ kind }] })) });
  return {
    packages: [
      pkg("whisper-core", "0.1.0", null, null),
      pkg("whisper-ai", "0.1.0", null, null),
      pkg("serde", "1.0.200", "MIT OR Apache-2.0"),
      pkg("itoa", "1.0.11", "MIT OR Apache-2.0"),
      pkg("cc", "1.1.0", "MIT OR Apache-2.0"),
      pkg("tempfile", "3.10.0", "MIT OR Apache-2.0"),
    ],
    workspace_members: ["whisper-core 0.1.0", "whisper-ai 0.1.0"],
    resolve: {
      root: null,
      nodes: [
        node("whisper-core 0.1.0", [
          ["whisper-ai 0.1.0", null],
          ["serde 1.0.200", null],
          ["cc 1.1.0", "build"],
          ["tempfile 3.10.0", "dev"],
        ]),
        node("whisper-ai 0.1.0", [["itoa 1.0.11", null]]),
        node("serde 1.0.200", []),
        node("itoa 1.0.11", []),
        node("cc 1.1.0", []),
        node("tempfile 3.10.0", []),
      ],
    },
  };
}

test("crates: every third-party crate linked into the app, through any path, and no others", () => {
  const got = crateEntries(metadata(tmp()), "whisper-core");
  assert.deepEqual(
    got.map((c) => `${c.name} ${c.version} ${c.license}`),
    ["itoa 1.0.11 MIT OR Apache-2.0", "serde 1.0.200 MIT OR Apache-2.0"],
    "build-only (cc), dev-only (tempfile) and the app's own crates are left out; sorted by name",
  );
});

// VB L2: a proc-macro crate runs in the compiler and is not linked, and neither is what only it uses.
test("crates: proc-macro crates and their own dependencies are not listed", () => {
  const m = metadata(tmp());
  const pm = (name, version) => ({
    id: `${name} ${version}`,
    name,
    version,
    license: "MIT OR Apache-2.0",
    source: "registry+https://github.com/rust-lang/crates.io-index",
    manifest_path: join(tmp(), name, "Cargo.toml"),
    targets: [{ kind: name === "serde_derive" ? ["proc-macro"] : ["lib"] }],
  });
  m.packages.push(pm("serde_derive", "1.0.200"), pm("syn", "2.0.0"));
  m.resolve.nodes.find((n) => n.id === "serde 1.0.200").deps.push({ pkg: "serde_derive 1.0.200", dep_kinds: [{ kind: null }] });
  m.resolve.nodes.push({ id: "serde_derive 1.0.200", deps: [{ pkg: "syn 2.0.0", dep_kinds: [{ kind: null }] }] });
  m.resolve.nodes.push({ id: "syn 2.0.0", deps: [] });
  assert.deepEqual(
    crateEntries(m, "whisper-core").map((c) => c.name),
    ["itoa", "serde"],
  );
});

// VB L3: a package with no licence file still names who holds the copyright and where it comes from.
test("render: a package with no licence file shows its authors and repository", () => {
  const md = render(
    [{ name: "tiny", version: "0.1.0", license: "MIT", authors: ["Ann Author <a@x.dev>"], repository: "https://github.com/x/tiny", texts: [] }],
    [],
  );
  assert.match(md, /tiny 0\.1\.0 \(MIT\): no licence file in the package; authors: Ann Author <a@x\.dev>; source: https:\/\/github\.com\/x\/tiny/);
});

// The release build stops when the list would be empty or missing the UI's texts (decision 78 g).
test("checkOutput: no crates, no npm packages or no npm licence texts each fail the build", () => {
  const crate = { name: "serde", version: "1", license: "MIT", texts: [["LICENSE", "x"]] };
  const npm = { name: "react", version: "19", license: "MIT", texts: [["LICENSE", "y"]] };
  const bare = { ...npm, texts: [] };
  assert.deepEqual(checkOutput([crate], [npm]), []);
  assert.match(checkOutput([], [npm]).join(), /no Rust crates/);
  assert.match(checkOutput([crate], []).join(), /no npm packages/);
  assert.match(checkOutput([crate], [bare, bare]).join(), /node_modules/);
  // VB L5: crates with no licence text at all means the crate sources aren't where cargo says.
  const bareCrate = { ...crate, texts: [] };
  assert.match(checkOutput([bareCrate, bareCrate], [npm]).join(), /no crate licence texts/);
  assert.deepEqual(checkOutput([crate, bareCrate], [npm]), [], "some crates without a file is normal");
});

// Wired into the release build: generated before `tauri build`, bundled beside the exe.
test("wiring: tauri build generates the list first and bundles it beside the exe", () => {
  const conf = JSON.parse(readFileSync(join(repo, "app/core/tauri.conf.json"), "utf8"));
  const win = JSON.parse(readFileSync(join(repo, "app/core/tauri.windows.conf.json"), "utf8"));
  const before = conf.build.beforeBuildCommand;
  assert.match(before, /^node \.\.\/scripts\/licences\/third-party-deps\.mjs && /, "first, and its failure stops the build");
  assert.ok(conf.bundle.resources.includes("THIRD-PARTY-DEPENDENCIES.md"));
  assert.equal(win.bundle.resources["THIRD-PARTY-DEPENDENCIES.md"], "THIRD-PARTY-DEPENDENCIES.md");
  const ignore = readFileSync(join(repo, "app/core/.gitignore"), "utf8");
  assert.match(ignore, /^\/THIRD-PARTY-DEPENDENCIES\.md$/m, "generated, never committed");
});

test("npm: the packages the UI ships, not its dev tools", () => {
  const lock = {
    lockfileVersion: 3,
    packages: {
      "": { name: "whisper-ui" },
      "node_modules/react": { version: "19.0.0", license: "MIT" },
      "node_modules/@tauri-apps/api": { version: "2.1.0", license: "Apache-2.0 OR MIT" },
      "node_modules/vite": { version: "6.0.0", license: "MIT", dev: true },
      "node_modules/fsevents": { version: "2.3.3", license: "MIT", dev: true, optional: true },
      "node_modules/react/node_modules/scheduler": { version: "0.25.0", license: "MIT" },
    },
  };
  assert.deepEqual(
    npmEntries(lock).map((p) => `${p.name} ${p.version} ${p.license} ${p.path}`),
    [
      "@tauri-apps/api 2.1.0 Apache-2.0 OR MIT node_modules/@tauri-apps/api",
      "react 19.0.0 MIT node_modules/react",
      "scheduler 0.25.0 MIT node_modules/react/node_modules/scheduler",
    ],
  );
});

test("licence files: LICENSE, LICENCE, COPYING and NOTICE files in any case and with any suffix", () => {
  const d = tmp();
  for (const f of ["LICENSE-MIT", "LICENSE-APACHE", "licence.md", "COPYING", "NOTICE.txt", "README.md", "Cargo.toml"]) {
    writeFileSync(join(d, f), f);
  }
  mkdirSync(join(d, "LICENSES"));
  assert.deepEqual(licenceFiles(d), ["COPYING", "LICENSE-APACHE", "LICENSE-MIT", "NOTICE.txt", "licence.md"]);
  assert.deepEqual(licenceFiles(join(d, "missing")), []);
});

test("render: each package once, each identical licence text once with every package it covers", () => {
  const md = render(
    [
      { name: "serde", version: "1.0.200", license: "MIT OR Apache-2.0", texts: [["LICENSE-MIT", "MIT text A"]] },
      { name: "itoa", version: "1.0.11", license: "MIT OR Apache-2.0", texts: [["LICENSE-MIT", "MIT text A"]] },
    ],
    [{ name: "react", version: "19.0.0", license: "MIT", texts: [] }],
  );
  assert.match(md, /^# Third-party dependencies/m);
  assert.match(md, /\| serde \| 1\.0\.200 \| MIT OR Apache-2\.0 \|/);
  assert.match(md, /\| react \| 19\.0\.0 \| MIT \|/);
  assert.equal(md.split("MIT text A").length - 1, 1, "the shared text is printed once");
  assert.match(md, /Used by: itoa 1\.0\.11, serde 1\.0\.200/);
  assert.match(md, /react 19\.0\.0 \(MIT\): no licence file in the package/);
});
