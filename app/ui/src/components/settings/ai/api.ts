// The AI commands, called by name until the generated bindings carry them (contract.ts).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AiChoice, AiConfig, AiError, AiFeature, AiFeatureInfo, AiModel, AiTest } from "./contract";

/** Anything that isn't the contract's error is dropped whole: its text could echo an argument. */
export function toAiError(e: unknown): AiError {
  if (e && typeof e === "object" && "code" in e) return e as AiError;
  return { code: "bad_reply", detail: null };
}

export const aiApi = {
  getConfig: () => invoke<AiConfig>("get_ai_config"),
  /** `confirmed`: the user has just said yes to what leaves the PC. */
  setFeature: (feature: AiFeature, choice: AiChoice, confirmed: boolean) =>
    invoke<AiFeatureInfo>("set_ai_feature", { feature, choice, confirmed }),
  /** First run: Writing, the rulesheet and meeting summaries together, all three or none. */
  setWriting: (choice: AiChoice, confirmed: boolean, keyFrom?: AiFeature) =>
    invoke<AiConfig>("set_ai_writing", { choice, confirmed, keyFrom }),
  /** `typedFor`: the address shown while the key was typed; the core refuses any other origin (K1c). */
  setKey: (feature: AiFeature, choice: AiChoice, key: string, typedFor: string) =>
    invoke<AiFeatureInfo>("set_ai_key", { feature, choice, key, typedFor }),
  copyKey: (from: AiFeature, to: AiFeature) => invoke<AiFeatureInfo>("copy_ai_key", { from, to }),
  clearKey: (feature: AiFeature) => invoke<AiFeatureInfo>("clear_ai_key", { feature }),
  listModels: (feature: AiFeature, choice: AiChoice) => invoke<AiModel[]>("list_ai_models", { feature, choice }),
  test: (feature: AiFeature, choice: AiChoice) => invoke<AiTest>("test_ai_feature", { feature, choice }),
  onChanged: (f: () => void) => listen("ai-config-changed", f),
};
