// block_type -> renderer. Every catalogue type must have one (blocks.test.tsx checks).
import type { Renderer } from "./parts";
import { textRenderers } from "./renderers/text";
import { listRenderers } from "./renderers/lists";
import { tableRenderers } from "./renderers/tables";
import { timeRenderers } from "./renderers/time";
import { dataRenderers } from "./renderers/data";
import { mediaRenderers } from "./renderers/media";
import { inputRenderers } from "./renderers/inputs";

export const RENDERERS: Record<string, Renderer> = {
  ...textRenderers,
  ...listRenderers,
  ...tableRenderers,
  ...timeRenderers,
  ...dataRenderers,
  ...mediaRenderers,
  ...inputRenderers,
};
