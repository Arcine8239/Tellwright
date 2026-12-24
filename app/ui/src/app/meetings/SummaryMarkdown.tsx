import ReactMarkdown, { type Components } from "react-markdown";
import { openUrl } from "@tauri-apps/plugin-opener";

// The summary is written by a model from what people said, so it is treated as untrusted: no raw
// HTML, no images (nothing is fetched from the network), and links open in the user's browser only
// for http, https and mailto, never inside the app's webview.
const ALLOWED = ["a", "blockquote", "br", "code", "em", "h1", "h2", "h3", "h4", "hr", "li", "ol", "p", "pre", "strong", "ul"];

export const isSafeUrl = (url: string) => {
  try {
    return ["http:", "https:", "mailto:"].includes(new URL(url).protocol);
  } catch {
    return false;
  }
};

const components: Components = {
  a: ({ children, href }) =>
    href && isSafeUrl(href) ? (
      <a
        href={href}
        rel="noreferrer"
        onClick={(e) => {
          e.preventDefault();
          openUrl(href).catch(() => {});
        }}
      >
        {children}
      </a>
    ) : (
      <>{children}</>
    ),
};

export const SummaryMarkdown = ({ markdown }: { markdown: string }) => (
  <ReactMarkdown allowedElements={ALLOWED} unwrapDisallowed skipHtml components={components}>
    {markdown}
  </ReactMarkdown>
);
