// d194: the ask box's job limit is the core's, so a typed job is never refused by one and not the
// other.
import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { MAX_JOB_CHARS, jobLength } from "./jobLimit";

test("the ask box's job limit is the core's MAX_JOB_CHARS", () => {
  const host = readFileSync(new URL("../../../core/src/agent/host.rs", import.meta.url), "utf8");
  const m = /pub const MAX_JOB_CHARS: usize = ([\d_]+);/.exec(host);
  expect(m).not.toBeNull();
  expect(Number(m![1].replace(/_/g, ""))).toBe(MAX_JOB_CHARS);
});

test("a job's length counts code points of the trimmed text, as the core does", () => {
  expect(jobLength("  ab  ")).toBe(2);
  expect(jobLength("😀")).toBe(1);
});
