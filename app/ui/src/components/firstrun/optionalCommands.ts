/**
 * Core commands first run uses once they exist. The contracts are Dictation Backend's
 * (app/core/src/ipc/settings.rs) and Agent AI's:
 *   models_info() -> { speech_present, writer_present, final_pass_present, meeting_speech_present, ... }
 *   work_mode_set(on: bool), work_mode_idle_set(v: "15" | "30" | "60" | "never")
 *   mic_level_start(device?: string), mic_level_stop()
 *   agent_key_present() -> bool (never the key itself)
 * Until the generated bindings carry them, each is looked up by name and its result read strictly:
 * a missing command or an answer that isn't the contract's shape means "unknown", never a guess.
 */
import { commands } from "@/bindings";

type AnyCommand = (...args: unknown[]) => Promise<unknown>;

export type Outcome<T> = { ok: true; data: T } | { ok: false };

export function optionalCommand(
  name: string,
  source: Record<string, unknown> = commands as unknown as Record<string, unknown>,
): AnyCommand | null {
  if (!Object.prototype.hasOwnProperty.call(source, name)) return null;
  const f = source[name];
  return typeof f === "function" ? (f as AnyCommand) : null;
}

/** Bindings return `{status, data}` or `{status, error}`; some commands return the value bare. */
export function unwrap(result: unknown): Outcome<unknown> {
  if (result && typeof result === "object" && "status" in result) {
    const r = result as { status: unknown; data?: unknown };
    return r.status === "ok" ? { ok: true, data: r.data } : { ok: false };
  }
  return { ok: true, data: result };
}

/** Calls a command if the core has it. Null: no such command. `{ok:false}`: it failed or threw. */
export async function callOptional(
  name: string,
  args: unknown[] = [],
  source?: Record<string, unknown>,
): Promise<Outcome<unknown> | null> {
  const f = optionalCommand(name, source);
  if (!f) return null;
  try {
    return unwrap(await f(...args));
  } catch {
    return { ok: false };
  }
}

export type Presence = "present" | "missing" | "unknown";

const own = (o: Record<string, unknown>, k: string) =>
  Object.prototype.hasOwnProperty.call(o, k) ? o[k] : undefined;

/** The final pass's model: as a Presence, or "off" when its settings turn the pass off (it needs none). */
export type PassPresence = Presence | "off";

export type ModelsPresence = { speech: Presence; writer: Presence; finalPass: PassPresence; meetingSpeech: Presence };

const NOT_CHECKED: ModelsPresence = { speech: "unknown", writer: "unknown", finalPass: "unknown", meetingSpeech: "unknown" };

/** models_info's flags, read only from its own boolean fields; anything else is unknown. */
export function readModelsInfo(info: unknown): ModelsPresence {
  const flag = (v: unknown): Presence => (v === true ? "present" : v === false ? "missing" : "unknown");
  if (!info || typeof info !== "object" || Array.isArray(info)) return { ...NOT_CHECKED };
  const o = info as Record<string, unknown>;
  // d165: final_pass_present is null when the pass is off; a core without the field leaves it unknown.
  const pass = own(o, "final_pass_present");
  // vc-fr-d165-L1: settings that couldn't be read are "couldn't check", never "off".
  const passError = typeof own(o, "final_pass_error") === "string";
  return {
    speech: flag(own(o, "speech_present")),
    writer: flag(own(o, "writer_present")),
    finalPass: passError ? "unknown" : pass === null ? "off" : flag(pass),
    meetingSpeech: flag(own(o, "meeting_speech_present")),
  };
}

/** Each model's presence from the core: unknown for each unless models_info says so. */
export async function checkModels(source?: Record<string, unknown>): Promise<ModelsPresence> {
  const res = await callOptional("modelsInfo", [], source);
  return res?.ok ? readModelsInfo(res.data) : { ...NOT_CHECKED };
}

/** agent_key_present(): found or missing when it answers a boolean, else unknown. */
export async function checkAgentKey(source?: Record<string, unknown>): Promise<"found" | "missing" | "unknown"> {
  const res = await callOptional("agentKeyPresent", [], source);
  if (!res?.ok || typeof res.data !== "boolean") return "unknown";
  return res.data ? "found" : "missing";
}
