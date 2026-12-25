// Where the AI runs, as first run and the Models page read it: a feature that runs elsewhere needs
// none of Tellwright's models here.
import { useCallback, useEffect, useState } from "react";
import { aiApi, toAiError } from "./api";
import { isAiConfig, type AiConfig, type AiFeature } from "./contract";

export type NotHere = { off: boolean; names: string };

/**
 * Null when any of `features` needs a model Tellwright downloads, or can't be told. Goes by the
 * chosen source: a server on this PC is "local" to the core and still needs none of them.
 */
export function notHere(config: AiConfig | null | undefined, ...features: AiFeature[]): NotHere | null {
  const names = new Set<string>();
  for (const feature of features) {
    const info = config?.features.find((i) => i.feature === feature);
    if (!info || (info.choice.source === "builtin" && !info.choice.gguf_path)) return null;
    if (info.choice.source !== "off") names.add(info.runs_on.name);
  }
  return { off: names.size === 0, names: [...names].join(", ") };
}

/** The choices: undefined until read, null when the core can't say. `reload` reads them again. */
export function useAiConfig(): [AiConfig | null | undefined, () => Promise<void>] {
  const [config, setConfig] = useState<AiConfig | null>();

  const reload = useCallback(async () => {
    const read: unknown = await aiApi.getConfig().catch(() => null);
    if (isAiConfig(read)) setConfig(read);
  }, []);

  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const first = async (tries: number) => {
      try {
        const read: unknown = await aiApi.getConfig();
        if (live) setConfig(isAiConfig(read) ? read : null);
      } catch (e) {
        if (!live) return;
        // Still loading the choices: ask again.
        if (tries > 1 && toAiError(e).code === "not_ready") timer = setTimeout(() => void first(tries - 1), 1000);
        else setConfig(null);
      }
    };
    void first(30);
    const off = aiApi.onChanged(() => void reload()).catch(() => undefined);
    return () => {
      live = false;
      clearTimeout(timer);
      void off.then((f) => f?.());
    };
  }, [reload]);

  return [config, reload];
}
