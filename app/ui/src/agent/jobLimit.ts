/**
 * d194: the longest job, in characters (Unicode code points, as the core counts them), typed or
 * spoken. The core's MAX_JOB_CHARS (app/core/src/agent/host.rs) is the same number; jobLimit.test.ts
 * keeps the two equal.
 */
export const MAX_JOB_CHARS = 16_000;

/** A job's length as the core counts it: code points of the trimmed text. */
export const jobLength = (text: string) => [...text.trim()].length;
