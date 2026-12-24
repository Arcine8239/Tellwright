// d264 zoom-5 (CL 1.6): Meetings settings, "Calls": Detect calls (on by default, the card is the consent) and, per
// call app, Ask / Always / Never. Always starts at once with a notice and an Undo; the setting is turned off here.
import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Segmented, Switch } from "@/design/primitives";
import { logError } from "./api";
import { Notice } from "./Notice";
import { callSettings, type CallMode, type CallSettingsState } from "./callModes";

const MODES: CallMode[] = ["ask", "always", "never"];

export const CallSettings = () => {
  const { t } = useTranslation();
  // null until loaded (the controls stay disabled); "off" when this core has no call detection (the section is not shown).
  const [state, setState] = useState<CallSettingsState | null | "off">(null);
  const [failed, setFailed] = useState(false);

  const load = useCallback(async () => {
    try {
      setState((await callSettings.get()) ?? "off");
    } catch (e) {
      logError("call settings", e);
      setState("off");
    }
  }, []);
  useEffect(() => void load(), [load]);

  if (state === "off") return null;
  const detect = state?.detect ?? false;

  const save = async (change: () => Promise<unknown>, next: CallSettingsState, before: CallSettingsState | null) => {
    setState(next);
    try {
      await change();
      setFailed(false);
    } catch (e) {
      logError("save call setting", e);
      setState(before);
      setFailed(true);
    }
  };

  return (
    <section className="flex flex-col gap-3" aria-labelledby="calls-group" data-testid="call-settings">
      <h2 id="calls-group" className="w-heading">
        {t("meetings.calls.group")}
      </h2>
      {failed && <Notice tone="danger">{t("meetings.errors.prefsSave")}</Notice>}
      <div className="flex items-start justify-between gap-6">
        <div className="flex flex-col gap-1">
          <h3 id="call-detect" className="w-label">
            {t("meetings.calls.detect")}
          </h3>
          <p id="call-detect-hint" className="w-hint max-w-[52ch]">
            {t("meetings.calls.detectHint")}
          </p>
        </div>
        <Switch
          labelledBy="call-detect"
          aria-describedby="call-detect-hint"
          checked={detect}
          disabled={state === null}
          onChange={(on) => state && void save(() => callSettings.setDetect(on), { ...state, detect: on }, state)}
        />
      </div>
      {/* Disabled, not hidden, while detection is off: a fieldset disables every button inside it. */}
      <fieldset className="flex flex-col gap-2 border-0 p-0" disabled={!detect}>
        {(state?.apps ?? []).map((app) => (
          <div key={app.id} className="flex items-center justify-between gap-6">
            <span className="w-label">{app.name}</span>
            <Segmented
              label={t("meetings.calls.appWhen", { app: app.name })}
              value={app.mode}
              options={MODES.map((m) => ({ value: m, label: t(`meetings.calls.${m}`) }))}
              onChange={(mode) =>
                state &&
                void save(
                  () => callSettings.setApp(app.id, mode),
                  { ...state, apps: state.apps.map((a) => (a.id === app.id ? { ...a, mode } : a)) },
                  state,
                )
              }
            />
          </div>
        ))}
      </fieldset>
      {state !== null && !detect && <p className="w-hint">{t("meetings.calls.turnOnFirst")}</p>}
    </section>
  );
};
