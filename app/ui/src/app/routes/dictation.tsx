import { ChevronLeft } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/design/primitives";
import { ipc } from "@/ipc";
import { Apps } from "../dictation/Apps";
import { DictationHome } from "../dictation/Home";
import { Keybinds } from "../dictation/Keybinds";
import { Models } from "../dictation/Models";
import { Modes } from "../dictation/Modes";
import { Rulesheet } from "../dictation/Rulesheet";
import { Words } from "../dictation/Words";
import { useLoad } from "../dictation/useLoad";
import "../dictation/dictation.css";

const PAGES = ["modes", "rulesheet", "words", "apps", "keybinds", "models"] as const;
export type DictationPage = (typeof PAGES)[number];

/** A request to show a page; each new request (a fresh object, a new n) shows it again. */
export type OpenPage = { page: DictationPage; n: number };

/** What is on screen: a page the tray can ask for, or one mode's own page. */
type View = DictationPage | "mode";

/**
 * The dictation tab (t6 D1-SETTINGS) in the Daylight look: one page (DictationHome) of rows, and each row's own page
 * behind it: a mode and its comments, then Rulesheet, Your words, Apps to modes, Keybinds and Models. "modes" is the
 * home page. Board 6 (agent shortcuts) lives in the Agent tab's panel (t8 G3-ICON).
 * `openPage` is how the tray sends the user to a page (t6 tray-followups: Models).
 */
export const DictationRoute = ({ openPage }: { openPage?: OpenPage } = {}) => {
  const { t } = useTranslation();
  const [page, setPage] = useState<View>(openPage?.page ?? "modes");
  useEffect(() => {
    if (!openPage) return;
    setFromMode(false);
    setPage(openPage.page);
  }, [openPage]);
  const [picked, setPicked] = useState<string | null>(null);
  // Rulesheet opens from the home page or from a mode's page; Back returns to the one it came from.
  const [fromMode, setFromMode] = useState(false);
  const open = (next: View) => {
    setFromMode(false);
    setPage(next);
  };
  const modes = useLoad(() => ipc.settings.listModes(), "modes");

  const list = modes.load.state === "ready" ? modes.load.data : [];
  const mode = picked && list.includes(picked) ? picked : (list[0] ?? null);

  // The pressed row or button leaves the page with the move, so focus is handed on: to the new page's title, or on
  // the way back to the row that was opened. Never on the first showing, and never away from where it still is.
  const root = useRef<HTMLDivElement>(null);
  const from = useRef<View>(page);
  useEffect(() => {
    const was = from.current;
    from.current = page;
    if (was === page || (document.activeElement && document.activeElement !== document.body)) return;
    const rows = page === "modes" ? Array.from(root.current?.querySelectorAll<HTMLElement>("[data-mode], [data-page]") ?? []) : [];
    const row = rows.find((el) => (was === "mode" ? el.dataset.mode === picked : el.dataset.page === was));
    const title = root.current?.querySelector<HTMLElement>("h1");
    title?.setAttribute("tabindex", "-1");
    (row ?? title)?.focus();
  }, [page]);

  return (
    <div ref={root} data-testid="route-dictation" data-area="dictation" className="ds-root" data-w-root>
      {page !== "modes" && (
        <div>
          <Button
            variant="ghost"
            size="sm"
            className="ds-back"
            onClick={() => open(page === "rulesheet" && fromMode ? "mode" : "modes")}
          >
            <ChevronLeft size={16} aria-hidden="true" />
            {t("dictationSettings.nav.back")}
          </Button>
        </div>
      )}
      {page === "modes" && (
        <DictationHome
          modes={modes}
          onOpenMode={(m) => {
            setPicked(m);
            setPage("mode");
          }}
          onOpen={open}
        />
      )}
      {page === "mode" && (
        <Modes
          modes={modes}
          mode={mode}
          onPick={setPicked}
          onOpenRulesheet={() => {
            setFromMode(true);
            setPage("rulesheet");
          }}
        />
      )}
      {page === "rulesheet" && <Rulesheet modes={modes} mode={mode} onPick={setPicked} />}
      {page === "words" && <Words />}
      {page === "apps" && <Apps modes={list} />}
      {page === "keybinds" && <Keybinds />}
      {page === "models" && <Models />}
    </div>
  );
};
