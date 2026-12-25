// node --test scripts/release/check-installer.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";

import { checkInstaller, imports } from "./check-installer.mjs";

const SCRIPT = join(dirname(fileURLToPath(import.meta.url)), "check-installer.mjs");
const made = [];
after(() => made.forEach((d) => rmSync(d, { recursive: true, force: true })));

// Put together at run time, so this file holds no home folder path of its own.
const home = (name, slash = "\\") => ["C:", "Users", name, "src", "x.rs"].join(slash);

// The least of a 64-bit program file: headers, one section, and the two import tables.
function program({ needs = [], later = [], text = "" } = {}) {
  const RVA = 0x1000;
  const RAW = 0x200;
  const tables = (needs.length + 1) * 20 + (later.length + 1) * 32;
  const names = [...needs, ...later].map((n) => Buffer.from(`${n}\0`, "latin1"));
  const body = Buffer.alloc(tables + names.reduce((n, b) => n + b.length, 0) + Buffer.byteLength(text, "latin1"));
  let at = tables;
  const rvas = names.map((b) => {
    b.copy(body, at);
    at += b.length;
    return RVA + at - b.length;
  });
  body.write(text, at, "latin1");
  needs.forEach((_, i) => body.writeUInt32LE(rvas[i], i * 20 + 12));
  const delayAt = (needs.length + 1) * 20;
  later.forEach((_, i) => {
    body.writeUInt32LE(1, delayAt + i * 32);
    body.writeUInt32LE(rvas[needs.length + i], delayAt + i * 32 + 4);
  });
  const head = Buffer.alloc(RAW);
  head.write("MZ", 0, "latin1");
  head.writeUInt32LE(0x40, 0x3c);
  head.write("PE\0\0", 0x40, "latin1");
  head.writeUInt16LE(1, 0x46);
  head.writeUInt16LE(240, 0x54);
  const opt = 0x58;
  head.writeUInt16LE(0x20b, opt);
  head.writeUInt32LE(16, opt + 108);
  if (needs.length) head.writeUInt32LE(RVA, opt + 112 + 8);
  if (later.length) head.writeUInt32LE(RVA + delayAt, opt + 112 + 13 * 8);
  const section = opt + 240;
  head.writeUInt32LE(body.length, section + 8);
  head.writeUInt32LE(RVA, section + 12);
  head.writeUInt32LE(body.length, section + 16);
  head.writeUInt32LE(RAW, section + 20);
  return Buffer.concat([head, body]);
}

const GOOD = {
  "whisper-core.exe": program({ needs: ["KERNEL32.dll", "api-ms-win-crt-math-l1-1-0.dll", "vcruntime140.dll"], later: ["sherpa-onnx-c-api.dll"] }),
  "vcruntime140.dll": program({ needs: ["KERNEL32.dll"] }),
  "onnxruntime.dll": program({ needs: ["KERNEL32.dll"] }),
  "sherpa-onnx-c-api.dll": program({ needs: ["onnxruntime.dll"] }),
  "llama/llama-server.exe": program({ needs: ["VCRUNTIME140.dll", "ggml.dll"] }),
  "llama/ggml.dll": program({ needs: ["KERNEL32.dll"] }),
  "llama/ggml-vulkan.dll": program({ needs: ["vulkan-1.dll"] }),
  "llama/vcruntime140.dll": program({ needs: ["KERNEL32.dll"] }),
  "agent/node.exe": program({ needs: ["WS2_32.dll"] }),
  // The SDK's bare name is how the fetched copy is asked for: it is no sign of packed code.
  "agent/main.mjs": "// the agent\nawait import('@anthropic-ai/claude-agent-sdk');\n",
  "agent/prompts/system.md": "You are the agent.\n",
  "agent/NOTICES.md": "# Notices\n",
  "THIRD-PARTY-NOTICES.md": "# Notices\n",
};

// A folder as the installer unpacks: GOOD, with `change` on top (null takes a file out).
function tree(change = {}) {
  const dir = mkdtempSync(join(tmpdir(), "installer-check-"));
  made.push(dir);
  for (const [path, content] of Object.entries({ ...GOOD, ...change })) {
    if (content === null) continue;
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), content);
  }
  return dir;
}

const problems = (change, options) => checkInstaller([tree(change)], options).map((f) => `${f.file}: ${f.problem}`);

test("reads a program's imports, the delayed ones too", () => {
  assert.deepEqual(imports(program({ needs: ["a.dll", "b.dll"], later: ["c.dll"] })), ["a.dll", "b.dll", "c.dll"]);
});

test("a complete package passes", () => {
  assert.deepEqual(problems({}), []);
});

test("a package without the agent's Node or llama-server fails", () => {
  assert.deepEqual(problems({ "agent/node.exe": null }), ["agent/node.exe: not in the package"]);
  assert.deepEqual(problems({ "llama/llama-server.exe": null }), ["llama/llama-server.exe: not in the package"]);
});

