import { useEffect, useState } from "react";
import type { Keybind } from "@/bindings";
import { ipc } from "@/ipc";
import { keycapLabels } from "@/lib/utils/keyboard";

export type KeybindAction = "dictation" | "agent" | "meeting" | "flag";
/** Keycaps by action ("Ctrl+Alt+D"). An action is missing until the core has said its key. */
export type Keys = Partial<Record<KeybindAction, string>>;

const readers = new Set<() => void>();

/** Saves the keybinds; every screen showing one then reads them again. */
export async function saveKeybinds(next: Keybind[]) {
  const saved = await ipc.settings.setKeybinds(next);
  if (saved.status === "ok") readers.forEach((read) => read());
  return saved;
}

/**
 * The user's keybinds as the core registers them (get_keybinds): the one place a screen reads a key
 * from. While a key is unknown its sentence goes without one, never with a default. `refresh` reads
 * them again when it changes (the overlay's own window hears no save).
 */
export function useKeybinds(refresh?: unknown): Keys {
  const [keys, setKeys] = useState<Keys>({});
  useEffect(() => {
    let live = true;
    const read = () => {
      void Promise.resolve()
        .then(() => ipc.settings.getKeybinds())
        .then((r) => {
          if (!live || r.status !== "ok" || !Array.isArray(r.data)) return;
          const known = r.data.filter((k) => k.binding?.trim());
          setKeys(Object.fromEntries(known.map((k) => [k.action, keycapLabels(k.binding, "windows").join("+")])));
        })
        .catch(() => {});
    };
    read();
    readers.add(read);
    return () => {
      live = false;
      readers.delete(read);
    };
  }, [refresh]);
  return keys;
}
