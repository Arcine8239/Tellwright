// Ctrl+K: go to a page or a setting; start or stop meeting notes or work mode, or a new agent chat;
// find a meeting by its title or one of your words. Lists are read once as it opens, so typing never
// waits on them; what was written and said in meetings is searched after a pause, and its lines join
// below. A combobox over a list: the box keeps the focus and says which line is picked.
import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { commands } from "@/bindings";
import { openSection } from "@/app/sectionNav";
import { openMeeting } from "@/app/meetings/alerts";
import { notify } from "@/stores/noticeStore";
import { askNewChat } from "./newChat";
import { SECTIONS_CONFIG, type SidebarSection } from "@/components/Sidebar";
import { useSettings } from "@/hooks/useSettings";
import { FORMER_NAMES, SETTINGS_PAGES, SETTING_NAMES } from "./settingsIndex";
import { focusPageTitle } from "./focusPageTitle";
import { OTHER_DIALOG } from "./otherDialog";
import { useWorkState } from "./useWorkState";
import "./shell.css";

interface Item {
  /** It does something here rather than going somewhere. */
  stays?: boolean;
  label: string;
  /** Which kind of line it is, said beside it. */
  kind: string;
  run: () => void;
  /** The words around a match in a meeting's text. */
  snippet?: string;
  /** Also matched, never shown: what a word sounds like. */
  also?: string;
  /** Settings, meetings and words show only once something is typed. */
  searchOnly?: boolean;
}

const APP: SidebarSection[] = ["dashboard", "meetings", "dictation", "agent"];
const DICTATION = ["modes", "rulesheet", "words", "apps", "keybinds", "models"] as const;
const PER_GROUP = 8;
/** How long typing rests before meeting text is searched: each search reads every meeting. */
const PAUSE_MS = 150;
/** The parts of a meeting searched by the core; titles are matched here, as they are typed. */
const FIELDS = { summary: "sidebar.command.inSummary", notes: "sidebar.command.inNotes", transcript: "sidebar.command.inTranscript" } as const;

/** One line of `text_search` (app/core/src/meeting/search.rs). */
interface TextHit {
  meeting_id: number;
  title: string;
  field: "title" | keyof typeof FIELDS;
  snippet: string;
}

