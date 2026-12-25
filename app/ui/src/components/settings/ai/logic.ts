import type { AiApi, AiChoice, AiFeature, AiProvider, AiSource } from "./contract";

export const FEATURES: readonly AiFeature[] = [
  "live_speech",
  "final_speech",
  "writing",
  "rulesheet",
  "meeting_speech",
  "meeting_summary",
  "agent",
];

export type AiKind = "speech" | "text" | "agent";

/** The wire formats each feature takes. Where it can run is the core's `sources`. */
export const RULES: Record<AiFeature, { kind: AiKind; apis: AiApi[] }> = {
  live_speech: { kind: "speech", apis: [] },
  final_speech: { kind: "speech", apis: ["openai"] },
  writing: { kind: "text", apis: ["openai", "anthropic"] },
  rulesheet: { kind: "text", apis: ["openai", "anthropic"] },
  meeting_speech: { kind: "speech", apis: ["openai"] },
  meeting_summary: { kind: "text", apis: ["openai", "anthropic"] },
  agent: { kind: "agent", apis: ["anthropic", "openai"] },
};

/** "Use one for all text" copies the writing choice to these. */
export const OTHER_TEXT_FEATURES: readonly AiFeature[] = ["rulesheet", "meeting_summary"];

export const isRemote = (source: AiSource) => source === "online" || source === "local_server";

/** Where the page offers to run a feature. Speech always runs on this PC, whatever the core lists. */
export const offeredSources = (info: { feature: AiFeature; sources: AiSource[] }) =>
  info.sources.filter((s) => RULES[info.feature].kind !== "speech" || !isRemote(s));

/** Nothing to choose: one place, and the feature is already there. */
export const hasNoChoice = (info: { feature: AiFeature; sources: AiSource[]; choice: AiChoice }) => {
  const offered = offeredSources(info);
  return offered.length < 2 && offered.includes(info.choice.source);
};

export function providersFor(all: AiProvider[], feature: AiFeature, source: AiSource): AiProvider[] {
  const speech = RULES[feature].kind === "speech";
  return all.filter(
    (p) =>
      p.source === source &&
      (speech ? p.speech : p.text) &&
      (p.id === "custom" || RULES[feature].apis.includes(p.api)),
  );
}

// "custom" is listed once online and once as a local server, so the source is part of the name.
export const presetOf = (all: AiProvider[], c: AiChoice) =>
  all.find((p) => p.id === c.provider && p.source === c.source);

export const addressOf = (all: AiProvider[], c: AiChoice) => c.base_url.trim() || presetOf(all, c)?.base_url || "";

function parse(address: string): URL | null {
  try {
    return new URL(address);
  } catch {
    return null;
  }
}

/** scheme://host:port, the unit a key is bound to. "" for no usable address. */
export const hostOf = (address: string) => parse(address)?.origin ?? "";

/** Anthropic at Anthropic's own address: AI models can give the choice another, and its key goes there. */
export function atAnthropic(all: AiProvider[], c: AiChoice): boolean {
  if (c.source !== "online" || c.provider !== "anthropic") return false;
  const origin = hostOf(addressOf(all, c));
  return origin !== "" && origin === hostOf(presetOf(all, c)?.base_url ?? "");
}

export function isLoopback(address: string): boolean {
  const name = parse(address)?.hostname ?? "";
  // A dotted quad, not a prefix: 127.example.com is someone else's computer.
  return (
    name === "localhost" || name.endsWith(".localhost") || name === "[::1]" || /^127(\.\d{1,3}){3}$/.test(name)
  );
}

/** Whether this choice sends the user's data off this PC. */
export const leavesPc = (all: AiProvider[], c: AiChoice) =>
  c.source === "online" || (c.source === "local_server" && !isLoopback(addressOf(all, c)));

/** A new provider or place off this PC needs the user's yes; a new model there doesn't. Plain http
 *  to another computer needs it until the core has recorded it (`allow_http`). */
export function needsConsent(all: AiProvider[], saved: AiChoice, next: AiChoice): boolean {
  if (!leavesPc(all, next)) return false;
  if (plainHttpElsewhere(all, next) && !saved.allow_http) return true;
  const to = (c: AiChoice) => `${c.provider} ${c.api} ${hostOf(addressOf(all, c))}`;
  return !leavesPc(all, saved) || to(saved) !== to(next);
}

export type AddressProblem = "missing" | "invalid" | "secret";

export function addressProblem(all: AiProvider[], c: AiChoice): AddressProblem | null {
  if (!isRemote(c.source)) return null;
  const address = addressOf(all, c);
  if (!address) return "missing";
  const url = parse(address);
  if (!url || (url.protocol !== "https:" && url.protocol !== "http:")) return "invalid";
  // The address is saved in the settings file; a key must never be.
  if (url.username || url.password || url.search || url.hash) return "secret";
  return null;
}

/** An unencrypted address on another computer. The core refuses a public one even with a yes. */
export const plainHttpElsewhere = (all: AiProvider[], c: AiChoice) =>
  isRemote(c.source) && parse(addressOf(all, c))?.protocol === "http:" && !isLoopback(addressOf(all, c));

const blank = { base_url: "", model: "", gguf_path: null, context_tokens: null, price: null, allow_http: false };

export function withProvider(all: AiProvider[], c: AiChoice, provider: string): AiChoice {
  const next = { ...c, ...blank, provider };
  return { ...next, api: presetOf(all, next)?.api ?? c.api };
}

export function withSource(all: AiProvider[], feature: AiFeature, c: AiChoice, source: AiSource): AiChoice {
  const next = { ...c, ...blank, source, provider: "", api: "openai" as AiApi };
  const first = providersFor(all, feature, source)[0];
  return first ? withProvider(all, next, first.id) : next;
}

/** A yes to plain http was for one address (the core sets it; the page only forgets it). */
export const withAddress = (c: AiChoice, base_url: string): AiChoice => ({ ...c, base_url, allow_http: false });
