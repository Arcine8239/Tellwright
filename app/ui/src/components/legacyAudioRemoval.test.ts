import { expect, test } from "vitest";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";

// t6 legacy-audio (Dict Backend; CoS ruling): the legacy recorder and
// live-stream engine are gone from the core. Its options refuse with "removed", every legacy shortcut
// is refused (R-M5), the model choice loads nothing (R-M4), and the old recording overlay has no
// events (t6-vf-150). So the UI drops the controls, the shortcut inputs, the footer model picker and
// the recording overlay page.
const REMOVED = [
  // commands the regenerated bindings no longer have (set/t6-legacy-audio d4f96b7)
  "updateMicrophoneMode",
  "setSelectedChannel",
  "changeAirpodsModeSetting",
  "getMicrophoneMode",
  "isLanguageDetectorDownloaded",
  "openRecordingsFolder",
  "changeBinding",
  "resetBinding",
  // t6-vf-196 (extended): commands and types only the deleted recorder and overlay settings used
  "getClamshellMicrophone",
  "isLaptop",
  "OverlayStyle",
  "OverlayPosition",
  // events with no emitter (t6-vf-150)
  "StreamTextEvent",
  "streamTextEvent",
  "StreamPhaseEvent",
  "streamPhaseEvent",
  // settings the UI no longer writes
  "always_on_microphone",
  "selected_channel",
  "airpods_mode",
  // Planner #39 (CoS ruling): dictation is always a toggle, never hold-to-talk, so the activation
  // choice goes; the saved value stays at its default.
  "shortcut_activation",
  "changeShortcutActivationSetting",
  "ShortcutActivation",
  "ShortcutActivationSetting",
  // t6-vf-194, 195: settings only the deleted recorder and overlay read.
  "ShowOverlay",
  "overlay_style",
  "overlay_position",
  "changeOverlayStyleSetting",
  "changeOverlayPositionSetting",
  "LazyStreamClose",
  "lazy_stream_close",
  "changeLazyStreamCloseSetting",
  "ClamshellMicrophoneSelector",
  "clamshell_microphone",
  "setClamshellMicrophone",
  "HoldThreshold",
  "hold_threshold_ms",
  "changeHoldThresholdMsSetting",
  // components
  "AlwaysOnMicrophone",
  "ChannelSelector",
  "AirPodsMode",
  "ShortcutInput",
  "ModelSelector",
  "RecordingOverlay",
];

const DELETED = [
  "components/settings/AlwaysOnMicrophone.tsx",
  "components/settings/ChannelSelector.tsx",
  "components/settings/AirPodsMode.tsx",
  "components/settings/ShortcutInput.tsx",
  "components/settings/ShortcutActivation.tsx",
  "components/settings/ShowOverlay.tsx",
  "components/settings/LazyStreamClose.tsx",
  "components/settings/ClamshellMicrophoneSelector.tsx",
  "components/settings/debug/HoldThreshold.tsx",
  "hooks/useShortcutCapture.ts",
  "components/model-selector",
  "overlay/RecordingOverlay.tsx",
  "overlay/RecordingOverlay.css",
  "overlay/recording.tsx",
  "overlay/index.html",
];

const SRC = resolve(__dirname, "..");
const HERE = relative(SRC, __filename).replace(/\\/g, "/");

function sources(dir: string, ext = /\.(ts|tsx)$/): string[] {
  return readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) return name === "i18n" ? [] : sources(p, ext);
    return ext.test(name) ? [p] : [];
  });
}

// As in flowRemoval.test.ts (t6-vf-152): a raw invoke("change_binding") or
// listen("stream-text-event") skips the bindings, so the quoted snake_case and kebab-case wire
// names count too.
const wire = (name: string, sep: string) =>
  name.replace(/(?<=[a-z0-9])([A-Z])/g, `${sep}$1`).toLowerCase();
const patterns = (name: string) => [
  new RegExp(`\\b${name}\\b`),
  ...[wire(name, "_"), wire(name, "-")].map(
    (w) => new RegExp(`["'\`]${w}["'\`]`),
  ),
];

