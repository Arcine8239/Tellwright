import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { commands } from "@/bindings";
import { isolate } from "@/overlay/callPrompt";

const FEATURE = { speech: "meeting_speech", summary: "meeting_summary" } as const;

interface RunsOnValue {
  local: boolean;
  name: string;
}
// Contract v1 (2-AI-CHOICE.md). Read loosely until the generated bindings carry it.
type Config = { features: { feature: string; runs_on: RunsOnValue }[] };
// Async, so a build without the command answers like a failed read.
const getAiConfig = async () =>
  (commands as unknown as { getAiConfig?: () => Promise<{ status: "ok"; data: Config } | { status: "error" }> }).getAiConfig?.();

/** Where the next run of this work happens, as the core says it. It says nothing when that can't be
 *  read: never "On this PC" by default. */
export const RunsOn = ({ feature, className = "w-hint" }: { feature: keyof typeof FEATURE; className?: string }) => {
  const { t } = useTranslation();
  const [where, setWhere] = useState<RunsOnValue | null>(null);
  useEffect(() => {
    let gone = false;
    let asked = 0;
    const read = async () => {
      const n = ++asked;
      const result = await getAiConfig().catch(() => undefined);
      // An older read never overwrites a newer one.
      if (gone || n !== asked) return;
      const found = result?.status === "ok" ? result.data.features.find((f) => f.feature === FEATURE[feature]) : undefined;
      setWhere(found?.runs_on ?? null);
    };
    void read();
    const off = listen("ai-config-changed", () => void read()).catch(() => () => {});
    return () => {
      gone = true;
      void off.then((stop) => stop());
    };
  }, [feature]);
  if (!where) return null;
  return (
    <span className={className} data-testid={`runs-on-${feature}`}>
      {t(`meetings.runsOn.${feature}`, { where: where.local ? t("meetings.runsOn.thisPc") : where.name })}
    </span>
  );
};

/** Where a stored transcript or summary was made, as the core saved it then (null: this PC). */
export const RanOn = ({ what, where }: { what: "transcript" | "summary"; where: string | null | undefined }) => {
  const { t } = useTranslation();
  return (
    <p className="w-hint" data-testid={`ran-on-${what}`}>
      {where ? t(`meetings.ranOn.${what}`, { where: isolate(where) }) : t(`meetings.ranOn.${what}Here`)}
    </p>
  );
};
