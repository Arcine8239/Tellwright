import { describe, expect, it } from "vitest";
import { BLOCKS, parseBlock } from "../catalogue";
import { richSamples, stressSamples } from "./samples";

const NOW = Date.parse("2026-12-24T10:00:00Z");

describe("the gallery's samples", () => {
  it("cover every block type", () => {
    expect(Object.keys(richSamples(NOW)).sort()).toEqual(BLOCKS.map((b) => b.type).sort());
  });
  it.each([...Object.entries(richSamples(NOW)), ...stressSamples(NOW).map((s) => [s.type, s.fields] as const)])("%s is a block the agent could send", (type, fields) => {
    expect(parseBlock(type, fields)).toMatchObject({ ok: true });
  });
});
