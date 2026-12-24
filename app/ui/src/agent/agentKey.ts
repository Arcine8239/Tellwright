import { useKeybinds } from "@/hooks/useKeybinds";

/**
 * The user's own agent key as keycaps ("Ctrl+Shift+Space"), or null when none is set or it can't be
 * read, so copy never names a key the user doesn't have (t6-31, VC L4).
 */
export function useAgentKey(): string | null {
  return useKeybinds().agent ?? null;
}
