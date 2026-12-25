// Checks what the installer packs, before it is published.
//   node scripts/release/check-installer.mjs <unpacked folder> [more folders or files] [--private <word list>]
//     [--built <folder>]...
// A folder is the installer unpacked: it must hold what the app needs, none of Anthropic's program, every DLL its
// programs import (beside them, or part of Windows 11), and no home folder path in our own files. A file on its own,
// such as the setup program, is read for paths and words only.
// Our own files must not hold a path into the folders the build ran in either, which shows the build replaced them:
// this checkout, CARGO_HOME (else .cargo in the home folder), CARGO_TARGET_DIR (else target), and any --built folder.
// --private names a list of words, one a line, that no file may hold. A finding gives the word's number, never the word.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const REQUIRED = [
  "whisper-core.exe",
  "onnxruntime.dll",
  "sherpa-onnx-c-api.dll",
  "llama/llama-server.exe",
  "agent/node.exe",
  "agent/main.mjs",
  "agent/prompts/system.md",
  "agent/NOTICES.md",
  "THIRD-PARTY-NOTICES.md",
];
// Fetched when the user turns the agent on, never packed.
const NOT_PACKED = (path) => /^(claude\.exe|sdk\.mjs)$/i.test(basename(path)) || /(^|\/)agent\/node_modules\//i.test(path);
// Built by others: their build paths are theirs.
const THEIRS = (path) =>
  /^(llama|\$PLUGINSDIR)\//i.test(path) ||
  /^agent\/node\.exe$/i.test(path) ||
  /^(vcruntime|msvcp|vcomp|concrt|onnxruntime|sherpa-onnx)[^/]*\.dll$/i.test(basename(path));
