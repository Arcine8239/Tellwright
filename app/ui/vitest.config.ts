import { defineConfig } from "vitest/config";
import { resolve } from "path";
import { thirdPartyNotices } from "./notices-plugin";

export default defineConfig({
  resolve: {
    alias: {
      "@/bindings": resolve(__dirname, "../core/bindings/bindings.ts"),
      "@tauri-apps/api": resolve(__dirname, "node_modules/@tauri-apps/api"),
      "@": resolve(__dirname, "./src"),
    },
  },
  plugins: [thirdPartyNotices()],
  test: {
    // ext-meet: the meeting browser extension's tests (t7 Task 4) run in this suite too.
    include: ["src/**/*.test.{ts,tsx}", "ext-meet/test/**/*.test.ts", "notices-plugin.test.ts"],
  },
});
