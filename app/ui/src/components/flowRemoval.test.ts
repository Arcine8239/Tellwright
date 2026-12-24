import { expect, test } from "vitest";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import en from "@/i18n/locales/en/translation.json";

// D1-FLOW (t6.md Task 10, `old_pipeline_gone`): the old pipeline's history manager, transcription
// jobs and their settings are gone from the core, so no UI may use them (CoS ruling: file
// transcription into History goes too). The names below are Dict Backend's list of what leaves
// bindings.ts.
const REMOVED = [
  // commands
  "getHistoryEntries",
  "toggleHistoryEntrySaved",
  "getAudioFilePath",
  "deleteHistoryEntry",
  "retryHistoryEntryTranscription",
  "cancelHistoryEntryTranscription",
  "transcribeFile",
  "updateHistoryLimit",
  "updateRecordingRetentionPeriod",
  // f873391: TranscriptionManager has no UI IPC (CoS ruling)
  "setModelUnloadTimeout",
  "getLanguageStatus",
  "getModelLoadStatus",
  "unloadModelManually",
  "ModelLoadStatus",
  // types and events
  "HistoryEntry",
  "HistoryUpdatePayload",
  "historyUpdatePayload",
  "TranscriptionJob",
  "transcriptionJob",
  "RecordingStateEvent",
  "recordingStateEvent",
  "TranscriptionCompleteEvent",
  "transcriptionCompleteEvent",
  "RecordingRetentionPeriod",
  // settings
  "history_limit",
  "recording_retention_period",
];

const SRC = resolve(__dirname, "..");
const HERE = relative(SRC, __filename).replace(/\\/g, "/");

function sources(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) return name === "i18n" ? [] : sources(p);
    return /\.(ts|tsx)$/.test(name) ? [p] : [];
  });
}

// t6-vf-152: a raw `invoke("get_history_entries")` or `listen("transcription-job")` skips the
// bindings, so each name is also looked for as a quoted snake_case (command) or kebab-case (event)
// wire name.
const wire = (name: string, sep: string) =>
  name
    .replace(/(?<=[a-z0-9])([A-Z])/g, `${sep}$1`)
    .replace(/(?<=[A-Z])([A-Z][a-z])/g, `${sep}$1`)
    .toLowerCase();
const patterns = (name: string) => [
  new RegExp(`\\b${name}\\b`),
  ...[wire(name, "_"), wire(name, "-")].map(
    (w) => new RegExp(`["'\`]${w}["'\`]`),
  ),
];

test("old_pipeline_gone_ui: no source uses a removed command, type, event or setting", () => {
  const uses: string[] = [];
  for (const file of sources(SRC)) {
    const rel = relative(SRC, file).replace(/\\/g, "/");
    if (rel === HERE) continue;
    const text = readFileSync(file, "utf-8");
    for (const name of REMOVED)
      if (patterns(name).some((p) => p.test(text)))
        uses.push(`${rel}: ${name}`);
  }
  expect(uses).toEqual([]);
});

test("old_pipeline_gone_ui: the wire names cover raw invoke and listen", () => {
  expect(
    patterns("getHistoryEntries").some((p) =>
      p.test('invoke("get_history_entries")'),
    ),
  ).toBe(true);
  expect(
    patterns("transcriptionJob").some((p) =>
      p.test("listen('transcription-job')"),
    ),
  ).toBe(true);
  expect(
    patterns("getHistoryEntries").some((p) => p.test('invoke("get_history")')),
  ).toBe(false);
});

// t6-vf-158: wire() is how a renamed-by-specta name is found in a raw invoke or listen, so it must split a
// name the way specta does (heck): at a lower-case or digit before a capital, and at the end of a run of
// capitals before a capital that starts a word. It mis-split consecutive capitals before this.
test("old_pipeline_gone_ui: wire() splits PascalCase, acronyms and digits like the bindings do", () => {
  expect(wire("HistoryUpdatePayload", "_")).toBe("history_update_payload");
  expect(wire("RecordingHTTPState", "_")).toBe("recording_http_state");
  expect(wire("HTTPServer", "-")).toBe("http-server");
  expect(wire("retry2Times", "_")).toBe("retry2_times");
  expect(wire("Mp3Job", "-")).toBe("mp3-job");
});

test("old_pipeline_gone_ui: a PascalCase name is found as a quoted wire name, and a near name is not", () => {
  expect(patterns("TranscriptionJob").some((p) => p.test('invoke("transcription_job")'))).toBe(true);
  expect(patterns("RecordingHTTPState").some((p) => p.test("listen('recording-http-state')"))).toBe(true);
  expect(patterns("TranscriptionJob").some((p) => p.test('invoke("transcription_jobs")'))).toBe(false);
  // Known limit (t6-vf-158): a name kept in a constant (`const E = "history-update"; listen(E)`) has no
  // quoted wire name at its use, so the quoted-name search cannot see it; only the bindings names are searched.
});

test("old_pipeline_gone_ui: the History page, file drop and its job store are deleted", () => {
  for (const f of [
    "components/settings/history/HistorySettings.tsx",
    "components/settings/history/transcribeFiles.ts",
    "components/FileDropOverlay.tsx",
    "components/footer/TranscriptionStatus.tsx",
    "components/settings/HistoryLimit.tsx",
    "components/settings/RecordingRetentionPeriod.tsx",
    "stores/transcriptionJobsStore.ts",
    "components/settings/LanguageSelector.tsx",
    "components/settings/ModelUnloadTimeout.tsx",
  ])
    expect(existsSync(join(SRC, f)), f).toBe(false);
});

test("old_pipeline_gone_ui: no History section in the sidebar and no History strings", () => {
  const sidebar = readFileSync(join(SRC, "components/Sidebar.tsx"), "utf-8");
  expect(sidebar).not.toMatch(/^\s*history:\s*\{/m);
  const t = en as Record<string, Record<string, unknown>>;
  expect(t.sidebar).not.toHaveProperty("history");
  expect(t.settings).not.toHaveProperty("history");
});
