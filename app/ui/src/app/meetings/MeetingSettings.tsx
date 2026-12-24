import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy } from "lucide-react";
import { resolveResource } from "@tauri-apps/api/path";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type { ExtensionState, Pairing } from "@/bindings";
import { ipc } from "@/ipc";
import { Button, Surface, Switch, TextField } from "@/design/primitives";
import { call, logError } from "./api";
import { CallSettings } from "./CallSettings";
import { RunsOn } from "./RunsOn";
import { Notice } from "./Notice";

const Section = ({ title, help, children }: { title: string; help: string; children: ReactNode }) => (
  <section className="flex flex-col gap-3">
    <div className="flex flex-col gap-1">
      <h2 className="w-heading">{title}</h2>
      <p className="w-hint max-w-[60ch]">{help}</p>
    </div>
    {children}
  </section>
);

const CopyField = ({ label, value }: { label: string; value: string }) => {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  return (
    <div className="flex items-center justify-between gap-3 px-4 py-3">
      <span className="w-label">{label}</span>
      <span className="flex min-w-0 items-center gap-2">
        <code className="w-mono truncate rounded-w-sm bg-w-sunken px-2.5 py-1 text-w-ink" aria-label={label}>
          {value}
        </code>
        <Button
          size="sm"
          variant="ghost"
          icon={copied ? <Check aria-hidden /> : <Copy aria-hidden />}
          onClick={async () => {
            try {
              await navigator.clipboard.writeText(value);
              setCopied(true);
              setTimeout(() => setCopied(false), 1500);
            } catch {
              // The value stays on screen to select and copy by hand.
            }
          }}
        >
          <span aria-live="polite">{copied ? t("meetings.prefs.copied") : t("meetings.prefs.copy")}</span>
          {/* cl-audit-MT5: the two Copy buttons say which value each copies. */}
          <span className="sr-only"> {label}</span>
        </Button>
      </span>
    </div>
  );
};

/** The browser extension the installer carries (d281). The folder is the manifest's. */
const EXTENSION_MANIFEST = "resources/meet-extension/manifest.json";

/** Where the shipped extension is and how to load it. Nothing shows until the path is known. */
const ExtensionFolder = () => {
  const { t } = useTranslation();
  const [manifest, setManifest] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let live = true;
    resolveResource(EXTENSION_MANIFEST)
      // Windows can answer with its verbatim `\\?\` prefix, which Chrome's folder dialog doesn't take.
      .then((p) => live && setManifest(p.replace(/^\\\\\?\\/, "")))
      .catch((e) => logError("extension folder", e));
    return () => {
      live = false;
    };
  }, []);

  if (!manifest) return null;
  return (
    <>
      <p className="w-hint max-w-[60ch]">{t("meetings.prefs.extensionInstall")}</p>
      <Surface className="divide-y divide-w-edge">
        <CopyField label={t("meetings.prefs.extensionFolder")} value={manifest.replace(/[\\/]manifest\.json$/, "")} />
      </Surface>
      <div>
        <Button
          size="sm"
          onClick={async () => {
            try {
              await revealItemInDir(manifest);
              setFailed(false);
            } catch (e) {
              logError("show the extension folder", e);
              setFailed(true);
            }
          }}
        >
          {t("meetings.prefs.extensionShowFolder")}
        </Button>
      </div>
      {failed && <Notice tone="danger">{t("meetings.errors.extensionFolder")}</Notice>}
    </>
  );
};

