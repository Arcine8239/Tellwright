// vb-dfcard-L2: which right-clicks on the overlay may open the webview's context menu. The overlay
// floats over other apps, so main.tsx blocks the menu (Reload, Save as, ...) everywhere but the words
// block a failed Copy shows (.wo-heard), where the native menu may offer Copy.
export function allowContextMenu(target: EventTarget | null): boolean {
  const el = target as Element | null;
  return typeof el?.closest === "function" && el.closest(".wo-heard") !== null;
}
