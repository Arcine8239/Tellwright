// Where the features behind the overlay run (overhaul 2-AI-CHOICE: every live surface says it).
// The core decides; until it has get_ai_config, or if it can't say, the overlay says nothing
// rather than claim "On this PC".
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { isFeatureInfo } from "@/components/settings/ai/contract";

export interface Running {
  feature: string;
  choice: { source: string };
  runs_on: { local: boolean; name: string };
}

export function useRunning(visible: boolean): Running[] | null {
  const [features, setFeatures] = useState<Running[] | null>(null);
  useEffect(() => {
    if (!visible) return;
    let live = true;
    const read = async () => {
      try {
        const c = await invoke<{ features?: unknown } | null>("get_ai_config");
        if (live) setFeatures(Array.isArray(c?.features) ? (c.features.filter(isFeatureInfo) as Running[]) : null);
      } catch {
        if (live) setFeatures(null);
      }
    };
    void read();
    const off = listen("ai-config-changed", () => void read()).catch(() => undefined);
    return () => {
      live = false;
      void off.then((f) => f?.());
    };
  }, [visible]);
  return features;
}

/** A dictation's audio and words go to these two; an agent take goes to the agent. */
export const featuresBehind = (view: string): string[] =>
  view === "agent" ? ["agent"] : ["final_speech", "writing"];

/** The places off this PC that get something, "" when all of it stays here, null when unknown. */
export function elsewhere(features: Running[] | null, view: string): string | null {
  const behind = featuresBehind(view).map((f) => features?.find((i) => i.feature === f));
  if (behind.some((i) => !i)) return null;
  const away = behind.filter((i) => i!.choice.source !== "off" && !i!.runs_on.local).map((i) => i!.runs_on.name);
  return [...new Set(away)].join(", ");
}

/** A meeting's audio and its transcript, each named with where it goes when that isn't this PC. */
export function meetingSends(features: Running[] | null): ["sendsAudio" | "sendsText", string][] {
  const pairs = [["sendsAudio", "meeting_speech"], ["sendsText", "meeting_summary"]] as const;
  return pairs.flatMap(([key, feature]) => {
    const i = features?.find((x) => x.feature === feature);
    return i && i.choice.source !== "off" && !i.runs_on.local ? [[key, i.runs_on.name]] : [];
  });
}
