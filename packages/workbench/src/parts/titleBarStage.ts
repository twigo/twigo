/** Where the traffic lights end: what stands left of them starts after it (`trafficLightPosition` in `tauri.conf.json`). */
export const TRAFFIC_LIGHTS = 84;
/** The button that shows the side bar, its margin and the gap after it. */
export const SHOW_BUTTON = 30;
export const BAR_GAP = 12;
const ROUNDING = 0.5;

/** What stands at the bar's right end and folds to its icon, in the order it does: what waits for the person keeps its words the longest. */
const FOLDING = ["goTo", "sessions", "waits"] as const;

/** How many parts of the right end are folded, from none to all of them. */
export const EVERY_FOLDS = [0, 1, 2, 3] as const;
export type Folds = (typeof EVERY_FOLDS)[number];

export function isFolded(
  part: (typeof FOLDING)[number],
  folds: Folds,
): boolean {
  return FOLDING.indexOf(part) < folds;
}

/** The width the grid gives the breadcrumb's column in a bar `width` wide, with a right end `end` wide. */
export function breadcrumbRoom(width: number, end: number): number {
  return width - BAR_GAP - end;
}

/** What the hidden copies of the title bar's parts measure at their natural size. */
export interface TitleBarWidths {
  /** What stands before the breadcrumb: room for the window's buttons and the button that shows the side bar, or nothing. */
  readonly lead: number;
  /** The breadcrumb with the chip's words. */
  readonly crumbs: number;
  /** The right end at each of {@link EVERY_FOLDS}. */
  readonly ends: Readonly<Record<Folds, number>>;
}

export interface TitleBarStage {
  readonly folds: Folds;
  readonly chipFolded: boolean;
}

/**
 * Which parts of the title bar give way at a measured width: those of its
 * right end one by one ({@link FOLDING}), and then the mode chip, each to its
 * icon. Past that the layout cuts the editor's crumb and the scope in the
 * middle, sharing what the name leaves them, and the name only once both are
 * at their floors; the chip, which says the context's mode, is folded and never
 * cut. The widths come rounded, each off by up to half a pixel, so a part
 * stays unfolded only where it fits whichever way they were rounded. `width`
 * is the bar's content width, as the observer reports it, and the room the
 * breadcrumb has is what its grid column leaves.
 */
export function titleBarStage(
  width: number,
  { lead, crumbs, ends }: TitleBarWidths,
): TitleBarStage {
  if (
    width === 0 ||
    crumbs === 0 ||
    EVERY_FOLDS.some((folds) => ends[folds] === 0)
  ) {
    return { folds: 0, chipFolded: false };
  }
  const folds = EVERY_FOLDS.find(
    (each) =>
      lead + crumbs + ROUNDING <=
      breadcrumbRoom(width - ROUNDING, ends[each] + ROUNDING),
  );
  return { folds: folds ?? 3, chipFolded: folds === undefined };
}
