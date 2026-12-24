// Features set to run off this PC (the AI models page). The Models page lists what is built in, so
// it has to say when one of these is not used here. No get_ai_config yet: nothing to say.
import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { isFeatureInfo } from "@/components/settings/ai/contract";

interface Running {
  feature: string;
  choice: { source: string };
  runs_on: { local: boolean; name: string };
}

export function awayFrom(config: unknown): Running[] {
  const features = (config as { features?: unknown } | null)?.features;
  return Array.isArray(features)
    ? (features.filter(isFeatureInfo) as Running[]).filter((f) => f.choice.source !== "off" && !f.runs_on.local)
    : [];
}

export function useElsewhere(): Running[] {
  const [away, setAway] = useState<Running[]>([]);
  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const read = async (tries: number) => {
      try {
        const found = awayFrom(await invoke("get_ai_config"));
        if (live && found.length) setAway(found);
      } catch (e) {
        // Still loading the choices: ask again. Anything else (no such command yet): nothing to say.
        if (live && tries > 1 && (e as { code?: unknown } | null)?.code === "not_ready") {
          timer = setTimeout(() => void read(tries - 1), 1000);
        }
      }
    };
    void read(30);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, []);
  return away;
}
