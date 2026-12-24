import type { TFunction } from "i18next";
import type { BadgeParts } from "@/bindings";
import { useAgentState } from "./state";

/**
 * The agent's badge: the core's one number (State.badge, Agent AI's jobs::badge: unseen finished jobs,
 * $2 pauses and waiting asks), shown as is. The UI adds nothing, so the sidebar, tray and notices agree
 * (t6-31, VC L6).
 */
export function useAgentBadge(): number {
  return useAgentBadgeParts().count;
}

/** The badge's number and, when the core sent them, its parts (Q5), for the words that go with it. */
export function useAgentBadgeParts(): { count: number; parts: BadgeParts | null } {
  const [agent] = useAgentState();
  if (!agent || agent.unreachable) return { count: 0, parts: null };
  return { count: agent.badge, parts: agent.parts ?? null };
}

/**
 * Q5 (the orchestrator's answer): what the badge counts, in plain words, for its tooltip and spoken
 * name: "3 waiting: 1 approval, 2 finished jobs you haven't opened". Parts that are missing (an older
 * core) or don't add up to the count give the count alone ("3 things need you"), never a wrong split.
 */
export function badgeWords(t: TFunction, count: number, parts?: BadgeParts | null): string {
  if (count <= 0) return "";
  if (!parts || parts.asks + parts.paused + parts.unopened !== count) {
    return t("sidebar.agentBadgeTitle", { count });
  }
  const said = (["asks", "paused", "unopened"] as const)
    .filter((k) => parts[k] > 0)
    .map((k) => t(`agent.badge.${k}`, { count: parts[k] }));
  return t("agent.badge.title", { count, parts: said.join(", ") });
}
