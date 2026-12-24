import { forwardRef, useRef, type MouseEvent, type PointerEvent, useState } from "react";
import { useTranslation } from "react-i18next";
import { badgeWords } from "./badge";
import { Character } from "./Character";
import { moodOf } from "./mood";
import type { AgentState } from "./state";

type Props = {
  agent: AgentState;
  /** The quick select is open. */
  open: boolean;
  asleep?: boolean;
  cheering?: boolean;
  /** A finish that wasn't clean, or a quick action done: one small nod. */
  nodding?: boolean;
  shaking?: boolean;
  blinking?: boolean;
  /** The voice agent's mic level while it listens (RMS 0..1); null or absent when it isn't. */
  mic?: number | null;
  onToggle: () => void;
  /** Double click: the current task's chat. */
  onOpenCurrent?: () => void;
  /** The pointer moved with the button down: the core carries the icon until it is let go. */
  onDragStart?: () => void;
};

/** A press that moves further than this is a drag, not a click. */
const DRAG_AFTER = 5;

/** The permanent agent icon: a character that shows the agent's state, with a count when it waits. */
export const AgentIcon = forwardRef<HTMLButtonElement, Props>(
  ({ agent, open, asleep, cheering, nodding, shaking, blinking, mic, onToggle, onOpenCurrent, onDragStart }, ref) => {
    const { t } = useTranslation();
    const { state, badge, detail, unreachable } = agent;
    const name = unreachable
      ? t("agent.icon.unreachable")
      : state === "waiting"
        ? agent.parts
          ? // Q5: the badge counts more than requests; say what it counts.
            t("agent.icon.waitingWords", { words: badgeWords(t, badge, agent.parts) })
          : t("agent.icon.waiting", { count: badge })
        : state === "busy"
          ? t("agent.icon.busy")
          : state === "error"
            ? t("agent.icon.error", { detail: detail ?? "" })
            : t("agent.icon.idle");
    const listening = typeof mic === "number";
    const mood = moodOf(agent, { asleep: asleep && !open, cheering, nodding, shaking, listening });

    // Carried: the core moves the window while the button is held, and ink drips from the nib.
    const [carried, setCarried] = useState(false);
    const press = useRef<{ x: number; y: number } | null>(null);
    const dragged = useRef(false);
    const down = (e: PointerEvent) => {
      dragged.current = false;
      setCarried(false);
      press.current = e.button === 0 ? { x: e.screenX, y: e.screenY } : null;
    };
    // Screen coordinates: the window itself moves under the pointer during a drag.
    const move = (e: PointerEvent) => {
      const at = press.current;
      if (!(e.buttons & 1)) setCarried(false);
      if (!at || dragged.current || !(e.buttons & 1) || !onDragStart) return;
      if (Math.hypot(e.screenX - at.x, e.screenY - at.y) <= DRAG_AFTER) return;
      dragged.current = true;
      setCarried(true);
      onDragStart();
    };
    const click = (e: MouseEvent) => {
      if (dragged.current) {
        dragged.current = false;
        return;
      }
      // The second click of a double click leaves the quick select as the first one set it.
      if (e.detail < 2) onToggle();
    };

    return (
      <button
        ref={ref}
        type="button"
        className="agent-icon"
        data-state={state}
        data-mood={mood}
        data-blink={blinking || undefined}
        data-open={open || undefined}
        aria-label={name}
        aria-description={t("agent.icon.hint")}
        aria-haspopup="dialog"
        aria-expanded={open}
        title={name}
        onPointerDown={down}
        onPointerMove={move}
        onPointerUp={() => setCarried(false)}
        onClick={click}
        onDoubleClick={onOpenCurrent}
      >
        {/* The character moves inside; the button's own box stays still for the click-through rects. */}
        <span className="agent-icon__figure">
          {/* Speech sits around 0.02 to 0.2 RMS: scaled so the mouth is seen to move. */}
          <Character mood={mood} blinking={blinking} level={listening ? Math.min(1, mic * 6) : 0} />
        </span>
        {carried && (
          <span className="agent-icon__dots" aria-hidden>
            <i />
            <i />
            <i />
          </span>
        )}
        {state === "waiting" && badge > 0 && (
          <span
            key={badge}
            className="agent-icon__badge"
            data-testid="agent-badge"
            aria-hidden
          >
            {badge > 9 ? "9+" : badge}
          </span>
        )}
      </button>
    );
  },
);
AgentIcon.displayName = "AgentIcon";
