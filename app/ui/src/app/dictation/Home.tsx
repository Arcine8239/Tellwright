import { AppWindow, BookOpen, Cpu, Keyboard, PenLine, ScrollText } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useKeybinds } from "@/hooks/useKeybinds";
import { Line } from "@/design/line/Line";
import { Banner, EmptyState, Group, Kbd, Page, Row, Tile, type TileArea } from "@/design/primitives";
import { ipc } from "@/ipc";
import { LoadState } from "./LoadState";
import { modeName, modeTile } from "./logic";
import { unwrap, useLoad, type LoadHandle } from "./useLoad";

export type HomeTarget = "words" | "rulesheet" | "apps" | "keybinds" | "models";

interface Props {
  modes: LoadHandle<string[]>;
  onOpenMode: (mode: string) => void;
  onOpen: (page: HomeTarget) => void;
}

/** The Dictation page: the keys to press, how Whisper writes for you, and what it knows about you. Each row opens
 * its own page. */
export function DictationHome({ modes, onOpenMode, onOpen }: Props) {
  const { t } = useTranslation();
  const key = useKeybinds().dictation;
  const list = modes.load.state === "ready" ? modes.load.data : [];
  const counts = useCommentCounts(list);
  const rows = useLoad(() => ipc.settings.getModeTable(), "home-mode-table");

  /** The apps that write in this mode, "gmail, discord"; empty until known. */
  const appsFor = (mode: string) => {
    if (rows.load.state !== "ready" || !Array.isArray(rows.load.data)) return "";
    const names = rows.load.data.filter((r) => r.mode === mode && r.exe).map((r) => r.exe.replace(/\.exe$/i, ""));
    return Array.from(new Set(names)).join(", ");
  };

  const link = (page: HomeTarget, area: TileArea, icon: React.ReactNode) => (
    <Row
      data-page={page}
      tile={<Tile area={area}>{icon}</Tile>}
      title={t(`dictationSettings.nav.${page}`)}
      sub={t(`dictationSettings.home.about.${page}`)}
      onClick={() => onOpen(page)}
    />
  );

  return (
    <Page className="ds-homepage" title={t("sidebar.dictation")} lede={t("dictationSettings.home.lede")}>
      <Banner title={t("dictationSettings.home.banner")}>
        <div className="ds-banner__keys">
          <p>
            {key ? (
              <>
                <Kbd keys={key} /> {t("dictationSettings.modes.homeHint")}
              </>
            ) : (
              t("dictationSettings.modes.homeHintNoKey")
            )}
          </p>
          <Line state="rest" height={28} label="" />
        </div>
      </Banner>
      <nav aria-label={t("dictationSettings.nav.label")}>
        <LoadState load={modes.load} onRetry={modes.reload} />
        {modes.load.state === "ready" && list.length === 0 && (
          <EmptyState title={t("dictationSettings.modes.empty")} body={t("dictationSettings.modes.emptyBody")} />
        )}
        {list.length > 0 && (
          <Group title={t("dictationSettings.home.writes")}>
            <ul className="ds-home__modes" aria-label={t("dictationSettings.modes.listLabel")}>
              {list.map((mode, i) => (
                <li key={mode}>
                  <Row
                    data-mode={mode}
                    tile={
                      <Tile area={modeTile(i)}>
                        <PenLine />
                      </Tile>
                    }
                    title={modeName(mode)}
                    sub={
                      counts[mode] === undefined
                        ? undefined
                        : t("dictationSettings.home.comments", { count: counts[mode] })
                    }
                    end={appsFor(mode) || undefined}
                    onClick={() => onOpenMode(mode)}
                  />
                </li>
              ))}
            </ul>
          </Group>
        )}
        <p className="ds-meta ds-home__note">{t("dictationSettings.modes.newModes")}</p>
        <Group title={t("dictationSettings.home.knows")}>
          {link("words", "teal", <BookOpen />)}
          {link("rulesheet", "home", <ScrollText />)}
        </Group>
        <Group title={t("dictationSettings.home.setup")}>
          {link("apps", "agent", <AppWindow />)}
          {link("keybinds", "settings", <Keyboard />)}
          {link("models", "dictation", <Cpu />)}
        </Group>
      </nav>
    </Page>
  );
}

/** Each mode's comment count, read once per list of modes. */
function useCommentCounts(modes: string[]) {
  const [counts, setCounts] = useState<Record<string, number>>({});
  const key = modes.join("\n");
  useEffect(() => {
    let live = true;
    for (const m of modes) {
      unwrap(ipc.settings.getComments(m)).then(
        (rows) => live && setCounts((c) => ({ ...c, [m]: rows.length })),
        () => {},
      );
    }
    return () => {
      live = false;
    };
    // `key` stands for the list's contents.
  }, [key]);
  return counts;
}
