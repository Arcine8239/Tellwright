/* eslint-disable i18next/no-literal-string -- test fixtures, never shown to users */
// DP-APPLY round 2: the licences page carries the bundled notices (t9-vf-40, 43), and anything drawn on
// tide uses --w-on-tide, which the design tokens hold to 4.5:1 in both themes (t9-vf-41).
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { renderToStaticMarkup as html } from "react-dom/server";
import { beforeAll, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}) }));

import { Licences, LICENCE_NOTICES } from "./settings/about/Licences";
import { Button } from "./ui/Button";
import { Radio } from "./ui/Radio";
import { Switch } from "./ui/Switch";

beforeAll(async () => {
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});

describe("Open-source licences page", () => {
  // The filter itself is unit-tested beside the plugin (notices-plugin.test.ts).
  // t9-vf-72 / 73: third-party notices only; no room tooling, no repo bookkeeping, no tables.
  it("bundles the credits, copyrights and licence texts, and none of the repo-internal parts", () => {
    // t6-vf-213: the installed notices (app/core), which name the speech runtime that ships;
    // d149 removed the old engine, so it is not named.
    expect(LICENCE_NOTICES).toContain("### sherpa-onnx (");
    expect(LICENCE_NOTICES).not.toMatch(/transcribe\.cpp/i);
    // What 1.1 newly ships is named too.
    expect(LICENCE_NOTICES).toContain("### llama.cpp (");
    expect(LICENCE_NOTICES).toContain("The ggml authors");
    expect(LICENCE_NOTICES).toContain("**Node.js** (`agent\\node.exe`)");
    expect(LICENCE_NOTICES).toContain("Permission is hereby granted");
    expect(LICENCE_NOTICES).toContain("SIL Open Font License");
    expect(LICENCE_NOTICES).toContain("### Inter (");
    expect(LICENCE_NOTICES).toContain("### Newsreader (");
    expect(LICENCE_NOTICES).not.toContain("Mona Sans");
    expect(LICENCE_NOTICES).toContain("Geist Mono");
    expect(LICENCE_NOTICES).not.toContain("Skill folder");
    expect(LICENCE_NOTICES).not.toMatch(/Keep and strip lists/i);
    expect(LICENCE_NOTICES).not.toMatch(/^#+\s+Ignored tests/im);
    expect(LICENCE_NOTICES).not.toMatch(/^\|/m);
  });
  // Decision 78 (f): the code Whisper grew from is named here, with its copyright line and MIT
  // licence; attribution only, on this page and nowhere else.
  it("credits Handy by name, with its copyright line and MIT licence", () => {
    expect(LICENCE_NOTICES).toContain("Built on Handy, an open-source dictation app by CJ Pais");
    expect(LICENCE_NOTICES).toMatch(/Built on Handy[\s\S]*Copyright \(c\) 2025 CJ Pais[\s\S]*Permission is hereby granted/);
    const out = html(<Licences onBack={() => {}} />);
    expect(out).toContain("Built on Handy, an open-source dictation app by CJ Pais");
  });
  it("renders the notices, including the MIT text, with a way back", () => {
    const out = html(<Licences onBack={() => {}} />);
    expect(out).toContain("sherpa-onnx");
    expect(out).toContain("Permission is hereby granted");
    expect(out).toContain("Back to About");
  });
  // t6-vf-214: under the page's h1, the notices' sections are h2 and their projects h3; no level is skipped.
  it("keeps the heading order: h2 sections, h3 projects, no skipped level", () => {
    const out = html(<Licences onBack={() => {}} />);
    const levels = [...out.matchAll(/<h([1-6])\b/g)].map((m) => Number(m[1]));
    expect(levels[0]).toBe(2);
    expect(levels).not.toContain(1);
    for (let i = 1; i < levels.length; i++) expect(levels[i]).toBeLessThanOrEqual(levels[i - 1] + 1);
    expect(out).toMatch(/<h2[^>]*>Software<\/h2>/);
    expect(out).toMatch(/<h3[^>]*>sherpa-onnx \(/);
  });
  // t6-vf-220: the intro claims only what's true of every entry. Not all of it is open source (the VC++
  // runtime isn't), and not every entry carries a copyright line (sherpa-onnx, Noto Sans CJK).
  it("opens with one true sentence about what's listed, and where the same notices are", () => {
    const out = html(<Licences onBack={() => {}} />);
    const intro = /<article[^>]*>\s*<p[^>]*>([^<]*)<\/p>/.exec(out)?.[1];
    expect(intro).toBe(
      "Tellwright includes the software and fonts below, with the licence terms each is distributed under. " +
        "The same notices come with Tellwright, in THIRD-PARTY-NOTICES.md in the folder where it&#x27;s installed.",
    );
    expect(intro).not.toMatch(/open-source|copyright notice|in full/i);
  });
  // The project branding check (scripts/checks) guards upstream names; About just points at the page.
  it("About offers the licences page", () => {
    const about = JSON.stringify((en as { settings: { about: unknown } }).settings.about);
    expect(about).toContain("Open-source licences");
    expect(about).toContain("View licences");
    // t6-vf-222: the row that opens the page claims no more than the page's intro (t6-vf-220) does.
    const row = (en as { settings: { about: { licences: { description: string } } } }).settings.about.licences.description;
    expect(row).toBe("Software and fonts included in Tellwright, and the licence terms for each.");
    expect(row).not.toMatch(/open-source|copyright|built on/i);
  });
});

describe("marks on tide use --w-on-tide, never white", () => {
  it("primary button", () => {
    // Cross-screen C: Settings' Button is the primitive .w-btn; its primary (tide, --w-on-tide words)
    // is the primitive's, so the legacy tide classes are gone with it.
    const out = html(<Button variant="primary">Save</Button>);
    expect(out).toContain("w-btn--primary");
    expect(out).not.toContain("text-white");
  });
  it("radio check", () => {
    expect(html(<Radio checked />)).toContain("text-w-on-tide");
  });
  // t9-vf-70: the knob is on-tide on an edge-strong track (off) and a tide track (on), as the
  // design primitive; tokens.test.ts holds each pair to 3:1 in both themes.
  it("switch: on-tide knob, edge-strong track off, tide track on; no white or surface knob", () => {
    const sw = html(<Switch checked={false} onChange={() => {}} />);
    expect(sw).toContain("after:bg-w-on-tide");
    expect(sw).toContain("bg-w-edge-strong");
    expect(sw).toContain("peer-checked:bg-w-tide");
    expect(sw).not.toMatch(/bg-white|border-white|after:bg-w-surface|bg-line\b/);
  });
});

// t9-vf-96, vf-100: first run's demo pill sits above the box (as the overlay does over a field). Its
// 44 px plus the glass's 1 px border end clear of the box's focus ring, which starts above the box.
describe("first run matches the shell", () => {
  const read = (p: string) => readFileSync(resolve(__dirname, p), "utf8");
  it("the demo pill clears the box", () => {
    const css = read("firstrun/firstrun.css");
    const px = (rule: RegExp, from = css) => Number(rule.exec(from)?.[1]);
    const centre = px(/\.fr-pill-spot \{[^}]*?\btop: (\d+)px/);
    const height = px(/\.fr-pill \{[^}]*?\bheight: (\d+)px/);
    const border = px(/\.w-glass \{[^}]*?\bborder: (\d+)px/, read("../design/primitives.css"));
    const pad = px(/\.fr-desk \{[^}]*?\bpadding: (\d+)px/);
    const ring =
      px(/\.fr-practice:focus-visible \{ outline: (\d+)px/) + px(/\.fr-practice:focus-visible \{[^}]*?outline-offset: (\d+)px/);
    // 4 px clear, so the pill's shadow doesn't fall on the ring or the first line either.
    expect(centre + height / 2 + border).toBeLessThanOrEqual(pad - ring - 4);
  });
});
