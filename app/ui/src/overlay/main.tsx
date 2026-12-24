import React from "react";
import ReactDOM from "react-dom/client";
import { listen } from "@tauri-apps/api/event";
import Overlay from "./Overlay";
import { allowContextMenu } from "./contextMenu";
import { applyTheme, getStoredTheme, syncThemeFromSettings } from "@/lib/utils/theme";
import type { Theme } from "@/bindings";
import "@/i18n";

// The dictation overlay window (t6 D1-OVERLAY, loaded by D1-WINDOWS as overlay.html). Its own webview,
// so it follows the theme itself: the stored theme first, then the settings and theme-changed events.
applyTheme(getStoredTheme());
syncThemeFromSettings();
listen<Theme>("theme-changed", (event) => applyTheme(event.payload));

// It floats over other apps: no webview context menu (Reload, Save as, ...) in production, except on
// the words block a failed Copy shows (vb-dfcard-L2).
if (import.meta.env.PROD) {
  window.addEventListener("contextmenu", (e) => {
    if (!allowContextMenu(e.target)) e.preventDefault();
  });
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Overlay />
  </React.StrictMode>,
);
