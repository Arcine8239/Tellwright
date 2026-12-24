// The dashboard's look: tabs, the block grid, each block's frame (pin, remove) and every state.
// Presentational only: state in, handlers out. Blocks render through the Component Library's <Block/>.
import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { CircleAlert, Pin, PinOff, RotateCcw, Trash2, X } from "lucide-react";
import type { BlockRow } from "@/bindings";
import { Block } from "@/blocks/Block";
import { BLOCK_BY_TYPE } from "@/blocks/catalogue";
import type { BlockHostActions, HostResult } from "@/blocks/types";
import { gridSpan, type DashboardState, type NoticeKind } from "./store";
import "./dashboard.css";
import { Line } from "../../design/line/Line";

export interface DashboardHandlers {
  select(tab: number): void;
  retry(): void;
  /** A user edit, as complib's updater: apply it to the block's latest fields (BlockProps.onChange). */
  edit(id: number, update: (latest: Record<string, unknown>) => Record<string, unknown>): void;
  /** Asks the agent to refresh one block (its error state's Retry when there's no job to re-run). */
  refresh(id: number): HostResult;
  /** Re-runs the job a block failed on (the core checks the block names that job). */
  retryJob(id: number, jobId: string): HostResult;
  /** A host action this block asked for failed: show it next to the block. */
  failed(id: number, kind: NoticeKind): void;
  setPinned(id: number, pinned: boolean): void;
  remove(id: number): void;
  dismiss(): void;
  /** Opens the agent panel (the first-run empty state's one action). */
  openAgent(): void;
  actions: BlockHostActions;
}

/** What a block is called in its controls: its title, its label, else its type's name. */
function nameOf(b: BlockRow): string {
  const f = (b.fields ?? {}) as { title?: unknown; label?: unknown };
  for (const v of [f.title, f.label]) if (typeof v === "string" && v.trim()) return v.trim();
  return BLOCK_BY_TYPE.get(b.block_type)?.title ?? b.block_type;
}

/**
 * The host's actions for one block: refreshBlock knows which block it is, and any action that fails
 * is reported next to this block (the result still reaches the block, e.g. a form's "Sent").
 */
export const blockActions = (h: DashboardHandlers, id: number): BlockHostActions => {
  const watch = (result: HostResult, kind: NoticeKind): HostResult => {
    if (!result) return result;
    return result.then(
      (ok) => (ok || h.failed(id, kind), ok),
      () => (h.failed(id, kind), false),
    );
  };
  return {
    sendJob: (text) => watch(h.actions.sendJob(text), "send"),
    openUrl: (url) => watch(h.actions.openUrl(url), "open"),
    copyText: (text) => watch(h.actions.copyText(text), "copy"),
    revealFile: (path) => watch(h.actions.revealFile(path), "reveal"),
    // The picture's own placeholder says when it couldn't be loaded.
    loadImage: h.actions.loadImage,
    refreshBlock: () => watch(h.refresh(id), "refresh"),
    retryJob: (jobId) => watch(h.retryJob(id, jobId), "retry"),
  };
};

/** What went wrong in words, and the fix; the core's own text, if any, as a quieter detail line. */
function Problem({ kind, detail }: { kind: NoticeKind | "load" | "tab" | "hud"; detail?: string }) {
  const { t } = useTranslation();
  return (
    <>
      <span>{t(`dashboard.failed.${kind}`)}</span>
      {detail && <span className="dash-detail">{t("dashboard.detail", { error: detail })}</span>}
    </>
  );
}

function Tabs({ state, h }: { state: DashboardState; h: DashboardHandlers }) {
  const { t } = useTranslation();
  const ids = state.tabs.map((x) => x.id);
  // Arrow keys move between tabs, Home and End jump (the WAI-ARIA tabs pattern).
  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const i = ids.indexOf(state.tab ?? -1);
    const to =
      e.key === "ArrowRight" ? ids[(i + 1) % ids.length]
      : e.key === "ArrowLeft" ? ids[(i - 1 + ids.length) % ids.length]
      : e.key === "Home" ? ids[0]
      : e.key === "End" ? ids[ids.length - 1]
      : undefined;
    if (to === undefined) return;
    e.preventDefault();
    h.select(to);
    requestAnimationFrame(() => document.getElementById(`dash-tab-${to}`)?.focus());
  };
  return (
    <div role="tablist" aria-label={t("dashboard.tabs")} className="w-tabs dash-tabs" onKeyDown={onKey}>
      {state.tabs.map((tab) => (
        <button
          key={tab.id}
          id={`dash-tab-${tab.id}`}
          type="button"
          role="tab"
          aria-selected={tab.id === state.tab}
          aria-controls="dash-panel"
          tabIndex={tab.id === state.tab ? 0 : -1}
          className="w-tab"
          onClick={() => h.select(tab.id)}
        >
          {tab.name}
        </button>
      ))}
    </div>
  );
}

