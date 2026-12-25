import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ChevronLeft } from "lucide-react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type { RequestRow } from "@/bindings";
import { Button, Toast } from "../../design/primitives";
import { MAX_JOB_CHARS } from "../jobLimit";
import type { JobStep } from "../jobModel";
import { jobContinue, jobSteps, jobStop } from "../jobsApi";
import { sendRefusalKey } from "./sendRefusal";
import { chatSend, requestDecide, saveTable, threadDelete, threadGet, threadRename, threadsList, threadUndelete } from "./chatApi";
import { buildTurns, saveCardProps, saveInfoOf, summarize, type SaveKind, type ThreadRow, type ThreadView } from "./chatModel";
import { ChatList } from "./ChatList";
import { ChatThread } from "./ChatThread";
import { Composer } from "./Composer";
import { SaveCard, type SavePhase } from "./SaveCard";
import "./chat.css";

/** What a chat can be waiting on the user with. */
const WAITING_CARD = '.agent-request, .cs[data-phase="ask"], .cs[data-phase="failed"], .th-paused';
/** A chat this long answers better as a new one. */
const CEILING_MESSAGES = 40;
const UNDO_MS = 30_000;
/** A Save card the user has touched: it outlives its request so it can say what happened. */
type Saving = { ask: RequestRow; phase: SavePhase | "gone"; error?: string };

export interface ChatPageProps {
  /** The approvals waiting, from the Agent panel; each is drawn once, by renderAsk, inside its turn. */
  requests: readonly RequestRow[];
  renderAsk: (ask: RequestRow, inStep?: boolean) => ReactNode;
  /** The last Step event: the open chat reads again when it is one of its jobs. */
  stepTick: { job: string; n: number } | null;
  blocked?: "noKey" | "workOff";
  onOpenSettings?: () => void;
  onTurnOnWork: () => void;
  /** The command bar asked for a new chat: start one, unless New chat is off. */
  newChat?: boolean;
  /** Called once that ask is taken, so coming back to the tab doesn't start another. */
  onNewChatTaken?: () => void;
  /** A chat asked for from the icon: its id, or null for the chat page as it is. */
  openThread?: string | null;
  onOpenTaken?: () => void;
  /** A dictation paste or restore is in flight (d240): Copy waits. */
  copyBlocked?: boolean;
  now?: Date;
}

