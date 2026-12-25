// One feature's side panel: where it runs, the provider, its key, the model, and a test.
// The key is typed here, handed to the core and forgotten: it is never read back. While typed it belongs
// to this feature and the address it was typed for (contract K1c).
import { open as pickFile } from "@tauri-apps/plugin-dialog";
import { useEffect, useId, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Dialog } from "@/components/ui/Dialog";
import { Dropdown } from "@/components/ui/Dropdown";
import { Button, Segmented, TextField } from "@/design/primitives";
import { aiApi, toAiError } from "./api";
import type { AiApi, AiChoice, AiError, AiFeature, AiFeatureInfo, AiModel, AiProvider, AiTest } from "./contract";
import {
  FEATURES,
  RULES,
  addressOf,
  addressProblem,
  hostOf,
  hasNoChoice,
  isRemote,
  offeredSources,
  needsConsent,
  plainHttpElsewhere,
  presetOf,
  providersFor,
  withAddress,
  withProvider,
  withSource,
} from "./logic";

type Props = {
  info: AiFeatureInfo;
  providers: AiProvider[];
  others: AiFeatureInfo[];
  onClose: () => void;
  onSaved: () => void;
  /** What the panel opens on, when that isn't yet the saved choice; the yes is still asked. */
  start?: AiChoice;
  /** No Save until a model is named, for a flow that goes on to say the feature runs there. */
  modelRequired?: boolean;
  /** First run: the rulesheet and summaries, saved with Writing by the core's one call. The one
   * question says what each of the three sends. */
  also?: AiFeatureInfo[];
};

const NO_KEY = { text: "", for: "" };

