import { forwardRef, useId, type HTMLAttributes, type ReactNode } from "react";
import { cx } from "./cx";

export interface GroupProps extends Omit<HTMLAttributes<HTMLElement>, "title"> {
  /** Said above the list, and names it. */
  title?: ReactNode;
}

/** A grey rounded list of rows. Rows are its children; never put a card inside one. */
export const Group = forwardRef<HTMLElement, GroupProps>(function Group({ title, className, children, ...rest }, ref) {
  const id = useId();
  return (
    <section ref={ref} className={cx("w-section", className)} aria-labelledby={title ? id : undefined} {...rest}>
      {title && (
        <h2 id={id} className="w-group__title">
          {title}
        </h2>
      )}
      <div className="w-group">{children}</div>
    </section>
  );
});

export interface RowProps extends Omit<HTMLAttributes<HTMLElement>, "title"> {
  /** A Tile, or anything that marks the row. */
  tile?: ReactNode;
  title: ReactNode;
  sub?: ReactNode;
  /** At the right: a value, a time, or a control (then the row itself takes no onClick). */
  end?: ReactNode;
  /** With it the whole row is a button. */
  onClick?: () => void;
  /** The one you are on. */
  current?: boolean;
  disabled?: boolean;
}

export const Row = ({ tile, title, sub, end, onClick, current, disabled, className, ...rest }: RowProps) => {
  // As a button, its name is the title; the rest describes it.
  const id = useId();
  const described = [sub && `${id}s`, end && `${id}e`].filter(Boolean).join(" ") || undefined;
  const inner = (
    <>
      {tile}
      <span className="w-row__body">
        <span id={`${id}t`} className="w-row__title">
          {title}
        </span>
        {sub && (
          <span id={`${id}s`} className="w-row__sub">
            {sub}
          </span>
        )}
      </span>
      {end && (
        <span id={`${id}e`} className="w-row__end">
          {end}
        </span>
      )}
    </>
  );
  const cls = cx("w-row", !!tile && "w-row--tile", className);
  return onClick ? (
    <button
      type="button"
      className={cls}
      onClick={onClick}
      disabled={disabled}
      aria-current={current || undefined}
      aria-labelledby={`${id}t`}
      aria-describedby={described}
      {...rest}
    >
      {inner}
    </button>
  ) : (
    <div className={cls} aria-current={current || undefined} {...rest}>
      {inner}
    </div>
  );
};
