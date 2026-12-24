import { forwardRef, useId, type InputHTMLAttributes, type ReactNode, type TextareaHTMLAttributes } from "react";
import { cx } from "./cx";

interface FieldFrame {
  label?: ReactNode;
  hint?: ReactNode;
  /** Names the problem and the fix. Sets aria-invalid. */
  error?: ReactNode;
}

function Frame({ id, label, hint, error, children }: FieldFrame & { id: string; children: ReactNode }) {
  return (
    <div className="w-field">
      {label ? (
        <label className="w-label" htmlFor={id}>
          {label}
        </label>
      ) : null}
      {children}
      {error ? (
        <span className="w-field__error" id={`${id}-error`}>
          {error}
        </span>
      ) : hint ? (
        <span className="w-hint" id={`${id}-hint`}>
          {hint}
        </span>
      ) : null}
    </div>
  );
}

/** The error or hint id, after any ids the caller passed (kept, not replaced: T9-10). */
const describedBy = (id: string, f: FieldFrame, own?: string) =>
  [own, f.error ? `${id}-error` : f.hint ? `${id}-hint` : undefined].filter(Boolean).join(" ") || undefined;

export type TextFieldProps = FieldFrame & InputHTMLAttributes<HTMLInputElement>;

export const TextField = forwardRef<HTMLInputElement, TextFieldProps>(function TextField(
  { label, hint, error, id, className, "aria-describedby": own, ...rest },
  ref,
) {
  const auto = useId();
  const fid = id ?? auto;
  return (
    <Frame id={fid} label={label} hint={hint} error={error}>
      <input
        ref={ref}
        id={fid}
        className={cx("w-input", className)}
        aria-invalid={error ? true : undefined}
        {...rest}
        aria-describedby={describedBy(fid, { hint, error }, own)}
      />
    </Frame>
  );
});

export type TextAreaProps = FieldFrame & TextareaHTMLAttributes<HTMLTextAreaElement>;

export const TextArea = forwardRef<HTMLTextAreaElement, TextAreaProps>(function TextArea(
  { label, hint, error, id, className, rows = 4, "aria-describedby": own, ...rest },
  ref,
) {
  const auto = useId();
  const fid = id ?? auto;
  return (
    <Frame id={fid} label={label} hint={hint} error={error}>
      <textarea
        ref={ref}
        id={fid}
        rows={rows}
        className={cx("w-textarea", className)}
        aria-invalid={error ? true : undefined}
        {...rest}
        aria-describedby={describedBy(fid, { hint, error }, own)}
      />
    </Frame>
  );
});
