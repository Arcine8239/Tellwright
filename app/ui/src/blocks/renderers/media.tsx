import { useState, type ReactNode } from "react";
import type { TFunction } from "i18next";
import {
  Sun,
  CloudSun,
  Cloud,
  CloudRain,
  CloudDrizzle,
  CloudLightning,
  CloudSnow,
  CloudFog,
  Wind,
  ExternalLink,
  FileText,
  FolderOpen,
  ImageOff,
  Mail,
  MapPin,
  Phone,
  Play,
  Copy,
} from "lucide-react";
import { More, ExtLink, IconButton, fmtRelative, type Renderer, type RendererProps } from "../parts";
import type { BlockHostActions } from "../types";
import { IconTile, LetterTile } from "../icons";
import { Roll, Rows } from "../motion";
import { Tile } from "../../design/primitives";
import { clip, domainOf, fmtBytes, isHttpsUrl, numSize, rangeSpan, rowKeys } from "../logic";

const WEATHER = {
  clear: Sun,
  partly_cloudy: CloudSun,
  cloudy: Cloud,
  rain: CloudRain,
  showers: CloudDrizzle,
  storm: CloudLightning,
  snow: CloudSnow,
  fog: CloudFog,
  wind: Wind,
};

/**
 * A remote picture's bytes, once the user asked for them (vb-bl-imgexfil-H1, d237). They are kept with the
 * address they were asked for, so a changed address starts again: nothing loads by itself.
 */
function useClickToLoad(src: string, actions: BlockHostActions) {
  const [asked, setAsked] = useState<{ src: string; data?: string; busy: boolean }>();
  const mine = asked?.src === src ? asked : undefined;
  const done = (data?: string) => setAsked((now) => (now?.src === src ? { src, data, busy: false } : now));
  return {
    data: mine?.data,
    busy: mine?.busy ?? false,
    failed: mine !== undefined && !mine.busy && !mine.data,
    load() {
      if (!actions.loadImage || mine?.busy) return;
      setAsked({ src, busy: true });
      void actions.loadImage(src).then(done, () => done());
    },
    /** The bytes didn't draw. */
    broke: () => done(),
  };
}

const hostOf = (url: string) => {
  try {
    return new URL(url).hostname;
  } catch {
    return "";
  }
};

/** Stands where a remote picture would be, and names the host it would come from. */
function LoadPicture({ src, picture, t, className }: { src: string; picture: ReturnType<typeof useClickToLoad>; t: TFunction; className?: string }) {
  return (
    <button
      type="button"
      className={`wb-img-load ${className ?? ""}`}
      title={src}
      disabled={picture.busy}
      onClick={(e) => {
        e.stopPropagation();
        picture.load();
      }}
    >
      <ImageOff size={18} aria-hidden />
      <span>{t(picture.failed ? "blocks.picture.failed" : "blocks.picture.load", { host: hostOf(src) })}</span>
    </button>
  );
}

/** A remote picture, shown only after a click. `wrap` goes round the loaded picture (its link). */
function Img({
  src,
  alt,
  fit,
  className,
  actions,
  t,
  wrap = (picture) => picture,
}: {
  src: string;
  alt: string;
  fit?: string;
  className?: string;
  actions: BlockHostActions;
  t: TFunction;
  wrap?: (picture: ReactNode) => ReactNode;
}) {
  const picture = useClickToLoad(src, actions);
  if (!isHttpsUrl(src))
    return (
      <div className={`wb-img-broken ${className ?? ""}`} role="img" aria-label={alt}>
        <ImageOff size={18} aria-hidden />
      </div>
    );
  if (!picture.data) return <LoadPicture src={src} picture={picture} t={t} className={className} />;
  return wrap(<img src={picture.data} alt={alt} className={`${className ?? ""} wb-fit-${fit ?? "cover"}`} onError={picture.broke} />);
}

/** An embed's card opens its page; its thumbnail loads from a button of its own, under the card. */
function Embed({ f, hud, actions, t }: RendererProps) {
  const thumbnail = !hud && isHttpsUrl(f.thumbnail) ? f.thumbnail : undefined;
  const picture = useClickToLoad(thumbnail ?? "", actions);
  return (
    <div className="wb-embed-wrap">
      <button type="button" className={`wb-embed is-${f.kind}`} onClick={() => actions.openUrl(f.url)}>
        {thumbnail && picture.data ? (
          <img src={picture.data} alt="" className="wb-embed-thumb wb-fit-cover" onError={picture.broke} />
        ) : (
          <span className="wb-embed-thumb wb-embed-thumb--blank" aria-hidden>
            {f.kind === "video" || f.kind === "audio" ? <Play size={20} /> : <ExternalLink size={18} />}
          </span>
        )}
        <span className="wb-embed-text">
          <span className="wb-meta">
            {f.provider ?? domainOf(f.url)}
            {f.duration ? ` · ${f.duration}` : ""}
          </span>
          {!hud && f.description && <span className="wb-meta wb-clamp-2">{f.description}</span>}
          <span className="wb-embed-open">{t(`blocks.embed.open.${f.kind}`)}</span>
        </span>
      </button>
      {thumbnail && !picture.data && <LoadPicture src={thumbnail} picture={picture} t={t} className="wb-img-load--line" />}
    </div>
  );
}

