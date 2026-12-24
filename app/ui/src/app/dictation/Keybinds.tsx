import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ipc } from "@/ipc";
import { commands, type Keybind } from "@/bindings";
import { Button, EmptyState, Kbd } from "@/design/primitives";
import { keycapLabel, keycapLabels } from "@/lib/utils/keyboard";
import { comboFromEvent, knownKey } from "./combo";
import { LoadState } from "./LoadState";
import { hasCtrlOrAlt, isReserved } from "./logic";
import { errorText, unwrap, useLoad } from "./useLoad";
import { PenTitle } from "./PenTitle";
import { saveKeybinds } from "@/hooks/useKeybinds";

// The t6 defaults (docs/room/plans/t6.md, the hotkey registry); they avoid Chrome's and Zoom's own.
const DEFAULTS: Record<string, string> = {
  dictation: "ctrl+alt+d",
  agent: "ctrl+alt+a",
  // Decision 78(e): Ctrl+Alt+M is often taken; the core's DEFAULT_KEYBINDS has the same.
  meeting: "ctrl+alt+shift+m",
  flag: "ctrl+alt+f",
};

// While a capture runs, Whisper's own keybinds are paused in the core, so pressing one reaches this
// page instead of starting dictation (VB batch 5). A failure only means they stayed on: logged, no more.
const pauseOwnKeys = () => commands.suspendAllBindings().catch((e) => console.warn("keybinds stayed on", e));
const resumeOwnKeys = () => commands.resumeAllBindings().catch((e) => console.warn("keybinds not resumed", e));

// Whisper runs on Windows only (outcomes doc), so keys are labelled the Windows way.
const spoken = (binding: string) => keycapLabel(binding, "windows");
const compact = (binding: string) => keycapLabels(binding, "windows").join("+");

