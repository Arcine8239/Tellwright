import React from "react";
import { useTranslation } from "react-i18next";
import { NoticeBadgeIcon } from "@/components/icons/NoticeBadgeIcon";
import { NoticeInfoIcon } from "@/components/icons/NoticeInfoIcon";
import { useNoticeStore } from "@/stores/noticeStore";

/** Counts the active notices and opens the panel that lists them. */
const NoticeChip: React.FC = () => {
  const { t } = useTranslation();
  const backendNotices = useNoticeStore((s) => s.notices);
  const local = useNoticeStore((s) => s.local);
  const panelOpen = useNoticeStore((s) => s.panelOpen);
  const openPanel = useNoticeStore((s) => s.openPanel);
  const hide = useNoticeStore((s) => s.hide);

  const notices = [...backendNotices, ...local.filter((n) => n.kept)];
  if (notices.length === 0) return null;

  // Plain keys, not plural ones: languages with more plural forms than this
  // app's `_one`/`_other` would fall back to English for a count of 2.
  const errors = notices.filter((notice) => notice.level === "error").length;
  // An info notice is a calm note (nothing is wrong), counted apart: never as a warning.
  const infos = notices.filter((notice) => notice.level === "info").length;
  const warnings = notices.length - errors - infos;
  const errorText = t(errors === 1 ? "notices.errorOne" : "notices.errorMany", {
    n: errors,
  });
  const warningText = t(
    warnings === 1 ? "notices.warningOne" : "notices.warningMany",
    { n: warnings },
  );
  const noteText = t(infos === 1 ? "notices.noteOne" : "notices.noteMany", {
    n: infos,
  });
  const attention =
    errors > 0 && warnings > 0
      ? t("notices.errorsAndWarnings", {
          errors: errorText,
          warnings: warningText,
        })
      : errors > 0
        ? errorText
        : warnings > 0
          ? warningText
          : null;
  const chipText =
    attention === null
      ? noteText
      : infos > 0
        ? t("notices.withNotes", { rest: attention, notes: noteText })
        : attention;
  const Icon =
    errors === 0 && warnings === 0 ? NoticeInfoIcon : NoticeBadgeIcon;
  const iconColor =
    errors > 0
      ? "text-error"
      : warnings > 0
        ? "text-warning"
        : "text-w-info-ink";

  return (
    <button
      type="button"
      data-notices
      aria-expanded={panelOpen}
      onClick={panelOpen ? hide : openPanel}
      className="ms-auto flex shrink-0 cursor-pointer items-center gap-1.5 whitespace-nowrap rounded-sm text-ink-2 transition-colors hover:text-text aria-expanded:text-text focus:outline-none focus-visible:ring-1 focus-visible:ring-logo-primary"
    >
      <Icon className={`h-3 w-3 ${iconColor}`} />
      {chipText}
    </button>
  );
};

export default NoticeChip;
