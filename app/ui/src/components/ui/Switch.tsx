import React from "react";

interface SwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  /** Names the switch for assistive tech when no visible label points at it. */
  ariaLabel?: string;
  /** The id of a visible label that names the switch. */
  ariaLabelledBy?: string;
  /** The id of the text that explains the switch (its setting's description), read after its name. */
  ariaDescribedBy?: string;
}

/** The on/off switch on its own; ToggleSwitch puts it in a settings row. */
export const Switch: React.FC<SwitchProps> = ({
  checked,
  onChange,
  disabled = false,
  ariaLabel,
  ariaLabelledBy,
  ariaDescribedBy,
}) => {
  return (
    <label
      className={`flex items-center ${disabled ? "cursor-not-allowed" : "cursor-pointer"}`}
    >
      <input
        type="checkbox"
        // An on/off setting reads as a switch ("on"/"off"), as the design system's own Switch does.
        role="switch"
        aria-label={ariaLabel}
        aria-labelledby={ariaLabelledBy}
        aria-describedby={ariaDescribedBy}
        value=""
        className="sr-only peer"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      {/* As the design system's switch (primitives.css .w-switch): an on-tide knob on an edge-strong
          track when off and a tide track when on, each held to 3:1 in both themes by tokens.test.ts
          (t9-vf-70). Focus is the design's outline ring on the track. In Windows High Contrast the
          colours go (vc-hunt-M25): the knob's side still tells on from off, the track gets a
          system-colour border, and on fills the track with Highlight, as .w-switch does. */}
      <div className="relative w-11 h-6 bg-w-edge-strong rounded-full peer peer-focus-visible:outline-2 peer-focus-visible:outline-w-tide peer-focus-visible:outline-offset-2 peer-checked:after:translate-x-full rtl:peer-checked:after:-translate-x-full after:content-[''] after:absolute after:top-[2px] after:start-[2px] after:bg-w-on-tide after:shadow-w-1 after:rounded-full after:h-5 after:w-5 after:transition-all peer-checked:bg-w-tide peer-disabled:opacity-50 forced-colors:border forced-colors:border-[ButtonText] forced-colors:after:top-[1px] forced-colors:after:start-[1px] forced-colors:after:bg-[ButtonText] forced-colors:peer-checked:bg-[Highlight] forced-colors:peer-checked:after:bg-[HighlightText]"></div>
    </label>
  );
};
