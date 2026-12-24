import { platform } from "@tauri-apps/plugin-os";
import {
  checkAccessibilityPermission,
  checkMicrophonePermission,
} from "tauri-plugin-macos-permissions-api";
import { commands } from "@/bindings";

/** Where a returning user's start lands: the permissions page, or the app. */
export type ReturningStep = "permissions" | "done";

const reveal = async () => {
  try {
    await commands.showMainWindowCommand();
  } catch (e) {
    console.warn("Failed to show main window for permission onboarding:", e);
  }
};

/**
 * A returning user's start. On macOS a missing accessibility or microphone permission brings the
 * window forward on the permissions page (d161 keeps it: that is where lost accessibility access is
 * noticed). If the check itself fails, the app opens and the user can fix it there.
 */
export async function returningStart(): Promise<ReturningStep> {
  if (platform() === "macos") {
    try {
      const [hasAccessibility, hasMicrophone] = await Promise.all([
        checkAccessibilityPermission(),
        checkMicrophonePermission(),
      ]);
      if (!hasAccessibility || !hasMicrophone) {
        await reveal();
        return "permissions";
      }
    } catch (e) {
      console.warn("Failed to check macOS permissions:", e);
    }
  }
  // d161: Windows forces no window at start. A blocked microphone is explained by the overlay when
  // the user dictates (overlay error mic_permission), and first run has its own Microphone step.
  return "done";
}
