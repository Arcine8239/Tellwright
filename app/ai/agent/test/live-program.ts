// The live test of the fetched agent program (not a vitest file). scripts/checks/agent-live.ps1 runs it:
//   node test/live-program.ts <root> fake|real <models>
// <models>\agent-program\<version>\ already holds claude.exe and sdk.mjs. Two jobs run one after the
// other, each in its own node process. The program folder is listed with sizes and hashes before,
// between and after. claude.exe is given a profile, cache and temp folder under <root>, and a proxy
// that records every address it asks for. Fake API unless "real". The key is never printed.
// Exit: 0 nothing found, 1 findings, 2 the test itself could not run.
import { execFileSync, spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { closeSync, mkdirSync, openSync, readdirSync, readFileSync, readSync, statSync } from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { basename, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { API_HOST, recorder } from "./recorder.ts";

const HERE = dirname(fileURLToPath(import.meta.url));
const MODEL = "claude-haiku-5-5";
const CAP_USD = 0.5;
const PER_JOB_USD = 0.25;
const KEY_VARS = ["WHISPER_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY", "TELLWRIGHT_ANTHROPIC_API_KEY"];

const realKey = process.env.WHISPER_ANTHROPIC_API_KEY ?? "";
const scrub = (s: string) => (realKey.length >= 8 ? s.split(realKey).join("***") : s);
const say = (s: string) => console.log(scrub(s));
const pin = (name: string) => {
  const hit = readFileSync(join(HERE, "..", "program.toml"), "utf8").match(new RegExp(`^${name} = "([^"]+)"`, "m"));
  if (!hit) throw new Error(`no ${name} in program.toml`);
  return hit[1];
};

function sha256(path: string): string {
  const hash = createHash("sha256");
  const chunk = Buffer.alloc(1 << 20);
  const file = openSync(path, "r");
  try {
    for (let n; (n = readSync(file, chunk)) > 0; ) hash.update(chunk.subarray(0, n));
  } finally {
    closeSync(file);
  }
  return hash.digest("hex");
}

function walk(dir: string): string[] {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
  return entries.flatMap((e) => (e.isDirectory() ? walk(join(dir, e.name)) : [join(dir, e.name)]));
}

// ---- one job, in its own process ----------------------------------------------------------------

async function oneJob(root: string, real: boolean, n: number, proxy: string, budget: number, models: string) {
  const program = join(models, "agent-program", pin("version"), "claude.exe");
  const home = join(root, "home");
  const spawns: { command: string; pid?: number }[] = [];
  // What the app gives claude.exe has no profile variables, so Windows would hand it the real folders.
  // The test adds some under <root>, and the recording proxy. Nothing else about the start changes.
  const cp = createRequire(import.meta.url)("node:child_process");
  const spawnAsIs = cp.spawn;
  cp.spawn = (command: string, args: string[], options: { env?: Record<string, string> }) => {
    if (basename(command).toLowerCase() !== "claude.exe") return spawnAsIs(command, args, options);
    const env = {
      // The app's own LOCALAPPDATA wins (that is what is tested); this one only if it gives none.
      LOCALAPPDATA: join(home, "AppData", "Local"),
      ...options.env,
      USERPROFILE: home,
      HOME: home,
      APPDATA: join(home, "AppData", "Roaming"),
      TEMP: join(home, "temp"),
      TMP: join(home, "temp"),
      XDG_CACHE_HOME: join(home, "cache"),
      XDG_CONFIG_HOME: join(home, "config"),
      XDG_DATA_HOME: join(home, "data"),
      XDG_STATE_HOME: join(home, "state"),
      HTTP_PROXY: proxy,
      HTTPS_PROXY: proxy,
      NO_PROXY: "127.0.0.1,localhost",
    };
    const child = spawnAsIs(command, args, { ...options, env });
    spawns.push({ command: resolve(command), pid: child.pid });
    return child;
  };
  syncBuiltinESMExports();

  const { start } = await import("./harness.ts");
  const { startStub, text } = await import("./stub-anthropic.ts");
  const { startFakeBrowserOS } = await import("./fake-browseros.ts");
  const stub = real ? undefined : await startStub([text("ready"), text("ready"), text("ready")]);
  const browser = await startFakeBrowserOS();
  const env: Record<string, string> = {
    PATH: process.env.PATH ?? "",
    SYSTEMROOT: process.env.SystemRoot ?? process.env.SYSTEMROOT ?? "",
    ANTHROPIC_API_KEY: real ? realKey : "sk-test-123",
    ...(stub ? { ANTHROPIC_BASE_URL: stub.url } : {}),
    BROWSEROS_MCP_URL: browser.url,
    WHISPER_MCP_TOKEN: randomBytes(32).toString("hex"),
    WHISPER_AGENT_PROGRAM: program,
    WHISPER_AGENT_MODEL: MODEL,
  };
  const agent = start({ env, dataDir: join(root, "data") });
  const job = `j${n}`;
  agent.send({ type: "job", id: job, text: "Reply with the single word: ready. Use no tools.", shortcuts: [], budget_usd: budget });
  let outcome = "";
  try {
    const last = await agent.waitFor((m) => m.job === job && (m.type === "done" || m.type === "error"), 180_000);
    outcome = last.type === "done" ? `done: ${String(last.result).slice(0, 80)}` : `error: ${last.message}`;
  } catch {
    outcome = "no answer in 180 s";
  }
  const cost = agent.lines.filter((m) => m.type === "cost").reduce((sum, m) => sum + m.cost_usd, 0);
  agent.end();
  await agent.done;
  await stub?.close();
  await browser.close();
  const stubAsked = stub?.requests.length;
  console.log(`RESULT ${scrub(JSON.stringify({ outcome, cost, spawns, stubAsked }))}`);
}

// ---- the whole test -----------------------------------------------------------------------------

type Listed = Map<string, string>;
function list(folder: string, when: string): Listed {
  const out: Listed = new Map();
  for (const path of walk(folder)) out.set(relative(folder, path), `${statSync(path).size} bytes sha256 ${sha256(path)}`);
  say(`-- program folder ${when}`);
  for (const [name, what] of out) say(`   ${name}  ${what}`);
  return out;
}

function changes(before: Listed, after: Listed): string[] {
  const names = new Set([...before.keys(), ...after.keys()]);
  return [...names].flatMap((name) => {
    if (!before.has(name)) return [`new file in the program folder: ${name}`];
    if (!after.has(name)) return [`file gone from the program folder: ${name}`];
    return before.get(name) === after.get(name) ? [] : [`file changed in the program folder: ${name}`];
  });
}

const processesUnder = (root: string) =>
  execFileSync("powershell.exe", ["-NoProfile", "-Command", "Get-CimInstance Win32_Process | ForEach-Object { $_.ExecutablePath }"], { encoding: "utf8" })
    .split(/\r?\n/)
    .filter((p) => p.toLowerCase().startsWith(root.toLowerCase()));

// The user's real folders where Claude Code keeps things. Only names are read, and whether
// .claude.json mentions this run's folder.
function outside(root: string) {
  const profile = process.env.USERPROFILE ?? "";
  const local = process.env.LOCALAPPDATA ?? "";
  const roaming = process.env.APPDATA ?? "";
  const names = (dir: string, only?: RegExp) => {
    try {
      return readdirSync(dir).filter((n) => !only || only.test(n)).map((n) => join(dir, n));
    } catch {
      return [];
    }
  };
  const seen = [
    ...names(join(profile, ".claude", "projects")),
    ...names(join(local, "claude-cli-nodejs", "Cache")),
    ...names(join(profile, ".local", "bin"), /claude/i),
    ...names(join(profile, ".local", "share", "claude", "versions")),
    ...names(profile, /claude|anthropic/i),
    ...names(local, /claude|anthropic/i),
    ...names(roaming, /claude|anthropic/i),
  ];
  let inConfig = false;
  try {
    inConfig = readFileSync(join(profile, ".claude.json"), "utf8").includes(basename(root));
  } catch {
    // no such file
  }
  return { seen: new Set(seen), inConfig };
}

async function main(root: string, real: boolean, models: string): Promise<number> {
  if (!basename(root).startsWith("tellwright-agent-live-")) throw new Error("the root must be the test's own temp folder");
  if (real && !realKey) throw new Error("real run: WHISPER_ANTHROPIC_API_KEY is not set");
  if (!real && KEY_VARS.some((v) => process.env[v])) throw new Error("fake run: a real key is in the environment");
  for (const dir of ["data", join("home", "temp"), join("home", "AppData", "Local"), join("home", "AppData", "Roaming")])
    mkdirSync(join(root, dir), { recursive: true });
  const folder = join(models, "agent-program", pin("version"));
  const program = join(folder, "claude.exe");
  const findings: string[] = [];
  say(`mode: ${real ? `REAL API, ${MODEL}, cap $${CAP_USD}` : "fake API, no key"}`);
  say(`root: ${root}`);

  const before = list(folder, "before");
  if (sha256(program) !== pin("sha256")) throw new Error("claude.exe does not match the pin");
  if (sha256(join(folder, "sdk.mjs")) !== pin("sdk_sha256")) throw new Error("sdk.mjs does not match the pin");
  const outsideBefore = outside(root);
  const proxy = await recorder(real);
  let spent = 0;
  let last = before;
  for (const n of [1, 2]) {
    const budget = Math.min(PER_JOB_USD, CAP_USD - spent);
    if (budget <= 0) {
      findings.push("the cost cap was reached before the second job");
      break;
    }
    // Its own process, so the agent is fully stopped between the two jobs.
    const out = await new Promise<string>((done) => {
      const child = spawn(process.execPath, [fileURLToPath(import.meta.url), "--job", root, real ? "real" : "fake", String(n), proxy.url, String(budget), models], {
        stdio: ["ignore", "pipe", "pipe"],
        timeout: 300_000,
      });
      let text = "";
      child.stdout.on("data", (d) => (text += d));
      child.stderr.on("data", (d) => (text += d));
      child.on("close", (code) => done(`${text}\nEXIT ${code}`));
    });
    const line = out.split("\n").find((l) => l.startsWith("RESULT "));
    if (!line) {
      findings.push(`job ${n} did not report: ${out.slice(-800)}`);
      break;
    }
    const result = JSON.parse(line.slice(7)) as { outcome: string; cost: number; spawns: { command: string }[]; stubAsked?: number };
    spent += result.cost;
    say(`job ${n}: ${result.outcome} (cost $${result.cost.toFixed(5)}, program starts ${result.spawns.length}${real ? "" : `, stub requests ${result.stubAsked}`})`);
    if (!result.outcome.startsWith("done")) findings.push(`job ${n} did not finish: ${result.outcome}`);
    if (result.spawns.length === 0) findings.push(`job ${n}: the program's start was not seen, so its folders were not redirected`);
    for (const s of result.spawns)
      if (s.command.toLowerCase() !== program.toLowerCase()) findings.push(`job ${n} started another program: ${s.command}`);
    const left = [...processesUnder(root), ...processesUnder(folder)];
    if (left.length) findings.push(`still running after job ${n}: ${left.join(", ")}`);
    const now = list(folder, n === 1 ? "between the jobs" : "after");
    findings.push(...changes(last, now));
    last = now;
  }
  proxy.close();

  say("-- addresses asked of the proxy");
  for (const a of new Set(proxy.asked)) say(`   ${a} x${proxy.asked.filter((x) => x === a).length}`);
  if (!proxy.asked.length) say("   none");
  for (const a of new Set(proxy.asked))
    if (!(real && a === `CONNECT ${API_HOST}`)) findings.push(`the program asked for another address: ${a}`);
  if (real && !proxy.asked.includes(`CONNECT ${API_HOST}`)) findings.push("the real run never went through the proxy, so other addresses could not be seen");

  say("-- written under the test's profile and data folders");
  const written = [...walk(join(root, "home")), ...walk(join(root, "data"))];
  const key = real ? realKey : "sk-test-123";
  for (const path of written) {
    const size = statSync(path).size;
    say(`   ${relative(root, path)}  ${size} bytes`);
    if (/\.(exe|dll|node|msi|cmd|bat)$/i.test(path) || size > 5_000_000)
      findings.push(`a program or a large file was written (an update?): ${relative(root, path)}`);
    const body = size <= 20_000_000 ? readFileSync(path, "latin1") : "";
    if (body.includes(key) || /Bearer [0-9a-f]{64}/.test(body)) findings.push(`the key or the tool token is written in: ${relative(root, path)}`);
  }
  if (!written.length) say("   none");
  const appLogs = join(root, "data", "agent", "config", "local", "claude-cli-nodejs").toLowerCase();
  const programLogs = written.filter((p) => p.toLowerCase().includes("claude-cli-nodejs"));
  if (!programLogs.length) findings.push("no log of the program's was found, so where it writes them was not seen");
  for (const path of programLogs.filter((p) => !p.toLowerCase().startsWith(appLogs)))
    findings.push(`the program's log is outside the app's own folder: ${relative(root, path)}`);

  const outsideAfter = outside(root);
  for (const path of outsideAfter.seen) {
    if (outsideBefore.seen.has(path)) continue;
    findings.push(`new in the real profile during the run (other Claude on this PC could be the cause): ${path}`);
  }
  if ([...outsideAfter.seen].some((p) => p.includes(basename(root)))) findings.push("a real-profile folder is named after this run");
  if (outsideAfter.inConfig && !outsideBefore.inConfig) findings.push("the real .claude.json now mentions this run's folder");

  say(`total cost: $${spent.toFixed(5)}`);
  if (spent > CAP_USD) findings.push(`cost over the cap: $${spent}`);
  say(findings.length ? `FINDINGS (${findings.length})` : "no findings");
  for (const f of findings) say(`   - ${f}`);
  return findings.length ? 1 : 0;
}

const args = process.argv.slice(2);
try {
  if (args[0] === "--job") await oneJob(args[1], args[2] === "real", Number(args[3]), args[4], Number(args[5]), args[6]);
  else process.exitCode = await main(resolve(args[0]), args[1] === "real", resolve(args[2]));
} catch (e) {
  say(`could not run: ${e instanceof Error ? e.message : String(e)}`);
  process.exitCode = 2;
}
