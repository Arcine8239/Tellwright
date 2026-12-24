// @vitest-environment happy-dom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { blot, InkTick, Ring, Signature, Swash } from "./index";

// Stand-in words for what a caller passes.
const SAID = "Approved";

afterEach(() => vi.unstubAllGlobals());

describe("pen marks", () => {
  it("the decorative marks are hidden from screen readers; the signature speaks", () => {
    for (const mark of [<Swash key="s" />, <Ring key="r" />, <InkTick key="t" />])
      expect(renderToStaticMarkup(mark)).toContain('aria-hidden="true"');
    const signed = renderToStaticMarkup(<Signature label={SAID} />);
    expect(signed).toContain('role="img"');
    expect(signed).toContain(`aria-label="${SAID}"`);
  });

  const press = (reduced: boolean) => {
    vi.stubGlobal("matchMedia", () => ({ matches: reduced }));
    const host = document.createElement("button");
    blot({ currentTarget: host, clientX: 20, clientY: 12 });
    return host;
  };

  it("a press leaves one blot that goes when its animation ends", () => {
    const host = press(false);
    expect(host.querySelectorAll(".w-blot")).toHaveLength(1);
    host.querySelector(".w-blot")!.dispatchEvent(new Event("animationend"));
    expect(host.children).toHaveLength(0);
  });

  it("reduced motion: no blot", () => {
    expect(press(true).children).toHaveLength(0);
  });

  it("reduced motion shows the finished marks", () => {
    const css = readFileSync(resolve(__dirname, "../pen.css"), "utf8").replace(/\r\n/g, "\n");
    const reduced = css.slice(css.indexOf("@media (prefers-reduced-motion: reduce)"));
    for (const name of [".w-swash", ".w-ring", ".w-inktick", ".w-signature"]) expect(reduced).toContain(name);
    expect(reduced).toMatch(/animation: none;/);
  });
});
