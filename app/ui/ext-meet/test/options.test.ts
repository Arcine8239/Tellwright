import { describe, expect, it } from "vitest";
import { pair } from "../src/pair";
import type { SendResult } from "../src/post";
import type { Pairing, ReaderEvent } from "../src/events";

function deps(result: SendResult) {
  const saved: Pairing[] = [];
  const sent: ReaderEvent[] = [];
  return {
    saved,
    sent,
    save: async (p: Pairing) => void saved.push(p),
    send: async (e: ReaderEvent) => {
      sent.push(e);
      return result;
    },
  };
}

describe("pair (the options page's Save and test)", () => {
  it("saves a good pairing, sends a test status, and says it worked", async () => {
    const d = deps("ok");
    const out = await pair({ port: "47821", token: " abc " }, d, 5);
    expect(d.saved).toEqual([{ port: 47821, token: "abc" }]);
    expect(d.sent).toEqual([{ t_ms: 5, platform: "meet", kind: { type: "Status", readers: "ok", reason: "pairing-test" } }]);
    expect(out.tone).toBe("ok");
    expect(out.text).toMatch(/paired/i);
    expect(out.result).toBe("ok");
  });

  it("keeps the pairing but says so when Tellwright isn't running", async () => {
    const d = deps("unreachable");
    const out = await pair({ port: "47821", token: "abc" }, d, 5);
    expect(d.saved).toHaveLength(1);
    expect(out.tone).toBe("warn");
    expect(out.text).toContain("47821");
  });

  it("says the code was refused and how to fix it", async () => {
    const out = await pair({ port: "47821", token: "abc" }, deps("refused"), 5);
    expect(out.tone).toBe("error");
    expect(out.text).toMatch(/copy it again/i);
    expect(out.result).toBe("refused");
  });

  it("saves nothing and sends nothing for a bad port or an empty code", async () => {
    for (const raw of [
      { port: "0", token: "abc" },
      { port: "47821", token: "  " },
      { port: "", token: "abc" },
    ]) {
      const d = deps("ok");
      const out = await pair(raw, d, 5);
      expect(d.saved).toEqual([]);
      expect(d.sent).toEqual([]);
      expect(out.tone).toBe("error");
    }
  });
});
