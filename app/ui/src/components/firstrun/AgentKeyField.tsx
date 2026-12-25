// The agent's key, saved where AI models saves it (Windows Credential Manager, for Anthropic's address
// only), so nobody has to edit environment variables. An agent set to run elsewhere is left as it is, and
// a key that is already there is said, not asked for.
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { aiApi, toAiError } from "@/components/settings/ai/api";
import type { AiError, AiFeatureInfo, AiProvider } from "@/components/settings/ai/contract";
import { addressOf, atAnthropic, hostOf, withProvider } from "@/components/settings/ai/logic";
import { Button, StatusDot, TextField } from "@/design/primitives";

type Props = { info: AiFeatureInfo; providers: AiProvider[]; fromEnv: boolean; reload: () => Promise<void> };

export function AgentKeyField({ info, providers, fromEnv, reload }: Props) {
  const { t } = useTranslation();
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  /** Saved or removed here, until the core has said so itself. */
  const [mine, setMine] = useState<boolean>();
  const [error, setError] = useState<AiError>();
  const { choice } = info;
  const home = atAnthropic(providers, choice);
  const saved = mine ?? info.has_key;

  if (!home && choice.source !== "off") {
    // Under Anthropic's name with another address, the address is what there is to say.
    const name = choice.provider === "anthropic" ? hostOf(addressOf(providers, choice)) || info.runs_on.name : info.runs_on.name;
    return <p className="fr-note">{t("firstrun.agent.elsewhere", { name })}</p>;
  }

  const act = async (action: () => Promise<boolean>) => {
    setBusy(true);
    setError(undefined);
    try {
      setMine(await action());
    } catch (e) {
      setError(toAiError(e));
    } finally {
      setBusy(false);
      void reload();
    }
  };
  const save = () =>
    act(async () => {
      const target = home ? choice : withProvider(providers, { ...choice, source: "online" }, "anthropic");
      await aiApi.setKey("agent", target, key.trim(), addressOf(providers, target));
      // Switched off before: a key pasted here is for using it.
      if (!home) await aiApi.setFeature("agent", target, false);
      setKey("");
      return true;
    });
  const remove = () =>
    act(async () => {
      await aiApi.clearKey("agent");
      return false;
    });
  const failed = error && t(`aiModels.error.${error.code}`);

  if (saved)
    return (
      <div className="fr-key">
        <p className="fr-meta" role="status">
          <StatusDot hue="foam">{t("firstrun.agent.saved")}</StatusDot>
        </p>
        <Button variant="ghost" size="sm" disabled={busy} onClick={() => void remove()}>
          {t("aiModels.removeKey")}
        </Button>
        {failed && (
          <p className="w-field__error" role="alert">
            {failed}
          </p>
        )}
      </div>
    );
  if (fromEnv || info.key_from_env) return <p className="fr-note">{t(`firstrun.agent.${home ? "fromEnv" : "fromEnvOff"}`)}</p>;

  return (
    <form
      className="fr-key"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <TextField
        type="password"
        autoComplete="off"
        spellCheck={false}
        label={t("firstrun.agent.keyLabel")}
        hint={t("firstrun.agent.keyHint")}
        error={failed}
        value={key}
        onChange={(e) => setKey(e.target.value)}
      />
      <Button type="submit" disabled={!key.trim() || busy}>
        {t("firstrun.agent.save")}
      </Button>
    </form>
  );
}
