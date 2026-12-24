import { Copy, Info, Lightbulb, CircleCheck, TriangleAlert, OctagonAlert } from "lucide-react";
import { Md, Pill, IconButton, type Renderer } from "../parts";
import { clip } from "../logic";

const CALLOUT_ICON = { info: Info, tip: Lightbulb, success: CircleCheck, warning: TriangleAlert, danger: OctagonAlert };

export const textRenderers: Record<string, Renderer> = {
  text: ({ f, hud, actions }) => <Md text={f.body} actions={actions} className={hud ? "wb-clamp-4" : ""} />,

  heading: ({ f, hud }) => (
    <div className="wb-heading">
      <h2 className="wb-heading-text">{f.text}</h2>
      {f.caption && !hud && <p className="wb-heading-caption">{f.caption}</p>}
    </div>
  ),

  note: ({ f, hud, actions }) => (
    <div className={`wb-note wb-note-${f.color ?? "yellow"}${(f.body as string).length <= 90 ? " is-short" : ""}`}>
      <Md text={f.body} actions={actions} className={hud ? "wb-clamp-4" : ""} />
    </div>
  ),

  quote: ({ f, hud }) => (
    <figure className="wb-quote">
      <blockquote className={hud ? "wb-clamp-3" : ""}>{f.text}</blockquote>
      {(f.author || f.source) && (
        <figcaption>
          {f.author}
          {f.author && f.source && !hud ? ", " : ""}
          {!hud && f.source && <cite>{f.source}</cite>}
        </figcaption>
      )}
    </figure>
  ),

  callout: ({ f, hud, actions }) => {
    const I = CALLOUT_ICON[f.tone as keyof typeof CALLOUT_ICON];
    return (
      <div className={`wb-callout wb-callout-${f.tone}`} role={f.tone === "danger" ? "alert" : undefined}>
        <span className="wb-callout-icon" aria-hidden>
          <I size={hud ? 16 : 20} strokeWidth={2} />
        </span>
        <Md text={f.body} actions={actions} className={hud ? "wb-clamp-3" : ""} />
      </div>
    );
  },

  code: ({ f, hud, actions, t }) => (
    <div className="wb-code">
      {!hud && (
        <div className="wb-code-bar">
          <span>{f.filename ?? f.language}</span>
          <IconButton label={t("blocks.copy")} onClick={() => actions.copyText(f.code)}>
            <Copy size={16} aria-hidden />
          </IconButton>
        </div>
      )}
      <pre className={hud ? "wb-clamp-6" : ""}>
        <code>{f.code}</code>
      </pre>
      {hud && (
        <IconButton label={t("blocks.copy")} onClick={() => actions.copyText(f.code)}>
          <Copy size={16} aria-hidden />
        </IconButton>
      )}
    </div>
  ),

  divider: ({ f }) => (
    <div className="wb-divider" role="separator">
      {f.label && <span>{f.label}</span>}
    </div>
  ),

  tags: ({ f, hud, t }) => {
    const { shown, more } = clip(f.tags as { label: string; tone?: string }[], hud ? 6 : 60);
    return (
      <div className="wb-tags">
        {shown.map((tag, i) => (
          <Pill key={i} tone={tag.tone}>
            {tag.label}
          </Pill>
        ))}
        {more > 0 && <Pill>{t("blocks.moreShort", { count: more })}</Pill>}
      </div>
    );
  },
};
