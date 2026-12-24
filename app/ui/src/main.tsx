import React, { useEffect } from "react";
import ReactDOM from "react-dom/client";
import { platform } from "@tauri-apps/plugin-os";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { HudRoute } from "./app/dashboard/hud";
import { signalMainWindowReady } from "./app/windowReady";
import { installCompatShims } from "./lib/compat";
import {
  applyTheme,
  getStoredTheme,
  syncThemeFromSettings,
} from "./lib/utils/theme";

installCompatShims();

// Set platform before render so CSS can scope per-platform (e.g. scrollbar styles)
document.documentElement.dataset.platform = platform();

// Apply the last-known theme synchronously before render to avoid a flash of
// the wrong palette, then reconcile with the persisted setting once it loads.
applyTheme(getStoredTheme());
syncThemeFromSettings();

// Initialize i18n
import "./i18n";

import { useNoticeStore } from "./stores/noticeStore";
useNoticeStore.getState().initialize();

// The pinned-HUD window loads this same page; it shows only the pinned blocks (t8 G3-BLOCKS).
const isHud = getCurrentWindow().label === "hud";

// A-a: once the main window's first render has committed, tell the core it can show the window.
// The HUD window loads this page too, but it isn't the main window, so it never says so.
function MainWindowReady() {
  useEffect(signalMainWindowReady, []);
  return null;
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {isHud ? (
      <HudRoute />
    ) : (
      <>
        <App />
        <MainWindowReady />
      </>
    )}
  </React.StrictMode>,
);
