import { expect, test } from "vitest";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";

// d149 (removing the old speech engine, transcribe.cpp): the core drops the engine,
// its model catalog and its settings (Dictation Frontend, the Rust half). Dictation runs on whisper_ai,
// whose models live on Dictation › Models, which stays. So the UI drops Settings › Models, the engine's
// Advanced and Debug choices, the old onboarding's model screens and their strings.
const REMOVED = [
  // the old catalog's commands
  "getAvailableModels",
  "getModelInfo",
  "deleteModel",
  "getRetiredModels",
  "deleteRetiredModel",
  "cancelDownload",
  "setActiveModel",
  "getCurrentModel",
  "rescanLocalModels",
  "downloadModel",
  // the engine's settings commands
  "changeVadBackendSetting",
  "changeTranscribeAcceleratorSetting",
  "changeTranscribeGpuDevice",
  "getAvailableAccelerators",
  "changeLongFormChunkingSetting",
  "changeFillerWordRemovalEnabledSetting",
  "changeTranslateToEnglishSetting",
  "changeWordCorrectionThresholdSetting",
  "changeVadEnabledSetting",
  "changeLanguageDetectionSetting",
  "changeLanguageDetectionWindowSetting",
  // types
  "ModelInfo",
  "RetiredModel",
  "TranscribeAcceleratorSetting",
  "VadBackend",
  "LanguageDetectionMode",
  "ModelStateEvent",
  "ModelUnloadTimeout",
  // the notice only the old transcription manager raised (Dictation Frontend)
  "NoModelSelected",
  "noModelSelected",
  // settings the UI no longer reads or writes
  "selected_model",
  "transcribe_accelerator",
  "transcribe_gpu_device",
  "vad_backend",
  "vad_enabled",
  "long_form_chunking",
  "filler_word_removal_enabled",
  "custom_filler_words",
  "translate_to_english",
  "word_correction_threshold",
  "language_detection",
  "language_detection_window_secs",
  "model_unload_timeout",
  // components, stores and hooks
  "ModelsSettings",
  "RetiredModelsNotice",
  "ModelSettingsCard",
  "AccelerationSelector",
  "VadBackendSelector",
  "VoiceActivityDetection",
  "LongFormChunking",
  "FillerWordRemoval",
  "TranslateToEnglish",
  "WordCorrectionThreshold",
  "ModelMigration",
  "ReplaceModel",
  "DownloadStatus",
  "ModelTable",
  "useModelStore",
  "useModelCatalog",
  "useMachineTier",
  "useOnboardingModels",
  "downloadPick",
  "onRunModelMigration",
  "runModelMigration",
  "getMigrationModelId",
];

// The old model store's events: their emitters leave the core with the catalog.
const EVENTS = [
  "model-state-changed",
  "model-download-progress",
  "model-download-complete",
  "model-download-failed",
  "model-download-cancelled",
  "model-verification-started",
  "model-verification-completed",
  "model-deleted",
  "models-updated",
];

const DELETED = [
  "components/settings/models",
  "stores/modelStore.ts",
  "stores/modelStore.downloadOff.test.ts",
  "hooks/useModelCatalog.ts",
  "hooks/useMachineTier.ts",
  "lib/models",
  "lib/types/events.ts",
  "lib/utils/modelTranslation.ts",
  "components/settings/AccelerationSelector.tsx",
  "components/settings/VadBackendSelector.tsx",
  "components/settings/VoiceActivityDetection.tsx",
  "components/settings/LongFormChunking.tsx",
  "components/settings/FillerWordRemoval.tsx",
  "components/settings/TranslateToEnglish.tsx",
  "components/settings/debug/WordCorrectionThreshold.tsx",
  "components/settings/general/ModelSettingsCard.tsx",
  "components/settings/general/ModelSettingsCard.dom.test.tsx",
  "components/onboarding/ModelMigration.tsx",
  "components/onboarding/DownloadStatus.tsx",
  "components/onboarding/downloadPick.ts",
  "components/onboarding/useOnboardingModels.ts",
  "components/onboarding/screens/Model.tsx",
  "components/onboarding/screens/modelTransitions.ts",
  "components/onboarding/screens/modelTransitions.css",
  "components/onboarding/viewTransitions.ts",
  "components/shared/modelTable",
  "components/shared/GradeChip.tsx",
  "components/shared/SpeedBars.tsx",
  "components/shared/ProgressLine.tsx",
  "components/shared/DownloadMark.tsx",
  "components/shared/ProgressRing.tsx",
  "components/shared/Tag.tsx",
  // only the model screens read the onboarding store's languages, and nothing rendered DebugRun
  "lib/utils/languageSuggestions.ts",
  "components/settings/debug/OnboardingPreview.tsx",
];

