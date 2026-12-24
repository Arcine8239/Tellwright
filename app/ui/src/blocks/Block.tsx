// One dashboard block: checks its fields against the catalogue, then shows the block or one of its
// states (loading, error, empty, invalid, unsupported). Works on the dashboard ("app") and pinned ("hud").
import { Component, useCallback, useMemo, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { CircleAlert, Puzzle, RotateCcw } from "lucide-react";
import { Line } from "../design/line/Line";
import { parseBlock } from "./catalogue";
import { RENDERERS } from "./registry";
import { useNow } from "./parts";
import { useEntrance } from "./motion";
import { isFigure } from "./look";
import type { BlockProps } from "./types";
import { patchUpdater, replaceUpdater, type Edit, type Replace } from "./edits";
import "./blocks.css";

/** One block that throws while drawing shows its own error, never takes the dashboard down (SM4). */
class Boundary extends Component<{ fallback: ReactNode; children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

/** Blocks the user fills in themselves: when editable and empty they show their add control, not a dead end (CR4). */
const ADD_WHEN_EMPTY = new Set(["checklist", "notes_table"]);

/** Blocks whose required `title` is their content, so the frame doesn't repeat it as a heading. */
const OWN_TITLE = new Set(["link"]);

export function Block({ type, fields, variant, onChange, actions, now: fixedNow }: BlockProps) {
  const { t } = useTranslation();
  const parsed = useMemo(() => parseBlock(type, fields), [type, fields]);
  const f = parsed.ok ? parsed.fields : undefined;
  const now = useNow(type, f, fixedNow);
  const hud = variant === "hud";
  // Which block this is, as far as it can say: enough to draw itself in only on the first visit.
  const entering = useEntrance(`${variant}:${type}:${(f?.title ?? f?.label ?? "") as string}`);
  // Edits go to the host as updaters, applied to its latest fields (CR1).
  const edit = useCallback((e: Edit) => onChange?.(patchUpdater(type, e)), [onChange, type]);
  const set = useCallback((next: Replace) => onChange?.(replaceUpdater(type, next)), [onChange, type]);

  const cls = `wb wb--${variant} wb-type-${type}${isFigure(type) ? " is-figure" : ""}${f?.accent ? ` wb-accent-${f.accent}` : ""}`;

  if (!parsed.ok && parsed.reason === "unknown_type") {
    return (
      <section className={`${cls} wb-state`} data-block={type} data-state="unsupported">
        <Puzzle size={20} aria-hidden className="wb-state-icon" />
        <p className="wb-state-title">{t("blocks.state.unsupported")}</p>
        {!hud && <p className="wb-state-hint">{t("blocks.state.unsupportedHint", { type })}</p>}
      </section>
    );
  }
  if (!parsed.ok) {
    return (
      <section className={`${cls} wb-state`} data-block={type} data-state="invalid" role="alert">
        <CircleAlert size={20} aria-hidden className="wb-state-icon wb-tone-danger" />
        <p className="wb-state-title">{t("blocks.state.invalid")}</p>
        {!hud && (
          <details className="wb-state-details">
            <summary>{t("blocks.state.details")}</summary>
            <ul>
              {parsed.issues.slice(0, 8).map((i) => (
                <li key={i}>{i}</li>
              ))}
            </ul>
          </details>
        )}
      </section>
    );
  }

  const { def } = parsed;
  const fields_ = parsed.fields as Record<string, any>;
  const title = fields_.title as string | undefined;
  const header = title && !OWN_TITLE.has(def.type) ? (
    <header className="wb-head">
      <h3 className="wb-title">{title}</h3>
      {fields_.subtitle && !hud && <p className="wb-subtitle">{fields_.subtitle}</p>}
    </header>
  ) : null;

  let body: React.ReactNode;
  let state = "ready";
  if (fields_.status?.state === "loading") {
    state = "loading";
    body = (
      <div className="wb-loading" aria-busy="true">
        <span>{fields_.status.message || t("blocks.state.loading")}</span>
        {/* A job is running, so this may move; the line stops by itself in a hidden window. */}
        <Line state="thinking" label="" height={hud ? 16 : 28} />
      </div>
    );
  } else if (fields_.status?.state === "error") {
    state = "error";
    body = (
      <div className="wb-error" role="alert">
        <p>
          <CircleAlert size={16} aria-hidden className="wb-tone-danger" />
          <span>{fields_.status.message || t("blocks.state.error")}</span>
        </p>
        {!hud && ((fields_.status.job_id && actions.retryJob) || actions.refreshBlock) && (
          <button
            type="button"
            className="wb-btn"
            // By job id or block id, never with job text from the block (SM2, #19).
            onClick={() =>
              fields_.status.job_id && actions.retryJob ? actions.retryJob(fields_.status.job_id) : actions.refreshBlock?.()
            }
          >
            <RotateCcw size={14} aria-hidden />
            {t("blocks.state.retry")}
          </button>
        )}
      </div>
    );
  } else if (def.isEmpty?.(fields_) && !(onChange && !hud && ADD_WHEN_EMPTY.has(def.type))) {
    state = "empty";
    body = (
      <div className="wb-empty">
        <p>{t(`blocks.empty.${def.type}`, { defaultValue: t("blocks.empty.default") })}</p>
      </div>
    );
  } else {
    const R = RENDERERS[def.type];
    body = (
      <Boundary
        fallback={
          <div className="wb-error" role="alert">
            <p>
              <CircleAlert size={16} aria-hidden className="wb-tone-danger" />
              <span>{t("blocks.state.crashed")}</span>
            </p>
          </div>
        }
      >
        <R
          f={fields_}
          hud={hud}
          edit={onChange ? edit : undefined}
          set={onChange ? set : undefined}
          actions={actions}
          now={now}
          t={t}
        />
      </Boundary>
    );
  }

  return (
    <section
      className={cls}
      data-block={type}
      data-state={state}
      data-enter={entering || undefined}
      aria-label={title || def.title}
    >
      {header}
      <div className="wb-body">{body}</div>
    </section>
  );
}
