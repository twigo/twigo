import { leaving } from "@twigo/ui";

export type GrantColumn =
  "Context" | "Namespaces" | "Logs" | "Last used" | "State" | "Actions";

export interface Column {
  readonly name: GrantColumn;
  /** In px: what the column takes, or the least it takes while it grows with the room. */
  readonly width: number;
  readonly grows?: boolean;
  /** Where the column goes as the page narrows: the lowest leaves first. A column with none stays. */
  readonly drop?: number;
}

/** Between two columns, in px, as the `pr-3` of a table's cells draws it. */
const GAP = 12;

const COLUMNS: readonly Column[] = [
  { name: "Context", width: 96, grows: true },
  { name: "Namespaces", width: 120, grows: true, drop: 3 },
  { name: "Logs", width: 44, drop: 1 },
  { name: "Last used", width: 104, drop: 0 },
  { name: "State", width: 152, drop: 2 },
  { name: "Actions", width: 192 },
];

const STAYING = COLUMNS.filter(({ drop }) => drop === undefined);

/** Each takes the gap its cell leaves on its right, as the last column, which stays, is the one without. */
const LEAVERS = COLUMNS.flatMap(({ name, width, drop }) =>
  drop === undefined ? [] : [{ name, width: width + GAP, drop }],
);

/** The room the page's columns take at their narrowest, when only those that stay are left. */
export const LEAST_ROOM = STAYING.reduce(
  (sum, { width }) => sum + width,
  GAP * (STAYING.length - 1),
);

/**
 * The columns every card draws in `room` px: all of them, or what is left when
 * the first to leave have gone, one at a time, until the rest fit. The same
 * room gives the same columns, whichever way it came.
 */
export function columnsIn(room: number): readonly Column[] {
  const gone = leaving(LEAST_ROOM, LEAVERS, room);
  return COLUMNS.filter(({ name }) => !gone.has(name));
}

/** `grid-template-columns` for a table of `columns`: the same for every card, so a column stands at one x in all of them. Each column but the last holds the gap its cell leaves on its right. */
export function template(columns: readonly Column[]): string {
  return columns
    .map(({ width, grows }, index) => {
      const track = width + (index < columns.length - 1 ? GAP : 0);
      return grows ? `minmax(${String(track)}px, 1fr)` : `${String(track)}px`;
    })
    .join(" ");
}
