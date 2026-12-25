// @vitest-environment happy-dom
// The app's top strip carries the download line, which opens AI models.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({ opened: [] as string[] }));
vi.mock("@/app/sectionNav", () => ({ openSection: (s: string) => h.opened.push(s) }));
vi.mock("@/components/footer/NoticeChip", () => ({ default: () => null }));
vi.mock("@/components/footer/KeepDictationsIndicator", () => ({ KeepDictationsIndicator: () => null }));
vi.mock("./DownloadLine", () => ({
  DownloadLine: ({ onOpen }: { onOpen: () => void }) => (
    <button type="button" data-testid="download-line" onClick={onOpen} />
  ),
}));

import Footer from "@/components/footer/Footer";

it("shows the download line at the top of the app, and it opens AI models", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => root.render(<Footer />));
  const line = host.querySelector<HTMLButtonElement>('[data-testid="download-line"]');
  expect(line).toBeTruthy();
  await act(async () => line!.click());
  expect(h.opened).toEqual(["aimodels"]);
  act(() => root.unmount());
  host.remove();
});
