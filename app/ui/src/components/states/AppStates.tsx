import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { AlertTriangle } from "lucide-react";
import { Button, EmptyState, Spinner } from "@/design/primitives";

/** Waits this long before showing anything, so a quick start never flashes a spinner. */
export const LOADING_DELAY_MS = 300;
/** After this long, say the start is slow and offer Try again, rather than spin forever (t9-vf-22). */
export const LOADING_SLOW_MS = 10_000;

/**
 * The window while Whisper reads its settings at start. Blank for the first 300 ms, then the
 * brand and a spinner, so a slow start never looks like a broken, empty window.
 */
export function AppLoading({
  delayMs = LOADING_DELAY_MS,
  slowMs = LOADING_SLOW_MS,
  onRetry,
}: {
  delayMs?: number;
  slowMs?: number;
  onRetry?: () => void;
}) {
  const { t } = useTranslation();
  const [shown, setShown] = useState(delayMs <= 0);
  const [slow, setSlow] = useState(slowMs <= 0);
  useEffect(() => {
    if (shown) return;
    const id = setTimeout(() => setShown(true), delayMs);
    return () => clearTimeout(id);
  }, [delayMs, shown]);
  useEffect(() => {
    if (slow) return;
    const id = setTimeout(() => setSlow(true), slowMs);
    return () => clearTimeout(id);
  }, [slowMs, slow]);
  return (
    <div
      data-w-root=""
      className="h-screen grid place-items-center bg-w-ground text-w-ink-soft"
      aria-busy="true"
    >
      {shown && (
        <div className="flex flex-col items-center gap-3 text-w-small" role="status">
          {/* The words say it; the spinner is not read as well. */}
          <span aria-hidden="true">
            <Spinner label={t("states.app.loading")} />
          </span>
          <span>{slow ? t("states.app.slow") : t("states.app.loading")}</span>
          {slow && onRetry && (
            <Button
              variant="secondary"
              onClick={() => {
                setSlow(false);
                onRetry();
              }}
            >
              {t("states.crash.retry")}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * What a part of the app shows when it crashed while drawing. The rest of Whisper keeps
 * working; "Try again" redraws just this part.
 */
export function ErrorPanel({ onRetry, extra }: { onRetry: () => void; extra?: ReactNode }) {
  const { t } = useTranslation();
  return (
    <div data-w-root="" role="alert" className="w-full grid place-items-center p-8">
      <EmptyState
        mark={<AlertTriangle size={20} strokeWidth={1.75} />}
        title={t("states.crash.title")}
        body={t("states.crash.body")}
        action={
          <div className="flex flex-wrap justify-center gap-2">
            <Button variant="primary" onClick={onRetry}>
              {t("states.crash.retry")}
            </Button>
            {extra}
          </div>
        }
      />
    </div>
  );
}
