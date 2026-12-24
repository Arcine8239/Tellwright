import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

/** An empty list that says what will appear there and how. */
export function Empty({ title, body, note, children }: { title: string; body: string; note?: string; children?: ReactNode }) {
  return (
    <div className="w-empty">
      {/* One line of pen drawing, drawn once. */}
      <svg className="agent-pen" viewBox="0 0 160 32" aria-hidden="true">
        <path d="M6 22c14-18 26-16 24-4s14 10 26-2 22-10 18 2 16 10 30-4 24-8 20 2 14 6 30-6" />
      </svg>
      <p className="w-empty__title">{title}</p>
      <p className="w-empty__body">{body}</p>
      {note && <p className="w-empty__body">{note}</p>}
      {children}
    </div>
  );
}

/** A list that failed to load: what failed, the reason, how to fix it, and a retry. */
export function LoadError({ title, error, onRetry }: { title: string; error: string; onRetry: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="w-empty" role="alert">
      <p className="w-empty__title">{title}</p>
      <p className="w-empty__body">{t("agent.load.fix", { error })}</p>
      <button type="button" className="w-btn w-btn--secondary" onClick={onRetry}>
        {t("agent.load.retry")}
      </button>
    </div>
  );
}

/** Placeholder rows while a list loads. */
export function Skeleton() {
  return (
    <div className="agent-skeleton" aria-busy>
      <span />
      <span />
      <span />
    </div>
  );
}
