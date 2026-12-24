// Commands the core is adding (runtime-2: docs_dir_*, work_mode_*, models_info) are called by name
// until their bindings merge; Tauri's "command not found" reply means the core doesn't have one yet.

/** Tauri's reply to a command the core hasn't registered ("command docs_dir_get not found"). */
export const isMissingCommand = (err: unknown) =>
  /^command \S+ not found$/i.test((err instanceof Error ? err.message : String(err)).trim());
