import React, { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

export interface DropdownOption {
  value: string;
  label: React.ReactNode;
  description?: string;
  disabled?: boolean;
}

interface DropdownProps {
  /** Names the dropdown for assistive tech: the setting's visible title. */
  label: string;
  options: DropdownOption[];
  className?: string;
  menuClassName?: string;
  selectedValue: string | null;
  onSelect: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  onOpen?: () => void;
  /** Where the menu opens: below the button (default), or above it. */
  placement?: "below" | "above";
  /** Highlight colour for hover and selection. */
  tone?: "brand" | "neutral";
}

/** The words of an option's label, for type-ahead. */
function textOf(node: React.ReactNode): string {
  if (node == null || typeof node === "boolean") return "";
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textOf).join("");
  if (React.isValidElement<{ children?: React.ReactNode }>(node)) {
    return textOf(node.props.children);
  }
  return "";
}

const TYPEAHEAD_MS = 500;

/**
 * A select-only combobox (WAI-ARIA APG): focus stays on the button, which points at the active
 * option. Up/Down/Home/End move, Enter/Space choose, Escape closes, Tab closes without choosing,
 * and typing jumps to an option. Disabled options are skipped.
 */
export const Dropdown: React.FC<DropdownProps> = ({
  label,
  options,
  selectedValue,
  onSelect,
  className = "",
  menuClassName,
  placeholder = "Select an option...",
  disabled = false,
  onOpen,
  placement = "below",
  tone = "brand",
}) => {
  const { t } = useTranslation();
  const [isOpen, setIsOpen] = useState(false);
  const [active, setActive] = useState(-1);
  const dropdownRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const typed = useRef({ text: "", at: 0 });
  const id = useId();
  const listId = `${id}-listbox`;
  const optionId = (index: number) => `${id}-option-${index}`;

  useEffect(() => {
    const handleClickOutside = (event: MouseEvent) => {
      if (
        dropdownRef.current &&
        !dropdownRef.current.contains(event.target as Node)
      ) {
        setIsOpen(false);
      }
    };
    document.addEventListener("mousedown", handleClickOutside);
    return () => document.removeEventListener("mousedown", handleClickOutside);
  }, []);

  // Keep the active option in view as the keys move it.
  useEffect(() => {
    if (!isOpen || active < 0) return;
    document.getElementById(`${id}-option-${active}`)?.scrollIntoView?.({
      block: "nearest",
    });
  }, [id, isOpen, active]);

  // In the menu, hover is grey so it never looks chosen.
  const chosen = tone === "neutral" ? "bg-line" : "bg-logo-primary/15";

  const selectedIndex = options.findIndex(
    (option) => option.value === selectedValue,
  );
  const selectedOption = options[selectedIndex];
  const usable = (index: number) =>
    index >= 0 && index < options.length && !options[index].disabled;

  /** The nearest usable option from `from` going by `step`, or `fallback` if there is none. */
  const seek = (from: number, step: 1 | -1, fallback: number) => {
    for (let i = from; i >= 0 && i < options.length; i += step) {
      if (usable(i)) return i;
    }
    return fallback;
  };
  const first = () => seek(0, 1, -1);
  const last = () => seek(options.length - 1, -1, -1);

  const open = (to?: number) => {
    if (disabled) return;
    if (!isOpen) onOpen?.();
    setIsOpen(true);
    setActive(to ?? (usable(selectedIndex) ? selectedIndex : first()));
  };

  const close = () => {
    setIsOpen(false);
    setActive(-1);
  };

  const handleSelect = (value: string) => {
    onSelect(value);
    close();
  };

  const handleToggle = () => {
    if (disabled) return;
    if (isOpen) close();
    else open();
  };

  /** Type-ahead: the next usable option whose words start with what was typed. */
  const match = (key: string) => {
    const now = Date.now();
    const fresh = now - typed.current.at > TYPEAHEAD_MS;
    const text = (fresh ? "" : typed.current.text) + key.toLowerCase();
    typed.current = { text, at: now };
    const from = isOpen ? active : selectedIndex;
    // A new first letter moves on from the current option; more letters refine it.
    const start = text.length === 1 ? from + 1 : Math.max(from, 0);
    for (let n = 0; n < options.length; n++) {
      const i = (start + n) % options.length;
      if (
        usable(i) &&
        textOf(options[i].label).trim().toLowerCase().startsWith(text)
      ) {
        return i;
      }
    }
    return -1;
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLButtonElement>) => {
    if (disabled) return;
    const { key } = event;

    if (key === "Tab") {
      // Close without choosing; the Tab itself moves focus on.
      if (isOpen) close();
      return;
    }

    if (!isOpen) {
      if (["ArrowDown", "ArrowUp", "Enter", " "].includes(key)) {
        event.preventDefault();
        open();
      } else if (key === "Home") {
        event.preventDefault();
        open(first());
      } else if (key === "End") {
        event.preventDefault();
        open(last());
      } else if (key.length === 1 && !event.ctrlKey && !event.metaKey) {
        const found = match(key);
        if (found >= 0) {
          event.preventDefault();
          open(found);
        }
      }
      return;
    }

    switch (key) {
      case "ArrowDown":
        event.preventDefault();
        setActive(seek(active + 1, 1, active));
        return;
      case "ArrowUp":
        event.preventDefault();
        if (event.altKey) {
          if (usable(active)) handleSelect(options[active].value);
          else close();
          return;
        }
        setActive(active < 0 ? last() : seek(active - 1, -1, active));
        return;
      case "Home":
      case "PageUp":
        event.preventDefault();
        setActive(first());
        return;
      case "End":
      case "PageDown":
        event.preventDefault();
        setActive(last());
        return;
      case "Enter":
      case " ":
        event.preventDefault();
        if (key === " " && Date.now() - typed.current.at <= TYPEAHEAD_MS) {
          // A space inside a type-ahead run is part of the text.
          const found = match(key);
          if (found >= 0) setActive(found);
          return;
        }
        if (usable(active)) handleSelect(options[active].value);
        else close();
        return;
      case "Escape":
        event.preventDefault();
        event.stopPropagation();
        close();
        triggerRef.current?.focus();
        return;
      default:
        if (key.length === 1 && !event.ctrlKey && !event.metaKey) {
          const found = match(key);
          if (found >= 0) {
            event.preventDefault();
            setActive(found);
          }
        }
    }
  };

  const handleBlur = (event: React.FocusEvent<HTMLButtonElement>) => {
    const next = event.relatedTarget as Node | null;
    if (isOpen && !(next && dropdownRef.current?.contains(next))) close();
  };

  return (
    <div className={`relative ${className}`} ref={dropdownRef}>
      <button
        type="button"
        ref={triggerRef}
        role="combobox"
        aria-label={label}
        aria-haspopup="listbox"
        aria-expanded={isOpen}
        aria-controls={listId}
        aria-activedescendant={
          isOpen && active >= 0 ? optionId(active) : undefined
        }
        // The app's small field (primitives.css): its shape, hover, focus ring and disabled look.
        className={`w-input w-input--sm min-w-[200px] text-start grid grid-cols-[1fr_auto] gap-2 items-center ${
          disabled ? "" : "cursor-pointer"
        }`}
        onClick={handleToggle}
        onKeyDown={handleKeyDown}
        onBlur={handleBlur}
        disabled={disabled}
      >
        <span className="truncate">{selectedOption?.label || placeholder}</span>
        <svg
          className={`w-4 h-4 transition-transform duration-[var(--w-dur-quick)] ${isOpen ? "transform rotate-180" : ""}`}
          fill="none"
          stroke="currentColor"
          viewBox="0 0 24 24"
          aria-hidden="true"
        >
          <path
            strokeLinecap="round"
            strokeLinejoin="round"
            strokeWidth={2}
            d="M19 9l-7 7-7-7"
          />
        </svg>
      </button>
      {isOpen && !disabled && (
        <div
          id={listId}
          role={options.length === 0 ? undefined : "listbox"}
          aria-label={label}
          // A press inside the menu (its scrollbar too) keeps focus on the combobox.
          onMouseDown={(event) => event.preventDefault()}
          className={`absolute ${placement === "above" ? "bottom-full mb-1" : "top-full mt-1"} bg-background border border-line rounded-lg shadow-lg z-50 max-h-60 overflow-y-auto p-1 ${
            menuClassName ?? "left-0 right-0"
          }`}
        >
          {options.length === 0 ? (
            <div className="px-2 py-1.5 text-sm text-ink-3">
              {t("common.noOptionsFound")}
            </div>
          ) : (
            options.map((option, index) => {
              const isChosen = selectedValue === option.value;
              const isActive = index === active;
              return (
                // Focus stays on the combobox: an option is pointed at by aria-activedescendant,
                // never focused.
                <button
                  key={option.value}
                  id={optionId(index)}
                  type="button"
                  role="option"
                  tabIndex={-1}
                  aria-selected={isChosen}
                  aria-disabled={option.disabled || undefined}
                  className={`flex w-full items-center gap-2 rounded-md px-2 text-sm text-start transition-colors duration-[var(--w-dur-quick)] outline-transparent ${
                    option.description ? "py-2" : "py-1.5"
                  } ${isChosen ? chosen : isActive ? "bg-wash" : "hover:bg-wash"} ${
                    // In Windows High Contrast the backgrounds go; a transparent outline is painted as a ring.
                    isActive ? "outline-2 -outline-offset-2" : ""
                  } ${option.disabled ? "opacity-50 cursor-not-allowed" : ""}`}
                  onMouseMove={() => {
                    if (!option.disabled && active !== index) setActive(index);
                  }}
                  onClick={() => handleSelect(option.value)}
                  disabled={option.disabled}
                >
                  <span className="min-w-0 flex-1">
                    <span
                      className={`block whitespace-normal break-words ${
                        isChosen ? "font-semibold" : ""
                      }`}
                    >
                      {option.label}
                    </span>
                    {option.description && (
                      <span className="mt-0.5 block whitespace-normal text-xs font-normal leading-snug text-ink-3">
                        {option.description}
                      </span>
                    )}
                  </span>
                  {isChosen && (
                    <svg
                      width="16"
                      height="16"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth={2.2}
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      aria-hidden="true"
                      className="shrink-0 text-ink-2"
                    >
                      <path d="M5 12.5l4.5 4.5L19 7.5" />
                    </svg>
                  )}
                </button>
              );
            })
          )}
        </div>
      )}
    </div>
  );
};