test("the agent's own program and packages must not be in it", () => {
  const found = problems({ "agent/node_modules/a/claude.exe": program() });
  assert.deepEqual(found, ["agent/node_modules/a/claude.exe: must not be in the package"]);
  assert.deepEqual(problems({ "agent/node_modules/a/b.js": "x" }), ["agent/node_modules/a/b.js: must not be in the package"]);
  assert.deepEqual(problems({ "Claude.exe": program() }), ["Claude.exe: must not be in the package"]);
});

test("Anthropic's SDK is not in it, as a file or built into our own", () => {
  assert.deepEqual(problems({ "agent/sdk.mjs": "x" }), ["agent/sdk.mjs: must not be in the package"]);
  assert.deepEqual(problems({ "agent/NOTICES.md": "# Notices\n\n## @anthropic-ai/claude-agent-sdk 0.3.332\n" }), [
    "agent/NOTICES.md: lists Anthropic's code as packed",
  ]);
  assert.deepEqual(problems({ "agent/NOTICES.md": "# Notices\n\n## zod 4.6.7\n" }), []);
  // The bundler writes this above any code of theirs that it packs.
  assert.deepEqual(problems({ "agent/main.mjs": "// node_modules/@anthropic-ai/claude-agent-sdk/sdk.mjs\nvar a = 1;\n" }), [
    "agent/main.mjs: has Anthropic's code built into it",
  ]);
});

test("the agent's prompt and notices must be in it", () => {
  for (const file of ["agent/prompts/system.md", "agent/NOTICES.md"])
    assert.deepEqual(problems({ [file]: null }), [`${file}: not in the package`]);
});

test("every import is beside the program or part of Windows", () => {
  // The app's own folder has the runtime; llama's folder is searched on its own.
  assert.deepEqual(problems({ "llama/vcruntime140.dll": null }), [
    "llama/llama-server.exe: needs VCRUNTIME140.dll, which is not beside it or part of Windows",
  ]);
  assert.deepEqual(problems({ "sherpa-onnx-c-api.dll": null }).at(-1), "whisper-core.exe: needs sherpa-onnx-c-api.dll, which is not beside it or part of Windows");
});

test("the graphics driver's vulkan-1.dll is allowed to llama's graphics part only", () => {
  assert.deepEqual(problems({ "llama/ggml.dll": program({ needs: ["vulkan-1.dll"] }) }), [
    "llama/ggml.dll: needs vulkan-1.dll, which is not beside it or part of Windows",
  ]);
});

test("a program file that cannot be read fails", () => {
  assert.deepEqual(problems({ "extra.dll": "not a program" }), ["extra.dll: not a program file that can be read"]);
});

test("a home folder path in our own files fails, in either text form", () => {
  const want = (file) => [`${file}: holds a path into a user's home folder`];
  assert.deepEqual(problems({ "agent/main.mjs": `const a = ${JSON.stringify(home("zedz"))};` }), want("agent/main.mjs"));
  assert.deepEqual(problems({ "agent/main.mjs": home("zedz", "/") }), want("agent/main.mjs"));
  assert.deepEqual(problems({ "whisper-core.exe": program({ text: home("zedz") }) }), want("whisper-core.exe"));
  assert.deepEqual(problems({ "resources/a.bin": Buffer.from(home("zedz"), "utf16le") }), want("resources/a.bin"));
  assert.deepEqual(problems({ "resources/b.bin": Buffer.concat([Buffer.from("x"), Buffer.from(home("zedz"), "utf16le")]) }), want("resources/b.bin"));
});

test("the build machine's own folder and other people's programs are let through", () => {
  assert.deepEqual(problems({ "whisper-core.exe": program({ text: home("runneradmin") }) }), []);
  assert.deepEqual(problems({ "agent/node.exe": program({ text: home("zedz") }), "llama/ggml.dll": program({ text: home("zedz") }) }), []);
});

test("the app's example user, one ellipsis character, passes; anything like it does not", () => {
  const fail = ["resources/a.txt: holds a path into a user's home folder"];
  for (const form of ["utf8", "utf16le"]) {
    const found = (name) => problems({ "resources/a.txt": Buffer.from(home(name), form) });
    assert.deepEqual(found("\u2026"), [], form);
    assert.deepEqual(found("\u2026x"), fail, form);
    assert.deepEqual(found("..."), fail, form);
  }
});

test("a made-up user called me passes, a longer name does not", () => {
  assert.deepEqual(problems({ "agent/main.mjs": home("me") }), []);
  assert.deepEqual(problems({ "agent/main.mjs": home("meg") }), ["agent/main.mjs: holds a path into a user's home folder"]);
});

// A made-up build: the runner's folders are not under a home folder, so only this check can see them.
const BUILT = { source: "D:\\a\\app\\app", "cargo home": "E:\\build\\cargo-home", target: "E:\\build\\target" };

