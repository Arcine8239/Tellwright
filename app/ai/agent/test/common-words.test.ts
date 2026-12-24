// Decision 81 Guard B: the sidecar's copy of the t10 common-word list is the list itself.
import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { COMMON_WORDS } from "../src/common-words.ts";
import { isCommonWord } from "../src/policy.ts";

describe("the common-word list", () => {
  it("is the t10 list, word for word", () => {
    const original = readFileSync(fileURLToPath(new URL("../../src/words/common.txt", import.meta.url)), "utf8")
      .split(/\r?\n/)
      .map((l) => l.split("#")[0].trim())
      .filter(Boolean);
    expect([...COMMON_WORDS]).toEqual(original);
  });
  it("counts a plural or -ed/-ing form as common, as the core does", () => {
    expect(isCommonWord("mail")).toBe(true);
    expect(isCommonWord("Notes")).toBe(true);
    expect(isCommonWord("boxes")).toBe(true);
    expect(isCommonWord("wikipedia")).toBe(false);
  });
});