export const MeetingSettings = () => {
  const { t } = useTranslation();
  const [name, setName] = useState("");
  const nameField = useRef<HTMLInputElement>(null);
  const [savedName, setSavedName] = useState<string | null>(null);
  // null until loaded: the switch stays disabled, so an early click can't be overwritten by the load.
  const [keepAudio, setKeepAudio] = useState<boolean | null>(null);
  // d237: nothing listens until the user pairs the extension; the port and code show only then.
  // "NotListening": paired, but another program has the port (vb-listener-M1).
  const [extension, setExtension] = useState<ExtensionState | null>(null);
  const [pairing, setPairing] = useState<Pairing | null>(null);
  const [pairingBusy, setPairingBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);

  const load = useCallback(async () => {
    setLoadFailed(false);
    try {
      const [n, keep, on] = await Promise.all([
        call(ipc.meeting.meetingUserNameGet()),
        call(ipc.meeting.meetingKeepAudioGet()),
        call(ipc.meeting.meetingExtensionGet()),
      ]);
      setName(n);
      setSavedName(n);
      setKeepAudio(keep);
      setPairing(on === "Listening" ? await call(ipc.meeting.meetingPairingGet()) : null);
      setExtension(on);
    } catch (e) {
      logError("settings", e);
      setLoadFailed(true);
    }
  }, []);

  useEffect(() => void load(), [load]);

  const run = async (fn: () => Promise<unknown>) => {
    try {
      await fn();
      setError(null);
      return true;
    } catch (e) {
      logError("save setting", e);
      setError(t("meetings.errors.prefsSave"));
      return false;
    }
  };

  const pair = async (on: boolean) => {
    const was = extension;
    setPairingBusy(true);
    setExtension(on ? "Listening" : "Off");
    try {
      await call(ipc.meeting.meetingExtensionSet(on));
      setPairing(on ? await call(ipc.meeting.meetingPairingGet()) : null);
      setError(null);
    } catch (e) {
      logError("pair the extension", e);
      setExtension(was);
      setError(t(on ? "meetings.errors.pairing" : "meetings.errors.prefsSave"));
    } finally {
      setPairingBusy(false);
    }
  };

  const trimmed = name.trim();
  const saveName = async () => {
    if (trimmed && (await run(() => call(ipc.meeting.meetingUserNameSet(trimmed))))) {
      setSavedName(trimmed);
      // The Save button turns into "Saved": keep keyboard focus in the field (t7-vf-24).
      nameField.current?.focus();
    }
  };

  return (
    <div className="flex max-w-xl flex-col gap-10">
      <p className="flex flex-wrap gap-x-4 gap-y-1 empty:hidden">
        <RunsOn feature="speech" />
        <RunsOn feature="summary" />
      </p>
      {error && <Notice tone="danger">{error}</Notice>}
      {loadFailed && (
        <Notice
          tone="danger"
          action={
            <Button size="sm" onClick={() => void load()}>
              {t("meetings.retry")}
            </Button>
          }
        >
          {t("meetings.errors.prefsLoad")}
        </Notice>
      )}

      <Section title={t("meetings.prefs.you")} help={t("meetings.prefs.youHelp")}>
        <form
          className="flex items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            void saveName();
          }}
        >
          <div className="flex-1">
            <TextField ref={nameField} aria-label={t("meetings.prefs.you")} placeholder={t("meetings.prefs.youPlaceholder")} value={name} onChange={(e) => setName(e.target.value)} />
          </div>
          {trimmed && trimmed === savedName ? (
            // Readable text, not a faded disabled button (t7-vf-23).
            <span className="inline-flex h-[var(--w-control-md)] items-center gap-1.5 px-2 text-w-small text-w-ink-soft" role="status">
              <Check aria-hidden className="h-4 w-4 text-w-foam-ink" />
              {t("meetings.prefs.saved")}
            </span>
          ) : (
            <Button type="submit" variant="primary" disabled={!trimmed}>
              {t("meetings.prefs.save")}
            </Button>
          )}
        </form>
      </Section>

      <section className="flex flex-col gap-3">
        <div className="flex items-start justify-between gap-6">
          <div className="flex flex-col gap-1">
            <h2 id="pair-extension" className="w-heading">
              {t("meetings.prefs.extension")}
            </h2>
            <p className="w-hint max-w-[52ch]">{t("meetings.prefs.extensionHelp")}</p>
          </div>
          <Switch labelledBy="pair-extension" checked={extension !== null && extension !== "Off"} disabled={extension === null || pairingBusy} onChange={(on) => void pair(on)} />
        </div>
        {extension === "NotListening" && (
          <Notice
            tone="danger"
            action={
              <Button size="sm" onClick={() => void load()}>
                {t("meetings.retry")}
              </Button>
            }
          >
            {t("meetings.errors.pairing")}
          </Notice>
        )}
        {extension === "Listening" && pairing && (
          <>
            <ExtensionFolder />
            <p className="w-hint max-w-[60ch]">{t("meetings.prefs.extensionPaste")}</p>
            <Surface className="divide-y divide-w-edge">
              <CopyField label={t("meetings.prefs.port")} value={String(pairing.port)} />
              <CopyField label={t("meetings.prefs.code")} value={pairing.token} />
            </Surface>
          </>
        )}
      </section>

      <CallSettings />

      <div className="flex items-start justify-between gap-6">
        <div className="flex flex-col gap-1">
          <h2 id="keep-audio" className="w-heading">
            {t("meetings.prefs.keepAudio")}
          </h2>
          <p className="w-hint max-w-[52ch]">{t("meetings.prefs.keepAudioHelp")}</p>
        </div>
        <Switch
          labelledBy="keep-audio"
          checked={keepAudio ?? false}
          disabled={keepAudio === null}
          onChange={async (on) => {
            setKeepAudio(on);
            if (!(await run(() => call(ipc.meeting.meetingKeepAudioSet(on))))) setKeepAudio(!on);
          }}
        />
      </div>
    </div>
  );
};