function Weather({ f, hud, now, t }: RendererProps) {
  const I = WEATHER[f.condition as keyof typeof WEATHER];
  const deg = (v: number) => `${Math.round(v)}°`;
  const days = (f.forecast ?? []) as { day: string; condition: string; high: number; low: number }[];
  const min = Math.min(...days.map((d) => d.low));
  const max = Math.max(...days.map((d) => d.high));
  return (
    <div className={`wb-weather is-${f.condition}`}>
      <div className="wb-weather-now">
        <div>
          <p className="wb-stat-label">{f.location}</p>
          <p className="wb-stat-value wb-num is-xl">
            <Roll text={deg(f.temp)} />
            <span className="wb-unit">{f.unit}</span>
          </p>
          <p className="wb-weather-words">{t(`blocks.weather.${f.condition}`)}</p>
        </div>
        <I size={hud ? 32 : 64} strokeWidth={1.25} aria-hidden className="wb-weather-icon" />
      </div>
      {!hud && (
        <dl className="wb-weather-facts">
          {f.high !== undefined && f.low !== undefined && (
            <div>
              <dt>{t("blocks.weather.highLow")}</dt>
              <dd className="wb-num">{`${deg(f.high)} / ${deg(f.low)}`}</dd>
            </div>
          )}
          {f.feels_like !== undefined && (
            <div>
              <dt>{t("blocks.weather.feelsLike")}</dt>
              <dd className="wb-num">{deg(f.feels_like)}</dd>
            </div>
          )}
          {f.rain_chance !== undefined && (
            <div>
              <dt>{t("blocks.weather.rain_chance")}</dt>
              <dd className="wb-num">{`${Math.round(f.rain_chance)}%`}</dd>
            </div>
          )}
          {f.humidity !== undefined && (
            <div>
              <dt>{t("blocks.weather.humidity")}</dt>
              <dd className="wb-num">{`${Math.round(f.humidity)}%`}</dd>
            </div>
          )}
          {f.wind && (
            <div>
              <dt>{t("blocks.weather.wind_speed")}</dt>
              <dd>{f.wind}</dd>
            </div>
          )}
        </dl>
      )}
      {/* Each day's low to high as a line on one shared scale, so warm and cold days compare at a glance. */}
      {!hud && days.length > 0 && (
        <ul className="wb-forecast wb-num">
          {days.map((d, i) => {
            const D = WEATHER[d.condition as keyof typeof WEATHER];
            const { start, size } = rangeSpan(d.low, d.high, min, max);
            return (
              <li key={i}>
                <span className="wb-forecast-day">{d.day}</span>
                <D size={18} strokeWidth={1.75} aria-label={t(`blocks.weather.${d.condition}`)} role="img" />
                <span className="wb-meta">{deg(d.low)}</span>
                <span className="wb-range" aria-hidden>
                  <i style={{ left: `${start}%`, width: `${size}%` }} />
                </span>
                <span>{deg(d.high)}</span>
              </li>
            );
          })}
        </ul>
      )}
      {!hud && f.updated_at && <p className="wb-meta">{t("blocks.updated", { when: fmtRelative(f.updated_at, now) })}</p>}
    </div>
  );
}

