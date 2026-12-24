import { defineConfig, devices } from "@playwright/test";

// Each run starts its own Vite server on its own port and never reuses one: other worktrees on this
// PC run dev servers too (1420 is Tauri's), and reusing theirs could pass against the wrong code.
// The port is fixed per run through the environment, so Playwright's workers agree on it.
process.env.WHISPER_E2E_PORT ??= String(20000 + Math.floor(Math.random() * 20000));
const port = Number(process.env.WHISPER_E2E_PORT);

export default defineConfig({
  testDir: "./e2e",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 2 : 0,
  workers: process.env.CI ? 1 : undefined,
  reporter: "list",
  use: {
    baseURL: `http://localhost:${port}`,
    trace: "on-first-retry",
  },
  projects: [
    {
      name: "chromium",
      // The load rule: browser tests never use the GPU.
      // d127: keep --disable-gpu here and in every project added. src/e2eNoGpu.test.ts fails if a
      // project lacks it or a spec launches a browser of its own.
      use: { ...devices["Desktop Chrome"], launchOptions: { args: ["--disable-gpu"] } },
    },
  ],
  webServer: {
    command: `npx vite dev --port ${port} --strictPort`,
    url: `http://localhost:${port}`,
    reuseExistingServer: false,
    timeout: 30000,
  },
});
