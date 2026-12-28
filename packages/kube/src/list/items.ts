import type { Item, RowHealth, Run } from "@twigo/protocol";
import {
  CAPTION_HEIGHT,
  LINE_HEIGHT,
  ROW_HEIGHT,
  type GridRun,
  type Tone,
} from "@twigo/ui";

/** What a caption says over the rows of each health. */
export const CAPTIONS: Readonly<Record<RowHealth, string>> = {
  failing: "Failing",
  pending: "Pending",
  healthy: "Healthy",
  finished: "Finished",
};

export const HEALTH_TONE: Readonly<Record<RowHealth, Tone>> = {
  failing: "error",
  pending: "warn",
  healthy: "ok",
  finished: "idle",
};

/** The id of a group's item in the grid: no row's id starts so, so the two never meet. */
export const groupItemId = (group: string) => `group:${group}`;

/** The group an item id is of, none for a row's or a caption's. */
export const groupOf = (id: string): string | undefined =>
  id.startsWith("group:") ? id.slice("group:".length) : undefined;

export function itemId(item: Item): string {
  if (typeof item === "string") return item;
  return "group" in item ? groupItemId(item.group) : `caption:${item.caption}`;
}

/** The heights of the core's runs. */
export function gridRuns(runs: readonly Run[]): GridRun[] {
  return runs.map((run) => ({
    count: run.count,
    size:
      (run.of === "caption" ? CAPTION_HEIGHT : ROW_HEIGHT) +
      (run.lined ? LINE_HEIGHT : 0),
    lined: run.lined,
  }));
}
