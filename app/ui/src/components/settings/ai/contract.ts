// AI settings contract v1.4 (frozen). These types stand in for the generated
// bindings: delete this file when `@/bindings` carries them.

export type AiFeature =
  | "live_speech"
  | "final_speech"
  | "writing"
  | "rulesheet"
  | "meeting_speech"
  | "meeting_summary"
  | "agent";
export type AiSource = "builtin" | "local_server" | "online" | "off";
export type AiApi = "openai" | "anthropic";
export interface AiPrice {
  input_per_mtok: number;
  output_per_mtok: number;
}
export interface AiChoice {
  source: AiSource;
  provider: string;
  api: AiApi;
  base_url: string;
  model: string;
  gguf_path: string | null;
  context_tokens: number | null;
  price: AiPrice | null;
  allow_http: boolean;
}
export type AiState = "ready" | "needs_key" | "needs_model" | "off" | "not_available" | "unreachable";
export interface AiRunsOn {
  local: boolean;
  name: string;
}
export interface AiFeatureInfo {
  feature: AiFeature;
  choice: AiChoice;
  sources: AiSource[];
  state: AiState;
  has_key: boolean;
  key_from_env: boolean;
  not_tested: boolean;
  runs_on: AiRunsOn;
}
export interface AiProvider {
  id: string;
  name: string;
  source: AiSource;
  api: AiApi;
  base_url: string;
  text: boolean;
  speech: boolean;
  needs_key: boolean;
  can_list_models: boolean;
}
export interface AiConfig {
  features: AiFeatureInfo[];
  providers: AiProvider[];
}
export interface AiModel {
  id: string;
  context_tokens: number | null;
}
export interface AiTest {
  ms: number;
  sample: string;
}
export type AiErrorCode =
  | "no_key"
  | "bad_key"
  | "bad_address"
  | "insecure_address"
  | "not_confirmed"
  | "key_store"
  | "unreachable"
  | "timeout"
  | "rate_limited"
  | "model_not_found"
  | "unsupported"
  | "bad_reply"
  | "not_ready";
export interface AiError {
  code: AiErrorCode;
  detail: string | null;
}

/** The core can be busy or older than this page: only a whole entry is read. */
export const isFeatureInfo = (i: unknown): boolean => {
  const f = i as Partial<AiFeatureInfo> | null | undefined;
  return typeof f?.feature === "string" && typeof f.choice?.source === "string" && typeof f.runs_on?.local === "boolean";
};

export const isAiConfig = (c: unknown): c is AiConfig => {
  const x = c as Partial<AiConfig> | null | undefined;
  return Array.isArray(x?.features) && Array.isArray(x.providers) && x.features.every(isFeatureInfo);
};
