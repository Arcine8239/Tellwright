import { useId, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Send, Square } from "lucide-react";
import { Button } from "../../design/primitives";
import { fmtNum } from "../../blocks/logic";
import "./chat.css";

export interface ComposerProps {
  value: string;
  onChange: (value: string) => void;
  onSend: () => void;
  /** Stops this chat's running job (d195, per job). */
  onStop: () => void;
  /** Esc: the page moves focus out of the field (to the thread heading). */
  onEscape?: () => void;
  /** A job of this chat is running: Send becomes Stop, and the next message waits. */
  running: boolean;
  /** The most characters one message may have. The message alone: the history is separate. */
  limit: number;
  /** Why the chat can't send: no key, work mode off, or the daily limit reached. */
  blocked?: "noKey" | "workOff" | "dailyCap";
  /** Where a key or a limit is changed. Without one, the reason stands with no button. */
  onOpenSettings?: () => void;
  onTurnOnWork: () => void;
}

/** The core counts the trimmed message in code points (jobLength): so does this, or the box would say yes and Send no. */
const chars = (s: string) => Array.from(s.trim()).length;

/** The thresholds a screen reader hears; the visible number changes with every key, this one only when one is crossed. */
const THRESHOLDS = [2000, 1000, 500, 100] as const;
const WARN_FROM = 2000;

/** The message box: Enter sends, Shift+Enter adds a line, an input method's Enter is never a send. */
export function Composer({ value, onChange, onSend, onStop, onEscape, running, limit, blocked, onOpenSettings, onTurnOnWork }: ComposerProps) {
  const { t } = useTranslation();
  const hintId = useId();
  const countId = useId();
  const blockId = useId();

  const used = chars(value);
  const left = limit - used;
  const over = left < 0;
  const bucket = over ? "over" : left === 0 ? "none" : (THRESHOLDS.filter((n) => left <= n).pop() ?? null);
  const empty = value.trim() === "";
  const fieldOff = blocked === "noKey" || blocked === "workOff";
  const canSend = !running && !blocked && !over && !empty;

  const describedBy = [blocked === "dailyCap" ? blockId : undefined, over ? countId : undefined].filter(Boolean).join(" ") || undefined;

  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Escape") {
      onEscape?.();
      return;
    }
    if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
    e.preventDefault();
    if (canSend) onSend();
  };

  return (
    <div className="cc">
      {blocked === "noKey" && (
        <p className="cc-block" id={blockId}>
          {t("agent.chat.list.noKeyBody")}{" "}
          {onOpenSettings && (
            <Button size="sm" variant="secondary" onClick={onOpenSettings}>
              {t("agent.chat.list.openSettings")}
            </Button>
          )}
        </p>
      )}
      {blocked === "workOff" && (
        <p className="cc-block" id={blockId}>
          {t("agent.chat.composer.workOff")}{" "}
          <Button size="sm" variant="secondary" onClick={onTurnOnWork}>
            {t("agent.chat.list.turnOn")}
          </Button>
        </p>
      )}
      {blocked === "dailyCap" && (
        <p className="cc-block cc-block--alert" id={blockId} role="alert">
          {t("agent.chat.composer.dailyCap")}{" "}
          {onOpenSettings && (
            <Button size="sm" variant="secondary" onClick={onOpenSettings}>
              {t("agent.chat.list.openSettings")}
            </Button>
          )}
        </p>
      )}

      <div className="cc-box">
        <textarea
          className="cc-field w-textarea"
          aria-label={t("agent.chat.composer.label")}
          aria-describedby={[hintId, describedBy].filter(Boolean).join(" ")}
          placeholder={t("agent.chat.composer.placeholder")}
          value={value}
          disabled={fieldOff}
          rows={2}
          onChange={(e) => onChange(e.target.value)}
          onKeyDown={onKey}
        />
        {running ? (
          <Button variant="secondary" icon={<Square size={14} aria-hidden />} onClick={onStop}>
            {t("agent.chat.composer.stop")}
          </Button>
        ) : (
          <Button variant="primary" icon={<Send size={14} aria-hidden />} disabled={!canSend} aria-describedby={describedBy} onClick={onSend}>
            {t("agent.chat.composer.send")}
          </Button>
        )}
      </div>

      <p id={hintId} className="cc-hint">
        {t("agent.chat.composer.hint")}
      </p>
      {over ? (
        <p id={countId} className="cc-count cc-count--over">
          {t("agent.chat.composer.tooLong", { count: -left, n: fmtNum(-left) })}
        </p>
      ) : left <= WARN_FROM ? (
        <p id={countId} className="cc-count">
          {t("agent.chat.composer.charsLeft", { count: left, n: fmtNum(left) })}
        </p>
      ) : null}
      <p className="sr-only" role="status" data-count-status="">
        {bucket === null
          ? ""
          : bucket === "over"
            ? t("agent.chat.composer.liveOver")
            : bucket === "none"
              ? t("agent.chat.composer.liveNone")
              : t("agent.chat.composer.liveUnder", { n: fmtNum(bucket) })}
      </p>
    </div>
  );
}
