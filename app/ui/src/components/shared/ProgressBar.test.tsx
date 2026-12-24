// t-cl-lint-fix, then DP-APPLY (t9-vf-94): the strings come from the en translation (progress.*) and
// the wordmark is the brand mark plus the name; these pin what renders.
import { renderToStaticMarkup as html } from "react-dom/server";
import { beforeAll, describe, expect, it } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import ProgressBar from "./ProgressBar";
import TextLogo from "../icons/TextLogo";
import BrandMark from "../icons/BrandMark";

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

const text = (markup: string) => markup.replace(/<[^>]+>/g, "");

describe("TextLogo", () => {
  it("reads Tellwright beside the brand mark, keeping the caller's classes", () => {
    const out = html(<TextLogo className="m-4" />);
    expect(text(out)).toBe("Tellwright");
    expect(out).toContain("m-4");
    // t9-vf-95: the same mark as first run's rail, from the one component.
    expect(out).toContain(html(<BrandMark />));
    expect(html(<BrandMark />)).toMatch(
      /^<svg class="[^"]*text-w-ink[^"]*"[^>]*aria-hidden="true"/,
    );
  });
});

describe("ProgressBar", () => {
  it("one download without a speed says Downloading…", () => {
    const out = html(
      <ProgressBar progress={[{ id: "a", percentage: 40 }]} showSpeed />,
    );
    expect(text(out)).toBe("Downloading…");
  });
  it("one download with a speed shows MB/s", () => {
    const out = html(
      <ProgressBar
        progress={[{ id: "a", percentage: 40, speed: 2.5 }]}
        showSpeed
      />,
    );
    expect(text(out)).toBe("2.5MB/s");
  });
  it("several downloads say '<n> downloading…'", () => {
    const two = [
      { id: "a", percentage: 10 },
      { id: "b", percentage: 90 },
    ];
    expect(text(html(<ProgressBar progress={two} />))).toBe("2 downloading…");
    expect(
      text(
        html(<ProgressBar progress={[...two, { id: "c", percentage: 0 }]} />),
      ),
    ).toBe("3 downloading…");
  });
  it("no downloads still renders nothing", () => {
    expect(html(<ProgressBar progress={[]} />)).toBe("");
  });
});
