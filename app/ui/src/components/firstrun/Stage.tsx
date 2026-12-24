import { useEffect, useRef, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/design/primitives";
import { PenTitle } from "@/app/dictation/PenTitle";

/**
 * One step: a title the screen reader lands on, a line of why, the job, then Back / Continue.
 * `announce` is what just changed on the step, said through its live region. When it changes and the
 * button that had focus has gone (it did its job), focus moves to `focusTo` (an element id) or the
 * step's heading, never left on the page itself (vc-hunt-M16). Focus somewhere else stays put.
 */
export function Stage({
  title,
  lede,
  children,
  actions,
  announce,
  focusTo,
}: {
  title: ReactNode;
  lede?: ReactNode;
  children?: ReactNode;
  actions: ReactNode;
  announce?: string;
  focusTo?: string;
}) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    heading.current?.focus({ preventScroll: true });
  }, []);
  useEffect(() => {
    if (!announce) return;
    const at = document.activeElement;
    if (at && at !== document.body && at.isConnected) return;
    const target = (focusTo ? document.getElementById(focusTo) : null) ?? heading.current;
    target?.focus({ preventScroll: true });
  }, [announce, focusTo]);
  return (
    <>
      <div className="fr-body">
        <div className="fr-title">
          <h1 ref={heading} tabIndex={-1} style={{ outline: "none" }}>
            <PenTitle>{title}</PenTitle>
          </h1>
          {lede && <p>{lede}</p>}
        </div>
        {/* Always there, so a screen reader hears each change to it. */}
        <p className="fr-announce sr-only" aria-live="polite" aria-atomic="true">
          {announce ?? ""}
        </p>
        {children}
      </div>
      <div className="fr-bar">{actions}</div>
    </>
  );
}

/** The usual bar: Back on the left, the step's own buttons, then the primary on the right. */
export function NavBar({
  back,
  next,
  nextLabel,
  nextDisabled,
  hint,
  extra,
  left,
}: {
  back?: () => void;
  next: () => void;
  nextLabel?: string;
  nextDisabled?: boolean;
  hint?: ReactNode;
  extra?: ReactNode;
  left?: ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <>
      {back && (
        <Button variant="ghost" onClick={back}>
          {t("firstrun.nav.back")}
        </Button>
      )}
      {left}
      <span className="fr-spacer" />
      {hint && <span className="fr-hint">{hint}</span>}
      {extra}
      <Button
        variant="primary"
        size="lg"
        onClick={(e) => {
          // vc-hunt-M17: a double-click's second click lands here on the next step (the primary
          // button is in the same place on every step); it must not move on again.
          if (e.detail > 1) return;
          next();
        }}
        disabled={nextDisabled}
      >
        {nextLabel ?? t("firstrun.nav.continue")}
      </Button>
    </>
  );
}
