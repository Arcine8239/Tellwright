import React from "react";
interface SettingContainerProps {
  title: string;
  description: string;
  children: React.ReactNode;
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
  layout?: "horizontal" | "stacked";
  disabled?: boolean;
  tooltipPosition?: "top" | "bottom";
  /** Horizontal only: the control takes the row's free width, for content that fits itself to it. */
  grow?: boolean;
  /** The id the visible help line carries, so the control can point at it (aria-describedby). */
  descriptionId?: string;
}

// Every row says what it does under its label (5-DAYLIGHT: no info icon to hover). `descriptionMode`
// and `tooltipPosition` are still accepted from callers and change nothing.
export const SettingContainer: React.FC<SettingContainerProps> = ({
  title,
  description,
  children,
  grouped = false,
  layout = "horizontal",
  disabled = false,
  grow = false,
  descriptionId,
}) => {
  // Rows line up with their heading; a row on its own carries its own hairline, never a card.
  const containerClasses = grouped ? "px-1 py-3" : "px-1 py-3 border-b border-w-edge";
  const words = (
    <>
      <h3 className={`text-w-body font-semibold text-w-ink ${disabled ? "opacity-50" : ""}`}>{title}</h3>
      <p id={descriptionId} className={`text-w-meta text-w-ink-soft mt-0.5 ${disabled ? "opacity-50" : ""}`}>
        {description}
      </p>
    </>
  );

  if (layout === "stacked") {
    return (
      <div className={containerClasses}>
        <div className="mb-2">{words}</div>
        <div className="w-full">{children}</div>
      </div>
    );
  }

  return (
    <div className={`flex items-center justify-between gap-4 min-h-14 ${containerClasses}`}>
      <div className={grow ? "max-w-2/3 shrink-0" : "max-w-2/3"}>{words}</div>
      <div className={grow ? "relative flex min-w-0 flex-1 justify-end" : "relative"}>{children}</div>
    </div>
  );
};
