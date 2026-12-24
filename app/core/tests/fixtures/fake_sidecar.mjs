// A stand-in for the agent sidecar (app/ai/agent) in the core's process tests. It speaks the same
// stdio protocol with canned replies and reports what it can see of its own start, never a value.
import { createInterface } from "node:readline";

const out = (m) => process.stdout.write(JSON.stringify(m) + "\n");
const keys = Object.keys(process.env).sort();
const key = process.env.ANTHROPIC_API_KEY ?? "";
const token = process.env.WHISPER_MCP_TOKEN ?? "";
out({
  type: "log",
  job: "-",
  text: JSON.stringify({
    env: keys,
    key_set: key.length > 0,
    token_hex_chars: /^[0-9a-f]+$/.test(token) ? token.length : -1,
    argv: process.argv.slice(2),
  }),
});
// Noise a real Node process may print; the core must skip it.
process.stdout.write("(node) some warning\n");
// A leaked key in a log line must be scrubbed by the core.
if (key) out({ type: "log", job: "-", text: `leak ${key}` });

// vc-hunt-L23: a sidecar still saving after work mode off (the core gives it STOP_GRACE).
let linger = false;
for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
  if (!line.trim()) continue;
  const m = JSON.parse(line);
  if (m.type === "job") {
    // t6-30 vc-t6-30-M1: a job that never starts (no session, no reply), and a sidecar that dies on it.
    if (m.text === "stall") continue;
    if (m.text === "crash") process.exit(1);
    // vc-hunt-L23: a job that runs on (no reply), says each time it reaches a sidecar, and keeps this
    // sidecar up 3 s after its stdin closes.
    if (m.text === "linger") {
      linger = true;
      out({ type: "session", job: m.id, session_id: `s-${m.id}` });
      out({ type: "log", job: m.id, text: `got linger in ${process.pid}` });
      continue;
    }
    out({ type: "session", job: m.id, session_id: `s-${m.id}` });
    out({ type: "approval_request", request_id: `toolu_${m.id}`, job: m.id, tool: "mcp__browseros__click", input: { uid: "4" }, summary: "click Send" });
  } else if (m.type === "approval") {
    out({ type: "done", job: m.request_id.replace(/^toolu_/, ""), result: m.allow ? "Clicked." : "Skipped." });
  }
}
// Stdin closed: work mode off. Exit cleanly (after a lingering job's 3 s).
if (linger) await new Promise((r) => setTimeout(r, 3000));
process.exit(0);
