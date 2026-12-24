import type { TFunction } from "i18next";
import {
  commands,
  type OldHistory,
  type OldHistoryPlaces,
  type OldHistoryPlacesDeleted,
} from "@/bindings";
import { openSection } from "@/app/sectionNav";
import { appLocale } from "@/lib/utils/appLocale";
import { notify, useNoticeStore } from "@/stores/noticeStore";

/**
 * The old dictation history an earlier version left (vc-hunt-M19, d173): history.db and
 * recordings/*.wav, in Whisper's data folder and (d191) in the earlier builds' folder,
 * %APPDATA%/local.whisper.app. Settings' Privacy group has a line for it, and a notice says so at
 * start, only while some is left in either place. Only the line's Delete, after its confirm,
 * removes it.
 */
export const OLD_HISTORY_NOTICE = "old-dictation-history";
const K = "settings.privacy.oldHistory";

const inPlace = (h: OldHistory) => h.history_files > 0 || h.recordings > 0;
const bytesOf = (h: OldHistory) => h.history_bytes + h.recording_bytes;
/** Some old history in either place. */
export const hasOldHistory = (p: OldHistoryPlaces) => inPlace(p.current) || inPlace(p.earlier);
/** The space it takes in both places together. */
export const oldHistoryBytes = (p: OldHistoryPlaces) => bytesOf(p.current) + bytesOf(p.earlier);

/** A size for people: bytes under 1 KB, then KB, MB or GB (1024-based, as File Explorer counts). */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} bytes`;
  const units = ["KB", "MB", "GB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = value >= 100 ? 0 : 1;
  const number = new Intl.NumberFormat(appLocale(), {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  }).format(value);
  return `${number} ${units[unit]}`;
}

/**
 * What is there, mid-sentence. Only in Whisper's folder it reads as before ("the history database
 * and 3 recordings"); the earlier builds' folder is named when it has some (d191).
 */
export function describeOldHistory(p: OldHistoryPlaces, t: TFunction): string {
  const here = inPlace(p.current);
  const there = inPlace(p.earlier);
  const earlier = () => t(`${K}.place.earlier`, { what: whatIn(p.earlier, t) });
  if (!there) return here ? whatIn(p.current, t) : "";
  if (!here) return earlier();
  return t(`${K}.place.both`, {
    current: t(`${K}.place.current`, { what: whatIn(p.current, t) }),
    earlier: earlier(),
  });
}

/** One place's history, mid-sentence. */
function whatIn(h: OldHistory, t: TFunction): string {
  const n = h.recordings;
  if (h.history_files > 0) {
    if (n === 0) return t(`${K}.what.db`);
    return n === 1 ? t(`${K}.what.dbAndOne`) : t(`${K}.what.dbAndMany`, { n });
  }
  return n === 1 ? t(`${K}.what.one`) : t(`${K}.what.many`, { n });
}

type Answer<T> = { status: "ok"; data: T } | { status: "error"; error: string };
const unwrap = async <T>(answer: Promise<Answer<T>>): Promise<T> => {
  const a = await answer;
  if (a.status === "error") throw new Error(a.error);
  return a.data;
};

/** What is left, read only. */
export const surveyOldHistory = (): Promise<OldHistoryPlaces> => unwrap(commands.oldHistoryGet());
/** Deletes it for good: only Settings' confirm calls this. */
export const deleteOldHistory = (): Promise<OldHistoryPlacesDeleted> =>
  unwrap(commands.oldHistoryDelete());

/** At start: a kept info notice, only when old history exists; its action opens General settings. */
export async function raiseOldHistoryNotice(t: TFunction): Promise<void> {
  const h = await surveyOldHistory();
  if (!hasOldHistory(h)) return;
  notify({
    key: OLD_HISTORY_NOTICE,
    level: "info",
    title: t(`${K}.noticeTitle`),
    detail: t(`${K}.noticeDetail`, {
      what: describeOldHistory(h, t),
      size: formatBytes(oldHistoryBytes(h)),
    }),
    action: { label: t(`${K}.noticeAction`), onClick: () => openSection("general") },
  });
}

/** Once the history is gone, so is its notice. */
export const clearOldHistoryNotice = () =>
  useNoticeStore.getState().clearLocal(OLD_HISTORY_NOTICE);
