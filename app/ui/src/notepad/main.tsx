import React from "react";
import ReactDOM from "react-dom/client";
import { listen } from "@tauri-apps/api/event";
import type { Theme } from "@/bindings";
import { applyTheme, getStoredTheme, syncThemeFromSettings } from "@/lib/utils/theme";
import "@/i18n";
import "@/App.css"; // Tailwind, the legacy theme and the design system (src/design)
import { Notepad } from "./Notepad";

// Its own webview (the `notepad` window): light, without the main app's model and notice stores.
applyTheme(getStoredTheme());
syncThemeFromSettings();
listen<Theme>("theme-changed", (event) => applyTheme(event.payload));

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Notepad />
  </React.StrictMode>,
);
