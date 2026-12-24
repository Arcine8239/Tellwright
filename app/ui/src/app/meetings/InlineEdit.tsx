import { useEffect, useRef, useState, type ReactNode } from "react";

interface InlineEditProps {
  value: string;
  /** Accessible name of the button, e.g. "Rename Ada". Omit it to let the text name the button. */
  label?: string;
  /** Tooltip, e.g. "Rename meeting", for a button its own text names (a heading keeps its title). */
  hint?: string;
  /** Accessible name of the input. */
  inputLabel: string;
  onSave: (next: string) => Promise<void>;
  className?: string;
  children?: ReactNode;
}

/** Text that turns into an input on click. Enter or leaving the field saves; Esc cancels. */
export const InlineEdit = ({ value, label, hint, inputLabel, onSave, className = "", children }: InlineEditProps) => {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(value);
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  // An edit that ends from the keyboard gives focus back to the button (cl-audit-MT2).
  const refocus = useRef(false);
  // Set once the edit is ending, so the blur that follows Enter, Esc or the field being disabled
  // doesn't save (or save again).
  const closed = useRef(true);

  useEffect(() => {
    if (editing) input.current?.select();
    else if (refocus.current) {
      refocus.current = false;
      // Never taken from somewhere the user moved to while it saved.
      const at = document.activeElement;
      if (!at || at === document.body) button.current?.focus();
    }
  }, [editing]);

  const finish = async (save: boolean, fromKey = false) => {
    if (closed.current) return;
    closed.current = true;
    const next = draft.trim();
    if (!save || !next || next === value) {
      refocus.current = fromKey;
      setEditing(false);
      return;
    }
    setBusy(true);
    try {
      await onSave(next);
      refocus.current = fromKey;
      setEditing(false);
    } catch {
      // The caller shows the error; the field stays open with the draft, so nothing typed is lost.
      closed.current = false;
      setTimeout(() => input.current?.focus());
    } finally {
      setBusy(false);
    }
  };

  if (!editing) {
    return (
      <button
        ref={button}
        type="button"
        aria-label={label}
        title={hint}
        className={`-mx-1 cursor-text rounded-w-xs px-1 text-start transition-colors duration-[var(--w-dur-quick)] ease-w-glide hover:bg-w-sunken ${className}`}
        onClick={() => {
          closed.current = false;
          setDraft(value);
          setEditing(true);
        }}
      >
        {children ?? value}
      </button>
    );
  }
  return (
    <input
      ref={input}
      aria-label={inputLabel}
      value={draft}
      disabled={busy}
      onChange={(e) => setDraft(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter") void finish(true, true);
        if (e.key === "Escape") void finish(false, true);
      }}
      onBlur={() => void finish(true)}
      className={`-mx-1 rounded-w-xs border border-w-tide bg-w-surface px-1 text-w-ink outline-none ${className}`}
    />
  );
};
