// vb-fr-L2 / vc-hunt-M15: Dictation is an app tab of its own (the sidebar's app sections, not under
// the Settings label), and Keybinds is a page in its sub-nav. A text that tells the user where to
// change a keybind names that path from the nav's own titles, and never puts Dictation under Settings.
import { expect, test } from "vitest";
import en from "./locales/en/translation.json";

const strings = (node: unknown, path = ""): [string, string][] =>
  typeof node === "string"
    ? [[path, node]]
    : node && typeof node === "object"
      ? Object.entries(node).flatMap(([k, v]) => strings(v, path ? `${path}.${k}` : k))
      : [];

// The titles the user sees: the sidebar's Dictation tab, then its sub-nav's Keybinds page.
const KEYBINDS_PATH = `${en.sidebar.dictation} › ${en.dictationSettings.nav.keybinds}`;

test("no English string puts Dictation under Settings", () => {
  const wrong = strings(en).filter(([, text]) =>
    text.includes(`Settings › ${en.sidebar.dictation}`),
  );
  expect(wrong.map(([path]) => path)).toEqual([]);
});

test("each refused keybind's text names the nav path to its page: Dictation › Keybinds", () => {
  const e = en.errors;
  const texts = {
    "errors.keybindUnavailable": e.keybindUnavailable,
    "errors.agentKeybindUnavailable": e.agentKeybindUnavailable,
    "errors.meetingKeybindUnavailable": e.meetingKeybindUnavailable,
    "errors.flagKeybindUnavailable": e.flagKeybindUnavailable,
    "firstrun.keybind.refused": en.firstrun.keybind.refused,
  };
  for (const [key, text] of Object.entries(texts)) {
    expect(text, key).toContain(`in ${KEYBINDS_PATH}.`);
  }
});

// The Planner's nav-path guard, after vb-fr-L2 and the old "Settings > Models" text: every English
// string that names a path ("X › Y") must name one the user can follow, built from the nav's own
// titles. Whisper's Settings sections and their groups, Dictation's pages, and paths into Windows'
// own Settings app are known; any other path, or one written with ">", fails here.
type Nav = { [title: string]: Nav };
const s = en.settings;
const sb = en.sidebar;
const nav = en.dictationSettings.nav;
const NAV: Nav = {
  [sb.settingsLabel]: {
    [sb.general]: {
      [s.sound.title]: {},
      [s.startup.title]: {},
      [s.privacy.title]: {},
      [s.sound.microphone.title]: {},
    },
    [sb.debug]: {},
    [sb.about]: { [s.about.groups.look]: {}, [s.about.groups.app]: {} },
  },
  [sb.dictation]: Object.fromEntries(
    (["modes", "rulesheet", "words", "apps", "keybinds", "models"] as const).map((p) => [nav[p], {}]),
  ),
  [sb.dashboard]: {},
  [sb.meetings]: {},
  [sb.agent]: {},
  // Windows' own Settings app, as Windows 11 names its pages.
  "Windows Settings": { "Privacy & security": { Microphone: {} } },
};

const SEPARATOR = /\s+(›|>)\s+/g;
const notLetter = (ch: string | undefined) => ch === undefined || !/\p{L}/u.test(ch);
const longest = (names: string[], fits: (name: string) => boolean) =>
  names.filter(fits).sort((a, b) => b.length - a.length)[0];

// The path a string names, if every part of it is a real place; otherwise null.
const followPath = (text: string): string[] | null => {
  if ([...text.matchAll(SEPARATOR)].some((m) => m[1] !== "›")) return null;
  const parts = text.split(/\s+[›>]\s+/);
  const root = longest(
    Object.keys(NAV),
    (n) => parts[0].endsWith(n) && notLetter(parts[0][parts[0].length - n.length - 1]),
  );
  if (!root) return null;
  const path = [root];
  let node = NAV[root];
  for (const part of parts.slice(1, -1)) {
    if (!(part in node)) return null;
    path.push(part);
    node = node[part];
  }
  const last = parts[parts.length - 1];
  const leaf = longest(Object.keys(node), (n) => last.startsWith(n) && notLetter(last[n.length]));
  if (!leaf) return null;
  return [...path, leaf];
};

test("every English string that names a path names a real one, from the nav's titles", () => {
  const wrong = strings(en)
    .filter(([, text]) => text.search(SEPARATOR) >= 0)
    .filter(([, text]) => followPath(text) === null)
    .map(([key, text]) => `${key}: ${text}`);
  expect(wrong).toEqual([]);
});

test("the guard itself: real paths pass, made-up or '>' paths fail", () => {
  expect(followPath(`Choose one in ${KEYBINDS_PATH}.`)).toEqual(["Dictation", "Keybinds"]);
  expect(followPath("Pick it in Settings › General › Microphone.")).toEqual([
    "Settings",
    "General",
    "Microphone",
  ]);
  expect(followPath("Download or select a model in Settings > Models.")).toBeNull();
  expect(followPath("Change it in Settings › Models.")).toBeNull();
  expect(followPath("Turn it off in Settings › Advanced.")).toBeNull();
  expect(followPath("Change it in Settings › Dictation › Keybinds.")).toBeNull();
  expect(followPath("Change it in Dictation › Keybindings.")).toBeNull();
});