function Frame({ b, h, notice, now }: { b: BlockRow; h: DashboardHandlers; notice?: DashboardState["notice"]; now?: number }) {
  const { t } = useTranslation();
  const [confirming, setConfirming] = useState(false);
  // VC batch 6 M26: the confirm takes focus (Keep, autoFocus); closing it gives focus back to Remove.
  const removeButton = useRef<HTMLButtonElement>(null);
  const wasConfirming = useRef(false);
  useEffect(() => {
    if (wasConfirming.current && !confirming) removeButton.current?.focus();
    wasConfirming.current = confirming;
  }, [confirming]);
  const name = nameOf(b);
  const size = gridSpan(b.block_type, b.fields);
  return (
    <div className={`dash-cell dash-span-${size}${b.pinned ? " is-pinned" : ""}`} data-block-id={b.id}>
      <Block type={b.block_type} fields={b.fields} variant="app" actions={blockActions(h, b.id)} now={now} onChange={(u) => h.edit(b.id, u)} />
      <div
        className="dash-tools"
        data-open={confirming || undefined}
        onKeyDown={(e) => {
          // M26: Escape closes the confirm as Keep does.
          if (confirming && e.key === "Escape") {
            e.preventDefault();
            setConfirming(false);
          }
        }}
      >
        {confirming ? (
          <>
            <span className="dash-confirm">{t("dashboard.removeAsk")}</span>
            <button type="button" className="dash-tool dash-tool--danger" onClick={() => (setConfirming(false), h.remove(b.id))}>
              {t("dashboard.removeYes")}
            </button>
            <button type="button" className="dash-tool" onClick={() => setConfirming(false)} autoFocus>
              {t("dashboard.removeNo")}
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className="dash-tool dash-tool--icon"
              aria-pressed={b.pinned}
              aria-label={t(b.pinned ? "dashboard.unpin" : "dashboard.pin", { name })}
              title={t(b.pinned ? "dashboard.unpin" : "dashboard.pin", { name })}
              onClick={() => h.setPinned(b.id, !b.pinned)}
            >
              {b.pinned ? <PinOff size={16} aria-hidden /> : <Pin size={16} aria-hidden />}
            </button>
            <button
              ref={removeButton}
              type="button"
              className="dash-tool dash-tool--icon"
              aria-label={t("dashboard.remove", { name })}
              title={t("dashboard.remove", { name })}
              onClick={() => setConfirming(true)}
            >
              <Trash2 size={16} aria-hidden />
            </button>
          </>
        )}
      </div>
      {notice && (
        <div className="dash-notice" role="alert">
          <span className="dash-notice__text">
            <Problem kind={notice.kind} detail={notice.error} />
          </span>
          <button type="button" className="dash-tool dash-tool--icon" aria-label={t("dashboard.dismiss")} title={t("dashboard.dismiss")} onClick={h.dismiss}>
            <X size={14} aria-hidden />
          </button>
        </div>
      )}
    </div>
  );
}

/** The page's heading (D-1, design pass): every state has it, as Meetings and Your words do. */
function Heading() {
  const { t } = useTranslation();
  return <h1 className="w-title dash-title">{t("dashboard.title")}</h1>;
}

/**
 * The core's own words for a failure, kept for support behind a closed disclosure (D-2): the
 * message above says what to do, and the raw text never shows unless asked for.
 */
function Details({ error }: { error: string }) {
  const { t } = useTranslation();
  return (
    <details className="dash-detail">
      <summary>{t("dashboard.showDetails")}</summary>
      <p>{error}</p>
    </details>
  );
}

