import { forwardRef, type HTMLAttributes } from "react";
import { cx } from "./cx";

export interface SurfaceProps extends HTMLAttributes<HTMLDivElement> {
  /** raised: floats (menus, popovers); sunken: wells inside a surface; flat: no shadow. */
  tone?: "default" | "raised" | "sunken" | "flat";
}

/** A card or panel in the app window. Never nest one surface inside another. */
export const Surface = forwardRef<HTMLDivElement, SurfaceProps>(function Surface({ tone = "default", className, ...rest }, ref) {
  return <div ref={ref} className={cx("w-surface", tone !== "default" && `w-surface--${tone}`, className)} {...rest} />;
});

export interface GlassProps extends HTMLAttributes<HTMLDivElement> {
  /** Pebble-shaped, 44px tall: the dictation and agent pills. */
  pill?: boolean;
  /** Near-opaque: for long text (drafts) and HUDs over busy backdrops. */
  strong?: boolean;
}

/** Frosted overlay surface. Overlays and pinned HUDs only, never inside the app window. */
export const Glass = forwardRef<HTMLDivElement, GlassProps>(function Glass({ pill, strong, className, ...rest }, ref) {
  return <div ref={ref} className={cx("w-glass", pill && "w-glass--pill", strong && "w-glass--strong", className)} {...rest} />;
});
