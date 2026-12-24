import React, { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { OldHistoryPlaces } from "@/bindings";
import {
  clearOldHistoryNotice,
  deleteOldHistory,
  describeOldHistory,
  formatBytes,
  hasOldHistory,
  oldHistoryBytes,
  surveyOldHistory,
} from "@/app/legacyHistory";
import { notify } from "@/stores/noticeStore";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { SettingContainer } from "../ui/SettingContainer";

const K = "settings.privacy.oldHistory";

/**
 * "Old dictation history" (vc-hunt-M19, d173): shown only while an earlier version's history.db or
 * recordings are still in Whisper's data folder, with what is there and its size. Delete works like
 * d171's: a confirm that names what goes and the space it takes, Cancel the default, then deleted for
 * good. A file that can't be deleted is named, and done is never shown while data remains.
 */
export const OldDictationHistory: React.FC<{ grouped?: boolean }> = ({ grouped = false }) => {
  const { t } = useTranslation();
  const [history, setHistory] = useState<OldHistoryPlaces | null>(null);
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    let live = true;
    surveyOldHistory().then(
      (h) => live && setHistory(h),
      () => {},
    );
    return () => {
      live = false;
    };
  }, []);

  const onOpenChange = useCallback(
    (open: boolean) => {
      if (!open && !busy) setAsking(false);
    },
    [busy],
  );

  if (!history || !hasOldHistory(history)) return null;
  const what = describeOldHistory(history, t);
  const size = formatBytes(oldHistoryBytes(history));

  const ask = () => {
    setFailed([]);
    setError(null);
    setAsking(true);
  };

  const confirm = async () => {
    setBusy(true);
    setFailed([]);
    setError(null);
    try {
      const done = await deleteOldHistory();
      setHistory(done.left);
      if (done.failed.length === 0 && !hasOldHistory(done.left)) {
        setAsking(false);
        clearOldHistoryNotice();
        notify({ title: t(`${K}.deleted`), level: "info" });
      } else {
        // Something is still there: the dialog stays open and says so; never "deleted".
        setFailed(done.failed);
        if (done.failed.length === 0) setError(t(`${K}.stillThere`));
      }
    } catch (e) {
      setError(t(`${K}.error`, { error: e instanceof Error ? e.message : String(e) }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <SettingContainer
        title={t(`${K}.label`)}
        description={t(`${K}.description`, { what, size })}
        descriptionMode="inline"
        grouped={grouped}
      >
        <Button variant="danger-ghost" size="sm" onClick={ask}>
          {t(`${K}.delete`)}
        </Button>
      </SettingContainer>
      <Dialog
        open={asking}
        title={t(`${K}.confirmTitle`)}
        onOpenChange={onOpenChange}
        closeLabel={t("common.close")}
        dismissible={!busy}
        initialFocusRef={cancelRef}
        contentFades={false}
        footer={
          <>
            <button
              ref={cancelRef}
              type="button"
              className="w-btn w-btn--secondary"
              disabled={busy}
              onClick={() => setAsking(false)}
            >
              {t(`${K}.cancel`)}
            </button>
            <Button variant="danger" disabled={busy} onClick={() => void confirm()}>
              {busy ? t(`${K}.deleting`) : t(`${K}.confirm`)}
            </Button>
          </>
        }
      >
        <p className="text-sm text-text">{t(`${K}.confirmBody`, { what, size })}</p>
        {(failed.length > 0 || error) && (
          <div role="alert" className="mt-3 text-sm text-w-danger">
            {failed.length > 0 && (
              <>
                <p>{t(`${K}.failed`)}</p>
                <ul className="mt-1 list-disc ps-5 select-text break-all">
                  {failed.map((f) => (
                    <li key={f}>{f}</li>
                  ))}
                </ul>
              </>
            )}
            {error && <p>{error}</p>}
          </div>
        )}
      </Dialog>
    </>
  );
};
