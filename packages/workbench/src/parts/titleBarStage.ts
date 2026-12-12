/** Where the traffic lights end: the breadcrumb starts after them (`trafficLightPosition` in `tauri.conf.json`). */
export const TRAFFIC_LIGHTS = 84;
export const BAR_GAP = 12;
const ROUNDING = 0.5;

/** The width the grid gives the breadcrumb's column in a bar `width` wide, with a Go to `goTo` wide. */
export function breadcrumbRoom(width: number, goTo: number): number {
  return width - BAR_GAP - goTo;
}

/** What the hidden copies of the title bar's parts measure at their natural size. */
export interface TitleBarWidths {
  /** The breadcrumb with the chip's words, without the room for the traffic lights. */
  readonly crumbs: number;
  readonly goTo: number;
  /** Go to as its icon and its key. */
  readonly folded: number;
}

export interface TitleBarStage {
  readonly goToFolded: boolean;
  readonly chipFolded: boolean;
}

const UNFOLDED: TitleBarStage = { goToFolded: false, chipFolded: false };

/**
 * Which parts of the title bar give way at a measured width, in this order:
 * Go to folds to its icon and its key, then the mode chip folds to its icon.
 * Past that the layout cuts the editor's crumb and the scope in the middle,
 * sharing what the name leaves them, and the name only once both are at their
 * floors, so that the chip, which says the context's mode, stays longer than
 * any cut. The widths come rounded, each off by up to half a pixel, so a part
 * stays unfolded only where it fits whichever way they were rounded. `width`
 * is the bar's content width, as the observer reports it, and the room the
 * breadcrumb has is what its grid column leaves.
 */
export function titleBarStage(
  width: number,
  { crumbs, goTo, folded }: TitleBarWidths,
): TitleBarStage {
  if (width === 0 || crumbs === 0 || goTo === 0 || folded === 0) {
    return UNFOLDED;
  }
  const fits = (beside: number) =>
    TRAFFIC_LIGHTS + crumbs + ROUNDING <=
    breadcrumbRoom(width - ROUNDING, beside + ROUNDING);
  if (fits(goTo)) return UNFOLDED;
  return { goToFolded: true, chipFolded: !fits(folded) };
}
