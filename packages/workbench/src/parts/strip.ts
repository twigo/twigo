/** The width of a list's tab in the editor area, the only tab the strip's stages keep room for: its title is cut at its end and only Close follows it, and `styles.css` caps the title so that the tab comes to this width. A tab with a state mark is wider, and so is one whose title is cut in the middle at a floor wider than the cap. */
export const TAB_MAX = 220;

/** The characters of an editor tab's title that its cut leaves, head and tail together. */
export const TITLE_FLOOR = 16;

/** What ends a part of an editor's title: its cut keeps the last part as its tail where that fits. */
export const TITLE_SEPARATOR = /[-:/]/;

/** The characters of a context's whole name that its cut leaves, head and tail together. */
export const NAME_FLOOR = 28;

/** The characters its own name keeps where a cluster has a row or a button. */
export const OWN_NAME_FLOOR = 16;

/** What ends a part of a space's name: its cut keeps the last part as its tail where that fits. */
export const NAME_SEPARATOR = /[:/]/;

/** The space before a strip's first tab, and between its tabs: `styles.css` draws both. */
export const TABS_START = 4;
export const TABS_GAP = 2;

/** The width of a permanent editor's tab, the first of its group: its 16 px icon between 7 px of padding and a 1 px edge on each side, which `styles.css` draws. */
export const PERMANENT_TAB = 32;

/** What a group's strip keeps free for dockview's overflow button: its 24 px and the 4 px after it. */
export const OVERFLOW_BUTTON = 28;

/** What a strip at the window's top keeps free between its tabs and its actions, to drag the window by. */
export const DRAG_ROOM = 40;

/** The space after a group's actions, at the strip's right end. */
export const ACTIONS_PADDING = 6;

/** The space between a group's actions and what ends the strip after them. */
export const ACTIONS_GAP = 8;

/** What a group's strip takes besides its actions, whatever they take: the space before the first tab, the active list's tab (`TAB_MAX`), the overflow button, the room to drag the window by and the space after the actions, and in the group that holds its space's permanent editor, that editor's tab and the space after it. */
export const stripKept = (permanent: boolean) =>
  TABS_START +
  (permanent ? PERMANENT_TAB + TABS_GAP : 0) +
  TAB_MAX +
  OVERFLOW_BUTTON +
  DRAG_ROOM +
  ACTIONS_PADDING;

/** What a list's tab and its actions at their last stage take, about. */
const LIST_LEAST = 330;

/** What the start and the end of the window's top row leave of it for the tabs and the actions between them before they fold their words: the permanent editor, one list with its actions, and the rest of `stripKept`. The same whatever is open, so that no tab moves under the pointer as another comes in front. */
export const STRIP_LEAVES = stripKept(true) - TAB_MAX + LIST_LEAST;
