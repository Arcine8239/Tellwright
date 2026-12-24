import { forwardRef, useCallback, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { Button } from "@/design/primitives";

export interface MoreItem {
  key: string;
  label: string;
  icon?: ReactNode;
  onSelect: () => void;
}

/**
 * vc-t10-4-L2 (2), d244: the actions a row keeps out of reach of a stray click (Never learn, Delete) sit behind
 * a "More" button, as the menu button pattern: Enter, Space, click or ArrowDown opens it with focus on its first
 * item; the arrows (and Home and End) move, wrapping; Escape closes it and gives focus back to the button; Tab
 * and a press outside close it. The items open in the row, beside the button, not over the page, because the
 * table's wrapper scrolls and would clip a popover on the last rows. The button's ref is forwarded, so the row
 * can hand focus back to it (after a cancelled delete).
 */
export const MoreMenu = forwardRef<HTMLButtonElement, { label: string; text: string; menuLabel: string; items: MoreItem[]; busy: boolean }>(
  function MoreMenu({ label, text, menuLabel, items, busy }, forwarded) {
    const [open, setOpen] = useState(false);
    const own = useRef<HTMLButtonElement | null>(null);
    const wrap = useRef<HTMLSpanElement>(null);
    const setRef = useCallback(
      (el: HTMLButtonElement | null) => {
        own.current = el;
        if (typeof forwarded === "function") forwarded(el);
        else if (forwarded) forwarded.current = el;
      },
      [forwarded],
    );
    const itemEls = () => Array.from(wrap.current?.querySelectorAll<HTMLElement>("[role=menuitem]") ?? []);

    // Opening puts focus on the first item.
    useEffect(() => {
      if (open) itemEls()[0]?.focus();
    }, [open]);
    // A press outside the menu and its button closes it (focus stays where the user put it).
    useEffect(() => {
      if (!open) return;
      const away = (e: Event) => {
        if (!wrap.current?.contains(e.target as Node)) setOpen(false);
      };
      document.addEventListener("pointerdown", away);
      return () => document.removeEventListener("pointerdown", away);
    }, [open]);
    // A row that starts a change (busy) closes its menu.
    useEffect(() => {
      if (busy) setOpen(false);
    }, [busy]);

    const move = (to: (i: number, n: number) => number) => {
      const els = itemEls();
      if (els.length === 0) return;
      const at = els.indexOf(document.activeElement as HTMLElement);
      els[to(at, els.length)]?.focus();
    };
    const onButtonKey = (e: KeyboardEvent) => {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        setOpen(true);
      }
    };
    const onMenuKey = (e: KeyboardEvent) => {
      switch (e.key) {
        case "ArrowDown":
          e.preventDefault();
          return move((i, n) => (i + 1) % n);
        case "ArrowUp":
          e.preventDefault();
          return move((i, n) => (i <= 0 ? n - 1 : i - 1));
        case "Home":
          e.preventDefault();
          return move(() => 0);
        case "End":
          e.preventDefault();
          return move((_, n) => n - 1);
        case "Escape":
          e.preventDefault();
          e.stopPropagation();
          setOpen(false);
          return own.current?.focus();
        case "Tab":
          // Focus leaves from the button, so the next Tab stop is the one after it (or before, with Shift).
          own.current?.focus();
          return setOpen(false);
      }
    };

    return (
      <span ref={wrap} className="ds-more">
        <Button
          ref={setRef}
          variant="ghost"
          size="sm"
          disabled={busy}
          label={label}
          aria-haspopup="menu"
          aria-expanded={open}
          onKeyDown={onButtonKey}
          onClick={() => setOpen((o) => !o)}
        >
          {text}
        </Button>
        {open && (
          <span role="menu" aria-label={menuLabel} className="ds-more__menu" onKeyDown={onMenuKey}>
            {items.map((item) => (
              <button
                key={item.key}
                type="button"
                role="menuitem"
                tabIndex={-1}
                className="w-btn w-btn--ghost w-btn--sm ds-more__item"
                onClick={() => {
                  setOpen(false);
                  item.onSelect();
                }}
              >
                {item.icon}
                {item.label}
              </button>
            ))}
          </span>
        )}
      </span>
    );
  },
);
