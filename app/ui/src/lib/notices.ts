import type { TFunction } from "i18next";
import { platform } from "@tauri-apps/plugin-os";
import { commands, type NoticeCode, type Result } from "@/bindings";
import type { MainTarget } from "@/app/mainSection";
import { settingsRepairedLines } from "./settingsRepaired";

interface NoticeDisplay {
  title: string;
  // Without one, the Live overlay shows the notice's detail instead. It gets that detail too.
  explanation?: (t: TFunction, detail?: string | null) => string;
  // The explanation already says the detail (d217: a count), so it isn't shown again on its own.
  detailInExplanation?: boolean;
  // A link under the notice to the page that deals with it (d217).
  link?: { label: string; target: Omit<MainTarget, "job"> };
  // d197: a notice the user must see. Its toast never fades by itself; it stays until dismissed.
  staysUntilDismissed?: true;
  // d202: one label per line of the detail, in order, each given that line. A line with no label of
  // its own is shown as it came. With labels, the lines are always a list, even a single one.
  // d205: or one function given every line, for a detail whose lines are grouped (d205's reset
  // settings: several fields can share one line). It returns the lines to show, still a list.
  detailLines?: ((t: TFunction, line: string) => string)[] | ((t: TFunction, lines: string[]) => string[]);
  // d202: a button in the notice's row, shown only when the detail has at least `needsLines` lines.
  // An error from `run` is shown in the row, in the core's words.
  action?: {
    label: (t: TFunction) => string;
    needsLines: number;
    run: () => Promise<Result<null, string>>;
  };
}

// See "Error notices" in AGENTS.md for how to add a code.
const NOTICE_DISPLAY: Record<NoticeCode, NoticeDisplay> = {
  TranscriptionFailed: {
    title: "errors.transcriptionFailedTitle",
  },
  PasteFailed: {
    title: "errors.pasteFailedTitle",
    explanation: (t) => t("errors.pasteFailed"),
  },
  PasteBlockedElevated: {
    title: "errors.pasteBlockedElevatedTitle",
    explanation: (t) => t("errors.pasteBlockedElevated"),
  },
  NoMicrophone: {
    title: "errors.noInputDeviceTitle",
    explanation: (t) => t("errors.noInputDevice"),
  },
  MicrophoneSilent: {
    title: "errors.microphoneSilentTitle",
    explanation: (t) => t("errors.microphoneSilent"),
  },
  MicPermissionDenied: {
    title: "errors.micPermissionDeniedTitle",
    explanation: (t) =>
      t(`errors.micPermissionDenied.${platform()}`, {
        defaultValue: t("errors.micPermissionDenied.generic"),
      }),
  },
  RecordingFailed: {
    title: "errors.recordingFailedTitle",
  },
  ModelLoadFailed: {
    title: "errors.modelLoadFailedTitle",
    explanation: (t) => t("errors.modelLoadFailed"),
  },
  PostProcessFailed: {
    title: "errors.postProcessFailedTitle",
    explanation: (t) => t("errors.postProcessFailed"),
  },
  FileTranscriptionFailed: {
    title: "errors.fileTranscriptionFailedTitle",
  },
  FilePostProcessFailed: {
    title: "errors.filePostProcessFailedTitle",
    explanation: (t) => t("errors.filePostProcessFailed"),
  },
  MicrophoneNotFound: {
    title: "errors.microphoneNotFoundTitle",
    explanation: (t) => t("errors.microphoneNotFound"),
  },
  AccuracyModelMissing: {
    title: "errors.accuracyModelMissingTitle",
    explanation: (t) => t("errors.accuracyModelMissing"),
  },
  // d205: placeholder text; CL owns this entry's copy.
  // d205: a repair at load reset at least one setting. The detail is the reset field names, one per
  // line; each is named with its page, or as "Other settings" when its reset changes nothing seen.
  // Raised once, so it stays until dismissed.
  SettingsRepaired: {
    title: "errors.settingsRepairedTitle",
    explanation: (t) => t("errors.settingsRepaired"),
    detailLines: settingsRepairedLines,
    staysUntilDismissed: true,
  },
  // d217: the core sends only how many corrections it paused, never a word.
  LearnedWordsPaused: {
    title: "errors.learnedWordsPausedTitle",
    explanation: (t, detail) =>
      t("errors.learnedWordsPaused", { count: Number(detail) || 0 }),
    detailInExplanation: true,
    link: {
      label: "errors.learnedWordsPausedOpen",
      target: { section: "dictation", page: "words" },
    },
  },
  // Once: a saved choice sent speech to an address, which it can't any more.
  SpeechOnThisPc: {
    title: "errors.speechOnThisPcTitle",
    explanation: (t) => t("errors.speechOnThisPc"),
    staysUntilDismissed: true,
  },
  KeybindUnavailable: {
    title: "errors.keybindUnavailableTitle",
    explanation: (t) => t("errors.keybindUnavailable"),
  },
  AgentKeybindUnavailable: {
    title: "errors.agentKeybindUnavailableTitle",
    explanation: (t) => t("errors.agentKeybindUnavailable"),
  },
  MeetingKeybindUnavailable: {
    title: "errors.meetingKeybindUnavailableTitle",
    explanation: (t) => t("errors.meetingKeybindUnavailable"),
  },
  FlagKeybindUnavailable: {
    title: "errors.flagKeybindUnavailableTitle",
    explanation: (t) => t("errors.flagKeybindUnavailable"),
  },
  // d197: the detail names each change that wasn't saved, and why.
  WriteFailed: {
    title: "errors.writeFailedTitle",
    staysUntilDismissed: true,
  },
  // d198: a cold start's dictation used the default mode and none of the user's words.
  WordsNotLoaded: {
    title: "errors.wordsNotLoadedTitle",
    explanation: (t) => t("errors.wordsNotLoaded"),
  },
  // d202 condition 4: the portable notes folder takes no writes. The detail is the folder, then why.
  // Notes are never saved anywhere else, so it stays until dismissed.
  PortableNotesUnwritable: {
    title: "errors.portableNotesUnwritableTitle",
    explanation: (t) => t("errors.portableNotesUnwritable"),
    detailLines: [
      (t, path) => t("errors.portableNotesFolder", { path }),
      (t, reason) => t("errors.portableNotesReason", { reason }),
    ],
    staysUntilDismissed: true,
  },
  // d200: shown once, so it stays until dismissed. d202: the detail is this PC's data folder, then
  // its notes folder when there is one; the button opens that notes folder (the core opens the
  // folder it found, so no path is passed). It never shows a meeting's title.
  PortableHostMeetings: {
    title: "errors.portableHostMeetingsTitle",
    explanation: (t) => t("errors.portableHostMeetings"),
    detailLines: [
      (t, path) => t("errors.portableHostDataFolder", { path }),
      (t, path) => t("errors.portableHostNotesFolder", { path }),
    ],
    action: {
      label: (t) => t("errors.portableHostOpenNotes"),
      needsLines: 2,
      run: () => commands.openPortableHostNotesDir(),
    },
    staysUntilDismissed: true,
  },
  // vb-snapL3-L1: the store's loads keep failing; the detail is the cause.
  WordsLoadFailing: {
    title: "errors.wordsLoadFailingTitle",
    explanation: (t) => t("errors.wordsLoadFailing"),
  },
  // vb-hunt-d-M5: the detail says why the clipboard wasn't put back.
  ClipboardNotRestored: {
    title: "errors.clipboardNotRestoredTitle",
    explanation: (t) => t("errors.clipboardNotRestored"),
  },
};

export const noticeDisplay = (code: NoticeCode) => NOTICE_DISPLAY[code];