export function CommandBar() {
  const [open, setOpen] = useState(false);
  const back = useRef<HTMLElement | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.key.toLowerCase() !== "k" || !(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey)
        return;
      // Never over another dialog: it may be a card asking for a yes.
      if (document.querySelector(OTHER_DIALOG)) return;
      e.preventDefault();
      back.current = document.activeElement as HTMLElement | null;
      setOpen(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  if (!open) return null;
  return (
    <Bar
      onClose={(restore) => {
        setOpen(false);
        if (restore) back.current?.focus();
      }}
    />
  );
}

interface Meeting {
  id: number;
  title: string;
  started_at: string;
  status: string;
}

function Bar({ onClose }: { onClose: (restore: boolean) => void }) {
  const { t } = useTranslation();
  const { settings } = useSettings();
  const { state: work } = useWorkState();
  const [query, setQuery] = useState("");
  const [at, setAt] = useState(0);
  // null until read: "start" and "stop" are offered only once it is known which one is true.
  const [meetings, setMeetings] = useState<Meeting[] | null>(null);
  const [mine, setMine] = useState<{ id: number; text: string; heard: string[] }[]>([]);
  // What the last finished search of meeting text found, and for which words.
  const [said, setSaid] = useState<{ for: string; hits: TextHit[]; failed?: boolean }>({ for: "", hits: [] });
  const input = useRef<HTMLInputElement>(null);
  const id = useId();
  const typed = query.trim();

  useEffect(() => {
    if (!typed) return;
    let live = true;
    const wait = setTimeout(() => {
      invoke<TextHit[] | null>("text_search", { query: typed, limit: PER_GROUP })
        .then((hits) => live && setSaid({ for: typed, hits: hits ?? [] }))
        .catch((e) => {
          console.error("search meeting text", e);
          if (live) setSaid({ for: typed, hits: [], failed: true });
        });
    }, PAUSE_MS);
    return () => {
      live = false;
      clearTimeout(wait);
    };
  }, [typed]);

  useEffect(() => input.current?.focus(), []);
  useEffect(() => {
    let live = true;
    void commands
      .meetingList()
      .then((r) => {
        if (live && r.status === "ok") setMeetings([...r.data].sort((a, b) => b.started_at.localeCompare(a.started_at)));
      })
      .catch(() => {});
    void commands
      .wordsList()
      .then((r) => {
        if (live && r.status === "ok") setMine([...r.data].sort((a, b) => b.id - a.id));
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);

  const go = t("sidebar.command.goTo");
  const begin = t("sidebar.command.start");
  const recording = !!meetings?.some((m) => m.status === "recording");

  // The same command as the Meetings page's button, which asks nothing first either; its own words
  // when it fails, and the meeting is opened so the recording is in front of you.
  const toggleNotes = async (stopping: boolean) => {
    try {
      const r = await (stopping ? commands.meetingStop() : commands.meetingStart());
      if (r.status === "error") throw r.error;
      openMeeting(r.data);
    } catch (e) {
      console.error(stopping ? "stop meeting notes" : "start meeting notes", e);
      openMeeting();
      notify({ title: t(stopping ? "meetings.errors.stop" : "meetings.errors.start"), key: "shell/meeting" });
    }
    requestAnimationFrame(focusPageTitle);
  };
  const settingKind = t("sidebar.settingsLabel");
  const items: Item[] = [
    ...APP.map((s) => ({ label: t(SECTIONS_CONFIG[s].labelKey), kind: go, run: () => openSection(s) })),
    ...DICTATION.map((p) => ({
      label: t(`dictationSettings.nav.${p}`),
      kind: t("sidebar.dictation"),
      run: () => openSection("dictation", p),
    })),
    ...SETTINGS_PAGES.filter((s) => SECTIONS_CONFIG[s].enabled(settings)).flatMap((s) => [
      {
        label: t(SECTIONS_CONFIG[s].labelKey),
        also: FORMER_NAMES[s] && t(FORMER_NAMES[s]),
        kind: settingKind,
        run: () => openSection(s),
      },
      ...SETTING_NAMES[s].map((key) => ({
        label: t(key),
        kind: settingKind,
        run: () => openSection(s),
        searchOnly: true,
      })),
    ]),
    ...(meetings
      ? [{ label: t(recording ? "sidebar.command.stopNotes" : "meetings.start"), kind: begin, run: () => void toggleNotes(recording), stays: true }]
      : []),
    {
      label: t("sidebar.command.newChat"),
      kind: begin,
      run: () => {
        openSection("agent");
        askNewChat();
      },
    },
    ...(work
      ? [
          {
            label: t(work === "Off" ? "sidebar.command.workOn" : "sidebar.command.workOff"),
            kind: begin,
            run: () => void invoke("work_mode_set", { on: work === "Off" }).catch(() => openSection("dictation", "models")),
            stays: true,
          },
        ]
      : []),
    ...(meetings ?? []).map((m) => ({
      label: m.title || t("meetings.untitled"),
      kind: t("sidebar.meetings"),
      run: () => openMeeting(m.id),
      searchOnly: true,
    })),
    ...mine.map((w) => ({
      label: w.text,
      also: w.heard.join(" "),
      kind: t("dictationSettings.nav.words"),
      run: () => openSection("dictation", "words"),
      searchOnly: true,
    })),
  ];

  const words = query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  const shown = new Map<string, number>();
  const current = typed !== "" && said.for === typed;
  const inText: Item[] = current
    ? (Object.keys(FIELDS) as (keyof typeof FIELDS)[]).flatMap((field) =>
        said.hits
          .filter((h) => h.field === field)
          .slice(0, PER_GROUP)
          .map((h) => ({
            label: h.title || t("meetings.untitled"),
            kind: t(FIELDS[field]),
            snippet: h.snippet,
            run: () => openMeeting(h.meeting_id),
          })),
      )
    : [];
  const listed = items.filter((i) => {
    const text = `${i.label} ${i.also ?? ""}`.toLocaleLowerCase();
    if (words.length ? !words.every((w) => text.includes(w)) : i.searchOnly) return false;
    const n = (shown.get(i.kind) ?? 0) + 1;
    shown.set(i.kind, n);
    return n <= PER_GROUP;
  });
  // Added at the end, so a late answer never moves the line already picked.
  const found = [...listed, ...inText];
  const picked = Math.min(at, Math.max(0, found.length - 1));
  const optionId = (i: number) => `${id}-${i}`;

  useEffect(() => {
    document.getElementById(optionId(picked))?.scrollIntoView?.({ block: "nearest" });
  });

  const run = (item: Item) => {
    // A pick that goes somewhere takes the focus to that page's title; one that stays puts it back.
    onClose(!!item.stays);
    item.run();
    if (!item.stays) requestAnimationFrame(focusPageTitle);
  };

  return (
    <div className="shell-bar" onMouseDown={(e) => e.target === e.currentTarget && onClose(true)}>
      <div
        className="shell-bar__box"
        role="dialog"
        aria-modal="true"
        aria-label={t("sidebar.command.title")}
        // A press on the bar itself would drop the focus on the page behind it, out of Escape's reach.
        onMouseDown={(e) => {
          const on = e.target as HTMLElement;
          if (on !== input.current && on.getAttribute("role") !== "listbox") e.preventDefault();
        }}
      >
        <input
          ref={input}
          role="combobox"
          aria-expanded="true"
          aria-controls={`${id}-list`}
          aria-activedescendant={found.length ? optionId(picked) : undefined}
          aria-label={t("sidebar.command.placeholder")}
          placeholder={t("sidebar.command.placeholder")}
          autoComplete="off"
          spellCheck={false}
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setAt(0);
          }}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (e.key === "Escape") onClose(true);
            else if (e.key === "ArrowDown") setAt(found.length ? (picked + 1) % found.length : 0);
            else if (e.key === "ArrowUp") setAt(found.length ? (picked - 1 + found.length) % found.length : 0);
            else if (e.key === "Enter" && found[picked]) run(found[picked]);
            else if (e.key !== "Tab") return;
            e.preventDefault();
            e.stopPropagation();
          }}
        />
        <ul id={`${id}-list`} role="listbox" aria-label={t("sidebar.command.title")}>
          {found.map((item, i) => (
            <li
              key={`${item.kind}/${item.label}/${i}`}
              id={optionId(i)}
              role="option"
              aria-selected={i === picked}
              onMouseMove={() => setAt(i)}
              onClick={() => run(item)}
              data-said={item.snippet === undefined ? undefined : ""}
            >
              <span dir="auto">{item.label}</span>
              <small>{item.kind}</small>
              {item.snippet !== undefined && <bdi>{item.snippet}</bdi>}
            </li>
          ))}
        </ul>
        {current && said.failed ? (
          <p className="shell-bar__none" role="status">
            {t("sidebar.command.textFailed")}
          </p>
        ) : (
          // Not "nothing" while meeting text is still being searched.
          found.length === 0 &&
          (!typed || current) && (
            <p className="shell-bar__none" role="status">
              {t("sidebar.command.empty")}
            </p>
          )
        )}
      </div>
    </div>
  );
}