export function DashboardView({
  state,
  h,
  now,
  top,
}: {
  state: DashboardState;
  h: DashboardHandlers;
  now?: number;
  /** Home's greeting and what needs the user (home.tsx), in place of the plain heading. */
  top?: ReactNode;
}) {
  const { t } = useTranslation();
  const heading = top ?? <Heading />;
  if (state.phase === "error")
    return (
      <div className="dash" data-testid="route-dashboard">
        {heading}
        <div className="dash-message" role="alert">
          <CircleAlert size={20} aria-hidden className="dash-message__icon" />
          <p className="dash-message__title">{t("dashboard.errorTitle")}</p>
          <p className="dash-message__body">{t("dashboard.errorBody")}</p>
          {state.error && <Details error={state.error} />}
          <button type="button" className="w-btn w-btn--primary dash-action" onClick={h.retry}>
            <RotateCcw size={16} aria-hidden />
            {t("dashboard.retry")}
          </button>
        </div>
      </div>
    );
  if (state.phase === "loading" && state.tabs.length === 0)
    return (
      <div className="dash" data-testid="route-dashboard">
        {heading}
        <div className="dash-grid" aria-busy="true" aria-label={t("dashboard.loading")}>
          {(["m", "s", "s", "wide"] as const).map((s, i) => (
            <div key={i} className={`dash-cell dash-span-${s} dash-skeleton`} />
          ))}
        </div>
      </div>
    );
  if (state.tabs.length === 0)
    return (
      <div className="dash" data-testid="route-dashboard">
        {heading}
        <div className="dash-empty">
          <Line state="empty" label="" height={28} />
          <p className="dash-empty__say">{t("dashboard.emptyTitle")}</p>
          <p className="dash-empty__example">{t("dashboard.emptyExample")}</p>
          <button type="button" className="w-btn w-btn--primary dash-action" onClick={h.openAgent}>
            {t("dashboard.askAgent")}
          </button>
        </div>
      </div>
    );
  const tabName = state.tabs.find((x) => x.id === state.tab)?.name ?? "";
  return (
    <div className="dash" data-testid="route-dashboard">
      {heading}
      <Tabs state={state} h={h} />
      <div
        id="dash-panel"
        role="tabpanel"
        aria-labelledby={state.tab != null ? `dash-tab-${state.tab}` : undefined}
        aria-busy={state.phase === "loading" || undefined}
        className="dash-panel"
      >
        {state.blocks.length === 0 ? (
          state.phase === "loading" ? (
            // Switching tabs: placeholder cards, never a blank panel.
            <div className="dash-grid" aria-label={t("dashboard.loading")}>
              {(["m", "s", "s"] as const).map((s, i) => (
                <div key={i} className={`dash-cell dash-span-${s} dash-skeleton`} />
              ))}
            </div>
          ) : state.tabError ? (
            <div className="dash-message dash-message--tab" role="alert">
              <p className="dash-message__title">{t("dashboard.tabErrorTitle", { name: tabName })}</p>
              <p className="dash-message__body">{t("dashboard.failed.tab")}</p>
              <Details error={state.tabError} />
              <button type="button" className="w-btn w-btn--primary dash-action" onClick={h.retry}>
                <RotateCcw size={16} aria-hidden />
                {t("dashboard.retry")}
              </button>
            </div>
          ) : (
            <div className="dash-empty">
              <Line state="empty" label="" height={28} />
              <p className="dash-empty__say">{t("dashboard.tabEmptyTitle", { name: tabName })}</p>
              <p className="dash-empty__example">{t("dashboard.tabEmptyBody")}</p>
            </div>
          )
        ) : (
          <div className="dash-grid">
            {state.blocks.map((b) => (
              <Frame key={b.id} b={b} h={h} now={now} notice={state.notice?.block === b.id ? state.notice : undefined} />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * The pinned-HUD window: each pinned block in its compact layout. Nothing pinned, nothing drawn; but a
 * failed read or action shows one compact line with Try again (`problem`), never a silently empty window.
 */
export function HudView({
  blocks,
  h,
  now,
  problem,
  onRetry,
}: {
  blocks: BlockRow[];
  h: DashboardHandlers;
  now?: number;
  problem?: NoticeKind | "hud";
  onRetry?: () => void;
}) {
  const { t } = useTranslation();
  if (blocks.length === 0 && !problem) return null;
  return (
    <div className="dash-hud" data-testid="hud">
      {problem && (
        <div className="dash-hud-item dash-hud-problem" role="alert">
          <CircleAlert size={14} aria-hidden />
          <span className="dash-notice__text">
            <Problem kind={problem} />
          </span>
          {onRetry && (
            <button type="button" className="dash-tool" onClick={onRetry}>
              <RotateCcw size={14} aria-hidden />
              {t("dashboard.retry")}
            </button>
          )}
        </div>
      )}
      {blocks.map((b) => (
        <div key={b.id} className="dash-hud-item" data-block-id={b.id}>
          <Block type={b.block_type} fields={b.fields} variant="hud" actions={blockActions(h, b.id)} now={now} onChange={(u) => h.edit(b.id, u)} />
          <button
            type="button"
            className="dash-tool dash-tool--icon dash-hud-unpin"
            aria-label={t("dashboard.unpin", { name: nameOf(b) })}
            title={t("dashboard.unpin", { name: nameOf(b) })}
            onClick={() => h.setPinned(b.id, false)}
          >
            <PinOff size={14} aria-hidden />
          </button>
        </div>
      ))}
    </div>
  );
}