export function AiPanel({ info, providers, others, onClose, onSaved, start, modelRequired, also = [] }: Props) {
  const { t } = useTranslation();
  const feature = info.feature;
  const rule = RULES[feature];
  const listId = useId();

  const [draft, setDraft] = useState<AiChoice>(start ?? info.choice);
  // The typed key, and the address the page showed as it was typed: the core checks the two match.
  const [typed, setTyped] = useState(NO_KEY);
  const key = typed.text;
  // The address is being typed: nothing is tried or saved until the box is left.
  const [editing, setEditing] = useState(false);
  // A named provider's address is filled in and locked until asked for.
  const [addressOpen, setAddressOpen] = useState(false);
  // No red before the person has typed an address.
  const [addressTyped, setAddressTyped] = useState(false);
  // Where a key was saved while this panel was open; null = only what the core said when it opened.
  const [keyHost, setKeyHost] = useState<string | null>(null);
  const [removed, setRemoved] = useState(false);
  const [models, setModels] = useState<AiModel[] | null>(null);
  const [test, setTest] = useState<AiTest | null>(null);
  const [error, setError] = useState<AiError | null>(null);
  /** The core refused to store the typed key: the box is emptied and the error asks for it again. */
  const [retype, setRetype] = useState(false);
  /** The one call for all three failed, so none of them was saved. */
  const [unchanged, setUnchanged] = useState(false);
  /** What the yes being asked for will do. */
  const [asking, setAsking] = useState<"save" | "test" | "models" | null>(null);
  // The choice the core holds: it changes while the panel is open when a yes saves before a test.
  const [saved, setSaved] = useState<AiChoice>(info.choice);
  /** Another feature whose key is copied here on Save. */
  const [reuse, setReuse] = useState<AiFeature | null>(null);
  const [busy, setBusy] = useState(false);
  const [price, setPrice] = useState({
    input: info.choice.price?.input_per_mtok.toString() ?? "",
    output: info.choice.price?.output_per_mtok.toString() ?? "",
  });

  // Leaving by hiding the window empties the key box; closing the panel or changing page unmounts it.
  useEffect(() => {
    const drop = () => {
      if (document.hidden) setTyped(NO_KEY);
    };
    document.addEventListener("visibilitychange", drop);
    return () => document.removeEventListener("visibilitychange", drop);
  }, []);

  const change = (next: AiChoice) => {
    // K1c: the key box is for one place, provider and origin. Any other empties it at once, so a key is
    // never stored for, or sent to, an address it wasn't typed for.
    const moved = hostOf(addressOf(providers, next)) !== hostOf(addressOf(providers, draft));
    const elsewhere = next.source !== draft.source || next.provider !== draft.provider;
    if (moved || elsewhere) setTyped(NO_KEY);
    if (elsewhere) {
      setAddressOpen(false);
      setAddressTyped(false);
    }
    setDraft(next);
    setModels(null);
    setTest(null);
    setError(null);
    setAsking(null);
    setReuse(null);
  };

  const remote = isRemote(draft.source);
  const whereLabel = feature === "live_speech" ? t("aiModels.feature.live_speech.name") : t("aiModels.where");
  const host = hostOf(addressOf(providers, draft));
  const preset = presetOf(providers, draft);
  const problem = addressProblem(providers, draft);
  const named = draft.source === "online" && preset !== undefined && preset.id !== "custom";
  const locked = named && !addressOpen && !draft.base_url.trim();
  const hasKey =
    keyHost === host || (!removed && info.has_key && host === hostOf(addressOf(providers, info.choice)));
  const insecure = plainHttpElsewhere(providers, draft);
  // K1b: a stored key goes over plain http only once the yes for this address is saved.
  const httpNotAgreed = insecure && !(saved.allow_http && hostOf(addressOf(providers, saved)) === host);
  // Anthropic's own address is the one the agent is tested on.
  const notTested =
    rule.kind === "agent" &&
    remote &&
    host !== hostOf(providers.find((p) => p.id === "anthropic" && p.source === "online")?.base_url ?? "");
  const keySources = others.filter(
    (o) => o.feature !== feature && o.has_key && hostOf(addressOf(providers, o.choice)) === host,
  );
  const ownPrice = rule.kind === "agent" && draft.provider !== "anthropic";
  const listed = models?.find((m) => m.id === draft.model);
  const keySource = hasKey
    ? undefined
    : FEATURES.map((f) => keySources.find((o) => o.feature === f)).find(Boolean);
  const name = preset && preset.id !== "custom" ? preset.name : host.replace(/^https?:\/\//, "");

  // A refused key and a server that doesn't answer are said at the box to look at.
  const keyRefused = error?.code === "bad_key";
  const noAnswer = error?.code === "unreachable" && draft.source === "local_server";
  const atField = keyRefused || noAnswer;
  const priceValue = (): AiChoice["price"] | "bad" => {
    if (!ownPrice || (!price.input.trim() && !price.output.trim())) return null;
    const [input, output] = [price.input, price.output].map((v) => (v.trim() ? Number(v) : NaN));
    // Zero would switch the spending limit off (contract K9).
    const ok = [input, output].every((n) => Number.isFinite(n) && n > 0);
    return ok ? { input_per_mtok: input, output_per_mtok: output } : "bad";
  };
  const badPrice = priceValue() === "bad";

  /** Runs one call to the core, showing its error here. */
  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    setRetype(false);
    setUnchanged(false);
    try {
      await work();
    } catch (e) {
      setError(toAiError(e));
    } finally {
      setBusy(false);
    }
  };

  const storeKey = async () => {
    if (!remote || !key.trim()) return;
    try {
      await aiApi.setKey(feature, draft, key.trim(), typed.for);
    } catch (e) {
      if (toAiError(e).code === "bad_key") {
        setTyped(NO_KEY);
        setRetype(true);
      }
      throw e;
    }
    setTyped(NO_KEY);
    setKeyHost(host);
    setRemoved(false);
  };

  /** Stores the typed key, saves the choice, and copies another feature's key if asked to. */
  const commit = async (agreed: boolean) => {
    const choice = { ...draft, price: priceValue() as AiChoice["price"] };
    try {
      await storeKey();
      // The core also hands Writing's saved key, or the one reused, to all three.
      if (also.length > 0) await aiApi.setWriting(choice, agreed, reuse && !key.trim() ? reuse : undefined);
      else await aiApi.setFeature(feature, choice, agreed);
    } catch (e) {
      // A yes still to be asked for is not a failed save.
      if (also.length > 0 && (agreed || toAiError(e).code !== "not_confirmed")) setUnchanged(true);
      throw e;
    }
    setSaved({ ...choice, allow_http: insecure && agreed });
    if (also.length === 0 && reuse && !key.trim()) await aiApi.copyKey(reuse, feature);
  };

  const save = async (agreed: boolean) => {
    if (problem || badPrice || editing) return;
    if (!agreed && [saved, ...also.map((i) => i.choice)].some((c) => needsConsent(providers, c, draft))) {
      setAsking("save");
      return;
    }
    await run(async () => {
      try {
        await commit(agreed);
      } catch (e) {
        if (agreed || toAiError(e).code !== "not_confirmed") throw e;
        setAsking("save");
        return;
      }
      onSaved();
    });
  };

  /** Test or list the models; over plain http with a key, the yes and the save come first. */
  const probe = async (what: "test" | "models", agreed: boolean) => {
    if (!agreed && httpNotAgreed && (key.trim() || hasKey)) {
      setAsking(what);
      return;
    }
    await run(async () => {
      if (what === "test") setTest(null);
      if (agreed) await commit(true);
      else await storeKey();
      setAsking(null);
      if (what === "test") setTest(await aiApi.test(feature, draft));
      else setModels(await aiApi.listModels(feature, draft));
    });
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!asking) void save(false);
  };

  const chooseFile = async () => {
    const path = await pickFile({ multiple: false, filters: [{ name: "GGUF", extensions: ["gguf"] }] });
    if (typeof path === "string") change({ ...draft, gguf_path: path });
  };

  // A named provider's address is rarely changed: folded away, and placed under the model.
  const address = (
    <>
      {locked ? (
        <div className="ai-actions">
          <Button variant="ghost" size="sm" type="button" onClick={() => setAddressOpen(true)}>
            {t("aiModels.changeAddress")}
          </Button>
        </div>
      ) : (
        <TextField
          label={t("aiModels.address")}
          value={draft.base_url}
          autoFocus={addressOpen}
          placeholder={preset?.base_url}
          dir="ltr"
          spellCheck={false}
          autoComplete="off"
          error={
            problem && (addressTyped || draft.base_url.trim()) ? (
              t(`aiModels.addressProblem.${problem}`)
            ) : noAnswer ? (
              <span role="alert">
                {`${t("aiModels.error.unreachable")} ${t("aiModels.serverRunning")}`}
                {error?.detail && <span dir="auto"> {error.detail}</span>}
              </span>
            ) : undefined
          }
          onChange={(e) => {
            setEditing(true);
            setAddressTyped(true);
            change(withAddress(draft, e.target.value));
          }}
          onBlur={() => setEditing(false)}
          // Enter here finishes the address; it doesn't save.
          onKeyDown={(e) => {
            if (e.key !== "Enter") return;
            e.preventDefault();
            e.currentTarget.blur();
          }}
        />
      )}

      {insecure && <p className="w-hint">{t("aiModels.unencrypted")}</p>}
      {notTested && <p className="w-hint">{t("aiModels.notTested")}</p>}
    </>
  );

  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      // First run saves all three writing features from here, so it isn't titled for one.
      title={also.length > 0 ? t("aiModels.whereWriting") : t(`aiModels.feature.${feature}.name`)}
      description={also.length > 0 ? t("aiModels.whereWritingAbout") : t(`aiModels.feature.${feature}.about`)}
      closeLabel={t("aiModels.close")}
      className="ai-panel"
      contentFades={false}
    >
      <form className="ai-form" onSubmit={submit} noValidate>
        {!hasNoChoice({ ...info, choice: draft }) && (
          <div className="w-field">
            <span className="w-label" aria-hidden="true">
              {whereLabel}
            </span>
            <Segmented<AiChoice["source"]>
              className="ai-runs"
              label={whereLabel}
              value={draft.source}
              options={offeredSources(info).map((s) => ({
                value: s,
                // Live words only run here: the choice is whether there are any.
                label: feature === "live_speech" && s === "builtin" ? t("aiModels.on") : t(`aiModels.source.${s}`),
                hint: s === "local_server" || s === "online" ? t(`aiModels.sourceHint.${s}`) : undefined,
              }))}
              onChange={(s) => change(withSource(providers, feature, draft, s))}
            />
          </div>
        )}

        {draft.source === "off" && <p className="w-hint">{t("aiModels.liveOff")}</p>}

        {draft.source === "builtin" && rule.kind === "text" && (
          <div className="w-field">
            <span className="w-label">{t("aiModels.model")}</span>
            <p className="ai-file">{draft.gguf_path ?? t("aiModels.builtinModel")}</p>
            <div className="ai-actions">
              <Button variant="secondary" size="sm" type="button" onClick={() => void chooseFile()}>
                {t("aiModels.chooseFile")}
              </Button>
              {draft.gguf_path && (
                <Button variant="ghost" size="sm" type="button" onClick={() => change({ ...draft, gguf_path: null })}>
                  {t("aiModels.useBuiltin")}
                </Button>
              )}
            </div>
          </div>
        )}

        {remote && (
          <>
            <div className="w-field">
              <span className="w-label" aria-hidden="true">
                {t("aiModels.provider")}
              </span>
              <Dropdown
                label={t("aiModels.provider")}
                tone="neutral"
                selectedValue={draft.provider}
                options={providersFor(providers, feature, draft.source).map((p) => ({
                  value: p.id,
                  label: p.id === "custom" ? t("aiModels.custom") : p.name,
                }))}
                onSelect={(id) => change(withProvider(providers, draft, id))}
              />
            </div>

            {draft.provider === "custom" && rule.apis.length > 1 && (
              <div className="w-field">
                <span className="w-label" aria-hidden="true">
                  {t("aiModels.api")}
                </span>
                <Segmented<AiApi>
                  label={t("aiModels.api")}
                  value={draft.api}
                  options={rule.apis.map((a) => ({ value: a, label: t(`aiModels.apiName.${a}`) }))}
                  onChange={(api) => change({ ...draft, api })}
                />
              </div>
            )}

            {!named && address}

            <TextField
              label={t(preset?.needs_key ? "aiModels.key" : "aiModels.keyOptional")}
              type="password"
              value={key}
              dir="ltr"
              autoComplete="off"
              spellCheck={false}
              placeholder={hasKey && !keyRefused ? t("aiModels.keySaved") : undefined}
              error={
                keyRefused ? (
                  <span role="alert">
                    {/* The retype sentence is whole: the core's detail would say it twice. */}
                    {retype ? t("aiModels.retypeKey") : `${t("aiModels.error.bad_key")} ${t("aiModels.checkKey")}`}
                    {!retype && error?.detail && <span dir="auto"> {error.detail}</span>}
                  </span>
                ) : undefined
              }
              hint={
                info.key_from_env && !hasKey
                  ? t("aiModels.keyFromEnv")
                  : named && !hasKey && !key
                    ? t("aiModels.keyFrom", { name })
                    : t("aiModels.keyHint")
              }
              onChange={(e) => setTyped({ text: e.target.value, for: addressOf(providers, draft) })}
            />
            <div className="ai-actions">
              {hasKey && (
                <>
                  {!keyRefused && <span className="ai-saved">{t("aiModels.keySaved")}</span>}
                  <Button
                    variant="ghost"
                    size="sm"
                    type="button"
                    disabled={busy}
                    onClick={() =>
                      void run(async () => {
                        await aiApi.clearKey(feature);
                        setKeyHost(null);
                        setRemoved(true);
                      })
                    }
                  >
                    {t("aiModels.removeKey")}
                  </Button>
                </>
              )}
              {keySource && !key.trim() && (
                <label className="ai-check">
                  <input
                    type="checkbox"
                    checked={reuse === keySource.feature}
                    onChange={(e) => setReuse(e.target.checked ? keySource.feature : null)}
                  />
                  <span>
                    {t("aiModels.sameKey", { feature: t(`aiModels.feature.${keySource.feature}.name`) })}
                  </span>
                </label>
              )}
            </div>

            <TextField
              label={t("aiModels.model")}
              value={draft.model}
              list={listId}
              dir="ltr"
              spellCheck={false}
              autoComplete="off"
              hint={rule.kind === "agent" ? t("aiModels.agentModelHint") : undefined}
              onChange={(e) => {
                const found = models?.find((m) => m.id === e.target.value);
                setTest(null);
                setDraft({ ...draft, model: e.target.value, context_tokens: found?.context_tokens ?? draft.context_tokens });
              }}
            />
            <datalist id={listId}>
              {models?.map((m) => <option key={m.id} value={m.id} />)}
            </datalist>
            {preset?.can_list_models && (
              <div className="ai-actions">
                <Button
                  variant="secondary"
                  size="sm"
                  type="button"
                  disabled={busy || editing || Boolean(problem)}
                  onClick={() => void probe("models", false)}
                >
                  {t("aiModels.loadModels")}
                </Button>
                <span role="status">{models ? t("aiModels.modelsFound", { count: models.length }) : ""}</span>
              </div>
            )}

            {named && address}

            {rule.kind === "text" && !listed?.context_tokens && (
              <details className="ai-more" open={info.choice.context_tokens !== null || undefined}>
                <summary>{t("aiModels.moreOptions")}</summary>
                <TextField
                  label={t("aiModels.context")}
                  inputMode="numeric"
                  value={draft.context_tokens?.toString() ?? ""}
                  hint={t("aiModels.contextHint")}
                  onChange={(e) => {
                    const n = Math.floor(Number(e.target.value.replace(/\D/g, "")));
                    setDraft({ ...draft, context_tokens: n > 0 ? n : null });
                  }}
                />
              </details>
            )}

            {ownPrice && (
              <fieldset className="ai-price">
                <legend className="w-label">{t("aiModels.price")}</legend>
                <TextField
                  label={t("aiModels.priceInput")}
                  inputMode="decimal"
                  value={price.input}
                  onChange={(e) => setPrice({ ...price, input: e.target.value })}
                />
                <TextField
                  label={t("aiModels.priceOutput")}
                  inputMode="decimal"
                  value={price.output}
                  onChange={(e) => setPrice({ ...price, output: e.target.value })}
                />
                <p className={badPrice ? "w-field__error" : "w-hint"}>
                  {t(badPrice ? "aiModels.priceBad" : "aiModels.priceHint")}
                </p>
              </fieldset>
            )}

            <div className="ai-actions">
              <Button
                variant="secondary"
                size="sm"
                type="button"
                disabled={busy || editing || Boolean(problem)}
                onClick={() => void probe("test", false)}
              >
                {t("aiModels.test")}
              </Button>
              <span className="w-hint">{t("aiModels.testHint")}</span>
            </div>
          </>
        )}

        {/* Stays in view: Save needs no scrolling, and what a press did shows beside it. */}
        <div className="ai-foot">
        <div role="status">
          {test && (
            <p className="ai-test">
              {t("aiModels.testOk", { ms: test.ms })}
              <q dir="auto">{test.sample}</q>
            </p>
          )}
        </div>
        {error && (!atField || unchanged) && (
          <p className="w-field__error" role="alert">
            {!atField && t(`aiModels.error.${error.code}`)}
            {!atField && error.detail && <span dir="auto"> {error.detail}</span>}
            {unchanged && <span className="block">{t("aiModels.nothingChanged")}</span>}
          </p>
        )}

        {asking ? (
          <div className="ai-consent" role="group" aria-label={t("aiModels.consentLabel")}>
            <p role="alert">
              {[feature, ...also.map((i) => i.feature)].map((f) => (
                <span key={f} className="block">
                  {t(`aiModels.sends.${f}`, { name, host })}
                </span>
              ))}
              {insecure && ` ${t("aiModels.unencrypted")}`}
            </p>
            <div className="ai-actions">
              <Button
                variant="primary"
                type="button"
                disabled={busy || editing}
                onClick={() => void (asking === "save" ? save(true) : probe(asking, true))}
              >
                {asking === "save"
                  ? t("aiModels.consentYes", { name })
                  : t(asking === "test" ? "aiModels.saveAndTest" : "aiModels.saveAndLoad")}
              </Button>
              <Button variant="ghost" type="button" onClick={() => setAsking(null)}>
                {t("aiModels.back")}
              </Button>
            </div>
          </div>
        ) : (
          <div className="ai-actions ai-actions--end">
            <Button variant="ghost" type="button" onClick={onClose}>
              {t("aiModels.cancel")}
            </Button>
            <Button variant="primary" type="submit" disabled={busy || editing || Boolean(problem) || badPrice || (modelRequired && remote && !draft.model.trim())}>
              {t("aiModels.save")}
            </Button>
          </div>
        )}
        </div>
      </form>
    </Dialog>
  );
}
