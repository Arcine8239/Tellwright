import { call } from "./coreCall";

/** What the agent wrote down at a wall (the core's Lesson): hints it keeps for later jobs. */
export type LessonText = { site: string | null; shortcut: string | null; problem: string; cause: string; worked: string };
export type Lesson = LessonText & { id: number; job: string; created_at: string; updated_at: string };
/** Every lesson, the one used last first. */
export const lessonsList = () => call<Lesson[]>("lessonsList", "lessons_list", {});
export const lessonUpdate = (id: number, lesson: LessonText) => call<null>("lessonUpdate", "lesson_update", { id, lesson });
/** The user's delete, also the Undo at the end of the job that saved it. */
export const lessonDelete = (id: number) => call<null>("lessonDelete", "lesson_delete", { id });
