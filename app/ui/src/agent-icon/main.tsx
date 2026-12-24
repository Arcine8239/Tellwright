import React, { useCallback, useEffect, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import { useTranslation } from "react-i18next";
import { emit, listen } from "@tauri-apps/api/event";
import type { Theme } from "@/bindings";
import { badgeWords } from "@/agent/badge";
import { openChat, openJob } from "@/agent/actions";
import { AgentIcon } from "@/agent/Icon";
import { Quick } from "@/agent/Quick";
import { readQuick } from "@/agent/quickData";
import { useAgentState } from "@/agent/state";
import { useClickableRects } from "./rects";
import { useBlink, useCheer, useEyes, usePlace, useSleep, useTimed } from "./life";

/** `{ open: boolean }` to the core on every quick select open and close (approved name, vf-83). */
const AGENT_ICON_WHEEL_EVENT = "agent-icon-wheel";
/** The character is being dragged: the core carries the window until the button is let go. */
const AGENT_ICON_DRAG_EVENT = "agent-icon-drag";
import {
  applyTheme,
  getStoredTheme,
  syncThemeFromSettings,
} from "@/lib/utils/theme";
import "@/i18n";
import "@/styles/theme.css";
import "@/agent/agent.css";

// The agent-icon window: a small always-on-top transparent window the core shows with work mode.
// Like the overlay, it is its own webview, so it sets its own theme.
applyTheme(getStoredTheme());
syncThemeFromSettings();
listen<Theme>("theme-changed", (event) => applyTheme(event.payload));
if (import.meta.env.PROD) {
  window.addEventListener("contextmenu", (e) => e.preventDefault());
}

function AgentIconWindow() {
  const { t } = useTranslation();
  // Grows with every agent event, so the quick select reads again.
  const [tick, setTick] = useState(0);
  const [agent] = useAgentState(() => setTick((n) => n + 1));
  const [open, setOpen] = useState(false);
  const [mic, setMic] = useState<number | null>(null);
  useEffect(() => {
    const unlisten = listen<number | null>("agent-mic", (e) => setMic(typeof e.payload === "number" ? e.payload : null));
    return () => {
      void unlisten.then((f) => f()).catch(() => {});
    };
  }, []);
  // Clicking elsewhere passes through to another app and blurs this window: close the wheel, so
  // the core never hands focus back to a stale app later (vf-104).
  useEffect(() => {
    if (!open) return;
    const close = () => setOpen(false);
    window.addEventListener("blur", close);
    return () => window.removeEventListener("blur", close);
  }, [open]);
  // The core makes this window focusable while the wheel is open, so its keys work (vf-83).
  const opened = useRef(false);
  useEffect(() => {
    if (!opened.current && !open) return; // nothing to say before the first open
    opened.current = true;
    void emit(AGENT_ICON_WHEEL_EVENT, { open }).catch(() => {});
  }, [open]);
  const icon = useRef<HTMLButtonElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const windowRef = useRef<HTMLDivElement>(null);

  // A click anywhere outside the icon and wheel closes the wheel.
  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);

  const shown = agent && agent.state !== "off" ? agent : null;
  useEffect(() => {
    if (!shown) setOpen(false);
  }, [shown]);

  const [cheering, cheer] = useTimed(900);
  const [shaking, shake] = useTimed(700);
  const [nodding, nod] = useTimed(700);
  useCheer(shown, cheer, nod);
  const place = usePlace();
  const asleep = useSleep(shown?.state === "idle" && !open);
  const blinking = useBlink(!!shown && !asleep && !place.still);
  useEyes(icon);

  useClickableRects(windowRef, [shown, open, place.right, place.bottom]);

  const drag = useCallback(() => {
    setOpen(false);
    void emit(AGENT_ICON_DRAG_EVENT).catch(() => {});
  }, []);
  // The newest running task's chat (or its job, when it has no chat); else the chat page.
  const openCurrent = useCallback(async () => {
    setOpen(false);
    const task = (await readQuick())?.running[0];
    await (task && !task.thread ? openJob(task.job) : openChat(task?.thread ?? null));
  }, []);

  return (
    <div
      ref={windowRef}
      className="agent-icon-window"
      data-area="agent"
      data-testid="agent-icon-root"
      data-x={place.right ? "right" : "left"}
      data-y={place.bottom ? "bottom" : "top"}
      data-still={place.still || undefined}
    >
      {shown && (
        <div ref={root} className="agent-icon-anchor" data-settle={place.dropped || undefined}>
          {open && (
            <Quick
              tick={tick}
              onClose={(focusIcon) => {
                setOpen(false);
                if (focusIcon) icon.current?.focus();
              }}
              onDone={nod}
              onStopped={shake}
            />
          )}
          <AgentIcon
            mic={mic}
            ref={icon}
            agent={shown}
            open={open}
            asleep={asleep}
            cheering={cheering}
            nodding={nodding}
            shaking={shaking}
            blinking={blinking}
            onToggle={() => setOpen((o) => !o)}
            onOpenCurrent={() => void openCurrent()}
            onDragStart={drag}
          />
          {/* Announces the count in words when it changes; a bare number means nothing aloud. */}
          <span className="agent-sr" role="status" aria-atomic="true">
            {shown.state === "waiting" && shown.badge > 0
              ? shown.parts
                ? t("agent.icon.waitingWords", { words: badgeWords(t, shown.badge, shown.parts) })
                : t("agent.icon.waiting", { count: shown.badge })
              : ""}
          </span>
        </div>
      )}
    </div>
  );
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <AgentIconWindow />
  </React.StrictMode>,
);
