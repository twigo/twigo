import type { Item, RowHealth, Run } from "@twigo/protocol";
import {
  CAPTION_HEIGHT,
  LINE_HEIGHT,
  PARENT_ROW_HEIGHT,
  ROW_HEIGHT,
  type GridRun,
} from "@twigo/ui";

/** What a caption says over the rows of each health. */
export const CAPTIONS: Readonly<Record<RowHealth, string>> = {
  failing: "Failing",
  pending: "Pending",
  healthy: "Healthy",
  finished: "Finished",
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

/**
 * The heights of the core's runs. In a `tree` the groups are parents, and in a
 * list of objects `owning` pods each row is one: a parent is the taller.
 */
export function gridRuns(
  runs: readonly Run[],
  { tree = false, owning = false } = {},
): GridRun[] {
  const height = {
    caption: CAPTION_HEIGHT,
    group: tree ? PARENT_ROW_HEIGHT : ROW_HEIGHT,
    row: owning ? PARENT_ROW_HEIGHT : ROW_HEIGHT,
  };
  return runs.map((run) => ({
    count: run.count,
    size: height[run.of] + (run.lined ? LINE_HEIGHT : 0),
  }));
}

/** Whether the item at an index of the sequence has a second line. */
export function linedIn(runs: readonly Run[]): (index: number) => boolean {
  const ends: number[] = [];
  let length = 0;
  for (const { count } of runs) {
    length += count;
    ends.push(length);
  }
  return (index) => {
    let low = 0;
    let high = ends.length - 1;
    while (low < high) {
      const middle = (low + high) >> 1;
      if ((ends[middle] ?? 0) > index) high = middle;
      else low = middle + 1;
    }
    return runs[low]?.lined === true;
  };
}
