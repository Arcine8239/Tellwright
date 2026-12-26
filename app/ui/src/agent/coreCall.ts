import { invoke } from "@tauri-apps/api/core";
import { commands } from "@/bindings";

/**
 * A core command: through the generated bindings once they have it, else the same command by name
 * (their bindings follow their cargo slot). A thrown error is a result with its words.
 */
type Result<T> = { status: "ok"; data: T } | { status: "error"; error: string };

export async function call<T>(binding: string, command: string, args: Record<string, unknown>): Promise<Result<T>> {
  const fn = (commands as unknown as Record<string, unknown>)[binding];
  try {
    if (typeof fn === "function") return await (fn as (...a: unknown[]) => Promise<Result<T>>)(...Object.values(args));
    return { status: "ok", data: await invoke<T>(command, args) };
  } catch (e) {
    return { status: "error", error: String(e) };
  }
}
