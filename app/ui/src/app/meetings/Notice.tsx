import type { ReactNode } from "react";
import { AlertCircle, CheckCircle2, TriangleAlert } from "lucide-react";

type Tone = "danger" | "warning" | "success";

// Full class strings, so Tailwind sees each one.
const TONE: Record<Tone, string> = {
  danger: "bg-w-danger-tint text-w-danger-ink",
  warning: "bg-w-amber-tint text-w-amber-ink",
  success: "bg-w-foam-tint text-w-foam-ink",
};
const ICON = { danger: AlertCircle, warning: TriangleAlert, success: CheckCircle2 };

/** A one-line message in the page flow: what happened, and the one thing to do about it. */
export const Notice = ({ tone, children, action }: { tone: Tone; children: ReactNode; action?: ReactNode }) => {
  const Icon = ICON[tone];
  return (
    <div
      role={tone === "danger" ? "alert" : "status"}
      className={`w-settle-in flex items-center gap-2.5 rounded-w-md px-3 py-2 text-w-small ${TONE[tone]}`}
    >
      <Icon aria-hidden className="h-4 w-4 shrink-0" />
      <p className="min-w-0 flex-1">{children}</p>
      {action}
    </div>
  );
};
