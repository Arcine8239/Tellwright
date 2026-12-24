import { useTranslation } from "react-i18next";
import { Button, Spinner } from "@/design/primitives";
import type { Load } from "./useLoad";

/** The loading and error states every dictation settings page shares. */
export function LoadState<T>({ load, onRetry }: { load: Load<T>; onRetry: () => void }) {
  const { t } = useTranslation();
  if (load.state === "loading") {
    return (
      <p className="ds-inline ds-pad ds-status">
        <Spinner label={t("dictationSettings.loading")} />
        <span aria-hidden="true">{t("dictationSettings.loading")}</span>
      </p>
    );
  }
  if (load.state === "error") {
    return (
      <div className="ds-inline ds-pad" role="alert">
        <p className="ds-error">{t("dictationSettings.loadFailed", { error: load.error })}</p>
        <Button size="sm" onClick={onRetry}>
          {t("dictationSettings.retry")}
        </Button>
      </div>
    );
  }
  return null;
}
