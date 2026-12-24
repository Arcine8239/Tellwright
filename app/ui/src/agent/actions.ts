import { emit } from "@tauri-apps/api/event";
import { commands } from "@/bindings";
import { OPEN_PANEL_EVENT, TALK_EVENT } from "./state";

// The quick select's commands. Dashboard actions go ahead without asking (as the agent's prompt
// has it); they use the core's typed ops, never the agent, so they cost nothing.

type Ok = { ok: true } | { ok: false; error: string };

const fail = (error: unknown): Ok => ({ ok: false, error: String(error) });

/** The id of the dashboard tab with this name, creating it at the end if missing. */
async function tabNamed(name: string): Promise<number> {
  const got = await commands.agentDashboardGet(null);
  if (got.status === "error") throw got.error;
  const tab = got.data.tabs.find(
    (t) => t.name.toLowerCase() === name.toLowerCase(),
  );
  if (tab) return tab.id;
  const made = await commands.agentDashboardApply({ op: "create_tab", name });
  if (made.status === "error") throw made.error;
  if (made.data == null) throw `no id for new tab ${name}`;
  return made.data;
}

export async function openPanel(): Promise<Ok> {
  try {
    await commands.showMainWindowCommand();
    await emit(OPEN_PANEL_EVENT);
    return { ok: true };
  } catch (e) {
    return fail(e);
  }
}

/** Brings the main window forward on a chat; `thread` null opens the Agent chat page as it is. */
export async function openChat(thread: string | null): Promise<Ok> {
  return openAt({ chat: true, thread });
}

/** Brings the main window forward on one job. */
export async function openJob(job: string): Promise<Ok> {
  return openAt({ job });
}

async function openAt(target: { chat?: boolean; thread?: string | null; job?: string }): Promise<Ok> {
  try {
    await commands.showMainWindowCommand();
    await emit(OPEN_PANEL_EVENT, target);
    return { ok: true };
  } catch (e) {
    return fail(e);
  }
}

/**
 * Talk to the agent, as its key does: the core opens the microphone and the overlay shows it. Only
 * ever called from the user's own click.
 */
export async function talk(): Promise<Ok> {
  try {
    await emit(TALK_EVENT);
    return { ok: true };
  } catch (e) {
    return fail(e);
  }
}

export async function newNote(): Promise<Ok> {
  try {
    const tab = await tabNamed("Notes");
    const r = await commands.agentDashboardApply({
      op: "add_block",
      tab,
      // The catalogue's sticky note (v2); the core checks it against catalogue.json.
      block_type: "note",
      fields: { body: "" },
    });
    return r.status === "ok" ? { ok: true } : fail(r.error);
  } catch (e) {
    return fail(e);
  }
}

export async function startTimer(minutes: number, label: string): Promise<Ok> {
  try {
    const tab = await tabNamed("Actions");
    const r = await commands.agentDashboardApply({
      op: "add_block",
      tab,
      block_type: "timer",
      fields: {
        label,
        seconds: minutes * 60,
        started_at: new Date().toISOString(),
      },
    });
    return r.status === "ok" ? { ok: true } : fail(r.error);
  } catch (e) {
    return fail(e);
  }
}

export async function startMeetingNotes(): Promise<Ok> {
  try {
    const r = await commands.meetingStart();
    return r.status === "ok" ? { ok: true } : fail(r.error);
  } catch (e) {
    return fail(e);
  }
}
