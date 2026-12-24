import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Pencil, Plus, Trash2 } from "lucide-react";
import { Button, EmptyState, Skeleton } from "../../design/primitives";
import { whenLabel } from "./chatWhen";
import "./chat.css";

export interface ChatSummary {
  id: string;
  title: string;
  messages: number;
  /** ISO time of the last change. */
  updatedAt: string;
  /** "needs": an ask or the $2 pause is waiting on the user. "working": a job of this chat is running. */
  state: "idle" | "working" | "needs";
}

export interface ChatListProps {
  chats: ChatSummary[];
  selectedId?: string;
  loading?: boolean;
  /** Loading the chats failed. */
  error?: boolean;
  /** New chat is off: there is no API key, or work mode is off. Old chats still open. */
  blocked?: "noKey" | "workOff";
  now?: Date;
  onOpen: (id: string) => void;
  onNew: () => void;
  onRename: (id: string, title: string) => void;
  /** The page deletes (stopping a running job first) and shows the 30 s undo. */
  onDelete: (id: string) => void;
  onRetry: () => void;
  onOpenSettings?: () => void;
  onTurnOnWork: () => void;
}

const SEARCH_ABOVE = 8;

/** The sessions list: one tab stop, arrows between rows, F2 renames, Delete deletes. It lists; the page decides. */
export function ChatList(props: ChatListProps) {
  const { chats, selectedId, loading, error, blocked, onOpen, onNew, onRename, onDelete, onRetry, onOpenSettings, onTurnOnWork } = props;
  const { t, i18n } = useTranslation();
  const now = props.now ?? new Date();
  const headingId = useId();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState<string | undefined>(undefined);
  const [renaming, setRenaming] = useState<string | null>(null);
  const newBtn = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const rowFocus = useRef<string | null>(null);
  const afterDelete = useRef<{ deleted: string; next: string | null } | null>(null);

  const q = query.trim().toLowerCase();
  const shown = q ? chats.filter((c) => c.title.toLowerCase().includes(q)) : chats;
  const tabStop = shown.some((c) => c.id === active) ? active : (shown.find((c) => c.id === selectedId) ?? shown[0])?.id;

  const rowEl = (id: string) =>
    [...(listRef.current?.querySelectorAll<HTMLElement>("[data-chat-open]") ?? [])].find((n) => n.dataset.chatId === id) ?? null;
  const goto = (id: string) => {
    setActive(id);
    rowEl(id)?.focus();
  };

  // After a rename ends, focus goes back to the row.
  useEffect(() => {
    if (rowFocus.current && renaming === null) {
      rowEl(rowFocus.current)?.focus();
      rowFocus.current = null;
    }
  });

  // After a delete, focus goes to the next row (or New chat) once the page has taken the chat away.
  useEffect(() => {
    const d = afterDelete.current;
    if (!d) return;
    afterDelete.current = null;
    if (chats.some((c) => c.id === d.deleted)) return;
    const next = d.next && chats.some((c) => c.id === d.next) ? d.next : null;
    if (next) {
      setActive(next);
      rowEl(next)?.focus();
    } else newBtn.current?.focus();
  }, [chats]);

  const requestDelete = (id: string) => {
    const i = shown.findIndex((c) => c.id === id);
    const next = shown[i + 1] ?? shown[i - 1];
    afterDelete.current = { deleted: id, next: next ? next.id : null };
    onDelete(id);
  };

  const onRowKey = (e: KeyboardEvent<HTMLElement>, id: string) => {
    const i = shown.findIndex((c) => c.id === id);
    const move = (to: number) => {
      e.preventDefault();
      if (shown[to]) goto(shown[to].id);
    };
    if (e.key === "ArrowDown") move(Math.min(i + 1, shown.length - 1));
    else if (e.key === "ArrowUp") move(Math.max(i - 1, 0));
    else if (e.key === "Home") move(0);
    else if (e.key === "End") move(shown.length - 1);
    else if (e.key === "F2") {
      e.preventDefault();
      setRenaming(id);
    } else if (e.key === "Delete") {
      e.preventDefault();
      requestDelete(id);
    }
  };

  const endRename = (id: string) => {
    rowFocus.current = id;
    setRenaming(null);
  };

  const noKey = blocked === "noKey";
  const empty = !loading && !error && chats.length === 0;
  const translate = (k: string) => t(k);

  return (
    <nav className="cl" aria-label={t("agent.chat.list.label")}>
      <div className="cl-head">
        <h2 id={headingId} className="cl-title-h">
          {t("agent.chat.list.title")}
        </h2>
        <Button ref={newBtn} size="sm" variant="primary" icon={<Plus size={14} aria-hidden />} disabled={!!blocked} onClick={onNew}>
          {t("agent.chat.list.new")}
        </Button>
      </div>

      {blocked === "workOff" && (
        <p className="cl-block">
          {t("agent.chat.list.workOff")}{" "}
          <Button size="sm" variant="secondary" onClick={onTurnOnWork}>
            {t("agent.chat.list.turnOn")}
          </Button>
        </p>
      )}
      {noKey && !empty && (
        <p className="cl-block">
          {t("agent.chat.list.noKeyBody")}{" "}
          {onOpenSettings && (
            <Button size="sm" variant="secondary" onClick={onOpenSettings}>
              {t("agent.chat.list.openSettings")}
            </Button>
          )}
        </p>
      )}

      {error && (
        <div className="cl-error" role="alert">
          <p>{t("agent.chat.list.loadFailed")}</p>
          <Button size="sm" variant="secondary" onClick={onRetry}>
            {t("agent.chat.list.retry")}
          </Button>
        </div>
      )}

      {chats.length > SEARCH_ABOVE && (
        <input
          type="search"
          className="cl-search w-input"
          aria-label={t("agent.chat.list.search")}
          placeholder={t("agent.chat.list.search")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      )}

      {loading && (
        <ul className="cl-list" aria-busy="true" aria-label={t("agent.chat.list.loading")}>
          {[0, 1, 2].map((i) => (
            <li key={i} className="cl-row cl-row--skeleton">
              <Skeleton height={16} width="60%" />
              <Skeleton height={12} width="35%" />
            </li>
          ))}
        </ul>
      )}

      {empty && (
        <EmptyState
          title={t("agent.chat.list.emptyTitle")}
          body={noKey ? t("agent.chat.list.noKeyBody") : t("agent.chat.list.emptyBody")}
          action={
            noKey && onOpenSettings ? (
              <Button size="sm" variant="secondary" onClick={onOpenSettings}>
                {t("agent.chat.list.openSettings")}
              </Button>
            ) : undefined
          }
        />
      )}

      {!loading && chats.length > 0 && shown.length === 0 && <p className="cl-nomatch">{t("agent.chat.list.noMatch", { query })}</p>}

      {!loading && shown.length > 0 && (
        <ul className="cl-list" ref={listRef} aria-labelledby={headingId}>
          {shown.map((c) => {
            const running = c.state === "working";
            return (
              <li key={c.id} className="cl-row" data-state={c.state}>
                {renaming === c.id ? (
                  <RenameBox
                    title={c.title}
                    label={t("agent.chat.list.renameLabel", { title: c.title })}
                    onSave={(v) => {
                      if (v.trim() && v.trim() !== c.title) onRename(c.id, v.trim());
                      endRename(c.id);
                    }}
                    onCancel={() => endRename(c.id)}
                  />
                ) : (
                  <>
                    <button
                      type="button"
                      className="cl-open"
                      data-chat-open=""
                      data-chat-id={c.id}
                      tabIndex={c.id === tabStop ? 0 : -1}
                      aria-current={c.id === selectedId ? "true" : undefined}
                      aria-keyshortcuts="F2 Delete"
                      onFocus={() => setActive(c.id)}
                      onClick={() => onOpen(c.id)}
                      onKeyDown={(e) => onRowKey(e, c.id)}
                    >
                      <span className="cl-title" data-chat-title="" dir="auto">
                        {c.title}
                      </span>
                      <span className="cl-meta">
                        {t("agent.chat.list.messages", { count: c.messages })} · {whenLabel(c.updatedAt, now, translate, i18n.language || undefined)}
                      </span>
                      {c.state !== "idle" && (
                        <span className="cl-chip" data-tone={c.state}>
                          {t(c.state === "needs" ? "agent.chat.list.needsYou" : "agent.chat.list.working")}
                        </span>
                      )}
                    </button>
                    <span className="cl-tools">
                      <button type="button" tabIndex={-1} className="cl-tool" aria-label={t("agent.chat.list.renameLabel", { title: c.title })} onClick={() => setRenaming(c.id)}>
                        <Pencil size={14} aria-hidden />
                      </button>
                      <button
                        type="button"
                        tabIndex={-1}
                        className="cl-tool"
                        aria-label={t(running ? "agent.chat.list.stopDelete" : "agent.chat.list.deleteLabel", { title: c.title })}
                        onClick={() => requestDelete(c.id)}
                      >
                        <Trash2 size={14} aria-hidden />
                      </button>
                    </span>
                  </>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </nav>
  );
}

function RenameBox({ title, label, onSave, onCancel }: { title: string; label: string; onSave: (v: string) => void; onCancel: () => void }) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    ref.current?.focus();
    ref.current?.select();
  }, []);
  return (
    <input
      ref={ref}
      data-chat-rename=""
      className="cl-rename w-input"
      defaultValue={title}
      aria-label={label}
      maxLength={120}
      dir="auto"
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          onSave(e.currentTarget.value);
        } else if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          onCancel();
        }
      }}
      onBlur={onCancel}
    />
  );
}
