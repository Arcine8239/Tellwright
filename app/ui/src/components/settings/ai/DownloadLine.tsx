// The model download as one small line, in setup's rail and at the top of the app, there only while
// something is being fetched or has stopped. It also says, once, that the writing models have arrived.
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Progress } from "@/design/primitives";
import { useNoticeStore } from "@/stores/noticeStore";
import { downloadApi, type ModelsDownload } from "./download";
import { size } from "./DownloadModels";
import "./aiModels.css";

/** Which sentence a report is. */
const words = (d: ModelsDownload) => {
  if (d.state === "paused" || d.state === "failed") return d.state;
  if (d.state !== "running") return "checking";
  if (d.set === "agent") return "runningAgent";
  return d.set === "full" && d.speech_ready ? "speechReady" : "running";
};

export function DownloadLine({ onOpen }: { onOpen: () => void }) {
  const { t } = useTranslation();
  const [now, setNow] = useState<ModelsDownload>();
  /** The writing models were on their way: their arrival is news. */
  const coming = useRef(false);

  useEffect(() => {
    let live = true;
    let reported = false;
    const take = (d: ModelsDownload) => {
      coming.current = d.set === "full" && d.state !== "done";
      setNow(d);
    };
    const off = downloadApi
      .onChanged((d) => {
        reported = true;
        if (coming.current && d.set === "full" && d.state === "done") {
          useNoticeStore.getState().notify({
            title: t("aiModels.downloadLine.readyTitle"),
            detail: t("aiModels.downloadLine.readyDetail"),
            level: "info",
            key: "writing-models-ready",
          });
        }
        take(d);
      })
      .catch(() => undefined);
    // A download already going before this was drawn: every set's plan carries the last report.
    void downloadApi
      .plan("speech")
      .then((p) => {
        if (live && !reported && p?.download) take(p.download);
      })
      .catch(() => {});
    return () => {
      live = false;
      void off.then((f) => f?.());
    };
    // Read once, when the line is first drawn.
  }, []);

  if (!now || now.set === null || now.state === "idle" || now.state === "done") return null;
  return (
    <div className="dl-line">
      <button type="button" className="ai-link" onClick={onOpen}>
        {t(`aiModels.downloadLine.${words(now)}`, { done: size(now.done_bytes), total: size(now.total_bytes) })}
      </button>
      <Progress
        value={now.total_bytes > 0 ? (now.done_bytes / now.total_bytes) * 100 : 0}
        label={t("aiModels.download.bar")}
      />
    </div>
  );
}
