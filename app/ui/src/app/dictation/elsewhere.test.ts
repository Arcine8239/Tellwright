import { describe, expect, it } from "vitest";
import { awayFrom } from "./elsewhere";

const at = (feature: string, source: string, local: boolean) => ({
  feature,
  choice: { source },
  runs_on: { local, name: local ? "" : "OpenAI" },
});

describe("features the Models page must not claim", () => {
  it("are those the core says run off this PC", () => {
    const config = { features: [at("writing", "online", false), at("final_speech", "builtin", true), at("live_speech", "off", false)] };
    expect(awayFrom(config).map((f) => f.feature)).toEqual(["writing"]);
  });

  it("are none when the core can't say", () => {
    expect(awayFrom(undefined)).toEqual([]);
    expect(awayFrom({ features: "?" })).toEqual([]);
  });
});
