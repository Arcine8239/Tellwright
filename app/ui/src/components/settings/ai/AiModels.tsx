// The "AI models" page: one row per feature (where it runs, which model, its state), and the panel
// that changes it. Replaces the old Post-processing page.
import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Dialog } from "@/components/ui/Dialog";
import { Button, PenTitle } from "@/design/primitives";
import { AiPanel } from "./AiPanel";
import { DownloadModels } from "./DownloadModels";
import { aiApi, toAiError } from "./api";
import { isAiConfig, type AiConfig, type AiError, type AiFeature, type AiFeatureInfo } from "./contract";
import { FEATURES, OTHER_TEXT_FEATURES, RULES, addressOf, hostOf, isRemote, leavesPc, plainHttpElsewhere, hasNoChoice } from "./logic";
import "./aiModels.css";

// What each feature runs on when built in (ai/models/recorded.toml and ai/src/speech). Names, not copy.
const BUILTIN: Record<AiFeature, string> = {
  live_speech: "Nemotron",
  final_speech: "Parakeet",
  writing: "Gemma 4 E2B",
  rulesheet: "Gemma 4 E4B",
  meeting_speech: "Parakeet",
  meeting_summary: "Gemma 4 E4B",
  agent: "",
};

export function AiModelsSettings() {
  const { t } = useTranslation();
  const [config, setConfig] = useState<AiConfig | null>(null);
  const [failed, setFailed] = useState<AiError | null>(null);
  const [open, setOpen] = useState<AiFeature | null>(null);
  const [askingAll, setAskingAll] = useState(false);
  const [allError, setAllError] = useState<AiError | null>(null);

  const load = useCallback(async () => {
    try {
      const read: unknown = await aiApi.getConfig();
      // Missing or half filled (settings not read yet): the page says it is loading and offers to try again.
      setConfig(isAiConfig(read) ? read : null);
      setFailed(null);
    } catch (e) {
      setFailed(toAiError(e));
    }
  }, []);

  useEffect(() => {
    void load();
    const off = aiApi.onChanged(() => void load()).catch(() => undefined);
    return () => {
      void off.then((f) => f?.());
    };
  }, [load]);

  const infos = FEATURES.map((f) => config?.features.find((i) => i.feature === f)).filter(
    (i): i is AiFeatureInfo => Boolean(i),
  );
  const providers = config?.providers ?? [];
  const shown = infos.find((i) => i.feature === open);
  const writing = infos.find((i) => i.feature === "writing");
  // Built-in models that aren't on this PC yet. A file the user named is theirs to put back.
  const absent = infos.filter((i) => i.choice.source === "builtin" && !i.choice.gguf_path && i.state === "not_available");
  const toFetch = absent.some((i) => RULES[i.feature].kind === "text") ? "full" : absent.length > 0 ? "speech" : null;
  // The agent's program isn't in the installer. The panel shows nothing once it is here.
  const agentUsed = infos.some((i) => i.feature === "agent" && i.choice.source !== "off");

  const where = (i: AiFeatureInfo) =>
    i.choice.source === "off" ? t("aiModels.source.off") : i.runs_on.local ? t("aiModels.onPc") : i.runs_on.name;

  /** The model alone: the column beside it already names the provider. `alone`: it starts its own line. */
  const model = (i: AiFeatureInfo, alone = true) => {
    const c = i.choice;
    if (c.source === "off") return "";
    if (c.source === "builtin") {
      const file = c.gguf_path?.split(/[\\/]/).pop();
      return file ?? t("aiModels.builtinNamed", { model: BUILTIN[i.feature] });
    }
    if (c.model) return c.model;
    const fallback = t(i.feature === "agent" && c.provider === "anthropic" ? "aiModels.agentDefault" : "aiModels.defaultModel");
    return alone ? fallback.charAt(0).toLocaleUpperCase() + fallback.slice(1) : fallback;
  };

  const useForAll = () =>
    void (async () => {
      if (!writing) return;
      setAllError(null);
      try {
        // One call: all three or none, with Writing's key. The dialog has just said what each sends.
        await aiApi.setWriting(writing.choice, leavesPc(providers, writing.choice));
        setAskingAll(false);
      } catch (e) {
        setAllError(toAiError(e));
      } finally {
        await load();
      }
    })();

  return (
    <section className="ai-page" aria-labelledby="ai-title">
      <header className="ai-head">
        <div>
          <h1 id="ai-title">
            <PenTitle shape={1}>{t("aiModels.title")}</PenTitle>
          </h1>
          <p>{t("aiModels.lede")}</p>
        </div>
        <Button variant="secondary" disabled={!writing} onClick={() => setAskingAll(true)}>
          {t("aiModels.useForAll")}
        </Button>
      </header>

      {toFetch && (
        <DownloadModels
          key={toFetch}
          set={toFetch}
          onDone={() => void load()}
          card={{ title: t(toFetch === "speech" ? "aiModels.download.titleSpeech" : "aiModels.download.titleModels"), text: t("aiModels.download.modelsText") }}
        />
      )}
      {agentUsed && <DownloadModels set="agent" onDone={() => void load()} card={{ title: t("aiModels.download.titleAgent") }} />}

      {failed && (
        <p className="w-field__error" role="alert">
          {t(failed.code === "not_ready" ? "aiModels.error.not_ready" : "aiModels.loadFailed")}{" "}
          <Button variant="secondary" size="sm" onClick={() => void load()}>
            {t("aiModels.tryAgain")}
          </Button>
        </p>
      )}

      {!config && !failed && (
        <p className="ds-status" role="status">
          {t("dictationSettings.loading")}{" "}
          <Button variant="secondary" size="sm" onClick={() => void load()}>
            {t("aiModels.tryAgain")}
          </Button>
        </p>
      )}

      <ul className="ai-list">
        {infos.map((i) => (
          <li key={i.feature} className="ai-row" data-testid={`ai-row-${i.feature}`}>
            <div>
              <b>{t(`aiModels.feature.${i.feature}.name`)}</b>
              <span>{t(`aiModels.feature.${i.feature}.about`)}</span>
            </div>
            {/* The mark is never the only sign: the words beside it say where. */}
            <div className={`ai-where${i.choice.source !== "off" && !i.runs_on.local ? " ai-where--net" : ""}`}>
              {where(i)}
            </div>
            <div>
              <bdi>{model(i)}</bdi>
              <span>
                {t(`aiModels.state.${i.state}`)}
                {i.has_key ? `, ${t("aiModels.keySaved")}` : ""}
                {i.not_tested ? `. ${t("aiModels.notTested")}` : ""}
              </span>
            </div>
            {/* Speech that only runs here has nothing to change; the button's column stays. */}
            {hasNoChoice(i) ? (
              <Button variant="secondary" size="sm" className="ai-nochange" disabled aria-hidden="true">
                {t("aiModels.change")}
              </Button>
            ) : (
              <Button
                variant="secondary"
                size="sm"
                aria-label={t("aiModels.changeNamed", { feature: t(`aiModels.feature.${i.feature}.name`) })}
                onClick={() => setOpen(i.feature)}
              >
                {t("aiModels.change")}
              </Button>
            )}
          </li>
        ))}
      </ul>

      {shown && (
        <AiPanel
          key={shown.feature}
          info={shown}
          providers={providers}
          others={infos}
          onClose={() => {
            setOpen(null);
            void load();
          }}
          onSaved={() => {
            setOpen(null);
            void load();
          }}
        />
      )}

      {askingAll && writing && (
        <Dialog
          open
          onOpenChange={(o) => !o && setAskingAll(false)}
          title={t("aiModels.useForAll")}
          closeLabel={t("aiModels.close")}
          contentFades={false}
        >
          <div className="ai-form">
            <p>{t("aiModels.useForAllBody", { where: where(writing), model: model(writing, false) })}</p>
            {leavesPc(providers, writing.choice) &&
              OTHER_TEXT_FEATURES.map((f) => (
                <p key={f}>
                  {t(`aiModels.sends.${f}`, {
                    name: writing.runs_on.name,
                    host: hostOf(addressOf(providers, writing.choice)),
                  })}
                </p>
              ))}
            {plainHttpElsewhere(providers, writing.choice) && <p>{t("aiModels.unencrypted")}</p>}
            {allError && (
              <p className="w-field__error" role="alert">
                {t(`aiModels.error.${allError.code}`)}
                <span className="block">{t("aiModels.nothingChanged")}</span>
              </p>
            )}
            <div className="ai-actions ai-actions--end">
              <Button variant="ghost" onClick={() => setAskingAll(false)}>
                {t("aiModels.cancel")}
              </Button>
              <Button variant="primary" onClick={useForAll}>
                {t("aiModels.useForAllYes")}
              </Button>
            </div>
          </div>
        </Dialog>
      )}
    </section>
  );
}
