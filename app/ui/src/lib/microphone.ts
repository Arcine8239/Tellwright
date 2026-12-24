import type { AudioDevice } from "@/bindings";

/**
 * The device a stored `selected_microphone` names (t6-23). It holds the device's id (AudioDevice.index),
 * which dictation opens by; a name stored before t6-23 still matches until the core migrates it. The id
 * wins when both could match. The default ("default", "Default" or empty) and an unplugged device match
 * nothing.
 */
export function findMic(stored: string | null | undefined, devices: readonly AudioDevice[]): AudioDevice | undefined {
  if (!stored || stored === "default" || stored === "Default") return undefined;
  return devices.find((d) => d.index === stored) ?? devices.find((d) => d.name === stored);
}

/**
 * The real microphones in the core's list. get_available_microphones always starts with its own
 * "Default" entry (id "default"): that is the Windows default, not a device, so it is dropped here as
 * Settings drops it (settingsStore), and a list holding only it means no microphone (vc-hunt-M14).
 */
export function realMics(devices: readonly AudioDevice[]): AudioDevice[] {
  return devices.filter((d) => d.index !== "default" && d.name !== "Default" && d.name !== "default");
}

/** The stored microphone's name to show: null for the default, the stored value if it isn't plugged in. */
export function micLabel(stored: string | null | undefined, devices: readonly AudioDevice[]): string | null {
  if (!stored || stored === "default" || stored === "Default") return null;
  return findMic(stored, devices)?.name ?? stored;
}
