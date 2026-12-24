import { type HTMLAttributes, type ReactNode } from "react";
import { cx } from "./cx";
import { PenTitle } from "./Pen";

/** The areas, one colour each; a page or window says which it is with `data-area`. */
export type Area = "home" | "meetings" | "dictation" | "agent" | "settings";
export type TileArea = Area | "pink" | "teal";

/** An icon on its colour. Identity only: a tile's colour never says a status. */
export const Tile = ({ area, className, children, ...rest }: HTMLAttributes<HTMLSpanElement> & { area: TileArea }) => (
  <span className={cx("w-tile", className)} data-tile={area} aria-hidden="true" {...rest}>
    {children}
  </span>
);

/** The area's colours under white words. Its title is Newsreader and large, so white reads on it. */
export const Banner = ({ title, className, children, ...rest }: Omit<HTMLAttributes<HTMLDivElement>, "title"> & { title: ReactNode }) => (
  <div className={cx("w-banner", className)} {...rest}>
    <p className="w-banner__title">{title}</p>
    {children}
  </div>
);

export interface PageProps extends Omit<HTMLAttributes<HTMLDivElement>, "title"> {
  title: ReactNode;
  /** The one lead sentence under it. */
  lede?: ReactNode;
  /** Beside the title: at most one main button. */
  actions?: ReactNode;
  /** "read" is the narrower column for long text. */
  width?: "read";
}

/** A page's title, lead sentence and main button, and what follows, inside the frame's column. */
export const Page = ({ title, lede, actions, width, className, children, ...rest }: PageProps) => (
  <div className={cx("w-column", className)} data-width={width} {...rest}>
    <header className="w-page__head">
      <div>
        <h1 className="w-title">
          <PenTitle shape={typeof title === "string" ? title.length : 0}>{title}</PenTitle>
        </h1>
        {lede && <p className="w-lede">{lede}</p>}
      </div>
      {actions && <div className="w-page__actions">{actions}</div>}
    </header>
    {children}
  </div>
);
