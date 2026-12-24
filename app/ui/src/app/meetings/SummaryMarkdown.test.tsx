import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { SummaryMarkdown } from "./SummaryMarkdown";

describe("SummaryMarkdown (t7-vf-05, the summary is model output: untrusted)", () => {
  const html = renderToStaticMarkup(
    <SummaryMarkdown
      markdown={[
        "## Budget",
        "<script>alert(1)</script><b onclick='x'>raw</b>",
        "![tracker](https://evil.example/pixel.png)",
        "[bad](javascript:alert(1)) [ok](https://example.com) [mail](mailto:a@b.c)",
      ].join("\n\n")}
    />,
  );

  it("keeps the summary's own structure", () => {
    expect(html).toContain("<h2>Budget</h2>");
  });

  it("drops raw HTML", () => {
    expect(html).not.toContain("<script");
    expect(html).not.toContain("onclick");
  });

  it("drops images, so nothing is fetched from the network", () => {
    expect(html).not.toContain("<img");
    expect(html).not.toContain("evil.example");
  });

  it("keeps only http, https and mailto links", () => {
    expect(html).not.toContain("javascript:");
    expect(html).toContain('href="https://example.com"');
    expect(html).toContain('href="mailto:a@b.c"');
    expect(html).toContain("bad");
  });
});
