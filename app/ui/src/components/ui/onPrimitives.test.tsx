/* eslint-disable i18next/no-literal-string -- test fixtures, never shown to users */
// Cross-screen C (CoS): Settings' Button and Input are the app's button and field. The legacy
// components keep their props (every caller follows), but render the design primitives' .w-btn and
// .w-input, so a Settings button is the same height, shape and colours as one on Dictation or Meetings.
import { renderToStaticMarkup as html } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Button } from "./Button";
import { Input } from "./Input";

const classes = (markup: string) => (markup.match(/class="([^"]*)"/)?.[1] ?? "").split(/\s+/);

describe("Settings' Button is the shared .w-btn", () => {
  it.each([
    ["primary", "w-btn--primary"],
    ["secondary", "w-btn--secondary"],
    ["outline", "w-btn--secondary"],
    ["primary-soft", "w-btn--secondary"],
    ["warning", "w-btn--secondary"],
    ["ghost", "w-btn--ghost"],
    ["danger", "w-btn--danger"],
    ["danger-ghost", "w-btn--ghost"],
  ] as const)("%s renders as %s", (variant, shared) => {
    const c = classes(html(<Button variant={variant}>Go</Button>));
    expect(c).toContain("w-btn");
    expect(c).toContain(shared);
    // None of the legacy look is left to fight the primitive.
    expect(c.filter((k) => /^(rounded|font-|px-|py-|bg-|border-|text-(xs|sm|base))/.test(k))).toEqual([]);
  });

  it("sizes map onto the primitive's: sm is small, md is the default, lg is large", () => {
    expect(classes(html(<Button size="sm">Go</Button>))).toContain("w-btn--sm");
    expect(classes(html(<Button>Go</Button>)).filter((k) => /^w-btn--(sm|lg)$/.test(k))).toEqual([]);
    expect(classes(html(<Button size="lg">Go</Button>))).toContain("w-btn--lg");
  });

  it("a danger-ghost button keeps its red words; a caller's own classes still apply", () => {
    expect(classes(html(<Button variant="danger-ghost">Remove</Button>))).toContain("text-w-danger");
    expect(classes(html(<Button className="w-full">Go</Button>))).toContain("w-full");
  });
});

describe("Settings' Input is the shared .w-input", () => {
  it("renders .w-input with none of the legacy bold, washed look", () => {
    const c = classes(html(<Input />));
    expect(c).toContain("w-input");
    expect(c.filter((k) => /^(font-semibold|bg-wash|rounded|px-|py-|text-sm)/.test(k))).toEqual([]);
  });

  it("compact is the small field; a caller's own classes still apply", () => {
    expect(classes(html(<Input variant="compact" />))).toContain("w-input--sm");
    expect(classes(html(<Input className="w-24" />))).toContain("w-24");
  });
});
