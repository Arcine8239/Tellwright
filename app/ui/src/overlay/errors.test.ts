import { expect, test } from "vitest";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describeError, ERROR_CODES } from "./errors";
import en from "../i18n/locales/en/translation.json";

test("a known code becomes its own problem-and-fix copy, never the raw text", () => {
  expect(describeError("mic_permission")).toEqual({
    kind: "micPermission",
    detail: null,
    settings: true,
    retry: true,
  });
  expect(describeError("model_missing: gemma-4-e4b-q4")).toEqual({
    kind: "modelMissing",
    detail: "gemma-4-e4b-q4",
    settings: true,
    retry: true,
  });
  expect(describeError("mic_missing").kind).toBe("micMissing");
  expect(describeError("model_failed: exit 3").kind).toBe("modelFailed");
});

test("anything else is the generic copy, with the core's text kept only as a detail", () => {
  expect(describeError("thread panicked at core.rs:12")).toEqual({
    kind: "unknown",
    detail: "thread panicked at core.rs:12",
    settings: false,
    retry: true,
  });
  expect(describeError("weird_code").kind).toBe("unknown");
});

test("Dict Backend's frozen form is \"<code>: <detail>\" for all four codes (vf-20)", () => {
  for (const [code, kind] of [
    ["mic_permission", "micPermission"],
    ["mic_missing", "micMissing"],
    ["model_missing", "modelMissing"],
    ["model_failed", "modelFailed"],
  ] as const) {
    expect(describeError(`${code}: some detail`)).toMatchObject({ kind, detail: "some detail" });
  }
});

// vf-20b/20c: the core generates bindings/raw-events.json from ipc::dictation::OVERLAY_ERROR_CODES
// (runtime-2), with an "overlay:Error" entry { payload, codes, rule, to }. The overlay's codes must
// be exactly its `codes`. This fails, on purpose, until runtime-2 has merged to main and main into
// this branch: a drift check that skips when its source is missing checks nothing.
const RAW = resolve(__dirname, "../../../core/bindings/raw-events.json");

test("the overlay maps exactly the core's OVERLAY_ERROR_CODES (vf-20b, vf-20c)", () => {
  expect(existsSync(RAW), "bindings/raw-events.json is missing: merge runtime-2 (via main) first").toBe(true);
  const raw = JSON.parse(readFileSync(RAW, "utf8")) as Record<string, { codes?: string[] }>;
  expect([...ERROR_CODES].sort()).toEqual([...(raw["overlay:Error"]?.codes ?? [])].sort());
});

test("the codes the overlay maps today", () => {
  expect([...ERROR_CODES].sort()).toEqual([
    "job_too_long",
    "mic_missing",
    "mic_permission",
    "mic_silent",
    "model_failed",
    "model_missing",
  ]);
});

// d194: a job over the limit is never sent. Its card has the words heard to copy, and Close; no
// "Try again", which would only show the same card. Every code says retry outright (Dict FE), so no
// new code inherits a default; unknown keeps today's Try again.
test("a job over the limit has its own card, without Try again", () => {
  expect(describeError("job_too_long: 16,001 characters; the most is 16,000")).toEqual({
    kind: "jobTooLong",
    detail: "16,001 characters; the most is 16,000",
    settings: false,
    retry: false,
  });
});

test("every other code, and unknown, keeps Try again", () => {
  for (const code of ERROR_CODES.filter((c) => c !== "job_too_long")) {
    expect(describeError(`${code}: x`).retry, code).toBe(true);
  }
  expect(describeError("weird_code").retry).toBe(true);
});

// d150 fix 2: a take of pure zeros is a muted mic (or a privacy denial that feeds silence): its own
// card, not "No microphone found" and not the permission card. Its fix points at Settings.
test("a silent mic has its own card, with the settings button", () => {
  expect(describeError("mic_silent: ")).toEqual({ kind: "micSilent", detail: null, settings: true, retry: true });
});

// Every card's copy exists in English, the fallback for every locale's empty "overlay" block.
const EN = resolve(__dirname, "../i18n/locales/en/translation.json");

test("every error card has an English title and fix", () => {
  const en = JSON.parse(readFileSync(EN, "utf8")) as {
    overlay: { errors: Record<string, { title?: string; fix?: string }> };
  };
  for (const code of [...ERROR_CODES, "unknown"]) {
    const { kind } = describeError(code);
    const copy = en.overlay.errors[kind];
    expect(copy?.title, `${kind} title`).toBeTruthy();
    expect(copy?.fix, `${kind} fix`).toBeTruthy();
  }
  expect(en.overlay.errors.micSilent.fix).toContain("muted");
});

// vb-bl-modelcopy-L1: the app has no download (the core exposes no download command), so the missing-model
// card names the page that says where the model's files go, and promises no download.
test("the missing-model fix names the Models page and offers no download", () => {
  const fix = en.overlay.errors.modelMissing.fix;
  expect(fix).toContain(en.dictationSettings.nav.models);
  expect(fix).not.toMatch(/download/i);
});
