import { useState } from "react";
import { STAGE_MARGIN } from "@twigo/ui";

/** The width of an object's own page from which it draws the full page: a wide action row, the sections open, and the property rows in two columns. */
export const FULL_PAGE = 900;

/**
 * Whether a form whose natural width is `natural` fits in `room`, which it
 * comes back to only with the margin to spare. A form that measures 0 fits
 * nowhere, and is not counted as one that was drawn when it measures again.
 * The 0 is a hidden copy that unmounts and mounts again (the containers' while
 * the usage is not ready, the vitals' while the cell holds no share of a base),
 * not a hidden tab, which keeps its last width in `useClientWidth`.
 */
export function useFits(room: number, natural: number): boolean {
  return useHeld(natural > 0 ? room : 0, natural + STAGE_MARGIN);
}

/**
 * Whether a stage that starts at `from` px is drawn at `width`, remembering
 * whether it was: it comes at `from` and stays down to the margin below it, so
 * that a width on the boundary does not flicker. A width of 0 is none measured,
 * and no stage stands on it, as a form that measures 0 fits nowhere.
 */
export function useHeld(width: number, from: number): boolean {
  const [drawn, setDrawn] = useState(false);
  const next = width > 0 && width >= (drawn ? from - STAGE_MARGIN : from);
  if (next !== drawn) setDrawn(next);
  return next;
}
