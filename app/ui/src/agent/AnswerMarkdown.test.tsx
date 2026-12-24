// #11 live test F7 (orchestrator, CoS): the agent's answer showed raw markdown ("**Archie
// MacLaren**"). It renders a safe subset: bold, italic, lists, code. No raw HTML, no images, no
// headings; a link is its words (and its address), never something to click in the app.
import { renderToStaticMarkup as html } from "react-dom/server";
import { describe, expect, test } from "vitest";
import { AnswerMarkdown } from "./AnswerMarkdown";

describe("AnswerMarkdown", () => {
  test("bold, italic, lists and code render", () => {
    const out = html(<AnswerMarkdown text={"The winner is **Archie MacLaren**, *a Lancashire* batter.\n\n- one\n- two\n\nRun `npm test`."} />);
    expect(out).toContain("<strong>Archie MacLaren</strong>");
    expect(out).toContain("<em>a Lancashire</em>");
    expect(out).toContain("<li>one</li>");
    expect(out).toContain("<code>npm test</code>");
    expect(out).not.toContain("**");
  });

  test("raw HTML, images and headings don't render as such", () => {
    const out = html(<AnswerMarkdown text={'<img src=x onerror=alert(1)><b>hi</b>\n\n# Big\n\n![alt](https://evil.example/x.png)'} />);
    expect(out).not.toMatch(/<img|<b>|<h1|onerror/);
    expect(out).toContain("Big");
  });

  test("a link is its words and its address, never a link to click", () => {
    const out = html(<AnswerMarkdown text={"See [the timetable](https://transit.example.com/x) or https://example.com"} />);
    expect(out).not.toContain("<a");
    expect(out).toContain("the timetable (https://transit.example.com/x)");
  });

  test("inline: one line, bold and code kept, no paragraphs or lists", () => {
    const out = html(<AnswerMarkdown inline text={"Found **3** buses at `7:05`"} />);
    expect(out).toContain("<strong>3</strong>");
    expect(out).toContain("<code>7:05</code>");
    expect(out).not.toMatch(/<p|<ul|<li/);
  });
});

// vc-dfp-L3 (VC's probe): a right-to-left override in a link's words made "moc.knab" read "bank.com"
// beside its honest address. Hidden and direction controls are removed before the answer renders,
// so a link's words can't visually lie about where it goes.
describe("AnswerMarkdown: no hidden or direction controls survive", () => {
  test("VC's probe: the override is gone from the words; the address stays as it is", () => {
    const out = html(<AnswerMarkdown text={"Pay at [\u202Emoc.knab](https://evil.example) today"} />);
    expect(out).not.toMatch(/[\u202E\u202A-\u202D\u2066-\u2069\u200B]/u);
    expect(out).toContain("moc.knab (https://evil.example)");
  });

  test("inline too, and in the address as well as the words", () => {
    const out = html(<AnswerMarkdown inline text={"See [x](https://\u202Eevil.example) **b\u200Bold**"} />);
    expect(out).not.toMatch(/[\u202E\u200B]/u);
    expect(out).toContain("x (https://evil.example)");
  });
});