test("a path into the build's own folders fails in our files, however it is written", () => {
  const built = { built: BUILT };
  const want = (file, name) => [`${file}: holds a path into the build's ${name} folder`];
  const exe = (text) => problems({ "whisper-core.exe": program({ text }) }, built);
  assert.deepEqual(exe("E:\\build\\cargo-home\\registry\\src\\a.rs"), want("whisper-core.exe", "cargo home"));
  assert.deepEqual(exe("D:/a/app/app/app/core/src/lib.rs"), want("whisper-core.exe", "source"));
  assert.deepEqual(exe("e:\\\\BUILD\\\\target\\\\release"), want("whisper-core.exe", "target"));
  assert.deepEqual(problems({ "resources/a.bin": Buffer.from("E:\\build\\target\\x", "utf16le") }, built), want("resources/a.bin", "target"));
});

test("replaced paths, a folder that only starts alike and other people's programs pass", () => {
  const built = { built: BUILT };
  assert.deepEqual(problems({ "whisper-core.exe": program({ text: "src\\app\\core\\lib.rs home\\.cargo\\a.rs" }) }, built), []);
  assert.deepEqual(problems({ "whisper-core.exe": program({ text: "D:\\a\\app\\app-other\\x E:\\build\\targets\\x" }) }, built), []);
  assert.deepEqual(problems({ "agent/node.exe": program({ text: "E:\\build\\target\\x" }), "llama/ggml.dll": program({ text: "D:\\a\\app\\app\\x" }) }, built), []);
});

test("a private word in any file fails, and is named by its number only", () => {
  const words = ["Zed Zorbling", "orb"];
  const found = problems({ "agent/node.exe": program({ text: "by zed zorbling." }) }, { words });
  assert.deepEqual(found, ["agent/node.exe: holds private word 1"]);
  assert.deepEqual(problems({ "resources/a.bin": Buffer.from("x ZED ZORBLING y", "utf16le") }, { words }), ["resources/a.bin: holds private word 1"]);
  assert.deepEqual(problems({ "resources/b.txt": "an orb." }, { words }), ["resources/b.txt: holds private word 2"]);
  // Not inside another word.
  assert.deepEqual(problems({ "resources/c.txt": "absorbed forbidden" }, { words }), []);
});

test("a single file, such as the setup program, is checked for words and paths", () => {
  const dir = tree();
  const setup = join(dir, "x-setup.exe");
  writeFileSync(setup, program({ text: "Zed Zorbling" }));
  const found = checkInstaller([tree(), setup], { words: ["Zed Zorbling"] });
  assert.deepEqual(found.map((f) => `${f.file}: ${f.problem}`), ["x-setup.exe: holds private word 1"]);
});

const run = (...args) => spawnSync(process.execPath, [SCRIPT, ...args], { encoding: "utf8" });

test("the command says ok, or fails without printing what it found", () => {
  const list = join(tree(), "words.txt");
  writeFileSync(list, "# mine\nZed Zorbling\n");
  const ok = run(tree(), "--private", list);
  assert.equal(ok.status, 0, ok.stderr);
  assert.match(ok.stdout, /^ok: /);
  const bad = run(tree({ "agent/main.mjs": `Zed Zorbling ${home("zorbcat99")}` }), "--private", list);
  assert.equal(bad.status, 1);
  assert.match(bad.stdout, /agent\/main\.mjs: holds private word 1/);
  assert.doesNotMatch(bad.stdout + bad.stderr, /zorbling|zorbcat/i);
});

test("the command knows its own checkout, cargo home and target, and takes more folders with --built", () => {
  const checkout = resolve(dirname(SCRIPT), "../..");
  const env = { ...process.env, CARGO_HOME: "E:\\made\\cargo-home", CARGO_TARGET_DIR: "E:\\made\\target" };
  const check = (text, ...args) =>
    spawnSync(process.execPath, [SCRIPT, tree({ "resources/a.txt": text }), ...args], { encoding: "utf8", env });
  for (const [path, name] of [
    [join(checkout, "app", "a.rs"), "source"],
    ["E:\\made\\cargo-home\\a.rs", "cargo home"],
    ["E:\\made\\target\\a.rs", "target"],
  ]) {
    const bad = check(path);
    assert.equal(bad.status, 1, name);
    assert.match(bad.stdout, new RegExp(`resources/a\\.txt: holds a path into the build's ${name} folder`));
  }
  const elsewhere = "F:\\trial\\cargo\\a.rs";
  assert.equal(check(elsewhere).status, 0);
  const named = check(elsewhere, "--built", "F:\\trial\\cargo");
  assert.equal(named.status, 1);
  assert.match(named.stdout, /holds a path into the build's named folder/);
});

test("the command refuses nothing to check and a missing word list", () => {
  assert.equal(run().status, 1);
  const none = run(tree(), "--private", join(tree(), "nothing.txt"));
  assert.equal(none.status, 1);
  assert.match(none.stderr, /private word list/);
});