/** The Chat tab: the sessions list beside the open thread and its composer. Draws nothing of its own. */
export function ChatPage({ requests, renderAsk, stepTick, blocked, onOpenSettings, onTurnOnWork, newChat, onNewChatTaken, openThread, onOpenTaken, copyBlocked, now }: ChatPageProps) {
  const { t } = useTranslation();
  const [threads, setThreads] = useState<ThreadRow[] | null>(null);
  const [listError, setListError] = useState(false);
  const [chosen, setChosen] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [view, setView] = useState<ThreadView | null>(null);
  const [steps, setSteps] = useState<Record<string, JobStep[]>>({});
  const [draft, setDraft] = useState("");
  const [notice, setNotice] = useState<string | null>(null);
  const [undo, setUndo] = useState<{ id: string } | null>(null);
  const [pane, setPane] = useState<"list" | "thread">("thread");
  const [saves, setSaves] = useState<Record<string, Saving>>({});
  const focusSave = useRef<string | null>(null);
  const current = useRef<string | null>(null);
  const main = useRef<HTMLDivElement>(null);
  const page = useRef<HTMLDivElement>(null);
  // cl-read18-M2: where focus goes once the pane that shows is ready, and the control it comes from.
  const goTo = useRef<{ pane: "list" | "thread"; from: Element | null } | null>(null);
  current.current = selected;

  // The reply box's height, however tall a draft has made it: what takes the focus is scrolled clear
  // of it, and what sticks to the foot of the window (a card's Deny and Allow) sticks above it.
  useLayoutEffect(() => {
    const box = main.current?.querySelector<HTMLElement>(".cc");
    const scroller = box?.closest<HTMLElement>(".shell-scroll");
    if (!box || !scroller || typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(() => {
      scroller.style.scrollPaddingBottom = `${box.offsetHeight + 8}px`;
      scroller.style.setProperty("--chat-reply-h", `${box.offsetHeight}px`);
    });
    watch.observe(box);
    return () => {
      watch.disconnect();
      scroller.style.scrollPaddingBottom = "";
      scroller.style.removeProperty("--chat-reply-h");
    };
  }, []);

  const loadThreads = useCallback(async () => {
    const r = await threadsList();
    if (r.status !== "ok") {
      setListError(true);
      return null;
    }
    setListError(false);
    const list = Array.isArray(r.data) ? r.data : [];
    setThreads(list);
    return list;
  }, []);

  const loadThread = useCallback(async (id: string) => {
    const r = await threadGet(id);
    if (current.current !== id || r.status !== "ok") return;
    setView(r.data);
    const got = await Promise.all(r.data.messages.map(async (m) => [m.job, await jobSteps(m.job)] as const));
    if (current.current !== id) return;
    setSteps(Object.fromEntries(got.map(([job, s]) => [job, s.status === "ok" && Array.isArray(s.data) ? s.data : []])));
  }, []);

  // The list, once; the newest chat opens unless the user has already chosen.
  useEffect(() => {
    void loadThreads().then((list) => {
      if (!list) return;
      setChosen((was) => {
        if (!was && list[0]) setSelected(list[0].id);
        return true;
      });
    });
  }, [loadThreads]);

  useEffect(() => {
    if (selected === null) {
      setView(null);
      setSteps({});
      return;
    }
    void loadThread(selected);
  }, [selected, loadThread]);

  // A step of one of this chat's jobs: read the chat and the list again.
  useEffect(() => {
    if (!stepTick || !view || !view.messages.some((m) => m.job === stepTick.job)) return;
    void loadThread(view.thread.id);
    void loadThreads();
  }, [stepTick]);

  const asks = useMemo(() => {
    const mine = Object.values(saves)
      .filter((s) => s.phase !== "gone")
      .map((s) => (s.phase === "saved" || s.phase === "failed" ? { ...s.ask, answered: true } : s.ask));
    return [...requests.filter((a) => !saves[a.id]), ...mine];
  }, [requests, saves]);
  const turns = useMemo(() => (view ? buildTurns(view, steps, asks) : []), [view, steps, asks]);
  const hasAsk = turns.some((x) => x.asks.some((a) => !(a as { answered?: boolean }).answered));
  const summaries = (threads ?? []).map((th) => summarize(th, th.id === selected && hasAsk));
  const running = !!view?.thread.busy;

  const show = (to: "list" | "thread") => {
    goTo.current = { pane: to, from: document.activeElement };
    setPane(to);
  };

  // The pane the user came from is hidden with its controls, so focus would drop to the page body.
  useLayoutEffect(() => {
    const go = goTo.current;
    if (!go || !page.current) return;
    // Wait until the chosen chat is read (or cleared): the heading has its title only then.
    if (go.pane === "thread" && (view?.thread.id ?? null) !== selected) return;
    goTo.current = null;
    const at = document.activeElement;
    // The user has moved on to something else meanwhile: they stay there.
    if (at && at !== document.body && at !== go.from) return;
    const find = (selector: string) => page.current!.querySelector<HTMLElement>(selector);
    const target =
      go.pane === "thread"
        ? find("#chat-thread-title")
        : (find('.chat-list [aria-current="true"]') ?? find('.chat-list [data-chat-open][tabindex="0"]') ?? find(".chat-list button:not([disabled])"));
    target?.focus();
  });

  const open = (id: string) => {
    setChosen(true);
    setSelected(id);
    setNotice(null);
    show("thread");
  };
  const startNew = () => {
    setChosen(true);
    setSelected(null);
    setDraft("");
    setNotice(null);
    show("thread");
  };

  useEffect(() => {
    if (!newChat) return;
    onNewChatTaken?.();
    if (!blocked) startNew();
  }, [newChat]);

  // Asked for from the icon: open that chat, then show the card that waits there (d233: the user
  // answers on the card itself, never from the icon).
  const wantCard = useRef<string | null>(null);
  // Once the user does something here, a card that turns up later must not take the focus from them.
  useEffect(() => {
    const moved = () => {
      wantCard.current = null;
    };
    document.addEventListener("pointerdown", moved, true);
    document.addEventListener("keydown", moved, true);
    return () => {
      document.removeEventListener("pointerdown", moved, true);
      document.removeEventListener("keydown", moved, true);
    };
  }, []);
  useEffect(() => {
    if (openThread === undefined) return;
    onOpenTaken?.();
    if (!openThread) return;
    wantCard.current = openThread;
    open(openThread);
  }, [openThread]);
  useEffect(() => {
    if (!wantCard.current || view?.thread.id !== wantCard.current) return;
    // An ask, a Save still to be answered, or the spending limit's Continue? (vb-dl-agent-icon-L2).
    const card = page.current?.querySelector<HTMLElement>(WAITING_CARD);
    if (!card) {
      if (!view.thread.waiting) wantCard.current = null;
      return;
    }
    wantCard.current = null;
    card.scrollIntoView?.({ block: "center" });
    card.focus();
  });

  const send = async (text: string, clearDraft: boolean) => {
    const r = await chatSend(selected, text);
    if (r.status !== "ok") {
      setNotice(t(sendRefusalKey(r.error)));
      return;
    }
    setNotice(null);
    if (clearDraft) setDraft("");
    await loadThreads();
    if (r.data.thread === selected) void loadThread(r.data.thread);
    else {
      setChosen(true);
      setSelected(r.data.thread);
    }
  };

  const stop = async () => {
    const live = [...turns].reverse().find((x) => x.state === "working" || x.state === "waiting");
    if (!live) return;
    await jobStop(live.id);
    if (selected) void loadThread(selected);
    void loadThreads();
  };

  // The $2 "Continue?": yes allows another $2; Stop ends the job, as the Jobs tab does.
  const answerCeiling = async (job: string, go: boolean) => {
    const r = go ? await jobContinue(job, true) : await jobStop(job);
    if (r.status !== "ok") setNotice(t("agent.chat.page.ceilingFailed"));
    if (selected) void loadThread(selected);
    void loadThreads();
  };

  const remove = async (id: string) => {
    const before = threads ?? [];
    const rest = before.filter((x) => x.id !== id);
    setThreads(rest);
    if (selected === id) {
      const i = before.findIndex((x) => x.id === id);
      const next = rest[i] ?? rest[i - 1] ?? null;
      setSelected(next ? next.id : null);
    }
    const r = await threadDelete(id);
    if (r.status !== "ok") {
      setNotice(t("agent.chat.page.deleteFailed"));
      if (selected === id) setSelected(id);
      void loadThreads();
      return;
    }
    setUndo({ id });
  };

  const restore = async () => {
    if (!undo) return;
    const id = undo.id;
    setUndo(null);
    const r = await threadUndelete(id);
    if (r.status !== "ok") {
      setNotice(t("agent.chat.page.undoFailed"));
      return;
    }
    await loadThreads();
    open(id);
  };

  const rename = async (id: string, title: string) => {
    const r = await threadRename(id, title);
    if (r.status !== "ok") setNotice(t("agent.chat.page.renameFailed"));
    void loadThreads();
    if (id === selected) void loadThread(id);
  };

  const save = async (job: string, index: number, kind: SaveKind, order?: number[]) => {
    const r = await saveTable(job, index, kind, order);
    if (r.status !== "ok") setNotice(t("agent.chat.page.saveFailed"));
    // The user's click opened this card, so focus goes to it when it arrives.
    else focusSave.current = r.data?.request ?? null;
  };

  // The folder of the file core wrote, on that file; it may have been moved since. CSV only: a note
  // card's path is the note's name, not a file.
  const showSaved = (path: string) =>
    revealItemInDir(path).catch(() => setNotice(t("agent.chat.page.revealFailed")));

  const put = (ask: RequestRow, phase: Saving["phase"], error?: string) => setSaves((all) => ({ ...all, [ask.id]: { ask, phase, error } }));
  const allowSave = async (ask: RequestRow) => {
    put(ask, "saving");
    const r = await requestDecide(ask.id, true);
    if (r.status === "ok") put(ask, "saved");
    else put(ask, "failed", r.error);
  };
  const cancelSave = async (ask: RequestRow) => {
    const r = await requestDecide(ask.id, false);
    if (r.status === "ok") put(ask, "gone");
    else put(ask, "failed", r.error);
  };

  /** A Save card is its own exact card; every other ask is the page's. */
  const drawAsk = (ask: RequestRow, inStep?: boolean) => {
    const info = saveInfoOf(ask);
    if (!info) return renderAsk(ask, inStep);
    const s = saves[ask.id];
    return (
      <li key={ask.id}>
        <SaveCard
          ref={(node) => {
            if (node && focusSave.current === ask.id) {
              focusSave.current = null;
              node.focus();
            }
          }}
          {...saveCardProps(info)}
          phase={s && s.phase !== "gone" ? s.phase : "ask"}
          error={s?.error}
          onAllow={() => void allowSave(ask)}
          onCancel={() => void cancelSave(ask)}
          onShow={info.kind === "csv" ? () => void showSaved(info.path) : undefined}
          onDone={() => put(ask, "gone")}
        />
      </li>
    );
  };

  return (
    <div
      ref={page}
      className="chat"
      data-pane={pane}
      onKeyDown={(e) => {
        // The keyboard route to Undo (the toast never takes focus): Ctrl/Cmd+Z, except where the text box
        // keeps its own undo.
        if (!undo || e.shiftKey || e.altKey || !(e.ctrlKey || e.metaKey) || e.key.toLowerCase() !== "z") return;
        const el = e.target as HTMLElement;
        if (el.closest("textarea, input, [contenteditable]")) return;
        e.preventDefault();
        void restore();
      }}
    >
      <aside className="chat-list">
        <ChatList
          chats={summaries}
          selectedId={selected ?? undefined}
          loading={threads === null && !listError}
          error={listError}
          blocked={blocked}
          now={now}
          onOpen={open}
          onNew={startNew}
          onRename={(id, title) => void rename(id, title)}
          onDelete={(id) => void remove(id)}
          onRetry={() => void loadThreads()}
          onOpenSettings={onOpenSettings}
          onTurnOnWork={onTurnOnWork}
        />
      </aside>

      <div className="chat-main" ref={main}>
        <Button size="sm" variant="ghost" className="chat-back" icon={<ChevronLeft size={14} aria-hidden />} onClick={() => show("list")}>
          {t("agent.chat.page.back")}
        </Button>
        {notice && (
          <p className="chat-notice" role="alert">
            {notice}
          </p>
        )}
        <ChatThread
          title={view?.thread.title ?? t("agent.chat.page.newTitle")}
          turns={turns}
          renderAsk={drawAsk}
          onRetry={(job) => {
            const turn = turns.find((x) => x.id === job);
            if (turn) void send(turn.user, false);
          }}
          onContinue={(job) => void answerCeiling(job, true)}
          onStop={(job) => void answerCeiling(job, false)}
          onSaveCsv={(job, index, order) => void save(job, index, "csv", order)}
          onSaveNote={(job, index, order) => void save(job, index, "note", order)}
          copyBlocked={copyBlocked}
          ceiling={(view?.thread.messages ?? 0) >= CEILING_MESSAGES}
          onNew={startNew}
        />
        <Composer
          value={draft}
          onChange={setDraft}
          onSend={() => void send(draft, true)}
          onStop={() => void stop()}
          onEscape={() => main.current?.querySelector<HTMLElement>("#chat-thread-title")?.focus()}
          running={running}
          limit={MAX_JOB_CHARS}
          blocked={blocked}
          onOpenSettings={onOpenSettings}
          onTurnOnWork={onTurnOnWork}
        />
      </div>

      {undo && (
        <Toast
          message={t("agent.chat.page.deleted")}
          actionLabel={t("agent.chat.page.undo")}
          onAction={() => void restore()}
          onDismiss={() => setUndo(null)}
          durationMs={UNDO_MS}
        />
      )}
    </div>
  );
}
