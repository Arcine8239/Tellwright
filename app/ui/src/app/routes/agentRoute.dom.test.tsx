// @vitest-environment happy-dom
// The agent's program isn't in the installer, so its download stands on the agent page, and the page says
// the agent is AI and can be wrong.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

vi.mock("@/agent/Panel", () => ({
  AgentPanel: ({ program, quiet }: { program?: ReactNode; quiet?: boolean }) => (
    <div data-testid="panel" data-quiet={String(!!quiet)}>
      {program}
    </div>
  ),
}));
vi.mock("@/components/settings/ai/DownloadModels", () => ({
  DownloadModels: ({ set, card, onNeeded }: { set: string; card?: object; onNeeded?: (needed: boolean) => void }) => (
    <button type="button" data-testid={`download-${set}`} data-card={String(!!card)} onClick={() => onNeeded?.(true)} />
  ),
}));

import { AgentRoute } from "./agent";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});

it("hands the panel the agent's download as a card, and says the agent can be wrong below it", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => root.render(<AgentRoute />));
  const download = host.querySelector<HTMLButtonElement>('[data-testid="download-agent"]')!;
  const panel = host.querySelector('[data-testid="panel"]')!;
  expect(panel.contains(download)).toBe(true);
  expect(download.getAttribute("data-card")).toBe("true");
  // While the program is missing, the page's other big button steps back.
  expect(panel.getAttribute("data-quiet")).toBe("false");
  await act(async () => download.click());
  expect(panel.getAttribute("data-quiet")).toBe("true");
  expect(host.textContent).toContain(en.agent.aiNotice);
  act(() => root.unmount());
  host.remove();
});