export const mediaRenderers: Record<string, Renderer> = {
  link: ({ f, hud, actions }) => (
    <ExtLink url={f.url} actions={actions} className="wb-linkcard">
      <LetterTile of={domainOf(f.url)} letters={domainOf(f.url).charAt(0).toUpperCase()} />
      <span className="wb-linkcard-title">{f.title}</span>
      {!hud && f.description && <span className="wb-linkcard-text">{f.description}</span>}
      <span className="wb-linkcard-site">
        {domainOf(f.url)}
        <ExternalLink size={15} aria-hidden />
      </span>
    </ExtLink>
  ),

  bookmarks: ({ f, hud, actions, t }) => {
    const { shown, more } = clip(f.links as { title: string; url: string; note?: string }[], hud ? 4 : 100);
    const keys = rowKeys(shown, (l) => l.url);
    return (
      <>
        <Rows order={keys} className="wb-bookmarks wb-rows">
          {shown.map((l, i) => (
            <li key={keys[i]} data-row={keys[i]}>
              <LetterTile of={domainOf(l.url)} letters={domainOf(l.url).charAt(0).toUpperCase()} />
              <div className="wb-rich-main">
                <ExtLink url={l.url} actions={actions}>
                  {l.title}
                </ExtLink>
                {!hud && <p className="wb-meta">{l.note ?? domainOf(l.url)}</p>}
              </div>
            </li>
          ))}
        </Rows>
        <More n={more} t={t} />
      </>
    );
  },

  image: ({ f, hud, actions, t }) => (
    <figure className="wb-image">
      <Img
        src={f.src}
        alt={f.alt}
        fit={f.fit}
        className={hud ? "is-hud" : ""}
        actions={actions}
        t={t}
        wrap={(picture) => (
          <ExtLink url={f.link} actions={actions}>
            {picture}
          </ExtLink>
        )}
      />
      {f.caption && !hud && <figcaption className="wb-meta">{f.caption}</figcaption>}
    </figure>
  ),

  gallery: ({ f, hud, actions, t }) => {
    const { shown, more } = clip(f.images as { src: string; alt: string; caption?: string }[], hud ? 4 : 40);
    return (
      <>
        <ul className="wb-gallery">
          {shown.map((im, i) => (
            <li key={i}>
              <Img src={im.src} alt={im.alt} actions={actions} t={t} />
              {!hud && im.caption && <span className="wb-meta">{im.caption}</span>}
            </li>
          ))}
        </ul>
        <More n={more} t={t} />
      </>
    );
  },

  embed: (props) => <Embed {...props} />,

  file: ({ f, hud, actions, t }) => (
    <div className="wb-file">
      <Tile area="agent">
        <FileText strokeWidth={2} />
      </Tile>
      <div className="wb-rich-main">
        <p className="wb-strong wb-clamp-2">{f.name}</p>
        {!hud && (
          <p className="wb-meta">
            {[f.kind, f.size_bytes !== undefined ? fmtBytes(f.size_bytes) : undefined].filter(Boolean).join(" · ")}
          </p>
        )}
      </div>
      <IconButton label={t("blocks.file.reveal")} onClick={() => actions.revealFile(f.path)}>
        <FolderOpen size={18} aria-hidden />
      </IconButton>
    </div>
  ),

  contact: ({ f, hud, actions, t }) => (
    <div className="wb-contact">
      <div className="wb-contact-head">
        <span className="wb-avatar" aria-hidden>
          {f.name
            .split(/\s+/)
            .map((w: string) => w[0])
            .slice(0, 2)
            .join("")
            .toUpperCase()}
        </span>
        <div>
          <p className="wb-lead">{f.name}</p>
          {(f.role || f.org) && <p className="wb-meta">{[f.role, f.org].filter(Boolean).join(", ")}</p>}
        </div>
      </div>
      {!hud && (
        <ul className="wb-contact-ways">
          {f.email && (
            <li>
              <Mail size={16} aria-hidden />
              <span>{f.email}</span>
              <IconButton label={t("blocks.copyValue", { name: f.email })} onClick={() => actions.copyText(f.email)}>
                <Copy size={16} aria-hidden />
              </IconButton>
            </li>
          )}
          {f.phone && (
            <li>
              <Phone size={16} aria-hidden />
              <span className="wb-num">{f.phone}</span>
              <IconButton label={t("blocks.copyValue", { name: f.phone })} onClick={() => actions.copyText(f.phone)}>
                <Copy size={16} aria-hidden />
              </IconButton>
            </li>
          )}
        </ul>
      )}
      {!hud && f.note && <p className="wb-meta">{f.note}</p>}
    </div>
  ),

  location: ({ f, hud, actions, t }) => (
    <div className="wb-location">
      <Tile area="meetings">
        <MapPin strokeWidth={2} />
      </Tile>
      <div className="wb-rich-main">
        <p className="wb-lead">{f.name}</p>
        {f.address && <p className="wb-meta">{f.address}</p>}
        {!hud && f.hours && <p className="wb-meta">{f.hours}</p>}
        {!hud && f.note && <p className="wb-meta">{f.note}</p>}
        {f.maps_url && (
          <ExtLink url={f.maps_url} actions={actions} className="wb-btn">
            {t("blocks.location.open")}
          </ExtLink>
        )}
      </div>
    </div>
  ),

  headlines: ({ f, hud, actions, now, t }) => {
    const { shown, more } = clip(f.items as any[], hud ? 3 : 50);
    const keys = rowKeys(shown, (h) => h.title);
    return (
      <>
        <Rows order={keys} className="wb-headlines">
          {shown.map((h, i) => (
            <li key={keys[i]} data-row={keys[i]}>
              <ExtLink url={h.url} actions={actions} className="wb-headline">
                {h.title}
              </ExtLink>
              {(h.source || h.at) && (
                <p className="wb-meta">{[h.source, h.at ? fmtRelative(h.at, now) : undefined].filter(Boolean).join(" · ")}</p>
              )}
              {!hud && h.summary && <p className="wb-meta wb-clamp-2">{h.summary}</p>}
            </li>
          ))}
        </Rows>
        <More n={more} t={t} />
      </>
    );
  },

  weather: Weather,

  info_tile: ({ f, hud, actions }) => (
    <div className="wb-info">
      <p className="wb-stat-label">
        <IconTile name={f.icon} />
        <span>{f.label}</span>
      </p>
      <ExtLink url={f.url} actions={actions} className={`wb-stat-value is-${numSize(f.value)}`}>
        {f.value}
      </ExtLink>
      {f.caption && !hud && <p className="wb-meta">{f.caption}</p>}
    </div>
  ),
};
