// The download line shows in the top bar: with or without it, a page starts at the same height.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const css = readFileSync(join(__dirname, "shell.css"), "utf8");

describe("The top bar's row", () => {
  it("is one fixed height that the page's top gives back", () => {
    expect(css).toMatch(/\.shell-notices \{[^}]*min-height: 48px;/);
    expect(css).toMatch(/\.shell-notices:not\(:empty\) \+ \.shell-scroll > div \{\s*padding-top: calc\(var\(--w-page-top\) - 48px\);/);
    expect(css).toMatch(/\.shell-notices \.dl-line \{\s*margin-top: 0;/);
  });
});
