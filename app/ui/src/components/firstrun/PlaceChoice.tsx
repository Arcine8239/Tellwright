// First run's three places for writing, one short row each, or decide later. Only the picked one opens:
// this PC shows the models and the command; a server of your own or an online service opens the AI
// models panel, whose one yes saves Writing, the rulesheet and the meeting summaries together. This
// PC is a pick too: while any of the three runs elsewhere it brings all three back before it shows
// as picked. Speech always runs on this PC.
import { Fragment, useState } from "react";
import { useTranslation } from "react-i18next";
import { AiPanel } from "@/components/settings/ai/AiPanel";
import { aiApi } from "@/components/settings/ai/api";
import type { AiConfig, AiFeature, AiFeatureInfo } from "@/components/settings/ai/contract";
import { isRemote, withSource } from "@/components/settings/ai/logic";
import "@/components/settings/ai/aiModels.css";
import { Button } from "@/design/primitives";

// app/ai/scripts/fetch-models.ps1; a command, not copy.
const FETCH = "powershell -NoProfile -ExecutionPolicy Bypass -File app/ai/scripts/fetch-models.ps1";

type Place = "pc" | "local_server" | "online";
/** The other writing features, saved with "writing". */
const REST: readonly AiFeature[] = ["rulesheet", "meeting_summary"];

/** The command in one block: it wraps only at its spaces, never inside "-NoProfile". */
function Command() {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  return (
    <div className="fr-command">
      <code dir="ltr">
        {FETCH.split(" ").map((word, i) => (
          <Fragment key={i}>
            {i > 0 && " "}
            <span>{word}</span>
          </Fragment>
        ))}
      </code>
      <Button
        variant="secondary"
        size="sm"
        onClick={() =>
          // Refused: the command stays there to select.
          void navigator.clipboard.writeText(FETCH).then(
            () => setCopied(true),
            () => {},
          )
        }
      >
        {copied ? t("firstrun.agent.copied") : t("common.copy")}
      </Button>
    </div>
  );
}

export function PlaceChoice({
  config,
  offer,
  speechMissing,
  reload,
}: {
  config: AiConfig | null | undefined;
  /** The writing model is missing: the places are shown, not one button away. */
  offer: boolean;
  /** A speech model is missing too, so this PC costs the whole download. */
  speechMissing: boolean;
  reload: () => Promise<void>;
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

  const row = (place: Place, title: string, body: string, cost: string | null) => (
    <button
      type="button"
      className="fr-place"
      data-testid={`fr-place-${place === "local_server" ? "server" : place}`}
      data-on={picked === place ? "" : undefined}
      aria-expanded={place === "pc" ? picked === "pc" : undefined}
      aria-haspopup={place === "pc" ? undefined : "dialog"}
      disabled={busy || (place !== "pc" && !writing)}
      onClick={() => {
        setStillAt(null);
        if (place === "pc") return void pickHere();
        setPicked(place);
        setPanel(place);
      }}
    >
      {/* The cost sits beside the name, so a row is two lines and all three show at the smallest window. */}
      <strong>{title}</strong>
      {cost && <span className="fr-place-cost">{cost}</span>}
      <span className="fr-place-body">{body}</span>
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
                {row(
                  "pc",
                  t("firstrun.place.pcTitle"),
                  t("firstrun.place.pcBody"),
                  // A cost only while something is left to download.
                  offer ? t(speechMissing ? "firstrun.place.pcCostAll" : "firstrun.place.pcCost") : null,
                )}
                {stillAt !== null && (
                  <p className="fr-note w-field__error" role="alert">
                    {t("firstrun.place.stillAt", { name: stillAt })}
                  </p>
                )}
                {picked === "pc" && (
                  <div className="fr-place-details">
                    <p>{t("firstrun.place.pcModel")}</p>
                    <p>{t("firstrun.place.pcCommand")}</p>
                    <Command />
                  </div>
                )}
                {row("local_server", t("firstrun.place.serverTitle"), t("firstrun.place.serverBody"), t("firstrun.place.serverCost"))}
                {row("online", t("firstrun.place.onlineTitle"), t("firstrun.place.onlineBody"), t("firstrun.place.onlineCost"))}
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
