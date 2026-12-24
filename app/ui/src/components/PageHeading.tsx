import type { ReactNode } from "react";
import { PenTitle } from "@/design/primitives";

/**
 * A settings page's title, in the display face, on the page's own column. Kept apart from PageTitle
 * (which reads the sidebar's labels) so a page can title itself without importing the sidebar, which
 * imports the pages (t6-19: About titles its licences sub-page).
 */
export function PageHeading({ children, fact, actions }: { children: ReactNode; fact?: ReactNode; actions?: ReactNode }) {
  return (
    <header className="flex w-full items-end justify-between gap-6 pb-4">
      <div className="min-w-0">
        <h1 className="w-title text-w-ink">
          <PenTitle shape={typeof children === "string" ? children.length : 0}>{children}</PenTitle>
        </h1>
        {/* One short live fact, only where it is true. */}
        {fact && <p className="mt-1.5 text-w-small text-w-ink-soft">{fact}</p>}
      </div>
      {actions && <div className="flex flex-none items-center gap-2">{actions}</div>}
    </header>
  );
}
