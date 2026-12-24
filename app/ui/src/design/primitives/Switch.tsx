import { forwardRef, useId, useRef, type ButtonHTMLAttributes, type HTMLAttributes, type KeyboardEvent, type ReactElement, type Ref } from "react";
import { cx } from "./cx";

export interface SwitchProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "onChange" | "role" | "type"> {
  checked: boolean;
  onChange: (next: boolean) => void;
  /** Accessible name when no visible label is linked with aria-labelledby. */
  label?: string;
  labelledBy?: string;
}

export const Switch = forwardRef<HTMLButtonElement, SwitchProps>(function Switch(
  { checked, onChange, label, labelledBy, className, onClick, ...rest },
  ref,
) {
  // The caller's props go first, so they can't replace the switch's role, state or toggle (CL-L1);
  // a caller's onClick runs too, and can stop the toggle with preventDefault.
  return (
    <button
      {...rest}
      ref={ref}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      aria-labelledby={labelledBy}
      className={cx("w-switch", className)}
      onClick={(e) => {
        onClick?.(e);
        if (!e.defaultPrevented) onChange(!checked);
      }}
    />
  );
});

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  /** A second, smaller line: the radio's description, not part of its name. */
  hint?: string;
}

export interface SegmentedProps<T extends string> extends Omit<HTMLAttributes<HTMLDivElement>, "onChange" | "role"> {
  label: string;
  value: T;
  options: ReadonlyArray<SegmentedOption<T>>;
  onChange: (value: T) => void;
}

const STEP: Record<string, number> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };

function SegmentedInner<T extends string>(
  { label, value, options, onChange, className, onKeyDown, ...rest }: SegmentedProps<T>,
  ref: Ref<HTMLDivElement>,
) {
  const items = useRef<(HTMLButtonElement | null)[]>([]);
  const id = useId();
  const current = options.findIndex((o) => o.value === value);
  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(e);
    if (e.defaultPrevented) return;
    const last = options.length - 1;
    const step = STEP[e.key];
    // With no option picked, the arrows start at the ends (CL-L2).
    const fromNone = step > 0 ? 0 : last;
    const next =
      e.key === "Home"
        ? 0
        : e.key === "End"
          ? last
          : step
            ? current < 0
              ? fromNone
              : (current + step + options.length) % options.length
            : -1;
    if (next < 0 || !options.length) return;
    e.preventDefault();
    onChange(options[next].value);
    // By position, not a selector built from the value (which may hold quotes or brackets).
    items.current[next]?.focus();
  };
  return (
    <div {...rest} ref={ref} role="radiogroup" aria-label={label} className={cx("w-segmented", className)} onKeyDown={onKey}>
      {options.map((o, i) => (
        <button
          key={o.value}
          ref={(b) => void (items.current[i] = b)}
          type="button"
          role="radio"
          data-value={o.value}
          aria-checked={o.value === value}
          // With a value that matches no option, the first one keeps the group reachable by Tab.
          tabIndex={i === (current < 0 ? 0 : current) ? 0 : -1}
          className="w-segmented__item"
          onClick={() => onChange(o.value)}
          aria-labelledby={o.hint ? `${id}-${i}-label` : undefined}
          aria-describedby={o.hint ? `${id}-${i}-hint` : undefined}
        >
          {o.hint ? (
            <>
              <span id={`${id}-${i}-label`} className="w-segmented__label">
                {o.label}
              </span>
              <span id={`${id}-${i}-hint`} className="w-segmented__hint">
                {o.hint}
              </span>
            </>
          ) : (
            o.label
          )}
        </button>
      ))}
    </div>
  );
}

/** 2 to 5 mutually exclusive choices. Arrow keys move the choice; Home and End go to the ends. */
export const Segmented = forwardRef(SegmentedInner) as <T extends string>(
  props: SegmentedProps<T> & { ref?: Ref<HTMLDivElement> },
) => ReactElement;
