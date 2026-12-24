// The app's version, small at the foot of the menu (About says it too).
import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";

/** The app's version, "" until it is known: callers show nothing then, never a "v" on its own. */
export function useAppVersion(): string {
  const [version, setVersion] = useState("");
  useEffect(() => {
    getVersion()
      // A host with no version can answer with something that is not text.
      .then((v) => setVersion(typeof v === "string" ? v : ""))
      .catch((error) => console.error("Failed to get app version:", error));
  }, []);
  return version;
}

export function SidebarVersion() {
  const version = useAppVersion();
  if (!version) return null;
  return (
    // eslint-disable-next-line i18next/no-literal-string
    <span className="px-2.5 pb-1 font-w-mono tabular-nums text-w-micro text-w-ink-soft">v{version}</span>
  );
}
