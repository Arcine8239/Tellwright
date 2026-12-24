// d332: the system prompt makes no promise the gate doesn't keep.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const prompt = readFileSync(join(import.meta.dirname, "..", "src", "prompts", "system.md"), "utf8");

describe("the system prompt on asking (d332)", () => {
  it("claims no ask for everything that can't easily be undone", () => {
    expect(prompt).not.toMatch(/can't easily be undone|do what can be undone/i);
  });

  it("keeps the restraint on steps that can't be undone", () => {
    expect(prompt).toContain("Don't take a step that can't be undone unless the user's job asks for it.");
  });

  it("says which of its own blocks are free to change, and that removing one is for good", () => {
    expect(prompt).toContain("blocks you made that the user hasn't edited or pinned.");
    expect(prompt).toContain("A removed or rewritten block can't be brought back.");
  });
});
