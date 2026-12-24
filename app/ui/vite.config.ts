import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { resolve } from "path";
import { thirdPartyNotices, watchIgnored } from "./notices-plugin";

const host = process.env.TAURI_DEV_HOST;

// https://vitejs.dev/config/
export default defineConfig(async () => ({
  plugins: [react(), tailwindcss(), thirdPartyNotices()],

  // Path aliases
  resolve: {
    alias: {
      "@/bindings": resolve(__dirname, "../core/bindings/bindings.ts"),
      // The generated bindings live outside this package; resolve their imports from here.
      "@tauri-apps/api": resolve(__dirname, "node_modules/@tauri-apps/api"),
      // After "@/bindings": the first matching alias wins.
      "@": resolve(__dirname, "./src"),
    },
  },

  // Multiple entry points: the main app, the overlay and the agent icon
  build: {
    rollupOptions: {
      input: {
        main: resolve(__dirname, "index.html"),
        // The dictation overlay (t6 D1-OVERLAY); D1-WINDOWS loads it for Win::Overlay.
        overlay: resolve(__dirname, "overlay.html"),
        // The agent icon window (t8 G3-ICON); the core's `agent-icon` window loads agent-icon.html.
        "agent-icon": resolve(__dirname, "agent-icon.html"),
        notepad: resolve(__dirname, "src/notepad/index.html"),
      },
    },
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell vite to ignore watching the Rust core, except the notices file the licences page
      //    bundles (t6-vf-221)
      ignored: watchIgnored,
    },
  },
}));
