import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Line } from "@/design/line/Line";
import { clock } from "./model";
import { useMicLevels } from "./useMicLevels";

/** The running meeting on a yellow surface: its time, big, over the ink line. */
export const LiveNow = ({ id, since }: { id: number; since: string }) => {
  const { t } = useTranslation();
  const [now, setNow] = useState(() => Date.now());
  // A hidden window runs no timer (the look's cost rule); the time is right again when it's seen.
  useEffect(() => {
    let timer: ReturnType<typeof setInterval> | undefined;
    const run = () => {
      clearInterval(timer);
      if (document.visibilityState === "hidden") return;
      setNow(Date.now());
      timer = setInterval(() => setNow(Date.now()), 1000);
    };
    run();
    document.addEventListener("visibilitychange", run);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", run);
    };
  }, []);
  const levels = useMicLevels(id);
  const ms = now - Date.parse(since);
  return (
    <div className="meeting-now">
      {Number.isFinite(ms) && (
        <p className="meeting-now__clock" data-testid="meeting-clock">
          <span className="sr-only">{t("meetings.notepad.elapsed")} </span>
          {clock(Math.max(0, ms))}
        </p>
      )}
      <Line state={levels.length ? "listening" : "idle"} values={levels.length ? levels : undefined} height={32} label="" />
    </div>
  );
};
