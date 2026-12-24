/* eslint-disable i18next/no-literal-string -- test fixtures, never shown to users */
import { renderToStaticMarkup as html } from "react-dom/server";
import { beforeAll, describe, expect, it } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import { AppLoading, ErrorPanel } from "./AppStates";
import { ErrorBoundary } from "../ErrorBoundary";

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

describe("AppLoading", () => {
  it("shows nothing on its first frame, so a quick start never flashes", () => {
    const out = html(<AppLoading />);
    expect(out).toContain('aria-busy="true"');
    expect(out).not.toContain("Starting Tellwright");
  });
  it("a slow start says so and offers Try again instead of spinning forever (t9-vf-22)", () => {
    const out = html(<AppLoading delayMs={0} slowMs={0} onRetry={() => {}} />);
    expect(out).toContain("Tellwright is taking longer than usual to start.");
    expect(out).toContain("Try again");
    // The spinner beside the words is hidden, so they're read once.
    expect(out).toMatch(/<span aria-hidden="true"><span[^>]*w-spinner/);
  });
  it("names what is happening once shown", () => {
    const out = html(<AppLoading delayMs={0} />);
    expect(out).toContain("Starting Tellwright…");
    expect(out).toContain("w-spinner");
  });
});

describe("ErrorPanel", () => {
  it("says what broke, that the rest works, and offers Try again", () => {
    const out = html(<ErrorPanel onRetry={() => {}} />);
    expect(out).toContain('role="alert"');
    expect(out).toContain("This page stopped working");
    expect(out).toContain("dictation still works");
    expect(out).toContain("Try again");
  });
});

describe("ErrorBoundary", () => {
  const crashed = (fallback?: "none" | "panel") => {
    const b = new ErrorBoundary({ context: "test", fallback, children: "child" });
    b.state = ErrorBoundary.getDerivedStateFromError();
    return b.render();
  };
  it("keeps the old quiet behaviour by default", () => {
    expect(crashed()).toBeNull();
  });
  it("shows the error panel when asked", () => {
    const out = html(<>{crashed("panel")}</>);
    expect(out).toContain("This page stopped working");
  });
  it("draws its children while nothing has failed", () => {
    expect(html(<ErrorBoundary context="test" fallback="panel">ok</ErrorBoundary>)).toBe("ok");
  });
});