// String subtrees only the removed screens used, in every locale.
const STRINGS = [
  "modelTable",
  "modelSelector",
  "sidebar.models",
  "settings.models",
  "settings.modelSettings",
  "settings.advanced.acceleration",
  "settings.advanced.translateToEnglish",
  "settings.advanced.voiceActivityDetection",
  "settings.advanced.longFormChunking",
  "settings.advanced.vadBackend",
  "settings.advanced.fillerWordRemoval",
  "settings.debug.wordCorrectionThreshold",
  "settings.debug.modelMigration",
  "settings.debug.onboardingRun",
  "onboarding.model",
  "onboarding.models",
  "onboarding.migration",
  "onboarding.download",
  "onboarding.errors",
  "onboarding.customModelDescription",
  "errors.modelDownloadFailed",
  "errors.noModelSelected",
  "errors.noModelSelectedTitle",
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

// As in legacyAudioRemoval.test.ts: a raw invoke("get_available_models") skips the bindings, so the
// quoted snake_case and kebab-case wire names count too.
const wire = (name: string, sep: string) =>
  name.replace(/(?<=[a-z0-9])([A-Z])/g, `${sep}$1`).toLowerCase();
const patterns = (name: string) => [
  new RegExp(`\\b${name}\\b`),
  ...[wire(name, "_"), wire(name, "-")].map((w) => new RegExp(`["'\`]${w}["'\`]`)),
];

test("old_engine_gone_ui: no source uses a removed command, type, setting, component or event", () => {
  const uses: string[] = [];
  for (const file of sources(SRC)) {
    const rel = relative(SRC, file).replace(/\\/g, "/");
    // The other removal guards list their own removed names on purpose.
    if (rel === HERE || /Removal\.test\.ts$/.test(rel)) continue;
    const text = readFileSync(file, "utf-8");
    for (const name of REMOVED)
      if (patterns(name).some((p) => p.test(text))) uses.push(`${rel}: ${name}`);
    for (const event of EVENTS)
      if (new RegExp(`["'\`]${event}["'\`]`).test(text)) uses.push(`${rel}: ${event}`);
  }
  expect(uses).toEqual([]);
});

test("old_engine_gone_ui: the old engine's screens, store and helpers are deleted", () => {
  expect(DELETED.filter((f) => existsSync(join(SRC, f)))).toEqual([]);
});

test("old_engine_gone_ui: the sidebar has no Settings › Models and General has no engine choices", () => {
  const sidebar = readFileSync(join(SRC, "components/Sidebar.tsx"), "utf-8");
  expect(sidebar).not.toMatch(/\bmodels\s*:/);
  const general = readFileSync(join(SRC, "components/settings/general/GeneralSettings.tsx"), "utf-8");
  expect(general).not.toMatch(/Acceleration|VadBackend|VoiceActivity|LongForm|FillerWord|TranslateToEnglish/);
});

test("old_engine_gone_ui: no locale keeps the removed screens' strings", () => {
  const dir = join(SRC, "i18n/locales");
  const kept: string[] = [];
  for (const lang of readdirSync(dir)) {
    const json = JSON.parse(readFileSync(join(dir, lang, "translation.json"), "utf-8"));
    for (const path of STRINGS) {
      const value = path.split(".").reduce<unknown>(
        (o, k) => (o && typeof o === "object" ? (o as Record<string, unknown>)[k] : undefined),
        json,
      );
      if (value !== undefined) kept.push(`${lang}: ${path}`);
    }
  }
  expect(kept).toEqual([]);
});

test("old_engine_gone_ui: no live string sends the user to Settings › Models", () => {
  const en = readFileSync(join(SRC, "i18n/locales/en/translation.json"), "utf-8");
  expect(en).not.toMatch(/Settings\s*(›|&gt;|>)\s*Models/);
});
