// First run's three places for writing, one short row each, or decide later. Only the picked one opens:
// this PC shows the models and downloads them; a server of your own or an online service opens the AI
// models panel, whose one yes saves Writing, the rulesheet and the meeting summaries together. This
// PC is a pick too: while any of the three runs elsewhere it brings all three back before it shows
// as picked. Speech always runs on this PC, so its models are offered whichever place is picked.
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { AiPanel } from "@/components/settings/ai/AiPanel";
import { DownloadModels, size } from "@/components/settings/ai/DownloadModels";
import { downloadApi } from "@/components/settings/ai/download";
import { aiApi } from "@/components/settings/ai/api";
import type { AiConfig, AiFeature, AiFeatureInfo } from "@/components/settings/ai/contract";
import { isRemote, withSource } from "@/components/settings/ai/logic";
import "@/components/settings/ai/aiModels.css";
import { Button } from "@/design/primitives";

type Place = "pc" | "local_server" | "online";
/** The other writing features, saved with "writing". */
const REST: readonly AiFeature[] = ["rulesheet", "meeting_summary"];

export function PlaceChoice({
  config,
  offer,
  speechMissing,
  reload,
  onDownloaded,
}: {
  config: AiConfig | null | undefined;
  /** The writing model is missing: the places are shown, not one button away. */
  offer: boolean;
  /** A speech model is missing too, so this PC costs the whole download. */
  speechMissing: boolean;
  reload: () => Promise<void>;
  /** A download has finished: look for the models again. */
  onDownloaded: () => void;
}) {
  const { t } = useTranslation();
  const [opened, setOpened] = useState(false);
  const [later, setLater] = useState(false);
  const [picked, setPicked] = useState<Place | null>(null);
  const [panel, setPanel] = useState<"local_server" | "online" | null>(null);
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);
  /** Where writing still runs, after This PC couldn't be saved. */
  const [stillAt, setStillAt] = useState<string | null>(null);

  const providers = config?.providers ?? [];
  const writing = config?.features.find((i) => i.feature === "writing");
  const rest = REST.map((f) => config?.features.find((i) => i.feature === f)).filter(
    (i): i is AiFeatureInfo => Boolean(i),
  );
  const done = saved && writing !== undefined && isRemote(writing.choice.source);
  const shown = offer || opened;

  /** What This PC would still fetch, from the same plan its Download button reads. */
  const [left, setLeft] = useState<number>();
  /** Why this PC can't take the writing models, once the core has said. */
  const [short, setShort] = useState<"memory" | "space" | null>(null);
  // Nothing picked elsewhere yet: then This PC is picked for them, if it can take the writing models.
  const untouched =
    offer && writing?.choice.source === "builtin" && rest.every((i) => i.choice.source === "builtin");
  useEffect(() => {
    if (!offer) return;
    let live = true;
    void downloadApi
      .plan("full")
      .then((p) => {
        if (!live) return;
        if (p?.left_bytes > 0) setLeft(p.left_bytes);
        // Nothing is picked for someone who has chosen elsewhere, and no reason is given for it.
        if (!untouched) return;
        // A download of this PC's set already going (another step and back, a restart) opens it, with
        // its Pause.
        const going = p?.download?.set === "full" && p.download.state !== "idle" && p.download.state !== "done";
        if (going) setPicked((was) => was ?? "pc");
        else if (p?.memory_enough === false) setShort("memory");
        else if (p?.space_enough === false) setShort("space");
        // Opened only: the choice is already built in, so nothing is saved. Theirs, if made, stays.
        else if (p?.memory_enough && p.space_enough) setPicked((was) => was ?? "pc");
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [offer, untouched]);
  // This PC's details hold the full set, which has the speech models in it.
  const hereOpen = !done && !later && shown && picked === "pc";

  const pickHere = async () => {
    const away = [writing, ...rest].filter(
      (i): i is AiFeatureInfo => i !== undefined && i.choice.source !== "builtin",
    );
    setPicked(null);
    if (writing && away.length > 0) {
      setBusy(true);
      try {
        // Built in has no address: nothing to agree to, and every key stays where it is.
        await aiApi.setWriting(withSource(providers, "writing", writing.choice, "builtin"), false);
        await reload();
      } catch {
        setStillAt([...new Set(away.map((i) => i.runs_on.name))].join(", "));
        return;
      } finally {
        setBusy(false);
      }
    }
    setPicked("pc");
  };

  const row = (place: Place, title: string, body: string | null, cost: string | null) => (
    <button
      type="button"
      className="fr-place"
      data-testid={`fr-place-${place === "local_server" ? "server" : place}`}
      data-on={picked === place ? "" : undefined}
      aria-expanded={place === "pc" ? picked === "pc" : undefined}
      aria-haspopup={place === "pc" ? undefined : "dialog"}
      disabled={busy || !writing}
      onClick={() => {
        setStillAt(null);
        if (place === "pc") return void pickHere();
        setPicked(place);
        setPanel(place);
      }}
    >
      {/* Short, so all the choices and the Download button show at the smallest window. */}
      <strong>{title}</strong>
      {cost && <span className="fr-place-cost">{cost}</span>}
      {body && <span className="fr-place-body">{body}</span>}
    </button>
  );

  return (
    <>
      {done ? (
        <p className="fr-note" role="status">
          {t("firstrun.place.done", { name: writing.runs_on.name })}
        </p>
      ) : (
        // One box of its own: what sits straight in the scrolling page is squashed once it overflows.
        <div className="fr-places">
          {later ? (
            <p className="fr-note" role="status">
              {t("firstrun.place.laterNote")}
            </p>
          ) : (
            shown && (
              <>
                {offer && short !== null && <p className="fr-note">{t(`firstrun.place.tooBig.${short}`)}</p>}
                {row(
                  "pc",
                  t("firstrun.place.pcTitle"),
                  t("firstrun.place.pcBody"),
                  // One size on the page: open, the Download button says it.
                  offer && picked !== "pc" && left !== undefined ? t("firstrun.place.pcCost", { size: size(left) }) : null,
                )}
                {stillAt !== null && (
                  <p className="fr-note w-field__error" role="alert">
                    {t("firstrun.place.stillAt", { name: stillAt })}
                  </p>
                )}
                {picked === "pc" && (
                  <div className="fr-place-details">
                    <p>{t("firstrun.place.pcModel")}</p>
                    <DownloadModels set="full" onDone={onDownloaded} compact more={<p className="w-hint">{t("firstrun.place.pcModelMore")}</p>} />
                  </div>
                )}
                <div className="fr-place-pair">
                  {row("local_server", t("firstrun.place.serverTitle"), null, t("firstrun.place.serverCost"))}
                  {row("online", t("firstrun.place.onlineTitle"), null, t("firstrun.place.onlineCost"))}
                </div>
              </>
            )
          )}
          {(later || !shown) && (
            <Button
              variant="ghost"
              size="sm"
              onClick={() => {
                setLater(false);
                setOpened(true);
              }}
            >
              {t("firstrun.place.otherWays")}
            </Button>
          )}
          {!later && offer && (
            <Button variant="ghost" size="sm" onClick={() => setLater(true)}>
              {t("firstrun.place.later")}
            </Button>
          )}
        </div>
      )}

      {speechMissing && !hereOpen && (
        <div className="fr-places">
          <p className="fr-note">{t("firstrun.place.speechToo")}</p>
          <DownloadModels set="speech" onDone={onDownloaded} compact />
        </div>
      )}

      {panel && writing && config && (
        <AiPanel
          info={writing}
          also={rest}
          modelRequired
          start={writing.choice.source === panel ? writing.choice : withSource(providers, "writing", writing.choice, panel)}
          providers={providers}
          others={config.features}
          onClose={() => {
            setPanel(null);
            void reload();
          }}
          onSaved={() => {
            setPanel(null);
            setSaved(true);
            void reload();
          }}
        />
      )}
    </>
  );
}