// t6-vf-196: two removed names are words a page may well use for its own state ("const isRecording
// = ..."), so only their use as the removed command or store action counts, not the bare word.
const ONLY_AS = {
  // the command, by the bindings or by its quoted wire name
  isRecording: [/\bcommands\.isRecording\b/, /["'`]is[_-]recording["'`]/],
  // the store's binding updater: read from the store or useSettings, or defined on it again
  updateBinding: [
    /\.updateBinding\b/,
    /^\s*updateBinding\s*[:(]/m,
    /\{[^}]*\bupdateBinding\b[^}]*\}\s*=\s*use(Settings|SettingsStore)\b/,
  ],
};

const usesIn = (text: string) => [
  ...REMOVED.filter((name) => patterns(name).some((p) => p.test(text))),
  ...Object.entries(ONLY_AS)
    .filter(([, res]) => res.some((p) => p.test(text)))
    .map(([name]) => name),
];

test("legacy_audio_gone_ui: no source uses a removed command, event, setting or component", () => {
  const uses: string[] = [];
  for (const file of sources(SRC)) {
    const rel = relative(SRC, file).replace(/\\/g, "/");
    // The other removal guards list their own removed names on purpose.
    if (rel === HERE || /Removal\.test\.ts$/.test(rel)) continue;
    const text = readFileSync(file, "utf-8");
    for (const name of usesIn(text)) uses.push(`${rel}: ${name}`);
  }
  expect(uses).toEqual([]);
});

test("legacy_audio_gone_ui: the guard flags the removed command and action, not a page's own words", () => {
  for (const real of [
    "const r = await commands.isRecording();",
    'await invoke("is_recording");',
    "const update = useSettingsStore((s) => s.updateBinding);",
    "const { getSetting, updateBinding } = useSettings();",
    "  updateBinding: async (id, binding) => {",
    'listen("stream-text-event", cb);',
    "commands.getClamshellMicrophone()",
    'invoke("is_laptop")',
    "type T = OverlayPosition;",
  ])
    expect(usesIn(real), real).not.toEqual([]);
  for (const own of [
    'const isRecording = state === "recording";',
    "if (!isRecording) return;",
    "{isRecording && <Dot />}",
    "function updateBinding(next: string) {}",
    "const onChange = (b: string) => updateBinding(b);",
  ])
    expect(usesIn(own), own).toEqual([]);
});

// t6-vf-197 (extended): the removed controls' tombstone comments ("no X here; the core refuses it")
// said what used to be on a page and why; with the guard above they only go stale.
// vb-clapp-L2 (d): nor may a comment, CSS included, speak of the deleted recording overlay as if it
// were still there.
test("legacy_audio_gone_ui: no tombstone comment for the removed controls is left", () => {
  const left: string[] = [];
  for (const file of sources(SRC, /\.(ts|tsx|css)$/)) {
    const rel = relative(SRC, file).replace(/\\/g, "/");
    if (/\.test\.tsx?$/.test(rel)) continue;
    const text = readFileSync(file, "utf-8");
    if (/t6 legacy-audio|t6-vf-19[45]\b|recording\.tsx|recording overlay/i.test(text)) left.push(rel);
  }
  expect(left).toEqual([]);
});

// vb-clapp-L2 (c): the scan above skips i18n and stays inside src. The English strings, the end-to-end
// tests and the app's Tauri config must not name a removed command, setting or component either.
// Nothing there names one legitimately today, so nothing is exempt; the removal guards themselves
// live under src and are skipped above.
const UI = resolve(SRC, "..");
/** In a string users read, a removed name shows up bare (no quotes): "overlay_style", "ShowOverlay". */
const valueUses = (value: string) =>
  [...REMOVED, ...Object.keys(ONLY_AS)].filter((name) =>
    [name, wire(name, "_"), wire(name, "-")].some((w) => new RegExp(`\\b${w}\\b`).test(value)),
  );
function strings(o: unknown, path = ""): [string, string][] {
  if (typeof o === "string") return [[path, o]];
  if (!o || typeof o !== "object") return [];
  return Object.entries(o).flatMap(([k, v]) => strings(v, path ? `${path}.${k}` : k));
}

test("legacy_audio_gone_ui: no English string, end-to-end test or Tauri config names a removed one", () => {
  const uses: string[] = [];
  const en = JSON.parse(readFileSync(join(SRC, "i18n/locales/en/translation.json"), "utf-8"));
  for (const [path, value] of strings(en))
    for (const name of valueUses(value)) uses.push(`en ${path}: ${name}`);
  const e2e = sources(join(UI, "e2e"));
  expect(e2e.length).toBeGreaterThan(0);
  for (const file of e2e)
    for (const name of usesIn(readFileSync(file, "utf-8")))
      uses.push(`${relative(UI, file).replace(/\\/g, "/")}: ${name}`);
  const conf = readFileSync(resolve(UI, "../core/tauri.conf.json"), "utf-8");
  for (const name of new Set([...usesIn(conf), ...valueUses(conf)])) uses.push(`tauri.conf.json: ${name}`);
  expect(uses).toEqual([]);
  // The scan sees a removed name where it would appear.
  expect(valueUses("Overlay position (overlay_position)")).toContain("overlay_position");
  expect(valueUses("Overlay position")).toEqual([]);
});

test("legacy_audio_gone_ui: the removed components and the recording overlay page are deleted", () => {
  expect(DELETED.filter((f) => existsSync(join(SRC, f)))).toEqual([]);
});

test("legacy_audio_gone_ui: the build no longer has a recording overlay entry", () => {
  const vite = readFileSync(resolve(SRC, "../vite.config.ts"), "utf-8");
  expect(vite).not.toMatch(/src\/overlay\/index\.html/);
});
