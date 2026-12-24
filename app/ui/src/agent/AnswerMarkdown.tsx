import type { ReactNode } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import { shown } from "./text";

/**
 * The agent's answer, in markdown (#11 live test F7). It is written by a model from web pages, so it is
 * untrusted: a safe subset only (bold, italic, lists, code, quotes). No raw HTML (skipped), no images
 * (nothing is fetched), no headings (their words stay, as text). A link is its words, then its address
 * when that differs, as plain text: nothing in an answer opens anything.
 */
const BLOCK = ["p", "br", "strong", "em", "ul", "ol", "li", "code", "pre", "blockquote", "a"];
const INLINE = ["p", "strong", "em", "code", "a"];

const text = (n: ReactNode): string =>
  typeof n === "string" || typeof n === "number" ? String(n) : Array.isArray(n) ? n.map(text).join("") : "";

const link: Components["a"] = ({ children, href }) => {
  const words = text(children);
  return (
    <>
      {children}
      {href && href !== words ? ` (${href})` : null}
    </>
  );
};

export function AnswerMarkdown({ text: md, inline = false }: { text: string; inline?: boolean }) {
  // vc-dfp-L3: hidden and direction controls go first, so a link's words can't lie about it.
  return (
    <ReactMarkdown
      allowedElements={inline ? INLINE : BLOCK}
      unwrapDisallowed
      skipHtml
      components={inline ? { a: link, p: ({ children }) => <>{children}</> } : { a: link }}
    >
      {shown(md)}
    </ReactMarkdown>
  );
}