// Parts of Windows 11 as it is installed. The Visual C++ runtime is not one of them.
const WINDOWS = new Set(
  (
    "advapi32 authz avicap32 avrt bcrypt bcryptprimitives cabinet cfgmgr32 combase comctl32 comdlg32 credui crypt32 " +
    "cryptbase cryptnet cryptsp d2d1 d3d11 d3d12 d3dcompiler_47 dbgcore dbghelp dcomp dhcpcsvc dnsapi dsound dwmapi " +
    "dwrite dxgi dxva2 gdi32 gdiplus hid imm32 iphlpapi kernel32 kernelbase ksuser mf mfplat mfreadwrite mmdevapi " +
    "mpr msacm32 msimg32 msvcrt mswsock ncrypt netapi32 normaliz ntdll ole32 oleacc oleaut32 opengl32 pdh powrprof " +
    "profapi propsys psapi rpcrt4 rstrtmgr secur32 setupapi shcore shell32 shlwapi sspicli ucrtbase uiautomationcore " +
    "urlmon user32 userenv usp10 uxtheme version winhttp wininet winmm winspool winspool.drv wintrust wldap32 ws2_32 " +
    "wsock32 wtsapi32"
  )
    .split(" ")
    .map((name) => (name.includes(".") ? name : `${name}.dll`)),
);
// The runner's own user, Windows' own folders and the app's example text: nobody's name.
const NOBODY = new Set(["runneradmin", "runner", "public", "default", "me", "\u2026"]);
const HOME = /[a-z]:[\\/]{1,2}users[\\/]{1,2}([^\\/\0"'<>|:*?%$\r\n]{1,64})[\\/]/gi;

// The DLLs a program file imports, at start and later. Throws if it is not a program file.
export function imports(data) {
  if (data.toString("latin1", 0, 2) !== "MZ") throw new Error("not a program file");
  const pe = data.readUInt32LE(0x3c);
  if (data.toString("latin1", pe, pe + 4) !== "PE\0\0") throw new Error("not a program file");
  const count = data.readUInt16LE(pe + 6);
  const opt = pe + 24;
  const plus = data.readUInt16LE(opt) === 0x20b;
  const tables = data.readUInt32LE(opt + (plus ? 108 : 92));
  const dirs = opt + (plus ? 112 : 96);
  const sections = Array.from({ length: count }, (_, i) => {
    const at = opt + data.readUInt16LE(pe + 20) + 40 * i;
    const size = Math.max(data.readUInt32LE(at + 8), data.readUInt32LE(at + 16));
    return { start: data.readUInt32LE(at + 12), size, raw: data.readUInt32LE(at + 20) };
  });
  const offset = (rva) => {
    const s = sections.find((x) => rva >= x.start && rva < x.start + x.size);
    if (!s) throw new Error("not a program file");
    return s.raw + rva - s.start;
  };
  const name = (rva) => {
    const at = offset(rva);
    return data.toString("latin1", at, data.indexOf(0, at));
  };
  const table = (index) => (index < tables ? data.readUInt32LE(dirs + 8 * index) : 0);
  const found = [];
  for (let rva = table(1); rva; rva += 20) {
    const named = data.readUInt32LE(offset(rva) + 12);
    if (!named) break;
    found.push(name(named));
  }
  for (let rva = table(13); rva; rva += 32) {
    const at = offset(rva);
    let named = data.readUInt32LE(at + 4);
    if (!named) break;
    // An old 32-bit table holds addresses in memory, not offsets from the start of the file.
    if (!(data.readUInt32LE(at) & 1)) named -= data.readUInt32LE(opt + 28);
    found.push(name(named));
  }
  return found;
}

const views = (data) => [data.toString("utf8"), data.toString("utf16le"), data.subarray(1).toString("utf16le")];

const escaped = (word) => word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

// The numbers of the words `texts` hold, each word on its own and in any case.
function wordsIn(texts, words) {
  if (!words.length) return [];
  const all = new RegExp(`(?<![\\p{L}\\p{N}])(?:${words.map(escaped).join("|")})(?![\\p{L}\\p{N}])`, "giu");
  const number = new Map(words.map((word, i) => [word.toLowerCase(), i + 1]));
  const hits = texts.flatMap((text) => [...text.matchAll(all)].map((m) => number.get(m[0].toLowerCase())));
  return [...new Set(hits)].sort((a, b) => a - b);
}

// A folder however a path into it is written: either slash, doubled or not, in any case.
const inside = (folder) => new RegExp(`${folder.split(/[\\/]+/).filter(Boolean).map(escaped).join("[\\\\/]{1,2}")}[\\\\/]`, "i");

const holdsHome = (texts) => texts.some((text) => [...text.matchAll(HOME)].some((m) => !NOBODY.has(m[1].toLowerCase())));

const walk = (root) =>
  readdirSync(root, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => relative(root, join(entry.parentPath, entry.name)).split(sep).join("/"))
    .sort();

// `built` names the folders the build ran in: { name: folder }.
export function checkInstaller(paths, { words = [], built = {} } = {}) {
  const folders = Object.entries(built).map(([name, folder]) => [name, inside(folder)]);
  const findings = [];
  const found = (file, problem) => findings.push({ file, problem });
  for (const path of paths) {
    const folder = statSync(path).isDirectory();
    const files = folder ? walk(path) : [basename(path)];
    const have = new Set(files.map((file) => file.toLowerCase()));
    if (folder) for (const need of REQUIRED) if (!have.has(need.toLowerCase())) found(need, "not in the package");
    for (const file of files) {
      const data = readFileSync(folder ? join(path, file) : path);
      if (folder && NOT_PACKED(file)) found(file, "must not be in the package");
      else if (folder && /\.(exe|dll|pyd)$/i.test(file)) {
        const beside = file.slice(0, file.lastIndexOf("/") + 1).toLowerCase();
        try {
          for (const need of imports(data)) {
            const lower = need.toLowerCase();
            if (/^(api|ext)-ms-/.test(lower) || WINDOWS.has(lower) || have.has(beside + lower)) continue;
            // The graphics driver brings it, and llama.cpp runs on the processor without it.
            if (lower === "vulkan-1.dll" && basename(file).toLowerCase() === "ggml-vulkan.dll") continue;
            found(file, `needs ${need}, which is not beside it or part of Windows`);
          }
        } catch {
          found(file, "not a program file that can be read");
        }
      }
      // The notices are written from what the bundler packed, so they tell what is built into main.mjs.
      if (folder && file.toLowerCase() === "agent/notices.md" && /^## @anthropic-ai\//m.test(data.toString("utf8")))
        found(file, "lists Anthropic's code as packed");
      if (folder && file.toLowerCase() === "agent/main.mjs" && data.includes("node_modules/@anthropic-ai/"))
        found(file, "has Anthropic's code built into it");
      const texts = views(data);
      if (!THEIRS(file)) {
        if (holdsHome(texts)) found(file, "holds a path into a user's home folder");
        for (const [name, path] of folders)
          if (texts.some((text) => path.test(text))) found(file, `holds a path into the build's ${name} folder`);
      }
      for (const n of wordsIn(texts, words)) found(file, `holds private word ${n}`);
    }
  }
  return findings;
}

function wordList(file) {
  if (!file || !existsSync(file)) throw new Error("FAILED: no private word list. Nothing was checked.");
  const text = readFileSync(file, "utf8");
  // Windows PowerShell 5.1 saves UTF-16 by default, which would match nothing.
  if (text.includes("\0")) throw new Error("FAILED: the private word list is not UTF-8. Nothing was checked.");
  const words = text.split("\n").map((line) => line.trim()).filter((line) => line && !line.startsWith("#"));
  if (!words.length) throw new Error("FAILED: the private word list is empty. Nothing was checked.");
  return words;
}

function main(argv) {
  const paths = [];
  let words = [];
  const checkout = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
  const built = {
    source: checkout,
    "cargo home": resolve(process.env.CARGO_HOME || join(homedir(), ".cargo")),
    target: resolve(process.env.CARGO_TARGET_DIR || join(checkout, "target")),
  };
  for (let i = 0, named = 0; i < argv.length; i++) {
    if (argv[i] === "--private") words = wordList(argv[++i]);
    else if (argv[i] === "--built") {
      if (!argv[++i]) throw new Error("--built needs a folder");
      built[named++ ? `named (${named})` : "named"] = resolve(argv[i]);
    } else paths.push(argv[i]);
  }
  if (!paths.length) throw new Error("usage: check-installer.mjs <unpacked folder> [...] [--private <word list>] [--built <folder>]");
  const findings = checkInstaller(paths, { words, built });
  for (const { file, problem } of findings) console.log(`${file}: ${problem}`);
  if (findings.length) {
    console.log(`FAILED: ${findings.length} problem(s). Do not publish this installer.`);
    process.exitCode = 1;
  } else console.log(`ok: ${paths.length} item(s) checked, ${words.length} private words`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    console.error(e.message);
    process.exitCode = 1;
  }
}