/** Board 4: the global keybinds. A change is saved as soon as the new combo is pressed. */
export function Keybinds() {
  const { t } = useTranslation();
  const binds = useLoad(() => ipc.settings.getKeybinds(), "keybinds");
  const [capturing, setCapturing] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [askReset, setAskReset] = useState(false);
  const list = binds.load.state === "ready" ? binds.load.data : [];
  // The user's own combos that Reset would lose (vf-53).
  const custom = list.filter((b) => DEFAULTS[b.action] !== undefined && b.binding !== DEFAULTS[b.action]).length;
  const latest = useRef({ list });
  latest.current = { list };
  // vc-hunt-M26: Reset's confirm opens on Keep mine and, once it closes, gives focus back to Reset.
  const resetButton = useRef<HTMLButtonElement>(null);
  const keepMine = useRef<HTMLButtonElement>(null);
  const wasAsking = useRef(false);
  useEffect(() => {
    if (askReset) keepMine.current?.focus();
    else if (wasAsking.current) resetButton.current?.focus();
    wasAsking.current = askReset;
  }, [askReset]);
  const resetBlocked = saving || custom === 0 || askReset;

  const label = (action: string) => t(`dictationSettings.keybinds.actions.${action}`, { defaultValue: action });
  const about = (action: string) => t(`dictationSettings.keybinds.about.${action}`, { defaultValue: "" });
  // vc-hunt-L30: what each Change button changes, said in its name.
  const named = (action: string) => t(`dictationSettings.keybinds.names.${action}`, { defaultValue: action });
  const capturedNow = list.find((b) => b.action === capturing);
  const prompt = capturedNow ? t("dictationSettings.keybinds.capture", { keys: compact(capturedNow.binding) }) : "";

  const save = async (next: Keybind[]) => {
    setSaving(true);
    try {
      await unwrap(saveKeybinds(next));
      binds.set(next);
    } catch (err) {
      setProblem(t("dictationSettings.keybinds.refused", { error: errorText(err) }));
    } finally {
      setSaving(false);
    }
  };

  // A page that reloaded mid-capture never ran its cleanup: resume once on mount (the core does
  // nothing when nothing is paused, and ends a lost pause by itself after 60 s anyway).
  useEffect(() => {
    void resumeOwnKeys();
  }, []);

  // While capturing, every key goes to the capture: Escape keeps the old combo, Tab leaves. Whisper's
  // own keybinds are paused until the capture ends, however it ends (a combo, Esc, Cancel, blur, or
  // leaving the page). The core ends a pause by itself after 60 s, so an open capture renews it.
  useEffect(() => {
    if (!capturing) return;
    void pauseOwnKeys();
    const renew = setInterval(() => void pauseOwnKeys(), 20_000);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Tab") return;
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) return setCapturing(null);
      const combo = comboFromEvent(e);
      if (!combo) return; // modifiers only so far
      setCapturing(null);
      // A key the core's parser doesn't know is refused here, in plain words (VB batch 5).
      if (!knownKey(combo)) return setProblem(t("dictationSettings.keybinds.unknownKey", { keys: spoken(combo) }));
      if (isReserved(combo)) return setProblem(t("dictationSettings.keybinds.reserved", { keys: spoken(combo) }));
      if (!hasCtrlOrAlt(combo)) return setProblem(t("dictationSettings.keybinds.needsModifier"));
      const all = latest.current.list;
      const clash = all.find((b) => b.action !== capturing && b.binding === combo);
      if (clash) {
        return setProblem(t("dictationSettings.keybinds.taken", { action: label(clash.action), keys: spoken(combo) }));
      }
      void save(all.map((b) => (b.action === capturing ? { ...b, binding: combo } : b)));
    };
    // Space would "click" the focused button on key-up and end the capture.
    const onKeyUp = (e: KeyboardEvent) => e.key !== "Tab" && e.preventDefault();
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("keyup", onKeyUp, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("keyup", onKeyUp, true);
      clearInterval(renew);
      void resumeOwnKeys();
    };
  }, [capturing]);

  return (
    <div className="ds-page">
      <header className="ds-head">
        <div>
          <h1><PenTitle shape={2}>{t("dictationSettings.keybinds.title")}</PenTitle></h1>
          <p>{t("dictationSettings.keybinds.description")}</p>
        </div>
        {/* aria-disabled, not disabled: it keeps focus when the confirm hands it back (M26). */}
        <Button
          ref={resetButton}
          variant="ghost"
          aria-disabled={resetBlocked || undefined}
          onClick={() => {
            if (resetBlocked) return;
            setProblem(null);
            setAskReset(true);
          }}
        >
          {t("dictationSettings.keybinds.reset")}
        </Button>
      </header>
      {askReset && (
        <div
          className="ds-callout"
          role="alert"
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              setAskReset(false);
            }
          }}
        >
          <span>{t("dictationSettings.keybinds.resetAsk", { count: custom })}</span>
          <span className="ds-inline">
            <Button ref={keepMine} size="sm" variant="ghost" onClick={() => setAskReset(false)}>
              {t("dictationSettings.keybinds.keepMine")}
            </Button>
            <Button
              size="sm"
              variant="danger"
              onClick={() => {
                setAskReset(false);
                void save(list.map((b) => ({ ...b, binding: DEFAULTS[b.action] ?? b.binding })));
              }}
            >
              {t("dictationSettings.keybinds.resetConfirm", { count: custom })}
            </Button>
          </span>
        </div>
      )}
      <section className="ds-card">
        <LoadState load={binds.load} onRetry={binds.reload} />
        {binds.load.state === "ready" && list.length === 0 && <EmptyState title={t("dictationSettings.keybinds.empty")} />}
        {list.length > 0 && (
          <ul className="ds-rows" aria-label={t("dictationSettings.keybinds.listLabel")}>
            {list.map((b) => (
              <li key={b.action} className="ds-row ds-row--keys">
                <div className="ds-row__text">
                  <strong>{label(b.action)}</strong>
                  {about(b.action) && <span>{about(b.action)}</span>}
                </div>
                {/* Design pass 5: the keys and Change move together, so every row lines up. */}
                <span className="ds-row__end">
                  {capturing === b.action ? (
                    // Said by the page's live region below (L29); shown here.
                    <span className="ds-capture" aria-hidden="true">
                      {prompt}
                    </span>
                  ) : (
                    <Kbd keys={compact(b.binding)} />
                  )}
                  {/* M26: aria-disabled while saving, so the focused button keeps focus. */}
                  <Button
                    size="sm"
                    variant={capturing === b.action ? "ghost" : "secondary"}
                    aria-disabled={saving || undefined}
                    aria-label={t(
                      capturing === b.action ? "dictationSettings.keybinds.cancelLabel" : "dictationSettings.keybinds.changeLabel",
                      { keybind: named(b.action) },
                    )}
                    onClick={() => {
                      if (saving) return;
                      setProblem(null);
                      setCapturing(capturing === b.action ? null : b.action);
                    }}
                    onBlur={() => capturing === b.action && setCapturing(null)}
                  >
                    {capturing === b.action ? t("dictationSettings.keybinds.cancel") : t("dictationSettings.keybinds.change")}
                  </Button>
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
      {/* vc-hunt-L29: one live region, always on the page, so the capture prompt is announced. */}
      <p className="sr-only" role="status">
        {prompt}
      </p>
      {problem && (
        <p className="ds-callout" role="alert">
          <svg
            width="16"
            height="16"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" />
            <path d="M12 9v4" />
            <path d="M12 17h.01" />
          </svg>
          <span>{problem}</span>
        </p>
      )}
      <p className="ds-meta">{t("dictationSettings.keybinds.footer")}</p>
    </div>
  );
}
