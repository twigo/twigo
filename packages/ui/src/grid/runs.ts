import { useState } from "react";

export const ROW_HEIGHT = 24;
export const PARENT_ROW_HEIGHT = 28;
export const CAPTION_HEIGHT = 28;
/** What a second line adds to the height of its row. */
export const LINE_HEIGHT = 22;

/** Items that follow one another and are of one height. */
export interface GridRun {
  readonly count: number;
  readonly size: number;
  /** Its items have a second line, which their size counts. */
  readonly lined?: boolean;
}

/** The heights of a sequence of items, told by its runs. */
export interface Sizes {
  readonly runs: readonly GridRun[];
  readonly length: number;
  /** The height of the item at `index`, which is under `length`. */
  readonly sizeAt: (index: number) => number;
  /** Whether the item at `index` has a second line. */
  readonly linedAt: (index: number) => boolean;
  /**
   * The item's key to the virtualizer, its index. It is a function of its own
   * for each sizes, since a new one is what has the virtualizer measure every
   * item again, in the render that hands it the new runs.
   */
  readonly keyAt: (index: number) => number;
}

export function sizesOf(runs: readonly GridRun[]): Sizes {
  const ends: number[] = [];
  let length = 0;
  for (const { count } of runs) {
    length += count;
    ends.push(length);
  }
  const runAt = (index: number) => {
    let low = 0;
    let high = ends.length - 1;
    while (low < high) {
      const middle = (low + high) >> 1;
      if ((ends[middle] ?? 0) > index) high = middle;
      else low = middle + 1;
    }
    return runs[low];
  };
  return {
    runs,
    length,
    sizeAt: (index) => runAt(index)?.size ?? 0,
    linedAt: (index) => runAt(index)?.lined === true,
    keyAt: (index) => index,
  };
}

function sameRuns(a: readonly GridRun[], b: readonly GridRun[]): boolean {
  return (
    a === b ||
    (a.length === b.length &&
      a.every(
        (run, at) =>
          run.count === b[at]?.count &&
          run.size === b[at].size &&
          run.lined === b[at].lined,
      ))
  );
}

/** The sizes of `runs`, the same object while the runs say the same. */
export function useSizes(runs: readonly GridRun[]): Sizes {
  const [sizes, setSizes] = useState(() => sizesOf(runs));
  if (sameRuns(sizes.runs, runs)) return sizes;
  const next = sizesOf(runs);
  setSizes(next);
  return next;
}
