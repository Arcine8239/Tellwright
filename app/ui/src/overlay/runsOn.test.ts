import { describe, expect, it } from "vitest";
import { elsewhere, meetingSends, type Running } from "./runsOn";

const at = (feature: string, name = "", source = name ? "online" : "builtin"): Running => ({
  feature,
  choice: { source },
  runs_on: { local: !name, name },
});

describe("where the overlay says a take goes", () => {
  it("is nothing elsewhere only when the core says both stay here", () => {
    expect(elsewhere([at("final_speech"), at("writing")], "draft")).toBe("");
  });

  it("names every other place once", () => {
    expect(elsewhere([at("final_speech", "OpenAI"), at("writing", "OpenAI")], "dictation")).toBe("OpenAI");
    expect(elsewhere([at("final_speech", "Groq"), at("writing", "192.168.1.4")], "draft")).toBe("Groq, 192.168.1.4");
    expect(elsewhere([at("agent", "Anthropic")], "agent")).toBe("Anthropic");
  });

  it("claims nothing when it doesn't know", () => {
    expect(elsewhere(null, "draft")).toBeNull();
    expect(elsewhere([at("writing")], "dictation")).toBeNull();
  });
});

describe("what a call card says leaves the PC", () => {
  it("names the service for the audio and for the transcript, and nothing that stays", () => {
    expect(meetingSends([at("meeting_speech", "Groq"), at("meeting_summary")])).toEqual([["sendsAudio", "Groq"]]);
    expect(meetingSends([at("meeting_speech"), at("meeting_summary", "Anthropic")])).toEqual([["sendsText", "Anthropic"]]);
    expect(meetingSends(null)).toEqual([]);
  });
});
