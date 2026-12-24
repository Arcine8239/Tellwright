import { describe, expect, it } from "vitest";
import type { AiChoice, AiProvider } from "./contract";
import {
  addressProblem,
  isLoopback,
  leavesPc,
  needsConsent,
  plainHttpElsewhere,
  providersFor,
  withAddress,
  withProvider,
  withSource,
} from "./logic";

const p = (id: string, source: AiProvider["source"], base_url: string, more: Partial<AiProvider> = {}) => ({
  id,
  name: id,
  source,
  api: "openai" as const,
  base_url,
  text: true,
  speech: false,
  needs_key: source === "online" && id !== "custom",
  can_list_models: true,
  ...more,
});
const PROVIDERS: AiProvider[] = [
  p("openai", "online", "https://api.openai.com/v1", { speech: true }),
  p("anthropic", "online", "https://api.anthropic.com/v1", { api: "anthropic" }),
  p("custom", "online", "", { speech: true }),
  p("ollama", "local_server", "http://localhost:11434/v1"),
  p("custom", "local_server", "", { speech: true }),
];
const builtin: AiChoice = {
  source: "builtin",
  provider: "",
  api: "openai",
  base_url: "",
  model: "",
  gguf_path: null,
  context_tokens: null,
  price: null,
  allow_http: false,
};
const online = (more: Partial<AiChoice> = {}): AiChoice => ({ ...builtin, source: "online", provider: "openai", ...more });
const server = (base_url = ""): AiChoice => ({ ...builtin, source: "local_server", provider: "ollama", base_url });

describe("where the data goes", () => {
  it("counts only this computer's own addresses as loopback", () => {
    for (const a of ["http://localhost:11434/v1", "http://127.0.0.1:8080", "http://[::1]:1234/v1"])
      expect(isLoopback(a), a).toBe(true);
    for (const a of ["http://127.example.com/v1", "http://localhost.example.com", "http://192.168.1.4", ""])
      expect(isLoopback(a), a).toBe(false);
  });

  it("asks before the first send off this PC, and again for another place", () => {
    expect(needsConsent(PROVIDERS, builtin, online())).toBe(true);
    expect(needsConsent(PROVIDERS, builtin, server("http://192.168.1.4:11434/v1"))).toBe(true);
    expect(needsConsent(PROVIDERS, online(), online({ base_url: "https://other.example/v1" }))).toBe(true);
    expect(needsConsent(PROVIDERS, server(), online())).toBe(true);
    // Another provider at the same address asks again.
    expect(needsConsent(PROVIDERS, online(), online({ provider: "custom", base_url: "https://api.openai.com/v1" }))).toBe(true);
    expect(needsConsent(PROVIDERS, online(), online({ model: "another" }))).toBe(false);
  });

  it("asks nothing for what stays here", () => {
    expect(leavesPc(PROVIDERS, server())).toBe(false);
    expect(needsConsent(PROVIDERS, builtin, server())).toBe(false);
    expect(needsConsent(PROVIDERS, online(), builtin)).toBe(false);
  });
});

describe("plain http to another computer", () => {
  it("asks until the core has recorded the yes", () => {
    const home = server("http://192.168.1.4:11434/v1");
    expect(needsConsent(PROVIDERS, home, home)).toBe(true);
    expect(needsConsent(PROVIDERS, { ...home, allow_http: true }, home)).toBe(false);
  });
});

describe("addresses", () => {
  it("refuses anything in an address that could be a key", () => {
    for (const a of ["https://me:sk-1@host/v1", "https://host/v1?key=sk-1", "https://sk-1@host/v1", "https://host/v1#k"])
      expect(addressProblem(PROVIDERS, online({ base_url: a })), a).toBe("secret");
    expect(addressProblem(PROVIDERS, online({ base_url: "file:///c:/x" }))).toBe("invalid");
    expect(addressProblem(PROVIDERS, online({ provider: "custom" }))).toBe("missing");
    expect(addressProblem(PROVIDERS, online())).toBeNull();
  });

  it("takes back the yes to plain http when the address changes", () => {
    const allowed = { ...server("http://192.168.1.4:11434/v1"), allow_http: true };
    expect(plainHttpElsewhere(PROVIDERS, allowed)).toBe(true);
    expect(withAddress(allowed, "http://192.168.1.5:11434/v1").allow_http).toBe(false);
    expect(withProvider(PROVIDERS, allowed, "custom").allow_http).toBe(false);
    expect(plainHttpElsewhere(PROVIDERS, server())).toBe(false);
  });
});

describe("what a feature can use", () => {
  it("offers speech only providers that do speech", () => {
    expect(providersFor(PROVIDERS, "final_speech", "online").map((x) => x.id)).toEqual(["openai", "custom"]);
    expect(providersFor(PROVIDERS, "writing", "online").map((x) => x.id)).toEqual(["openai", "anthropic", "custom"]);
  });

  it("starts a new source on its first provider with nothing carried over", () => {
    const from = online({ model: "m", base_url: "https://x.example/v1", context_tokens: 5 });
    expect(withSource(PROVIDERS, "writing", from, "local_server")).toEqual({
      ...builtin,
      source: "local_server",
      provider: "ollama",
    });
  });
});
