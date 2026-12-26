import { useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { jobLength, MAX_JOB_CHARS } from "./jobLimit";
import { jobReply } from "./jobsApi";
import { sendRefusalKey } from "./chat/sendRefusal";

/**
 * The reply to an ended job ("try the other one", "keep going"): the core makes the next job of the
 * same chat from these words. Enter sends and Shift+Enter adds a line, as in the chat box.
 */
export function ReplyBox({ job, onSent }: { job: string; onSent: (next: string) => void }) {
  const { t, i18n } = useTranslation();
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const over = jobLength(text) - MAX_JOB_CHARS;
  const canSend = !sending && text.trim() !== "" && over <= 0;

  const send = async () => {
    if (!canSend) return;
    setSending(true);
    setRefused(null);
    setSent(false);
    const r = await jobReply(job, text.trim());
    setSending(false);
    if (r.status !== "ok") return setRefused(t(sendRefusalKey(String(r.error))));
    setText("");
    setSent(true);
    if (r.data?.job) onSent(r.data.job);
  };

  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
    e.preventDefault();
    void send();
  };

  return (
    <div className="aj-reply">
      <div className="aj-reply__row">
        <textarea
          className="w-textarea aj-reply__field"
          aria-label={t("agent.jobs.reply.label")}
          placeholder={t("agent.jobs.reply.placeholder")}
          dir="auto"
          rows={2}
          value={text}
          readOnly={sending}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={onKey}
        />
        <button type="button" className="w-btn w-btn--primary" disabled={!canSend} onClick={() => void send()}>
          {t("agent.chat.composer.send")}
        </button>
      </div>
      {over > 0 && <p className="agent-error">{t("agent.chat.composer.tooLong", { count: over, n: over.toLocaleString(i18n.language) })}</p>}
      {sent && (
        <p className="aj-result__note" role="status">
          {t("agent.jobs.reply.sent")}
        </p>
      )}
      {refused && (
        <p className="agent-error" role="alert">
          {refused}
        </p>
      )}
    </div>
  );
}
