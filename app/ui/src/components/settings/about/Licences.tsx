import React, { useEffect, useRef } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import { useTranslation } from "react-i18next";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ArrowLeft } from "lucide-react";
// The installed notices (app/core/THIRD-PARTY-NOTICES.md), bundled into the app as text (decision t9-vf-40,
// t6-vf-213): every credit, copyright line and licence text Whisper carries, shown exactly as the file has
// it, so nothing here can drift from what the installer ships.
import notices from "virtual:third-party-notices";
import { Button } from "@/design/primitives";

export { notices as LICENCE_NOTICES };

const open = (href?: string) => {
  if (href && /^https?:\/\//i.test(href)) void openUrl(href).catch(console.error);
};

// Every element is kept (licence text must be complete); each is styled on the Sea Glass tokens.
// Headings keep their level under the page's h1 (t6-vf-214): the notices' sections are h2, projects h3.
// The file's own h1 isn't bundled (notices-plugin.ts); one would still sit at h2.
const components: Components = {
  h1: ({ children }) => <h2 className="mt-6 text-w-lead font-semibold text-w-ink text-balance">{children}</h2>,
  h2: ({ children }) => <h2 className="mt-6 text-w-lead font-semibold text-w-ink text-balance">{children}</h2>,
  h3: ({ children }) => <h3 className="mt-5 text-w-body font-semibold text-w-ink">{children}</h3>,
  h4: ({ children }) => <h4 className="mt-4 text-w-small font-semibold text-w-ink">{children}</h4>,
  h5: ({ children }) => <h5 className="mt-3 text-w-small font-semibold text-w-ink-soft">{children}</h5>,
  h6: ({ children }) => <h6 className="mt-3 text-w-small font-semibold text-w-ink-soft">{children}</h6>,
  p: ({ children }) => <p className="mt-2 text-w-small leading-[var(--w-leading-body)] text-w-ink-soft">{children}</p>,
  ul: ({ children }) => <ul className="mt-2 list-disc ps-5 text-w-small text-w-ink-soft space-y-1">{children}</ul>,
  ol: ({ children }) => <ol className="mt-2 list-decimal ps-5 text-w-small text-w-ink-soft space-y-1">{children}</ol>,
  code: ({ children }) => <code className="font-w-mono text-w-label text-w-ink">{children}</code>,
  pre: ({ children }) => (
    <pre className="mt-2 overflow-x-auto whitespace-pre-wrap rounded-w-md bg-w-sunken p-3 font-w-mono text-[12px] text-w-ink-soft">{children}</pre>
  ),
  hr: () => <hr className="my-5 border-w-edge" />,
  a: ({ href, children }) => (
    <a
      href={href}
      onClick={(e) => {
        e.preventDefault();
        open(href);
      }}
    >
      {children}
    </a>
  ),
};

/** The in-app "Open-source licences" page, reached from About. */
export const Licences: React.FC<{ onBack: () => void }> = ({ onBack }) => {
  const { t } = useTranslation();
  const back = useRef<HTMLButtonElement>(null);
  useEffect(() => back.current?.focus(), []);
  return (
    <div className="w-full flex flex-col gap-3">
      <div>
        <Button ref={back} variant="ghost" size="sm" onClick={onBack} icon={<ArrowLeft size={16} strokeWidth={1.75} />}>
          {t("settings.about.licences.back")}
        </Button>
      </div>
      <article
        aria-label={t("settings.about.licences.title")}
        className="border-t border-w-edge px-1 py-5 select-text"
      >
        <p className="text-w-small leading-[var(--w-leading-body)] text-w-ink-soft text-pretty">
          {t("settings.about.licences.intro")}
        </p>
        <ReactMarkdown skipHtml components={components}>
          {notices}
        </ReactMarkdown>
      </article>
    </div>
  );
};
